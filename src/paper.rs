use crate::{
    classify::MarketClassifier,
    portfolio::{Portfolio, RiskEngine, RiskLimits},
    predictors::PredictorRegistry,
    rules::RuleParser,
    schema::{Market, MarketCategory, MarketOutcome},
    signals::SignalBook,
    strategy::{StrategyConfig, StrategyEngine, TradeAction},
};
use anyhow::{bail, Result};
use chrono::{DateTime, Utc};
use std::collections::HashMap;

#[derive(Debug, Clone)]
pub struct SimulationConfig {
    pub starting_bankroll: f64,
    pub strategy: StrategyConfig,
    pub risk: RiskLimits,
    pub signal_book: Option<SignalBook>,
}

impl Default for SimulationConfig {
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
pub struct SimulationTradeLog {
    pub market_id: String,
    pub title: String,
    pub category: MarketCategory,
    pub predictor: String,
    pub action: TradeAction,
    pub approved: bool,
    pub reason: String,
    pub p_yes: f64,
    pub p_no: f64,
    pub yes_edge: f64,
    pub no_edge: f64,
    pub stake: Option<f64>,
    pub quantity: Option<f64>,
    pub entry_price: Option<f64>,
    pub resolved_outcome: Option<MarketOutcome>,
    pub pnl: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct SimulationReport {
    pub total_markets: usize,
    pub trades_opened: usize,
    pub trades_closed: usize,
    pub final_cash: f64,
    pub realized_pnl: f64,
    pub win_rate: f64,
    pub open_exposure: f64,
    pub open_positions: usize,
    pub logs: Vec<SimulationTradeLog>,
}

pub struct PaperTrader {
    starting_bankroll: f64,
    classifier: MarketClassifier,
    predictors: PredictorRegistry,
    strategy: StrategyEngine,
    risk: RiskEngine,
}

impl PaperTrader {
    pub fn new(config: SimulationConfig) -> Self {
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

    pub fn simulate(&self, markets: &[Market]) -> Result<SimulationReport> {
        let mut enriched: Vec<Market> = markets
            .iter()
            .cloned()
            .map(|market| {
                let category = self.classifier.classify(&market);
                market.with_category(category)
            })
            .collect();

        let market_lookup: HashMap<String, Market> = enriched
            .iter()
            .cloned()
            .map(|market| (market.market_id.clone(), market))
            .collect();

        if market_lookup.len() != enriched.len() {
            bail!("duplicate market_id values found in input data");
        }

        enriched.sort_by_key(|market| market.effective_observed_at());

        let mut portfolio = Portfolio::new(self.starting_bankroll);
        let mut logs = Vec::new();
        let mut log_index = HashMap::new();

        for market in &enriched {
            self.resolve_due_positions(
                market.effective_observed_at(),
                &market_lookup,
                &mut portfolio,
                &mut logs,
                &log_index,
            );

            let category = market.effective_category();
            let rules = RuleParser::parse(market);
            let prediction = self.predictors.predict(category, market, &rules);
            let decision = self.strategy.evaluate(market, &prediction);

            let mut log = SimulationTradeLog {
                market_id: market.market_id.clone(),
                title: market.title.clone(),
                category,
                predictor: prediction.model_name.clone(),
                action: decision.action,
                approved: false,
                reason: format!(
                    "{} | {} | rules: {}",
                    prediction.rationale, decision.rationale, rules.settlement_summary
                ),
                p_yes: prediction.p_yes,
                p_no: prediction.p_no,
                yes_edge: decision.yes_edge,
                no_edge: decision.no_edge,
                stake: None,
                quantity: None,
                entry_price: None,
                resolved_outcome: None,
                pnl: None,
            };

            match self.risk.approve(&portfolio, market, &decision) {
                Ok(approved_trade) => {
                    portfolio
                        .open_position(approved_trade.clone(), market.effective_observed_at())?;
                    log.approved = true;
                    log.stake = Some(approved_trade.stake);
                    log.quantity = Some(approved_trade.quantity);
                    log.entry_price = Some(approved_trade.price);
                    log.reason = format!("opened | {}", log.reason);
                    log_index.insert(market.market_id.clone(), logs.len());
                }
                Err(reason) => {
                    log.reason = format!("skipped: {reason} | {}", log.reason);
                }
            }

            logs.push(log);
        }

        self.resolve_remaining_positions(&market_lookup, &mut portfolio, &mut logs, &log_index);

        Ok(SimulationReport {
            total_markets: markets.len(),
            trades_opened: logs.iter().filter(|log| log.approved).count(),
            trades_closed: portfolio.closed_positions().len(),
            final_cash: portfolio.cash(),
            realized_pnl: portfolio.realized_pnl(),
            win_rate: portfolio.win_rate(),
            open_exposure: portfolio.open_exposure(),
            open_positions: portfolio.open_positions_count(),
            logs,
        })
    }

    fn resolve_due_positions(
        &self,
        until: DateTime<Utc>,
        market_lookup: &HashMap<String, Market>,
        portfolio: &mut Portfolio,
        logs: &mut [SimulationTradeLog],
        log_index: &HashMap<String, usize>,
    ) {
        let mut due_markets = market_lookup
            .values()
            .filter(|market| {
                market.end_time <= until && portfolio.has_open_position(&market.market_id)
            })
            .collect::<Vec<_>>();

        due_markets.sort_by_key(|market| market.end_time);

        for market in due_markets {
            if let Some(outcome) = market.resolved_outcome {
                if let Some(closed) =
                    portfolio.resolve_position(&market.market_id, outcome, market.end_time)
                {
                    if let Some(index) = log_index.get(&market.market_id) {
                        if let Some(log) = logs.get_mut(*index) {
                            log.resolved_outcome = Some(outcome);
                            log.pnl = Some(closed.pnl);
                        }
                    }
                }
            }
        }
    }

    fn resolve_remaining_positions(
        &self,
        market_lookup: &HashMap<String, Market>,
        portfolio: &mut Portfolio,
        logs: &mut [SimulationTradeLog],
        log_index: &HashMap<String, usize>,
    ) {
        let mut markets = market_lookup.values().collect::<Vec<_>>();
        markets.sort_by_key(|market| market.end_time);

        for market in markets {
            if !portfolio.has_open_position(&market.market_id) {
                continue;
            }

            if let Some(outcome) = market.resolved_outcome {
                if let Some(closed) =
                    portfolio.resolve_position(&market.market_id, outcome, market.end_time)
                {
                    if let Some(index) = log_index.get(&market.market_id) {
                        if let Some(log) = logs.get_mut(*index) {
                            log.resolved_outcome = Some(outcome);
                            log.pnl = Some(closed.pnl);
                        }
                    }
                }
            }
        }
    }
}
