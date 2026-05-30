use crate::{
    backtest::{BacktestConfig, BacktestReport, Backtester},
    portfolio::RiskLimits,
    signals::{load_signal_book, SignalBook},
    snapshots::{list_snapshot_summaries, MarketSnapshot, SnapshotSummary},
    strategy::StrategyConfig,
};
use anyhow::{bail, Context, Result};
use serde::Serialize;
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone)]
pub struct CompetitionConfig {
    pub snapshots_path: PathBuf,
    pub signals_path: Option<PathBuf>,
    pub bankroll: f64,
}

impl Default for CompetitionConfig {
    fn default() -> Self {
        Self {
            snapshots_path: PathBuf::from("data/demo/snapshots"),
            signals_path: Some(PathBuf::from("data/demo/signals/combined_latest.json")),
            bankroll: 10_000.0,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct StrategyComparisonReport {
    pub rows: Vec<StrategyComparisonRow>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StrategyComparisonRow {
    pub name: String,
    pub description: String,
    pub trades_opened: usize,
    pub trades_closed: usize,
    pub final_equity: f64,
    pub realized_pnl: f64,
    pub max_drawdown: f64,
    pub brier_score: f64,
    pub hit_rate: f64,
    pub roi: f64,
    pub trade_candidates: usize,
    pub risk_rejected: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct StressTestReport {
    pub rows: Vec<StressScenarioRow>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StressScenarioRow {
    pub name: String,
    pub shock: String,
    pub trades_opened: usize,
    pub trades_closed: usize,
    pub final_equity: f64,
    pub realized_pnl: f64,
    pub max_drawdown: f64,
    pub equity_delta: f64,
    pub pnl_delta: f64,
}

#[derive(Debug, Clone)]
struct Variant {
    name: &'static str,
    description: &'static str,
    strategy: StrategyConfig,
    risk: RiskLimits,
    use_signals: bool,
}

pub fn run_strategy_comparison(config: &CompetitionConfig) -> Result<StrategyComparisonReport> {
    let snapshots = load_snapshots(&config.snapshots_path)?;
    let signals = load_optional_signals(config.signals_path.as_deref())?;
    let rows = comparison_variants()
        .into_iter()
        .map(|variant| {
            let report = run_variant(&snapshots, &signals, config.bankroll, &variant)?;
            Ok(StrategyComparisonRow {
                name: variant.name.to_string(),
                description: variant.description.to_string(),
                trades_opened: report.trades_opened,
                trades_closed: report.trades_closed,
                final_equity: report.final_equity,
                realized_pnl: report.realized_pnl,
                max_drawdown: report.max_drawdown,
                brier_score: report.evaluation.brier_score,
                hit_rate: report.evaluation.hit_rate,
                roi: report.evaluation.roi,
                trade_candidates: report.diagnostics.trade_candidates,
                risk_rejected: report.diagnostics.risk_rejected,
            })
        })
        .collect::<Result<Vec<_>>>()?;

    Ok(StrategyComparisonReport { rows })
}

pub fn run_stress_test(config: &CompetitionConfig) -> Result<StressTestReport> {
    let snapshots = load_snapshots(&config.snapshots_path)?;
    let signals = load_optional_signals(config.signals_path.as_deref())?;
    let base_variant = stress_base_variant();
    let base_report = run_variant(&snapshots, &signals, config.bankroll, &base_variant)?;
    let base_equity = base_report.final_equity;
    let base_pnl = base_report.realized_pnl;

    let mut rows = vec![stress_row(
        "Base",
        "Default capstone risk settings",
        &base_report,
        base_equity,
        base_pnl,
    )];

    for variant in stress_variants() {
        let report = run_variant(&snapshots, &signals, config.bankroll, &variant)?;
        rows.push(stress_row(
            variant.name,
            variant.description,
            &report,
            base_equity,
            base_pnl,
        ));
    }

    Ok(StressTestReport { rows })
}

fn run_variant(
    snapshots: &[(MarketSnapshot, Option<PathBuf>)],
    signals: &Option<SignalBook>,
    bankroll: f64,
    variant: &Variant,
) -> Result<BacktestReport> {
    let backtester = Backtester::new(BacktestConfig {
        starting_bankroll: bankroll,
        strategy: variant.strategy.clone(),
        risk: variant.risk.clone(),
        signal_book: variant.use_signals.then(|| signals.clone()).flatten(),
    });
    backtester.run_with_paths(snapshots.to_vec())
}

fn stress_row(
    name: &str,
    shock: &str,
    report: &BacktestReport,
    base_equity: f64,
    base_pnl: f64,
) -> StressScenarioRow {
    StressScenarioRow {
        name: name.to_string(),
        shock: shock.to_string(),
        trades_opened: report.trades_opened,
        trades_closed: report.trades_closed,
        final_equity: report.final_equity,
        realized_pnl: report.realized_pnl,
        max_drawdown: report.max_drawdown,
        equity_delta: report.final_equity - base_equity,
        pnl_delta: report.realized_pnl - base_pnl,
    }
}

fn comparison_variants() -> Vec<Variant> {
    vec![
        Variant {
            name: "Calibrated, no signals",
            description: "Category predictors with market anchoring, but no external signal book.",
            strategy: StrategyConfig::default(),
            risk: RiskLimits::default(),
            use_signals: false,
        },
        Variant {
            name: "Calibrated + signals",
            description: "Default system: calibrated predictors, external signals, and standard risk.",
            strategy: StrategyConfig::default(),
            risk: RiskLimits::default(),
            use_signals: true,
        },
        Variant {
            name: "Conservative risk",
            description: "Signals enabled with higher edge threshold, larger buffer, lower position count.",
            strategy: StrategyConfig {
                execution_buffer: 0.03,
                minimum_edge_threshold: 0.05,
            },
            risk: RiskLimits {
                max_total_open_positions: 6,
                max_exposure_per_category: 500.0,
                min_market_liquidity: 25_000.0,
                min_edge_threshold: 0.05,
                max_side_spread: Some(0.12),
                ..RiskLimits::default()
            },
            use_signals: true,
        },
        Variant {
            name: "Research aggressive",
            description: "Lower edge threshold to show the tradeoff between more trades and looser selectivity.",
            strategy: StrategyConfig {
                execution_buffer: 0.015,
                minimum_edge_threshold: 0.015,
            },
            risk: RiskLimits {
                max_total_open_positions: 16,
                min_market_liquidity: 5_000.0,
                min_edge_threshold: 0.015,
                max_side_spread: Some(0.30),
                ..RiskLimits::default()
            },
            use_signals: true,
        },
    ]
}

fn stress_base_variant() -> Variant {
    Variant {
        name: "Base",
        description: "Default capstone risk settings",
        strategy: StrategyConfig::default(),
        risk: RiskLimits::default(),
        use_signals: true,
    }
}

fn stress_variants() -> Vec<Variant> {
    vec![
        Variant {
            name: "Execution buffer +2%",
            description: "Raises execution buffer from 2% to 4%.",
            strategy: StrategyConfig {
                execution_buffer: 0.04,
                minimum_edge_threshold: 0.03,
            },
            risk: RiskLimits::default(),
            use_signals: true,
        },
        Variant {
            name: "Liquidity stress",
            description: "Requires higher liquidity and fewer total positions.",
            strategy: StrategyConfig::default(),
            risk: RiskLimits {
                min_market_liquidity: 100_000.0,
                max_total_open_positions: 8,
                ..RiskLimits::default()
            },
            use_signals: true,
        },
        Variant {
            name: "Spread stress",
            description: "Only allows very tight books with max side spread of 1%.",
            strategy: StrategyConfig::default(),
            risk: RiskLimits {
                max_side_spread: Some(0.01),
                ..RiskLimits::default()
            },
            use_signals: true,
        },
        Variant {
            name: "Category cap squeeze",
            description: "Cuts category exposure from 750 to 250.",
            strategy: StrategyConfig::default(),
            risk: RiskLimits {
                max_exposure_per_category: 250.0,
                ..RiskLimits::default()
            },
            use_signals: true,
        },
    ]
}

fn load_optional_signals(path: Option<&Path>) -> Result<Option<SignalBook>> {
    path.filter(|path| path.exists())
        .map(load_signal_book)
        .transpose()
}

fn load_snapshots(path: &Path) -> Result<Vec<(MarketSnapshot, Option<PathBuf>)>> {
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
    use super::{run_strategy_comparison, run_stress_test, CompetitionConfig};
    use crate::demo::write_demo_dataset;
    use std::{path::PathBuf, time::SystemTime};

    #[test]
    fn compares_demo_strategies() {
        let root = temp_root("satearn_compare");
        let demo = write_demo_dataset(&root).unwrap();
        let report = run_strategy_comparison(&CompetitionConfig {
            snapshots_path: demo.snapshots_dir,
            signals_path: Some(demo.combined_signals),
            ..CompetitionConfig::default()
        })
        .unwrap();

        assert!(report.rows.len() >= 3);
        assert!(report.rows.iter().any(|row| row.trades_opened > 0));

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn stress_tests_demo_strategy() {
        let root = temp_root("satearn_stress");
        let demo = write_demo_dataset(&root).unwrap();
        let report = run_stress_test(&CompetitionConfig {
            snapshots_path: demo.snapshots_dir,
            signals_path: Some(demo.combined_signals),
            ..CompetitionConfig::default()
        })
        .unwrap();

        assert!(report.rows.len() >= 4);
        assert_eq!(report.rows[0].name, "Base");

        std::fs::remove_dir_all(root).unwrap();
    }

    fn temp_root(prefix: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        PathBuf::from(std::env::temp_dir()).join(format!("{prefix}_{unique}"))
    }
}
