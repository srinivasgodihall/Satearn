use crate::{
    backtest::{BacktestConfig, BacktestReport, Backtester},
    classify::MarketClassifier,
    competition::{
        run_strategy_comparison, run_stress_test, CompetitionConfig, StrategyComparisonReport,
        StressTestReport,
    },
    portfolio::RiskLimits,
    signals::load_signal_book,
    snapshots::{list_snapshot_summaries, MarketSnapshot, SnapshotSummary},
    strategy::StrategyConfig,
};
use anyhow::{bail, Context, Result};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

#[derive(Debug, Clone)]
pub struct ReportConfig {
    pub snapshots_path: PathBuf,
    pub signals_path: Option<PathBuf>,
    pub out_path: PathBuf,
    pub bankroll: f64,
    pub min_liquidity: f64,
    pub min_edge: f64,
    pub execution_buffer: f64,
    pub max_spread: f64,
    pub max_open_positions: usize,
}

impl Default for ReportConfig {
    fn default() -> Self {
        Self {
            snapshots_path: PathBuf::from("data/demo/snapshots"),
            signals_path: Some(PathBuf::from("data/demo/signals/combined_latest.json")),
            out_path: PathBuf::from("reports/capstone_report.md"),
            bankroll: 10_000.0,
            min_liquidity: 10_000.0,
            min_edge: 0.03,
            execution_buffer: 0.02,
            max_spread: 0.25,
            max_open_positions: 12,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ReportWriteSummary {
    pub out_path: PathBuf,
    pub snapshot_count: usize,
    pub market_count: usize,
    pub trades_opened: usize,
    pub trades_closed: usize,
    pub final_equity: f64,
}

pub fn write_capstone_report(config: &ReportConfig) -> Result<ReportWriteSummary> {
    let snapshots = load_report_snapshots(&config.snapshots_path)?;
    let market_count = snapshots
        .iter()
        .flat_map(|(snapshot, _)| snapshot.markets.iter().map(|market| &market.market_id))
        .collect::<BTreeSet<_>>()
        .len();
    let signal_book = config
        .signals_path
        .as_ref()
        .filter(|path| path.exists())
        .map(|path| load_signal_book(path))
        .transpose()?;
    let backtester = Backtester::new(BacktestConfig {
        starting_bankroll: config.bankroll,
        strategy: StrategyConfig {
            execution_buffer: config.execution_buffer,
            minimum_edge_threshold: config.min_edge,
        },
        risk: RiskLimits {
            max_total_open_positions: config.max_open_positions,
            min_market_liquidity: config.min_liquidity,
            min_edge_threshold: config.min_edge,
            max_side_spread: Some(config.max_spread),
            ..RiskLimits::default()
        },
        signal_book,
    });
    let report = backtester.run_with_paths(snapshots.clone())?;
    let competition_config = CompetitionConfig {
        snapshots_path: config.snapshots_path.clone(),
        signals_path: config.signals_path.clone(),
        bankroll: config.bankroll,
    };
    let strategy_comparison = run_strategy_comparison(&competition_config)?;
    let stress_test = run_stress_test(&competition_config)?;
    let markdown = render_markdown(
        config,
        &snapshots,
        &report,
        &strategy_comparison,
        &stress_test,
        market_count,
    );

    if let Some(parent) = config.out_path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create report directory {}", parent.display()))?;
    }
    std::fs::write(&config.out_path, markdown)
        .with_context(|| format!("failed to write report {}", config.out_path.display()))?;

    Ok(ReportWriteSummary {
        out_path: config.out_path.clone(),
        snapshot_count: report.snapshot_count,
        market_count,
        trades_opened: report.trades_opened,
        trades_closed: report.trades_closed,
        final_equity: report.final_equity,
    })
}

fn render_markdown(
    config: &ReportConfig,
    snapshots: &[(MarketSnapshot, Option<PathBuf>)],
    report: &BacktestReport,
    strategy_comparison: &StrategyComparisonReport,
    stress_test: &StressTestReport,
    market_count: usize,
) -> String {
    let latest_snapshot = snapshots
        .iter()
        .max_by_key(|(snapshot, _)| snapshot.fetched_at)
        .map(|(snapshot, _)| snapshot);
    let category_counts = latest_snapshot.map(category_counts).unwrap_or_default();

    let mut out = String::new();
    out.push_str("# Satearn Capstone Report\n\n");
    out.push_str("## Project Summary\n\n");
    out.push_str("Satearn is a Rust-first Polymarket-style event-market research engine. It ingests event markets, normalizes them, classifies categories, parses settlement rules, matches external signals, estimates YES/NO probabilities, applies common strategy and risk logic, and evaluates paper-trading/backtest results. The project is paper-trading only and does not place live orders.\n\n");

    out.push_str("## Demo Dataset\n\n");
    out.push_str(&format!("- Snapshots: {}\n", report.snapshot_count));
    out.push_str(&format!("- Unique markets: {market_count}\n"));
    out.push_str(&format!(
        "- Window: {} -> {}\n",
        report.first_snapshot_at, report.last_snapshot_at
    ));
    out.push_str(&format!(
        "- Signals: {}\n\n",
        config
            .signals_path
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "none".to_string())
    ));

    out.push_str("## Latest Market Mix\n\n");
    out.push_str("| Category | Markets |\n|---|---:|\n");
    for (category, count) in category_counts {
        out.push_str(&format!("| {category} | {count} |\n"));
    }
    out.push('\n');

    out.push_str("## Backtest Summary\n\n");
    out.push_str("| Metric | Value |\n|---|---:|\n");
    out.push_str(&format!(
        "| Decisions evaluated | {} |\n",
        report.decisions_evaluated
    ));
    out.push_str(&format!(
        "| Strategy candidates | {} |\n",
        report.diagnostics.trade_candidates
    ));
    out.push_str(&format!(
        "| Risk rejected | {} |\n",
        report.diagnostics.risk_rejected
    ));
    out.push_str(&format!("| Trades opened | {} |\n", report.trades_opened));
    out.push_str(&format!("| Trades closed | {} |\n", report.trades_closed));
    out.push_str(&format!("| Final equity | ${:.2} |\n", report.final_equity));
    out.push_str(&format!("| Realized PnL | ${:.2} |\n", report.realized_pnl));
    out.push_str(&format!(
        "| Unrealized PnL | ${:.2} |\n",
        report.unrealized_pnl
    ));
    out.push_str(&format!(
        "| Max drawdown | {:.2}% |\n",
        report.max_drawdown * 100.0
    ));
    out.push_str(&format!(
        "| Win rate | {:.2}% |\n\n",
        report.win_rate * 100.0
    ));

    out.push_str("## Predictor Evaluation\n\n");
    out.push_str("| Metric | Value |\n|---|---:|\n");
    out.push_str(&format!(
        "| Closed trades evaluated | {} |\n",
        report.evaluation.closed_trades
    ));
    out.push_str(&format!(
        "| Brier score | {:.4} |\n",
        report.evaluation.brier_score
    ));
    out.push_str(&format!(
        "| Hit rate | {:.2}% |\n",
        report.evaluation.hit_rate * 100.0
    ));
    out.push_str(&format!(
        "| Average edge | {:.3} |\n",
        report.evaluation.average_edge
    ));
    out.push_str(&format!(
        "| ROI | {:.2}% |\n\n",
        report.evaluation.roi * 100.0
    ));

    if !report.evaluation.edge_buckets.is_empty() {
        out.push_str("## Edge Buckets\n\n");
        out.push_str("| Edge bucket | Closed | Open | Brier | Hit rate | ROI |\n|---|---:|---:|---:|---:|---:|\n");
        for row in &report.evaluation.edge_buckets {
            out.push_str(&format!(
                "| {} | {} | {} | {:.4} | {:.2}% | {:.2}% |\n",
                row.bucket,
                row.closed_trades,
                row.open_trades,
                row.brier_score,
                row.hit_rate * 100.0,
                row.roi * 100.0
            ));
        }
        out.push('\n');
    }

    if !strategy_comparison.rows.is_empty() {
        out.push_str("## Strategy Comparison\n\n");
        out.push_str("| Strategy | Opened | Closed | Final equity | Brier | ROI | Max DD | Risk rejected |\n|---|---:|---:|---:|---:|---:|---:|---:|\n");
        for row in &strategy_comparison.rows {
            out.push_str(&format!(
                "| {} | {} | {} | ${:.2} | {:.4} | {:.2}% | {:.2}% | {} |\n",
                row.name,
                row.trades_opened,
                row.trades_closed,
                row.final_equity,
                row.brier_score,
                row.roi * 100.0,
                row.max_drawdown * 100.0,
                row.risk_rejected
            ));
        }
        out.push('\n');
    }

    if !stress_test.rows.is_empty() {
        out.push_str("## Risk Stress Test\n\n");
        out.push_str("| Scenario | Opened | Closed | Final equity | Equity delta | PnL delta | Max DD |\n|---|---:|---:|---:|---:|---:|---:|\n");
        for row in &stress_test.rows {
            out.push_str(&format!(
                "| {} | {} | {} | ${:.2} | ${:.2} | ${:.2} | {:.2}% |\n",
                row.name,
                row.trades_opened,
                row.trades_closed,
                row.final_equity,
                row.equity_delta,
                row.pnl_delta,
                row.max_drawdown * 100.0
            ));
        }
        out.push('\n');
    }

    if !report.category_stats.is_empty() {
        out.push_str("## Category Performance\n\n");
        out.push_str("| Category | Opened | Closed | Realized PnL | Open Exposure | Win rate |\n|---|---:|---:|---:|---:|---:|\n");
        for row in &report.category_stats {
            out.push_str(&format!(
                "| {} | {} | {} | ${:.2} | ${:.2} | {:.2}% |\n",
                row.category,
                row.trades_opened,
                row.trades_closed,
                row.realized_pnl,
                row.open_exposure,
                row.win_rate * 100.0
            ));
        }
        out.push('\n');
    }

    if !report.diagnostics.rejection_reasons.is_empty() {
        out.push_str("## Risk Rejection Reasons\n\n");
        out.push_str("| Reason | Count |\n|---|---:|\n");
        for row in &report.diagnostics.rejection_reasons {
            out.push_str(&format!("| {} | {} |\n", row.reason, row.count));
        }
        out.push('\n');
    }

    out.push_str("## Architecture\n\n");
    out.push_str("```text\n");
    out.push_str("Ingestion -> Normalization -> Classification -> Rule Parsing -> External Signals -> Predictors -> Calibration -> Strategy -> Risk -> Paper/Backtest -> Dashboard/Report\n");
    out.push_str("```\n\n");
    out.push_str("## Limitations\n\n");
    out.push_str("- This report is generated from deterministic demo data unless pointed at live snapshots.\n");
    out.push_str("- The project does not place live trades.\n");
    out.push_str(
        "- Current predictors are calibrated heuristic baselines, not trained production models.\n",
    );
    out.push_str("- Real performance claims require a larger archive of timestamped snapshots and resolved outcomes.\n");

    out
}

fn category_counts(snapshot: &MarketSnapshot) -> BTreeMap<String, usize> {
    let classifier = MarketClassifier::default();
    let mut counts = BTreeMap::new();

    for market in &snapshot.markets {
        *counts
            .entry(classifier.classify(market).to_string())
            .or_insert(0) += 1;
    }

    counts
}

fn load_report_snapshots(path: &Path) -> Result<Vec<(MarketSnapshot, Option<PathBuf>)>> {
    if path.is_file() {
        let snapshot = MarketSnapshot::read_path(path)
            .with_context(|| format!("failed to read snapshot {}", path.display()))?;
        return Ok(vec![(snapshot, Some(path.to_path_buf()))]);
    }

    if !path.exists() {
        bail!("snapshot directory {} does not exist", path.display());
    }

    let mut summaries = dedupe_snapshot_summaries(list_snapshot_summaries(path)?);
    if summaries.is_empty() {
        bail!("no snapshot JSON files found in {}", path.display());
    }

    summaries.sort_by_key(|summary| summary.fetched_at);
    summaries
        .into_iter()
        .map(|summary| {
            let snapshot = MarketSnapshot::read_path(&summary.path)
                .with_context(|| format!("failed to read snapshot {}", summary.path.display()))?;
            Ok((snapshot, Some(summary.path)))
        })
        .collect()
}

fn dedupe_snapshot_summaries(summaries: Vec<SnapshotSummary>) -> Vec<SnapshotSummary> {
    let mut seen = BTreeSet::new();

    summaries
        .into_iter()
        .filter(|summary| {
            seen.insert((
                summary.fetched_at,
                summary.source.clone(),
                summary.market_count,
            ))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{write_capstone_report, ReportConfig};
    use crate::demo::write_demo_dataset;
    use std::{path::PathBuf, time::SystemTime};

    #[test]
    fn writes_capstone_report_from_demo_data() {
        let unique = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = PathBuf::from(std::env::temp_dir()).join(format!("satearn_report_{unique}"));
        let demo = write_demo_dataset(&root.join("demo")).unwrap();
        let out_path = root.join("report.md");

        let summary = write_capstone_report(&ReportConfig {
            snapshots_path: demo.snapshots_dir,
            signals_path: Some(demo.combined_signals),
            out_path: out_path.clone(),
            ..ReportConfig::default()
        })
        .unwrap();

        assert!(summary.out_path.exists());
        assert!(std::fs::read_to_string(out_path)
            .unwrap()
            .contains("Satearn Capstone Report"));

        std::fs::remove_dir_all(root).unwrap();
    }
}
