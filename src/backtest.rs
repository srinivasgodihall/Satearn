use crate::{
    classify::MarketClassifier,
    evaluation::{evaluate_samples, EvaluationReport, EvaluationSample},
    portfolio::{Portfolio, RiskEngine, RiskLimits},
    predictors::PredictorRegistry,
    rules::RuleParser,
    schema::{BinarySide, Market, MarketCategory, MarketOutcome},
    signals::SignalBook,
    snapshots::MarketSnapshot,
    strategy::{StrategyConfig, StrategyEngine},
};
use anyhow::{bail, Result};
use chrono::{DateTime, Utc};
use std::{
    collections::{BTreeSet, HashMap},
    path::PathBuf,
};

#[derive(Debug, Clone)]
pub struct BacktestConfig {
    pub starting_bankroll: f64,
    pub strategy: StrategyConfig,
    pub risk: RiskLimits,
    pub signal_book: Option<SignalBook>,
}

impl Default for BacktestConfig {
    fn default() -> Self {
        Self {
            starting_bankroll: 10_000.0,
            strategy: StrategyConfig::default(),
            risk: RiskLimits::default(),
            signal_book: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct BacktestSnapshotLog {
    pub fetched_at: DateTime<Utc>,
    pub source: String,
    pub path: Option<PathBuf>,
    pub market_count: usize,
    pub decisions_evaluated: usize,
    pub trades_opened: usize,
    pub trades_closed: usize,
    pub cash: f64,
    pub open_positions: usize,
    pub open_exposure: f64,
    pub mark_value: f64,
    pub unrealized_pnl: f64,
    pub equity: f64,
    pub drawdown: f64,
}

#[derive(Debug, Clone)]
pub struct BacktestTradeLog {
    pub market_id: String,
    pub title: String,
    pub category: MarketCategory,
    pub side: BinarySide,
    pub opened_at: DateTime<Utc>,
    pub entry_price: f64,
    pub stake: f64,
    pub quantity: f64,
    pub predicted_probability: f64,
    pub edge: f64,
    pub predictor: String,
    pub resolved_at: Option<DateTime<Utc>>,
    pub resolved_outcome: Option<MarketOutcome>,
    pub pnl: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct BacktestCategoryStats {
    pub category: MarketCategory,
    pub trades_opened: usize,
    pub trades_closed: usize,
    pub realized_pnl: f64,
    pub open_positions: usize,
    pub open_exposure: f64,
    pub win_rate: f64,
}

#[derive(Debug, Clone, Default)]
pub struct BacktestDiagnostics {
    pub strategy_no_trade: usize,
    pub trade_candidates: usize,
    pub risk_rejected: usize,
    pub rejection_reasons: Vec<BacktestRejectionReason>,
}

#[derive(Debug, Clone)]
pub struct BacktestRejectionReason {
    pub reason: String,
    pub count: usize,
}

#[derive(Debug, Clone)]
pub struct BacktestReport {
    pub snapshot_count: usize,
    pub first_snapshot_at: DateTime<Utc>,
    pub last_snapshot_at: DateTime<Utc>,
    pub unique_markets_seen: usize,
    pub decisions_evaluated: usize,
    pub trades_opened: usize,
    pub trades_closed: usize,
    pub final_cash: f64,
    pub realized_pnl: f64,
    pub unrealized_pnl: f64,
    pub final_equity: f64,
    pub max_drawdown: f64,
    pub win_rate: f64,
    pub open_positions: usize,
    pub open_exposure: f64,
    pub snapshot_logs: Vec<BacktestSnapshotLog>,
    pub trade_logs: Vec<BacktestTradeLog>,
    pub category_stats: Vec<BacktestCategoryStats>,
    pub evaluation: EvaluationReport,
    pub diagnostics: BacktestDiagnostics,
}

pub struct Backtester {
    starting_bankroll: f64,
    classifier: MarketClassifier,
    predictors: PredictorRegistry,
    strategy: StrategyEngine,
    risk: RiskEngine,
}

impl Backtester {
    pub fn new(config: BacktestConfig) -> Self {
        let predictors = match config.signal_book {
            Some(signal_book) => PredictorRegistry::default().with_signal_book(signal_book),
            None => PredictorRegistry::default(),
        };

        Self {
            starting_bankroll: config.starting_bankroll,
            classifier: MarketClassifier::default(),
            predictors,
            strategy: StrategyEngine::new(config.strategy),
            risk: RiskEngine::new(config.risk),
        }
    }

    pub fn run(&self, snapshots: &[MarketSnapshot]) -> Result<BacktestReport> {
        self.run_with_paths(snapshots.iter().cloned().map(|snapshot| (snapshot, None)))
    }

    pub fn run_with_paths(
        &self,
        snapshots: impl IntoIterator<Item = (MarketSnapshot, Option<PathBuf>)>,
    ) -> Result<BacktestReport> {
        let mut snapshots = snapshots.into_iter().collect::<Vec<_>>();
        if snapshots.is_empty() {
            bail!("backtest requires at least one market snapshot");
        }

        snapshots.sort_by_key(|(snapshot, _)| snapshot.fetched_at);
        let first_snapshot_at = snapshots[0].0.fetched_at;
        let last_snapshot_at = snapshots[snapshots.len() - 1].0.fetched_at;

        let mut portfolio = Portfolio::new(self.starting_bankroll);
        let mut seen_markets = BTreeSet::new();
        let mut last_markets = HashMap::new();
        let mut snapshot_logs = Vec::new();
        let mut trade_logs = Vec::new();
        let mut trade_log_index = HashMap::new();
        let mut opened_market_ids = BTreeSet::new();
        let mut decisions_evaluated = 0;
        let mut max_equity = self.starting_bankroll;
        let mut max_drawdown: f64 = 0.0;
        let mut strategy_no_trade = 0;
        let mut trade_candidates = 0;
        let mut risk_rejection_counts: HashMap<String, usize> = HashMap::new();

        for (snapshot, path) in snapshots {
            let mut step_decisions = 0;
            let mut step_opened = 0;
            let mut step_closed = 0;
            let observed_at = snapshot.fetched_at;
            let snapshot_markets =
                self.enrich_snapshot_markets(&snapshot.markets, observed_at, &mut seen_markets);

            for market in &snapshot_markets {
                last_markets.insert(market.market_id.clone(), market.clone());
            }

            step_closed += self.resolve_markets(
                &snapshot_markets,
                observed_at,
                &mut portfolio,
                &mut trade_logs,
                &trade_log_index,
            );

            for market in &snapshot_markets {
                if market.resolved_outcome.is_some() || market.end_time <= observed_at {
                    continue;
                }

                if opened_market_ids.contains(&market.market_id) {
                    continue;
                }

                step_decisions += 1;
                decisions_evaluated += 1;

                let category = market.effective_category();
                let rules = RuleParser::parse(market);
                let prediction = self.predictors.predict(category, market, &rules);
                let decision = self.strategy.evaluate(market, &prediction);

                if decision.side().is_none() {
                    strategy_no_trade += 1;
                    continue;
                }

                trade_candidates += 1;

                match self.risk.approve(&portfolio, market, &decision) {
                    Ok(approved_trade) => {
                        portfolio.open_position(approved_trade.clone(), observed_at)?;
                        opened_market_ids.insert(market.market_id.clone());
                        trade_log_index.insert(market.market_id.clone(), trade_logs.len());
                        trade_logs.push(BacktestTradeLog {
                            market_id: market.market_id.clone(),
                            title: market.title.clone(),
                            category,
                            side: approved_trade.side,
                            opened_at: observed_at,
                            entry_price: approved_trade.price,
                            stake: approved_trade.stake,
                            quantity: approved_trade.quantity,
                            predicted_probability: approved_trade.predicted_probability,
                            edge: approved_trade.edge,
                            predictor: prediction.model_name,
                            resolved_at: None,
                            resolved_outcome: None,
                            pnl: None,
                        });
                        step_opened += 1;
                    }
                    Err(reason) => {
                        *risk_rejection_counts
                            .entry(normalize_reason(&reason))
                            .or_default() += 1;
                    }
                }
            }

            let mark_value = mark_to_market(&portfolio, &last_markets);
            let open_exposure = portfolio.open_exposure();
            let unrealized_pnl = mark_value - open_exposure;
            let equity = portfolio.cash() + mark_value;
            max_equity = max_equity.max(equity);
            let drawdown = if max_equity > 0.0 {
                (max_equity - equity) / max_equity
            } else {
                0.0
            };
            max_drawdown = max_drawdown.max(drawdown);

            snapshot_logs.push(BacktestSnapshotLog {
                fetched_at: observed_at,
                source: snapshot.source,
                path,
                market_count: snapshot.market_count,
                decisions_evaluated: step_decisions,
                trades_opened: step_opened,
                trades_closed: step_closed,
                cash: portfolio.cash(),
                open_positions: portfolio.open_positions_count(),
                open_exposure,
                mark_value,
                unrealized_pnl,
                equity,
                drawdown,
            });
        }

        let final_mark_value = mark_to_market(&portfolio, &last_markets);
        let open_exposure = portfolio.open_exposure();
        let unrealized_pnl = final_mark_value - open_exposure;
        let final_equity = portfolio.cash() + final_mark_value;

        let evaluation = evaluate_trade_logs(&trade_logs);
        let risk_rejected = risk_rejection_counts.values().sum();
        let diagnostics = BacktestDiagnostics {
            strategy_no_trade,
            trade_candidates,
            risk_rejected,
            rejection_reasons: sorted_rejection_reasons(risk_rejection_counts),
        };

        Ok(BacktestReport {
            snapshot_count: snapshot_logs.len(),
            first_snapshot_at,
            last_snapshot_at,
            unique_markets_seen: seen_markets.len(),
            decisions_evaluated,
            trades_opened: trade_logs.len(),
            trades_closed: portfolio.closed_positions().len(),
            final_cash: portfolio.cash(),
            realized_pnl: portfolio.realized_pnl(),
            unrealized_pnl,
            final_equity,
            max_drawdown,
            win_rate: portfolio.win_rate(),
            open_positions: portfolio.open_positions_count(),
            open_exposure,
            category_stats: category_stats(&portfolio, &trade_logs),
            snapshot_logs,
            trade_logs,
            evaluation,
            diagnostics,
        })
    }

    fn enrich_snapshot_markets(
        &self,
        markets: &[Market],
        observed_at: DateTime<Utc>,
        seen_markets: &mut BTreeSet<String>,
    ) -> Vec<Market> {
        markets
            .iter()
            .cloned()
            .map(|mut market| {
                seen_markets.insert(market.market_id.clone());
                if market.observed_at.is_none() {
                    market.observed_at = Some(observed_at);
                }
                let category = self.classifier.classify(&market);
                market.with_category(category)
            })
            .collect()
    }

    fn resolve_markets(
        &self,
        markets: &[Market],
        observed_at: DateTime<Utc>,
        portfolio: &mut Portfolio,
        trade_logs: &mut [BacktestTradeLog],
        trade_log_index: &HashMap<String, usize>,
    ) -> usize {
        let mut closed_count = 0;

        for market in markets {
            let Some(outcome) = market.resolved_outcome else {
                continue;
            };

            if let Some(closed) =
                portfolio.resolve_position(&market.market_id, outcome, observed_at)
            {
                if let Some(index) = trade_log_index.get(&market.market_id) {
                    if let Some(log) = trade_logs.get_mut(*index) {
                        log.resolved_at = Some(observed_at);
                        log.resolved_outcome = Some(outcome);
                        log.pnl = Some(closed.pnl);
                    }
                }
                closed_count += 1;
            }
        }

        closed_count
    }
}

fn normalize_reason(reason: &str) -> String {
    if reason.starts_with("longshot probability") {
        "longshot probability below minimum".to_string()
    } else if reason.starts_with("longshot confidence") {
        "longshot confidence below minimum".to_string()
    } else if reason.starts_with("predicted probability") {
        "predicted probability below minimum".to_string()
    } else if reason.starts_with("market liquidity") {
        "market liquidity below minimum".to_string()
    } else if reason.starts_with("max side spread") {
        "max side spread exceeds limit".to_string()
    } else if reason.starts_with("quote failed sanity checks") {
        "quote failed sanity checks".to_string()
    } else if reason.starts_with("category exposure limit") {
        "category exposure limit reached".to_string()
    } else {
        reason.to_string()
    }
}

fn sorted_rejection_reasons(counts: HashMap<String, usize>) -> Vec<BacktestRejectionReason> {
    let mut reasons = counts
        .into_iter()
        .map(|(reason, count)| BacktestRejectionReason { reason, count })
        .collect::<Vec<_>>();
    reasons.sort_by(|left, right| {
        right
            .count
            .cmp(&left.count)
            .then_with(|| left.reason.cmp(&right.reason))
    });
    reasons.truncate(8);
    reasons
}

fn evaluate_trade_logs(trade_logs: &[BacktestTradeLog]) -> EvaluationReport {
    let samples = trade_logs
        .iter()
        .map(|trade| EvaluationSample {
            category: trade.category,
            side: trade.side,
            predicted_probability: trade.predicted_probability,
            edge: trade.edge,
            stake: trade.stake,
            pnl: trade.pnl,
            outcome: trade.resolved_outcome,
        })
        .collect::<Vec<_>>();

    evaluate_samples(&samples)
}

fn mark_to_market(portfolio: &Portfolio, last_markets: &HashMap<String, Market>) -> f64 {
    portfolio
        .open_positions()
        .map(|position| {
            let price = last_markets
                .get(&position.market_id)
                .and_then(|market| bid_price(position.side, market))
                .unwrap_or(position.entry_price);
            position.quantity * price
        })
        .sum()
}

fn bid_price(side: BinarySide, market: &Market) -> Option<f64> {
    let price = match side {
        BinarySide::Yes => market.yes_bid,
        BinarySide::No => market.no_bid,
    };

    (price.is_finite() && (0.0..=1.0).contains(&price)).then_some(price)
}

fn category_stats(
    portfolio: &Portfolio,
    trade_logs: &[BacktestTradeLog],
) -> Vec<BacktestCategoryStats> {
    #[derive(Default)]
    struct Builder {
        trades_opened: usize,
        trades_closed: usize,
        realized_pnl: f64,
        wins: usize,
        completed: usize,
        open_positions: usize,
        open_exposure: f64,
    }

    let mut stats: HashMap<MarketCategory, Builder> = HashMap::new();

    for log in trade_logs {
        stats.entry(log.category).or_default().trades_opened += 1;
    }

    for closed in portfolio.closed_positions() {
        let builder = stats.entry(closed.category).or_default();
        builder.trades_closed += 1;
        builder.realized_pnl += closed.pnl;
        if closed.outcome != MarketOutcome::Invalid {
            builder.completed += 1;
            if closed.pnl > 0.0 {
                builder.wins += 1;
            }
        }
    }

    for position in portfolio.open_positions() {
        let builder = stats.entry(position.category).or_default();
        builder.open_positions += 1;
        builder.open_exposure += position.stake;
    }

    let mut rows = stats
        .into_iter()
        .map(|(category, builder)| BacktestCategoryStats {
            category,
            trades_opened: builder.trades_opened,
            trades_closed: builder.trades_closed,
            realized_pnl: builder.realized_pnl,
            open_positions: builder.open_positions,
            open_exposure: builder.open_exposure,
            win_rate: if builder.completed == 0 {
                0.0
            } else {
                builder.wins as f64 / builder.completed as f64
            },
        })
        .collect::<Vec<_>>();

    rows.sort_by_key(|row| row.category.to_string());
    rows
}

#[cfg(test)]
mod tests {
    use super::{BacktestConfig, Backtester};
    use crate::{
        portfolio::RiskLimits,
        schema::{Market, MarketCategory, MarketOutcome},
        snapshots::MarketSnapshot,
        strategy::StrategyConfig,
    };
    use chrono::{TimeZone, Utc};

    fn sample_market(
        observed_at: chrono::DateTime<Utc>,
        yes_bid: f64,
        yes_ask: f64,
        outcome: Option<MarketOutcome>,
    ) -> Market {
        Market {
            market_id: "bt-sports-001".to_string(),
            title: "Will Team Alpha win the final?".to_string(),
            description: "This market resolves according to the official final result.".to_string(),
            category: Some(MarketCategory::Sports),
            end_time: Utc.with_ymd_and_hms(2026, 5, 1, 18, 0, 0).single().unwrap(),
            resolution_source: Some("Official league result".to_string()),
            rules_text: Some(
                "This market resolves to YES if Team Alpha wins the final.".to_string(),
            ),
            settlement_notes: None,
            yes_bid,
            yes_ask,
            no_bid: (1.0 - yes_ask).max(0.0),
            no_ask: (1.0 - yes_bid).min(1.0),
            liquidity: 50_000.0,
            volume: 150_000.0,
            tags: vec!["sports".to_string(), "final".to_string()],
            observed_at: Some(observed_at),
            resolved_outcome: outcome,
            quote: None,
        }
    }

    #[test]
    fn backtest_replays_snapshots_marks_to_market_and_resolves() {
        let t1 = Utc
            .with_ymd_and_hms(2026, 4, 29, 12, 0, 0)
            .single()
            .unwrap();
        let t2 = Utc
            .with_ymd_and_hms(2026, 4, 30, 12, 0, 0)
            .single()
            .unwrap();
        let t3 = Utc.with_ymd_and_hms(2026, 5, 1, 18, 0, 0).single().unwrap();
        let snapshots = vec![
            MarketSnapshot::new("fixture", t1, vec![sample_market(t1, 0.68, 0.70, None)]),
            MarketSnapshot::new("fixture", t2, vec![sample_market(t2, 0.82, 0.84, None)]),
            MarketSnapshot::new(
                "fixture",
                t3,
                vec![sample_market(t3, 0.99, 1.0, Some(MarketOutcome::Yes))],
            ),
        ];
        let backtester = Backtester::new(BacktestConfig {
            starting_bankroll: 1_000.0,
            strategy: StrategyConfig {
                execution_buffer: 0.0,
                minimum_edge_threshold: 0.001,
            },
            risk: RiskLimits {
                max_position_per_market: 100.0,
                max_exposure_per_category: 200.0,
                max_total_open_positions: 3,
                min_market_liquidity: 1_000.0,
                min_edge_threshold: 0.001,
                require_valid_quote: true,
                max_side_spread: Some(0.25),
                min_trade_probability: 0.01,
                longshot_price_threshold: 0.05,
                min_longshot_probability: 0.01,
                min_longshot_confidence: 0.10,
                max_longshot_stake_fraction: 1.0,
            },
            signal_book: None,
        });

        let report = backtester.run(&snapshots).unwrap();

        assert_eq!(report.snapshot_count, 3);
        assert_eq!(report.unique_markets_seen, 1);
        assert_eq!(report.trades_opened, 1);
        assert_eq!(report.trades_closed, 1);
        assert_eq!(report.open_positions, 0);
        assert!(report.realized_pnl > 0.0);
        assert!(report.final_equity > 1_000.0);
        assert!(report.snapshot_logs[1].unrealized_pnl > 0.0);
    }
}
