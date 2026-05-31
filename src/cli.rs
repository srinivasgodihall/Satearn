use crate::{
    adapters::{
        external::{parse_polling_csv, ExternalDataClient},
        kalshi::KalshiClient,
        polymarket::PolymarketClient,
    },
    backtest::{BacktestConfig, BacktestReport, Backtester},
    classify::MarketClassifier,
    competition::{run_strategy_comparison, run_stress_test, CompetitionConfig},
    dashboard::{serve_blocking, DashboardConfig, DashboardLiveConfig, DashboardLiveSource},
    demo::write_demo_dataset,
    execution::{ExecutionAdapter, ExecutionOrder, PreviewExecutionAdapter},
    ingestion::MarketLoader,
    paper::{PaperTrader, SimulationConfig},
    portfolio::{Portfolio, RiskEngine, RiskLimits},
    predictors::{Prediction, PredictorRegistry},
    report::{write_capstone_report, ReportConfig},
    resolution::{apply_resolutions, collect_unresolved_market_ids, ResolutionApplyOptions},
    rules::{ParsedRuleMetadata, RuleParser},
    schema::{Market, MarketCategory},
    signals::{
        combine_latest_signal_snapshots, list_signal_snapshot_paths, load_signal_book,
        signal_counts_by_category, SignalBook, SignalSnapshot,
    },
    snapshots::{list_snapshot_summaries, MarketSnapshot, SnapshotSummary},
    store::SqliteStore,
    strategy::{StrategyConfig, StrategyEngine, TradeAction, TradeDecision},
};
use anyhow::{anyhow, bail, Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use std::{
    cmp::Ordering,
    collections::HashMap,
    env,
    path::{Path, PathBuf},
    thread,
    time::Duration,
};

const DEFAULT_DATA_PATH: &str = "data/sample_markets.json";

#[derive(Debug, Parser)]
#[command(
    name = "satearn",
    version,
    about = "General Polymarket-style event trading framework"
)]
pub struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    DemoData {
        #[arg(long, default_value = "data/demo")]
        out_dir: PathBuf,
    },
    Demo {
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        #[arg(long, default_value_t = 8787)]
        port: u16,
        #[arg(long, default_value = "data/demo")]
        out_dir: PathBuf,
    },
    Report {
        #[arg(long, default_value = "data/demo/snapshots")]
        snapshots: PathBuf,
        #[arg(long, default_value = "data/demo/signals/combined_latest.json")]
        signals: PathBuf,
        #[arg(long, default_value = "reports/capstone_report.md")]
        out: PathBuf,
        #[arg(long, default_value_t = 10_000.0)]
        bankroll: f64,
        #[arg(long, default_value_t = 10_000.0)]
        min_liquidity: f64,
        #[arg(long, default_value_t = 0.03)]
        min_edge: f64,
        #[arg(long, default_value_t = 0.02)]
        execution_buffer: f64,
        #[arg(long, default_value_t = 0.25)]
        max_spread: f64,
        #[arg(long, default_value_t = 12)]
        max_open_positions: usize,
    },
    CompareStrategies {
        #[arg(long, default_value = "data/demo/snapshots")]
        snapshots: PathBuf,
        #[arg(long, default_value = "data/demo/signals/combined_latest.json")]
        signals: PathBuf,
        #[arg(long, default_value_t = 10_000.0)]
        bankroll: f64,
    },
    StressTest {
        #[arg(long, default_value = "data/demo/snapshots")]
        snapshots: PathBuf,
        #[arg(long, default_value = "data/demo/signals/combined_latest.json")]
        signals: PathBuf,
        #[arg(long, default_value_t = 10_000.0)]
        bankroll: f64,
    },
    SyncSignals {
        #[arg(long, value_enum)]
        source: SignalSourceArg,
        #[arg(long, conflicts_with = "out_dir")]
        out: Option<PathBuf>,
        #[arg(long, conflicts_with = "out")]
        out_dir: Option<PathBuf>,
        #[arg(long, value_delimiter = ',')]
        ids: Vec<String>,
        #[arg(long)]
        api_key: Option<String>,
        #[arg(long)]
        query: Option<String>,
        #[arg(long)]
        sport: Option<String>,
        #[arg(long)]
        csv: Option<PathBuf>,
        #[arg(long)]
        url: Option<String>,
        #[arg(long)]
        db: Option<PathBuf>,
    },
    Signals {
        #[arg(long, default_value = "data/sample_signals.json")]
        data: PathBuf,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    StoreSignals {
        #[arg(long, default_value = "data/signals")]
        signals: PathBuf,
        #[arg(long, default_value = "data/satearn.sqlite")]
        db: PathBuf,
    },
    CombineSignals {
        #[arg(long, default_value = "data/signals")]
        signals: PathBuf,
        #[arg(long, default_value = "data/signals/combined_latest.json")]
        out: PathBuf,
        #[arg(long)]
        db: Option<PathBuf>,
    },
    SyncMarkets {
        #[arg(long, conflicts_with = "out_dir")]
        out: Option<PathBuf>,
        #[arg(long, conflicts_with = "out")]
        out_dir: Option<PathBuf>,
        #[arg(long)]
        limit: Option<usize>,
        #[arg(long)]
        db: Option<PathBuf>,
    },
    SyncKalshi {
        #[arg(long, conflicts_with = "out_dir")]
        out: Option<PathBuf>,
        #[arg(long, conflicts_with = "out")]
        out_dir: Option<PathBuf>,
        #[arg(long)]
        limit: Option<usize>,
        #[arg(long, default_value = "open")]
        status: String,
        #[arg(long)]
        series_ticker: Option<String>,
        #[arg(long)]
        db: Option<PathBuf>,
    },
    CollectSnapshots {
        #[arg(long, default_value = "data/snapshots")]
        out_dir: PathBuf,
        #[arg(long)]
        limit: Option<usize>,
        #[arg(long, default_value_t = 1)]
        iterations: usize,
        #[arg(long, default_value_t = 300)]
        interval_seconds: u64,
        #[arg(long)]
        db: Option<PathBuf>,
        #[arg(long)]
        sync_resolutions: bool,
        #[arg(long)]
        resolution_limit: Option<usize>,
    },
    SyncResolutions {
        #[arg(long, default_value = "data/snapshots")]
        snapshots: PathBuf,
        #[arg(long)]
        limit: Option<usize>,
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        overwrite: bool,
        #[arg(long, default_value_t = 10)]
        show_audit: usize,
    },
    Snapshots {
        #[arg(long, default_value = "data/snapshots")]
        dir: PathBuf,
    },
    StoreSnapshots {
        #[arg(long, default_value = "data/snapshots")]
        snapshots: PathBuf,
        #[arg(long, default_value = "data/satearn.sqlite")]
        db: PathBuf,
    },
    Inspect {
        #[arg(long, default_value = DEFAULT_DATA_PATH)]
        data: PathBuf,
        #[arg(long, default_value_t = 10)]
        limit: usize,
    },
    Classify {
        #[arg(long, default_value = DEFAULT_DATA_PATH)]
        data: PathBuf,
    },
    Decide {
        #[arg(long, default_value = DEFAULT_DATA_PATH)]
        data: PathBuf,
        #[arg(long)]
        signals: Option<PathBuf>,
        #[arg(long)]
        market_id: Option<String>,
        #[arg(long, default_value_t = 0.02)]
        execution_buffer: f64,
        #[arg(long, default_value_t = 0.03)]
        min_edge: f64,
        #[arg(long)]
        category: Option<MarketCategory>,
        #[arg(long, default_value_t = 0.0)]
        min_liquidity: f64,
        #[arg(long)]
        max_spread: Option<f64>,
        #[arg(long)]
        only_trades: bool,
        #[arg(long)]
        top: Option<usize>,
        #[arg(long, alias = "require-valid-book")]
        require_valid_quote: bool,
        #[arg(long)]
        table: bool,
    },
    Simulate {
        #[arg(long, default_value = DEFAULT_DATA_PATH)]
        data: PathBuf,
        #[arg(long)]
        signals: Option<PathBuf>,
        #[arg(long, default_value_t = 10_000.0)]
        bankroll: f64,
        #[arg(long, default_value_t = 250.0)]
        max_position: f64,
        #[arg(long, default_value_t = 750.0)]
        max_category_exposure: f64,
        #[arg(long, default_value_t = 12)]
        max_open_positions: usize,
        #[arg(long, default_value_t = 10_000.0)]
        min_liquidity: f64,
        #[arg(long, default_value_t = 0.03)]
        min_edge: f64,
        #[arg(long, default_value_t = 0.02)]
        execution_buffer: f64,
        #[arg(long, default_value_t = 0.25)]
        max_spread: f64,
        #[arg(long)]
        allow_invalid_quote: bool,
    },
    Backtest {
        #[arg(long, default_value = "data/snapshots")]
        snapshots: PathBuf,
        #[arg(long)]
        signals: Option<PathBuf>,
        #[arg(long)]
        limit: Option<usize>,
        #[arg(long, default_value_t = 10_000.0)]
        bankroll: f64,
        #[arg(long, default_value_t = 250.0)]
        max_position: f64,
        #[arg(long, default_value_t = 750.0)]
        max_category_exposure: f64,
        #[arg(long, default_value_t = 12)]
        max_open_positions: usize,
        #[arg(long, default_value_t = 10_000.0)]
        min_liquidity: f64,
        #[arg(long, default_value_t = 0.03)]
        min_edge: f64,
        #[arg(long, default_value_t = 0.02)]
        execution_buffer: f64,
        #[arg(long, default_value_t = 0.25)]
        max_spread: f64,
        #[arg(long)]
        allow_invalid_quote: bool,
        #[arg(long, default_value_t = 10)]
        show_trades: usize,
    },
    ExecutionPreview {
        #[arg(long, default_value = DEFAULT_DATA_PATH)]
        data: PathBuf,
        #[arg(long)]
        signals: Option<PathBuf>,
        #[arg(long, default_value_t = 10)]
        top: usize,
        #[arg(long, default_value_t = 0.02)]
        execution_buffer: f64,
        #[arg(long, default_value_t = 0.03)]
        min_edge: f64,
        #[arg(long, default_value_t = 10_000.0)]
        min_liquidity: f64,
        #[arg(long, default_value_t = 0.25)]
        max_spread: f64,
    },
    ServeUi {
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        #[arg(long, default_value_t = 8787)]
        port: u16,
        #[arg(long, default_value = "data/snapshots/latest.json")]
        data: PathBuf,
        #[arg(long, default_value = "data/signals/combined_latest.json")]
        signals: PathBuf,
        #[arg(long, default_value = "data/snapshots")]
        snapshots: PathBuf,
        #[arg(long, value_enum)]
        live_source: Option<LiveSourceArg>,
        #[arg(long)]
        live_limit: Option<usize>,
        #[arg(long, default_value_t = 60)]
        live_refresh_seconds: u64,
        #[arg(long, default_value = "open")]
        kalshi_status: String,
        #[arg(long)]
        kalshi_series_ticker: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum SignalSourceArg {
    Crypto,
    Macro,
    Sports,
    Politics,
    News,
    PoliticsNews,
    BusinessNews,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum LiveSourceArg {
    Polymarket,
    Kalshi,
}

impl From<LiveSourceArg> for DashboardLiveSource {
    fn from(value: LiveSourceArg) -> Self {
        match value {
            LiveSourceArg::Polymarket => Self::Polymarket,
            LiveSourceArg::Kalshi => Self::Kalshi,
        }
    }
}

fn demo_data(out_dir: &Path) -> Result<()> {
    let summary = write_demo_dataset(out_dir)?;

    println!("Generated capstone demo dataset");
    println!("  root: {}", summary.root.display());
    println!("  snapshots: {}", summary.snapshots_dir.display());
    println!("  signals: {}", summary.signals_dir.display());
    println!("  active_snapshot: {}", summary.active_snapshot.display());
    println!("  combined_signals: {}", summary.combined_signals.display());
    println!("  snapshot_count: {}", summary.snapshot_count);
    println!("  market_count: {}", summary.market_count);
    println!("  signal_count: {}", summary.signal_count);
    println!();
    println!("Run the dashboard with:");
    println!(
        "  cargo run -- serve-ui --data {} --signals {} --snapshots {}",
        summary.active_snapshot.display(),
        summary.combined_signals.display(),
        summary.snapshots_dir.display()
    );

    Ok(())
}

fn demo_ui(host: String, port: u16, out_dir: &Path) -> Result<()> {
    let summary = write_demo_dataset(out_dir)?;
    println!("Generated capstone demo dataset");
    println!("  root: {}", summary.root.display());
    println!("  open: http://{}:{}", host, port);

    serve_blocking(DashboardConfig {
        host,
        port,
        data_path: summary.active_snapshot,
        signals_path: Some(summary.combined_signals),
        snapshots_path: summary.snapshots_dir,
        live: None,
    })
}

#[allow(clippy::too_many_arguments)]
fn report(
    snapshots: &Path,
    signals: &Path,
    out: &Path,
    bankroll: f64,
    min_liquidity: f64,
    min_edge: f64,
    execution_buffer: f64,
    max_spread: f64,
    max_open_positions: usize,
) -> Result<()> {
    let summary = write_capstone_report(&ReportConfig {
        snapshots_path: snapshots.to_path_buf(),
        signals_path: signals.exists().then(|| signals.to_path_buf()),
        out_path: out.to_path_buf(),
        bankroll,
        min_liquidity,
        min_edge,
        execution_buffer,
        max_spread,
        max_open_positions,
    })?;

    println!("Generated capstone report");
    println!("  output: {}", summary.out_path.display());
    println!("  snapshots: {}", summary.snapshot_count);
    println!("  markets: {}", summary.market_count);
    println!("  trades_opened: {}", summary.trades_opened);
    println!("  trades_closed: {}", summary.trades_closed);
    println!("  final_equity: {:.2}", summary.final_equity);

    Ok(())
}

fn compare_strategies(snapshots: &Path, signals: &Path, bankroll: f64) -> Result<()> {
    let report = run_strategy_comparison(&CompetitionConfig {
        snapshots_path: snapshots.to_path_buf(),
        signals_path: signals.exists().then(|| signals.to_path_buf()),
        bankroll,
    })?;

    println!("Strategy comparison");
    println!("  snapshots: {}", snapshots.display());
    println!("  signals: {}", signals.display());
    println!();
    println!(
        "{:<24} {:>7} {:>7} {:>11} {:>10} {:>8} {:>8} {:>8} {:>9}",
        "strategy", "opened", "closed", "equity", "realized", "brier", "roi", "dd", "rejected"
    );

    for row in report.rows {
        println!(
            "{:<24} {:>7} {:>7} {:>11.2} {:>10.2} {:>8.4} {:>7.2}% {:>7.2}% {:>9}",
            truncate(&row.name, 24),
            row.trades_opened,
            row.trades_closed,
            row.final_equity,
            row.realized_pnl,
            row.brier_score,
            row.roi * 100.0,
            row.max_drawdown * 100.0,
            row.risk_rejected
        );
    }

    Ok(())
}

fn stress_test(snapshots: &Path, signals: &Path, bankroll: f64) -> Result<()> {
    let report = run_stress_test(&CompetitionConfig {
        snapshots_path: snapshots.to_path_buf(),
        signals_path: signals.exists().then(|| signals.to_path_buf()),
        bankroll,
    })?;

    println!("Risk stress test");
    println!("  snapshots: {}", snapshots.display());
    println!("  signals: {}", signals.display());
    println!();
    println!(
        "{:<22} {:>7} {:>7} {:>11} {:>10} {:>10} {:>8}",
        "scenario", "opened", "closed", "equity", "eq_delta", "pnl_delta", "dd"
    );

    for row in report.rows {
        println!(
            "{:<22} {:>7} {:>7} {:>11.2} {:>10.2} {:>10.2} {:>7.2}%",
            truncate(&row.name, 22),
            row.trades_opened,
            row.trades_closed,
            row.final_equity,
            row.equity_delta,
            row.pnl_delta,
            row.max_drawdown * 100.0
        );
        println!("  {}", row.shock);
    }

    Ok(())
}

pub fn run() -> Result<()> {
    let cli = Cli::parse();

    match cli.command {
        Commands::DemoData { out_dir } => demo_data(&out_dir),
        Commands::Demo {
            host,
            port,
            out_dir,
        } => demo_ui(host, port, &out_dir),
        Commands::Report {
            snapshots,
            signals,
            out,
            bankroll,
            min_liquidity,
            min_edge,
            execution_buffer,
            max_spread,
            max_open_positions,
        } => report(
            &snapshots,
            &signals,
            &out,
            bankroll,
            min_liquidity,
            min_edge,
            execution_buffer,
            max_spread,
            max_open_positions,
        ),
        Commands::CompareStrategies {
            snapshots,
            signals,
            bankroll,
        } => compare_strategies(&snapshots, &signals, bankroll),
        Commands::StressTest {
            snapshots,
            signals,
            bankroll,
        } => stress_test(&snapshots, &signals, bankroll),
        Commands::SyncSignals {
            source,
            out,
            out_dir,
            ids,
            api_key,
            query,
            sport,
            csv,
            url,
            db,
        } => sync_signals(
            source,
            out.as_deref(),
            out_dir.as_deref(),
            &ids,
            api_key.as_deref(),
            query.as_deref(),
            sport.as_deref(),
            csv.as_deref(),
            url.as_deref(),
            db.as_deref(),
        ),
        Commands::Signals { data, limit } => signals(&data, limit),
        Commands::StoreSignals { signals, db } => store_signals(&signals, &db),
        Commands::CombineSignals { signals, out, db } => {
            combine_signals(&signals, &out, db.as_deref())
        }
        Commands::SyncMarkets {
            out,
            out_dir,
            limit,
            db,
        } => sync_markets(out.as_deref(), out_dir.as_deref(), limit, db.as_deref()),
        Commands::SyncKalshi {
            out,
            out_dir,
            limit,
            status,
            series_ticker,
            db,
        } => sync_kalshi(
            out.as_deref(),
            out_dir.as_deref(),
            limit,
            &status,
            series_ticker,
            db.as_deref(),
        ),
        Commands::CollectSnapshots {
            out_dir,
            limit,
            iterations,
            interval_seconds,
            db,
            sync_resolutions,
            resolution_limit,
        } => collect_snapshots(
            &out_dir,
            limit,
            iterations,
            interval_seconds,
            db.as_deref(),
            sync_resolutions,
            resolution_limit,
        ),
        Commands::SyncResolutions {
            snapshots,
            limit,
            dry_run,
            overwrite,
            show_audit,
        } => sync_resolutions(&snapshots, limit, dry_run, overwrite, show_audit),
        Commands::Snapshots { dir } => snapshots(&dir),
        Commands::StoreSnapshots { snapshots, db } => store_snapshots(&snapshots, &db),
        Commands::Inspect { data, limit } => inspect(&data, limit),
        Commands::Classify { data } => classify(&data),
        Commands::Decide {
            data,
            signals,
            market_id,
            execution_buffer,
            min_edge,
            category,
            min_liquidity,
            max_spread,
            only_trades,
            top,
            require_valid_quote,
            table,
        } => decide(
            &data,
            signals.as_deref(),
            market_id.as_deref(),
            execution_buffer,
            min_edge,
            category,
            min_liquidity,
            max_spread,
            only_trades,
            top,
            require_valid_quote,
            table,
        ),
        Commands::Simulate {
            data,
            signals,
            bankroll,
            max_position,
            max_category_exposure,
            max_open_positions,
            min_liquidity,
            min_edge,
            execution_buffer,
            max_spread,
            allow_invalid_quote,
        } => simulate(
            &data,
            signals.as_deref(),
            bankroll,
            max_position,
            max_category_exposure,
            max_open_positions,
            min_liquidity,
            min_edge,
            execution_buffer,
            max_spread,
            allow_invalid_quote,
        ),
        Commands::Backtest {
            snapshots,
            signals,
            limit,
            bankroll,
            max_position,
            max_category_exposure,
            max_open_positions,
            min_liquidity,
            min_edge,
            execution_buffer,
            max_spread,
            allow_invalid_quote,
            show_trades,
        } => backtest(
            &snapshots,
            signals.as_deref(),
            limit,
            bankroll,
            max_position,
            max_category_exposure,
            max_open_positions,
            min_liquidity,
            min_edge,
            execution_buffer,
            max_spread,
            allow_invalid_quote,
            show_trades,
        ),
        Commands::ExecutionPreview {
            data,
            signals,
            top,
            execution_buffer,
            min_edge,
            min_liquidity,
            max_spread,
        } => execution_preview(
            &data,
            signals.as_deref(),
            top,
            execution_buffer,
            min_edge,
            min_liquidity,
            max_spread,
        ),
        Commands::ServeUi {
            host,
            port,
            data,
            signals,
            snapshots,
            live_source,
            live_limit,
            live_refresh_seconds,
            kalshi_status,
            kalshi_series_ticker,
        } => serve_blocking(DashboardConfig {
            host,
            port,
            data_path: data,
            signals_path: Some(signals),
            snapshots_path: snapshots,
            live: live_source.map(|source| DashboardLiveConfig {
                source: source.into(),
                limit: live_limit,
                refresh_seconds: live_refresh_seconds,
                kalshi_status,
                kalshi_series_ticker,
            }),
        }),
    }
}

#[allow(clippy::too_many_arguments)]
fn sync_signals(
    source: SignalSourceArg,
    out: Option<&Path>,
    out_dir: Option<&Path>,
    ids: &[String],
    api_key: Option<&str>,
    query: Option<&str>,
    sport: Option<&str>,
    csv: Option<&Path>,
    url: Option<&str>,
    db: Option<&Path>,
) -> Result<()> {
    let snapshot = fetch_signal_snapshot(source, ids, api_key, query, sport, csv, url)?;

    if let Some(path) = out {
        snapshot.write_path(path)?;
        if let Some(db) = db {
            let mut store = SqliteStore::open(db)?;
            store.insert_signal_snapshot(&snapshot, Some(path))?;
        }
        print_signal_sync_summary(&snapshot, Some(path), None, db);
        return Ok(());
    }

    let directory = out_dir.unwrap_or_else(|| Path::new("data/signals"));
    std::fs::create_dir_all(directory)
        .with_context(|| format!("failed to create signal directory {}", directory.display()))?;

    let timestamped_path = directory.join(format!(
        "{}_{}.json",
        snapshot.source,
        snapshot.fetched_at.format("%Y%m%dT%H%M%SZ")
    ));
    let latest_path = directory.join("latest.json");

    snapshot.write_path(&timestamped_path)?;
    snapshot.write_path(&latest_path)?;
    if let Some(db) = db {
        let mut store = SqliteStore::open(db)?;
        store.insert_signal_snapshot(&snapshot, Some(&timestamped_path))?;
    }

    print_signal_sync_summary(&snapshot, Some(&timestamped_path), Some(&latest_path), db);
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn fetch_signal_snapshot(
    source: SignalSourceArg,
    ids: &[String],
    api_key: Option<&str>,
    query: Option<&str>,
    sport: Option<&str>,
    csv: Option<&Path>,
    url: Option<&str>,
) -> Result<SignalSnapshot> {
    let client = ExternalDataClient::new()?;

    match source {
        SignalSourceArg::Crypto => client.fetch_crypto_prices(ids),
        SignalSourceArg::Macro => client.fetch_bls_macro_series(ids),
        SignalSourceArg::Sports => {
            let api_key = configured_api_key(api_key, "THE_ODDS_API_KEY")?.unwrap_or_default();
            client.fetch_sports_odds(sport.unwrap_or("upcoming"), &api_key)
        }
        SignalSourceArg::News => {
            let api_key = configured_api_key(api_key, "NEWS_API_KEY")?.unwrap_or_default();
            client.fetch_news_events(query.unwrap_or_default(), &api_key)
        }
        SignalSourceArg::PoliticsNews => {
            let api_key = configured_api_key(api_key, "NEWS_API_KEY")?.unwrap_or_default();
            client.fetch_politics_news(query.unwrap_or_default(), &api_key)
        }
        SignalSourceArg::BusinessNews => {
            let api_key = configured_api_key(api_key, "NEWS_API_KEY")?.unwrap_or_default();
            client.fetch_business_news(query.unwrap_or_default(), &api_key)
        }
        SignalSourceArg::Politics => {
            let fetched_at = chrono::Utc::now();
            let csv_text = if let Some(path) = csv {
                std::fs::read_to_string(path)
                    .with_context(|| format!("failed to read polling CSV {}", path.display()))?
            } else if let Some(url) = url {
                reqwest::blocking::Client::builder()
                    .user_agent("satearn/0.1 external-signal-sync")
                    .build()?
                    .get(url)
                    .send()
                    .context("failed to fetch polling CSV URL")?
                    .error_for_status()
                    .context("polling CSV URL returned an error status")?
                    .text()
                    .context("failed to read polling CSV response body")?
            } else {
                bail!("politics signal sync requires --csv or --url pointing to a polling CSV");
            };

            parse_polling_csv(&csv_text, fetched_at)
        }
    }
}

fn configured_api_key(cli_value: Option<&str>, env_name: &str) -> Result<Option<String>> {
    if let Some(value) = cli_value.map(str::trim).filter(|value| !value.is_empty()) {
        return Ok(Some(value.to_string()));
    }

    if let Ok(value) = env::var(env_name) {
        let value = value.trim().to_string();
        if !value.is_empty() {
            return Ok(Some(value));
        }
    }

    Ok(load_dotenv_file()?.remove(env_name))
}

fn load_dotenv_file() -> Result<HashMap<String, String>> {
    let path = Path::new(".env");
    if !path.exists() {
        return Ok(HashMap::new());
    }

    let contents = std::fs::read_to_string(path).context("failed to read local .env file")?;
    let mut values = HashMap::new();

    for (line_number, line) in contents.lines().enumerate() {
        let line = line.trim();

        if line.is_empty() || line.starts_with('#') {
            continue;
        }

        let Some((key, value)) = line.split_once('=') else {
            bail!("invalid .env line {}: expected KEY=value", line_number + 1);
        };

        let key = key.trim();
        if key.is_empty() {
            bail!("invalid .env line {}: empty key", line_number + 1);
        }

        let value = value
            .trim()
            .trim_matches('"')
            .trim_matches('\'')
            .to_string();
        if !value.is_empty() {
            values.insert(key.to_string(), value);
        }
    }

    Ok(values)
}

fn print_signal_sync_summary(
    snapshot: &SignalSnapshot,
    output: Option<&Path>,
    latest: Option<&Path>,
    db: Option<&Path>,
) {
    println!("Synced external signals");
    println!("  fetched_at: {}", snapshot.fetched_at);
    println!("  source: {}", snapshot.source);
    println!("  signals: {}", snapshot.signal_count);
    for (category, count) in signal_counts_by_category(&snapshot.signals) {
        println!("  {category}: {count}");
    }
    if let Some(output) = output {
        println!("  output: {}", output.display());
    }
    if let Some(latest) = latest {
        println!("  latest_output: {}", latest.display());
    }
    if let Some(db) = db {
        println!("  database: {}", db.display());
    }
}

fn signals(path: &Path, limit: usize) -> Result<()> {
    let snapshots = load_signal_snapshots(path)?;
    let book = SignalBook::from_snapshots(snapshots.clone());

    println!("External signals");
    println!("  source_path: {}", path.display());
    println!("  snapshots: {}", snapshots.len());
    println!("  signals: {}", book.len());
    for (category, count) in signal_counts_by_category(book.signals()) {
        println!("  {category}: {count}");
    }

    for signal in book.signals().iter().take(limit) {
        println!();
        println!(
            "{} [{}] key={} direction={:?} delta_magnitude={:.3} confidence={:.2}",
            signal.source,
            signal.category,
            signal.key,
            signal.direction,
            signal.probability_delta,
            signal.confidence
        );
        println!("  label: {}", signal.label);
        if let Some(value) = signal.value {
            println!(
                "  value: {:.4} {}",
                value,
                signal.unit.as_deref().unwrap_or("")
            );
        }
        println!("  observed_at: {}", signal.observed_at);
        if !signal.keywords.is_empty() {
            println!("  keywords: {}", signal.keywords.join(", "));
        }
    }

    Ok(())
}

fn store_signals(signals_path: &Path, db_path: &Path) -> Result<()> {
    let snapshots = load_signal_snapshots(signals_path)?;
    let mut store = SqliteStore::open(db_path)?;
    let mut snapshots_stored = 0;
    let mut signals_stored = 0;

    for snapshot in snapshots {
        signals_stored += snapshot.signals.len();
        store.insert_signal_snapshot(&snapshot, None)?;
        snapshots_stored += 1;
    }

    println!("Stored external signals");
    println!("  database: {}", db_path.display());
    println!("  snapshots_stored: {}", snapshots_stored);
    println!("  signals_stored: {}", signals_stored);
    println!(
        "  database_signal_snapshots: {}",
        store.signal_snapshot_count()?
    );
    println!("  database_signal_rows: {}", store.signal_row_count()?);

    Ok(())
}

fn combine_signals(signals_path: &Path, out_path: &Path, db_path: Option<&Path>) -> Result<()> {
    let snapshots = load_signal_snapshots(signals_path)?;
    let combined = combine_latest_signal_snapshots(snapshots)
        .ok_or_else(|| anyhow!("no signal snapshots found to combine"))?;

    combined.write_path(out_path)?;
    if let Some(db_path) = db_path {
        let mut store = SqliteStore::open(db_path)?;
        store.insert_signal_snapshot(&combined, Some(out_path))?;
    }

    println!("Combined external signals");
    println!("  source_path: {}", signals_path.display());
    println!("  output: {}", out_path.display());
    println!("  fetched_at: {}", combined.fetched_at);
    println!("  signals: {}", combined.signal_count);
    for (category, count) in signal_counts_by_category(&combined.signals) {
        println!("  {category}: {count}");
    }
    if let Some(db_path) = db_path {
        println!("  database: {}", db_path.display());
    }

    Ok(())
}

fn load_signal_snapshots(path: &Path) -> Result<Vec<SignalSnapshot>> {
    if path.is_file() {
        return Ok(vec![SignalSnapshot::read_path(path)?]);
    }

    if !path.exists() {
        bail!("signal path {} does not exist", path.display());
    }

    let paths = list_signal_snapshot_paths(path)?;

    if paths.is_empty() {
        bail!("no signal JSON files found in {}", path.display());
    }

    paths
        .into_iter()
        .map(|path| {
            SignalSnapshot::read_path(&path)
                .with_context(|| format!("failed to read signal snapshot {}", path.display()))
        })
        .collect()
}

fn optional_signal_book(path: Option<&Path>) -> Result<Option<SignalBook>> {
    path.map(load_signal_book).transpose()
}

fn predictor_registry(signal_book: Option<SignalBook>) -> PredictorRegistry {
    match signal_book {
        Some(signal_book) => PredictorRegistry::default().with_signal_book(signal_book),
        None => PredictorRegistry::default(),
    }
}

fn sync_markets(
    out: Option<&Path>,
    out_dir: Option<&Path>,
    limit: Option<usize>,
    db: Option<&Path>,
) -> Result<()> {
    let client = PolymarketClient::new()?.with_market_limit(limit);
    let sync_result = client.fetch_active_markets()?;
    let snapshot = sync_result.clone().into_snapshot();

    if let Some(path) = out {
        snapshot.write_path(path)?;
        if let Some(db) = db {
            let mut store = SqliteStore::open(db)?;
            store.insert_snapshot(&snapshot, Some(path))?;
        }
        println!("Synced Polymarket markets");
        println!("  fetched_at: {}", sync_result.fetched_at);
        println!("  raw_markets: {}", sync_result.raw_market_count);
        println!(
            "  normalized_markets: {}",
            sync_result.normalized_market_count
        );
        println!("  skipped_markets: {}", sync_result.skipped_market_count);
        if let Some(limit) = limit {
            println!("  market_limit: {}", limit);
        }
        println!("  output: {}", path.display());
        if let Some(db) = db {
            println!("  database: {}", db.display());
        }
        return Ok(());
    }

    let directory = out_dir.unwrap_or_else(|| Path::new("data/snapshots"));
    std::fs::create_dir_all(directory).with_context(|| {
        format!(
            "failed to create snapshot directory {}",
            directory.display()
        )
    })?;

    let timestamped_path = directory.join(format!(
        "polymarket_{}.json",
        sync_result.fetched_at.format("%Y%m%dT%H%M%SZ")
    ));
    let latest_path = directory.join("latest.json");

    snapshot.write_path(&timestamped_path)?;
    snapshot.write_path(&latest_path)?;
    if let Some(db) = db {
        let mut store = SqliteStore::open(db)?;
        store.insert_snapshot(&snapshot, Some(&timestamped_path))?;
    }

    println!("Synced Polymarket markets");
    println!("  fetched_at: {}", sync_result.fetched_at);
    println!("  raw_markets: {}", sync_result.raw_market_count);
    println!(
        "  normalized_markets: {}",
        sync_result.normalized_market_count
    );
    println!("  skipped_markets: {}", sync_result.skipped_market_count);
    if let Some(limit) = limit {
        println!("  market_limit: {}", limit);
    }
    println!("  timestamped_output: {}", timestamped_path.display());
    println!("  latest_output: {}", latest_path.display());
    if let Some(db) = db {
        println!("  database: {}", db.display());
    }

    Ok(())
}

fn sync_kalshi(
    out: Option<&Path>,
    out_dir: Option<&Path>,
    limit: Option<usize>,
    status: &str,
    series_ticker: Option<String>,
    db: Option<&Path>,
) -> Result<()> {
    let status = status.trim().to_ascii_lowercase();
    if status.is_empty() {
        bail!("Kalshi status must not be empty");
    }

    let client = KalshiClient::new()?
        .with_market_limit(limit)
        .with_status(status.clone())
        .with_series_ticker(series_ticker.clone());
    let sync_result = client.fetch_markets()?;
    let snapshot = sync_result.clone().into_snapshot();

    if let Some(path) = out {
        snapshot.write_path(path)?;
        if let Some(db) = db {
            let mut store = SqliteStore::open(db)?;
            store.insert_snapshot(&snapshot, Some(path))?;
        }
        println!("Synced Kalshi markets");
        println!("  fetched_at: {}", sync_result.fetched_at);
        println!("  raw_markets: {}", sync_result.raw_market_count);
        println!(
            "  normalized_markets: {}",
            sync_result.normalized_market_count
        );
        println!("  skipped_markets: {}", sync_result.skipped_market_count);
        println!("  status: {}", status);
        if let Some(series_ticker) = &series_ticker {
            println!("  series_ticker: {}", series_ticker);
        }
        if let Some(limit) = limit {
            println!("  market_limit: {}", limit);
        }
        println!("  output: {}", path.display());
        if let Some(db) = db {
            println!("  database: {}", db.display());
        }
        return Ok(());
    }

    let directory = out_dir.unwrap_or_else(|| Path::new("data/kalshi_snapshots"));
    std::fs::create_dir_all(directory).with_context(|| {
        format!(
            "failed to create Kalshi snapshot directory {}",
            directory.display()
        )
    })?;

    let timestamped_path = directory.join(format!(
        "kalshi_{}.json",
        sync_result.fetched_at.format("%Y%m%dT%H%M%SZ")
    ));
    let latest_path = directory.join("latest.json");

    snapshot.write_path(&timestamped_path)?;
    snapshot.write_path(&latest_path)?;
    if let Some(db) = db {
        let mut store = SqliteStore::open(db)?;
        store.insert_snapshot(&snapshot, Some(&timestamped_path))?;
    }

    println!("Synced Kalshi markets");
    println!("  fetched_at: {}", sync_result.fetched_at);
    println!("  raw_markets: {}", sync_result.raw_market_count);
    println!(
        "  normalized_markets: {}",
        sync_result.normalized_market_count
    );
    println!("  skipped_markets: {}", sync_result.skipped_market_count);
    println!("  status: {}", status);
    if let Some(series_ticker) = &series_ticker {
        println!("  series_ticker: {}", series_ticker);
    }
    if let Some(limit) = limit {
        println!("  market_limit: {}", limit);
    }
    println!("  timestamped_output: {}", timestamped_path.display());
    println!("  latest_output: {}", latest_path.display());
    if let Some(db) = db {
        println!("  database: {}", db.display());
    }

    Ok(())
}

fn collect_snapshots(
    out_dir: &Path,
    limit: Option<usize>,
    iterations: usize,
    interval_seconds: u64,
    db: Option<&Path>,
    sync_resolution_updates: bool,
    resolution_limit: Option<usize>,
) -> Result<()> {
    if iterations == 0 {
        bail!("iterations must be greater than zero");
    }

    for iteration in 0..iterations {
        println!("Collection iteration {}/{}", iteration + 1, iterations);
        sync_markets(None, Some(out_dir), limit, db)?;
        if sync_resolution_updates {
            sync_resolutions(out_dir, resolution_limit, false, false, 0)?;
            if let Some(db) = db {
                store_snapshots(out_dir, db)?;
            }
        }

        if iteration + 1 < iterations {
            thread::sleep(Duration::from_secs(interval_seconds));
        }
    }

    Ok(())
}

fn sync_resolutions(
    snapshots_path: &Path,
    limit: Option<usize>,
    dry_run: bool,
    overwrite: bool,
    show_audit: usize,
) -> Result<()> {
    let snapshot_paths = snapshot_paths(snapshots_path)?;
    let snapshots = snapshot_paths
        .iter()
        .map(|path| {
            MarketSnapshot::read_path(path)
                .with_context(|| format!("failed to read snapshot {}", path.display()))
        })
        .collect::<Result<Vec<_>>>()?;
    let mut market_ids = collect_unresolved_market_ids(&snapshots, overwrite);

    if let Some(limit) = limit {
        market_ids.truncate(limit);
    }

    if market_ids.is_empty() {
        println!("No markets need resolution sync");
        println!("  snapshots_scanned: {}", snapshots.len());
        println!("  dry_run: {}", dry_run);
        return Ok(());
    }

    let client = PolymarketClient::new()?;
    let sync_result = client.fetch_resolutions_for_market_ids(&market_ids)?;
    let resolutions = sync_result
        .resolutions
        .into_iter()
        .map(|resolution| (resolution.market_id.clone(), resolution))
        .collect::<std::collections::HashMap<_, _>>();
    let options = ResolutionApplyOptions {
        overwrite_existing: overwrite,
    };
    let mut files_updated = 0;
    let mut markets_updated = 0;
    let mut conflicts = 0;

    for path in &snapshot_paths {
        let mut snapshot = MarketSnapshot::read_path(path)
            .with_context(|| format!("failed to read snapshot {}", path.display()))?;
        let update = apply_resolutions(&mut snapshot, &resolutions, &options);

        if update.markets_updated > 0 {
            files_updated += 1;
            markets_updated += update.markets_updated;
            if !dry_run {
                snapshot.write_path(path)?;
            }
        }

        conflicts += update.conflicts;
    }

    println!("Synced Polymarket resolutions");
    println!("  fetched_at: {}", sync_result.fetched_at);
    println!("  snapshots_scanned: {}", snapshot_paths.len());
    println!("  markets_checked: {}", sync_result.markets_checked);
    println!("  resolutions_found: {}", resolutions.len());
    println!(
        "  unresolved_or_ambiguous: {}",
        sync_result.unresolved_market_ids.len()
    );
    println!(
        "  missing_markets: {}",
        sync_result.missing_market_ids.len()
    );
    println!("  files_updated: {}", files_updated);
    println!("  markets_updated: {}", markets_updated);
    println!("  conflicts: {}", conflicts);
    println!("  dry_run: {}", dry_run);
    if show_audit > 0 {
        println!();
        println!("Resolution audit sample");
        for audit in sync_result.audit.iter().take(show_audit) {
            println!("  {} {:?}: {}", audit.market_id, audit.status, audit.detail);
        }
    }

    Ok(())
}

fn snapshot_paths(path: &Path) -> Result<Vec<PathBuf>> {
    if path.is_file() {
        return Ok(vec![path.to_path_buf()]);
    }

    if !path.exists() {
        bail!("snapshot path {} does not exist", path.display());
    }

    let summaries = list_snapshot_summaries(path)?;
    if summaries.is_empty() {
        bail!("no snapshot JSON files found in {}", path.display());
    }

    Ok(summaries.into_iter().map(|summary| summary.path).collect())
}

fn snapshots(directory: &Path) -> Result<()> {
    let summaries = list_snapshot_summaries(directory)?;

    if summaries.is_empty() {
        println!("No snapshots found in {}", directory.display());
        return Ok(());
    }

    println!("Snapshots in {}", directory.display());
    for summary in summaries {
        println!(
            "{} | {} | markets={} | source={}",
            summary.fetched_at,
            summary.path.display(),
            summary.market_count,
            summary.source
        );
    }

    Ok(())
}

fn store_snapshots(snapshots_path: &Path, db_path: &Path) -> Result<()> {
    let paths = snapshot_paths(snapshots_path)?;
    let mut store = SqliteStore::open(db_path)?;
    let mut snapshots_stored = 0;
    let mut markets_stored = 0;

    for path in paths {
        let snapshot = MarketSnapshot::read_path(&path)
            .with_context(|| format!("failed to read snapshot {}", path.display()))?;
        markets_stored += snapshot.markets.len();
        store.insert_snapshot(&snapshot, Some(&path))?;
        snapshots_stored += 1;
    }

    println!("Stored snapshots");
    println!("  database: {}", db_path.display());
    println!("  snapshots_stored: {}", snapshots_stored);
    println!("  markets_stored: {}", markets_stored);
    println!("  database_snapshots: {}", store.snapshot_count()?);
    println!("  database_market_rows: {}", store.market_row_count()?);

    Ok(())
}

fn inspect(path: &Path, limit: usize) -> Result<()> {
    let markets = load_markets(path)?;
    let classifier = MarketClassifier::default();

    for market in markets.iter().take(limit) {
        let category = classifier.classify(market);
        let parsed_rules = RuleParser::parse(market);
        println!("{} [{}]", market.market_id, category);
        println!("  title: {}", market.title);
        println!("  end_time: {}", market.end_time);
        println!(
            "  prices: yes_bid {:.3} yes_ask {:.3} no_bid {:.3} no_ask {:.3}",
            market.yes_bid, market.yes_ask, market.no_bid, market.no_ask
        );
        println!(
            "  liquidity: {:.0} volume: {:.0}",
            market.liquidity, market.volume
        );
        if let Some(quote) = &market.quote {
            println!(
                "  quote: source={} valid={} yes_spread={} no_spread={} combined_ask={} combined_bid={} warning={}",
                quote.source,
                quote.has_valid_book,
                format_optional_f64(quote.yes_spread),
                format_optional_f64(quote.no_spread),
                format_optional_f64(quote.combined_ask),
                format_optional_f64(quote.combined_bid),
                quote.warning.as_deref().unwrap_or("none")
            );
        }
        println!(
            "  resolution_source: {}",
            parsed_rules.resolution_source.as_deref().unwrap_or("n/a")
        );
        println!("  settlement_summary: {}", parsed_rules.settlement_summary);
        println!("  key_terms: {}", parsed_rules.key_terms.join(", "));
        println!();
    }

    Ok(())
}

fn classify(path: &Path) -> Result<()> {
    let markets = load_markets(path)?;
    let classifier = MarketClassifier::default();

    for market in markets {
        let predicted = classifier.classify(&market);
        let original = market
            .category
            .map(|category| category.to_string())
            .unwrap_or_else(|| "none".to_string());
        println!(
            "{} | raw={} | predicted={} | {}",
            market.market_id, original, predicted, market.title
        );
    }

    Ok(())
}

#[derive(Debug)]
struct DecisionRow {
    market: Market,
    category: MarketCategory,
    rules: ParsedRuleMetadata,
    prediction: Prediction,
    decision: TradeDecision,
}

#[derive(Debug, Default)]
struct DecisionFilterStats {
    loaded: usize,
    market_id: usize,
    category: usize,
    liquidity: usize,
    quote: usize,
    spread: usize,
    only_trades: usize,
}

#[allow(clippy::too_many_arguments)]
fn decide(
    path: &Path,
    signals_path: Option<&Path>,
    market_id: Option<&str>,
    execution_buffer: f64,
    min_edge: f64,
    category_filter: Option<MarketCategory>,
    min_liquidity: f64,
    max_spread: Option<f64>,
    only_trades: bool,
    top: Option<usize>,
    require_valid_quote: bool,
    table: bool,
) -> Result<()> {
    let markets = load_markets(path)?;
    let signal_book = optional_signal_book(signals_path)?;
    let classifier = MarketClassifier::default();
    let predictors = predictor_registry(signal_book);
    let strategy = StrategyEngine::new(StrategyConfig {
        execution_buffer,
        minimum_edge_threshold: min_edge,
    });

    let mut rows = Vec::new();
    let mut stats = DecisionFilterStats::default();

    for market in markets {
        stats.loaded += 1;

        if market_id.is_some_and(|id| market.market_id != id) {
            stats.market_id += 1;
            continue;
        }

        let category = classifier.classify(&market);
        if category_filter.is_some_and(|expected| expected != category) {
            stats.category += 1;
            continue;
        }

        let market = market.with_category(category);

        if market.liquidity < min_liquidity {
            stats.liquidity += 1;
            continue;
        }

        if require_valid_quote && !market.has_valid_quote() {
            stats.quote += 1;
            continue;
        }

        if let Some(max_spread) = max_spread {
            if !market
                .max_side_spread()
                .is_some_and(|spread| spread <= max_spread)
            {
                stats.spread += 1;
                continue;
            }
        }

        let rules = RuleParser::parse(&market);
        let prediction = predictors.predict(category, &market, &rules);
        let decision = strategy.evaluate(&market, &prediction);

        if only_trades && decision.action == TradeAction::NoTrade {
            stats.only_trades += 1;
            continue;
        }

        rows.push(DecisionRow {
            market,
            category,
            rules,
            prediction,
            decision,
        });
    }

    rows.sort_by(|left, right| {
        right
            .decision
            .selected_edge
            .partial_cmp(&left.decision.selected_edge)
            .unwrap_or(Ordering::Equal)
    });

    if let Some(top) = top {
        rows.truncate(top);
    }

    if rows.is_empty() {
        bail!(
            "no markets matched the supplied filter (loaded={}, filtered_market_id={}, filtered_category={}, filtered_liquidity={}, filtered_quote={}, filtered_spread={}, filtered_only_trades={}). Try lowering --min-liquidity, relaxing --max-spread, or removing --require-valid-quote.",
            stats.loaded,
            stats.market_id,
            stats.category,
            stats.liquidity,
            stats.quote,
            stats.spread,
            stats.only_trades
        );
    }

    if table {
        print_decision_table(&rows);
        return Ok(());
    }

    for row in rows {
        let quote_warning = row.market.quote_warning().unwrap_or("none");

        println!("{} [{}]", row.market.market_id, row.category);
        println!("  title: {}", row.market.title);
        println!("  predictor: {}", row.prediction.model_name);
        println!(
            "  p_yes {:.3} p_no {:.3} confidence {:.2}",
            row.prediction.p_yes, row.prediction.p_no, row.prediction.confidence
        );
        println!(
            "  yes_edge {:.3} no_edge {:.3} action {}",
            row.decision.yes_edge, row.decision.no_edge, row.decision.action
        );
        if let Some(quote) = &row.market.quote {
            println!(
                "  quote: source={} valid={} max_spread={} combined_ask={} combined_bid={} warning={}",
                quote.source,
                quote.has_valid_book,
                format_optional_f64(row.market.max_side_spread()),
                format_optional_f64(quote.combined_ask),
                format_optional_f64(quote.combined_bid),
                quote_warning
            );
        }
        println!("  rules: {}", row.rules.settlement_summary);
        println!("  rationale: {}", row.prediction.rationale);
        println!();
    }

    Ok(())
}

fn print_decision_table(rows: &[DecisionRow]) {
    println!(
        "{:<14} {:<8} {:<9} {:>7} {:>7} {:>7} {:>6} {:>6} {:>7} {:>7} {:>9} {:>7} title",
        "market_id",
        "category",
        "action",
        "edge",
        "yes_e",
        "no_e",
        "p_yes",
        "p_no",
        "yes_ask",
        "no_ask",
        "liq",
        "spread"
    );

    for row in rows {
        println!(
            "{:<14} {:<8} {:<9} {:>7.3} {:>7.3} {:>7.3} {:>6.3} {:>6.3} {:>7.3} {:>7.3} {:>9.0} {:>7} {}",
            truncate(&row.market.market_id, 14),
            row.category,
            row.decision.action,
            row.decision.selected_edge,
            row.decision.yes_edge,
            row.decision.no_edge,
            row.prediction.p_yes,
            row.prediction.p_no,
            row.market.yes_ask,
            row.market.no_ask,
            row.market.liquidity,
            format_optional_f64(row.market.max_side_spread()),
            truncate(&row.market.title, 80)
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn backtest(
    snapshots_path: &Path,
    signals_path: Option<&Path>,
    limit: Option<usize>,
    bankroll: f64,
    max_position: f64,
    max_category_exposure: f64,
    max_open_positions: usize,
    min_liquidity: f64,
    min_edge: f64,
    execution_buffer: f64,
    max_spread: f64,
    allow_invalid_quote: bool,
    show_trades: usize,
) -> Result<()> {
    let snapshots = load_backtest_snapshots(snapshots_path, limit)?;
    let signal_book = optional_signal_book(signals_path)?;
    let backtester = Backtester::new(BacktestConfig {
        starting_bankroll: bankroll,
        strategy: StrategyConfig {
            execution_buffer,
            minimum_edge_threshold: min_edge,
        },
        risk: RiskLimits {
            max_position_per_market: max_position,
            max_exposure_per_category: max_category_exposure,
            max_total_open_positions: max_open_positions,
            min_market_liquidity: min_liquidity,
            min_edge_threshold: min_edge,
            require_valid_quote: !allow_invalid_quote,
            max_side_spread: Some(max_spread),
            ..RiskLimits::default()
        },
        signal_book,
    });
    let report = backtester.run_with_paths(snapshots)?;

    print_backtest_report(&report, show_trades);
    Ok(())
}

fn load_backtest_snapshots(
    path: &Path,
    limit: Option<usize>,
) -> Result<Vec<(MarketSnapshot, Option<PathBuf>)>> {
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

    if let Some(limit) = limit {
        summaries.truncate(limit);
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
    let mut seen = std::collections::BTreeSet::new();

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

fn print_backtest_report(report: &BacktestReport, show_trades: usize) {
    println!("Backtest summary");
    println!("  snapshots: {}", report.snapshot_count);
    println!(
        "  window: {} -> {}",
        report.first_snapshot_at, report.last_snapshot_at
    );
    println!("  unique_markets_seen: {}", report.unique_markets_seen);
    println!("  decisions_evaluated: {}", report.decisions_evaluated);
    println!(
        "  strategy_no_trade: {}",
        report.diagnostics.strategy_no_trade
    );
    println!(
        "  trade_candidates: {}",
        report.diagnostics.trade_candidates
    );
    println!("  risk_rejected: {}", report.diagnostics.risk_rejected);
    println!("  trades_opened: {}", report.trades_opened);
    println!("  trades_closed: {}", report.trades_closed);
    println!("  final_cash: {:.2}", report.final_cash);
    println!("  realized_pnl: {:.2}", report.realized_pnl);
    println!("  unrealized_pnl: {:.2}", report.unrealized_pnl);
    println!("  final_equity: {:.2}", report.final_equity);
    println!("  max_drawdown: {:.2}%", report.max_drawdown * 100.0);
    println!("  win_rate: {:.2}%", report.win_rate * 100.0);
    println!("  open_positions: {}", report.open_positions);
    println!("  open_exposure: {:.2}", report.open_exposure);
    println!("  brier_score: {:.4}", report.evaluation.brier_score);
    println!("  evaluation_roi: {:.2}%", report.evaluation.roi * 100.0);

    if !report.category_stats.is_empty() {
        println!();
        println!("Category performance");
        println!(
            "{:<8} {:>7} {:>7} {:>12} {:>7} {:>12} {:>8}",
            "category", "opened", "closed", "realized", "open", "exposure", "win_rate"
        );
        for row in &report.category_stats {
            println!(
                "{:<8} {:>7} {:>7} {:>12.2} {:>7} {:>12.2} {:>7.2}%",
                row.category,
                row.trades_opened,
                row.trades_closed,
                row.realized_pnl,
                row.open_positions,
                row.open_exposure,
                row.win_rate * 100.0
            );
        }
    }

    if report.evaluation.closed_trades > 0 || report.evaluation.open_trades > 0 {
        println!();
        println!("Predictor evaluation");
        println!(
            "  closed={} open={} invalid={} hit_rate={:.2}% avg_edge={:.3} staked={:.2}",
            report.evaluation.closed_trades,
            report.evaluation.open_trades,
            report.evaluation.invalid_trades,
            report.evaluation.hit_rate * 100.0,
            report.evaluation.average_edge,
            report.evaluation.staked
        );

        if !report.evaluation.edge_buckets.is_empty() {
            println!();
            println!("Edge bucket evaluation");
            println!(
                "{:<8} {:>7} {:>7} {:>8} {:>10} {:>10} {:>8}",
                "edge", "closed", "open", "brier", "hit_rate", "realized", "roi"
            );
            for row in &report.evaluation.edge_buckets {
                println!(
                    "{:<8} {:>7} {:>7} {:>8.4} {:>9.2}% {:>10.2} {:>7.2}%",
                    row.bucket,
                    row.closed_trades,
                    row.open_trades,
                    row.brier_score,
                    row.hit_rate * 100.0,
                    row.realized_pnl,
                    row.roi * 100.0
                );
            }
        }
    }

    if report.trades_opened == 0 && !report.diagnostics.rejection_reasons.is_empty() {
        println!();
        println!("Why no trades opened");
        for row in &report.diagnostics.rejection_reasons {
            println!("  {}: {}", row.count, row.reason);
        }
    }

    if !report.snapshot_logs.is_empty() {
        println!();
        println!("Equity checkpoints");
        println!(
            "{:<20} {:>8} {:>7} {:>7} {:>10} {:>10} {:>10} {:>9}",
            "fetched_at", "markets", "opened", "closed", "cash", "mtm", "equity", "drawdown"
        );
        let start = report.snapshot_logs.len().saturating_sub(10);
        for log in &report.snapshot_logs[start..] {
            println!(
                "{:<20} {:>8} {:>7} {:>7} {:>10.2} {:>10.2} {:>10.2} {:>8.2}%",
                log.fetched_at.format("%Y-%m-%d %H:%M"),
                log.market_count,
                log.trades_opened,
                log.trades_closed,
                log.cash,
                log.mark_value,
                log.equity,
                log.drawdown * 100.0
            );
        }
    }

    if show_trades > 0 && !report.trade_logs.is_empty() {
        println!();
        println!("Trade log");
        let start = report.trade_logs.len().saturating_sub(show_trades);
        for trade in &report.trade_logs[start..] {
            let status = if let Some(outcome) = trade.resolved_outcome {
                format!(
                    "closed outcome={} pnl={:.2}",
                    outcome,
                    trade.pnl.unwrap_or_default()
                )
            } else {
                "open".to_string()
            };
            println!(
                "{} [{}] {} entry={:.3} stake={:.2} edge={:.3} opened_at={} {}",
                trade.market_id,
                trade.category,
                trade.side,
                trade.entry_price,
                trade.stake,
                trade.edge,
                trade.opened_at,
                status
            );
            println!("  title: {}", trade.title);
            println!("  predictor: {}", trade.predictor);
        }
    }
}

fn execution_preview(
    path: &Path,
    signals_path: Option<&Path>,
    top: usize,
    execution_buffer: f64,
    min_edge: f64,
    min_liquidity: f64,
    max_spread: f64,
) -> Result<()> {
    let markets = load_markets(path)?;
    let signal_book = optional_signal_book(signals_path)?;
    let classifier = MarketClassifier::default();
    let predictors = predictor_registry(signal_book);
    let strategy = StrategyEngine::new(StrategyConfig {
        execution_buffer,
        minimum_edge_threshold: min_edge,
    });
    let risk = RiskEngine::new(RiskLimits {
        min_market_liquidity: min_liquidity,
        min_edge_threshold: min_edge,
        max_side_spread: Some(max_spread),
        ..RiskLimits::default()
    });
    let adapter = PreviewExecutionAdapter;
    let mut portfolio = Portfolio::new(10_000.0);
    let mut previews = Vec::new();

    let mut candidates = markets
        .into_iter()
        .filter_map(|market| {
            let category = classifier.classify(&market);
            let market = market.with_category(category);
            let rules = RuleParser::parse(&market);
            let prediction = predictors.predict(category, &market, &rules);
            let decision = strategy.evaluate(&market, &prediction);
            (decision.action != TradeAction::NoTrade).then_some((market, category, decision))
        })
        .collect::<Vec<_>>();

    candidates.sort_by(|(_, _, left), (_, _, right)| {
        right
            .selected_edge
            .partial_cmp(&left.selected_edge)
            .unwrap_or(Ordering::Equal)
    });

    for (market, category, decision) in candidates.into_iter().take(top) {
        let approved = match risk.approve(&portfolio, &market, &decision) {
            Ok(approved) => approved,
            Err(_) => continue,
        };
        portfolio.open_position(approved.clone(), market.effective_observed_at())?;
        let order = ExecutionOrder {
            market_id: approved.market_id,
            title: approved.title,
            category,
            side: approved.side,
            limit_price: approved.price,
            stake: approved.stake,
            quantity: approved.quantity,
            created_at: chrono::Utc::now(),
        };
        previews.push(adapter.submit_order(order)?);
    }

    println!("Execution preview");
    println!("  source: {}", path.display());
    println!("  orders_previewed: {}", previews.len());
    println!("  live_orders_placed: 0");

    for report in previews {
        println!(
            "{} [{}] {} limit={:.3} stake={:.2} quantity={:.2} status={:?}",
            report.order.market_id,
            report.order.category,
            report.order.side,
            report.order.limit_price,
            report.order.stake,
            report.order.quantity,
            report.status
        );
        println!("  title: {}", report.order.title);
        println!("  {}", report.message);
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn simulate(
    path: &Path,
    signals_path: Option<&Path>,
    bankroll: f64,
    max_position: f64,
    max_category_exposure: f64,
    max_open_positions: usize,
    min_liquidity: f64,
    min_edge: f64,
    execution_buffer: f64,
    max_spread: f64,
    allow_invalid_quote: bool,
) -> Result<()> {
    let markets = load_markets(path)?;
    let signal_book = optional_signal_book(signals_path)?;
    let simulator = PaperTrader::new(SimulationConfig {
        starting_bankroll: bankroll,
        strategy: StrategyConfig {
            execution_buffer,
            minimum_edge_threshold: min_edge,
        },
        risk: RiskLimits {
            max_position_per_market: max_position,
            max_exposure_per_category: max_category_exposure,
            max_total_open_positions: max_open_positions,
            min_market_liquidity: min_liquidity,
            min_edge_threshold: min_edge,
            require_valid_quote: !allow_invalid_quote,
            max_side_spread: Some(max_spread),
            ..RiskLimits::default()
        },
        signal_book,
    });

    let report = simulator.simulate(&markets)?;

    println!("Simulation summary");
    println!("  markets: {}", report.total_markets);
    println!("  trades_opened: {}", report.trades_opened);
    println!("  trades_closed: {}", report.trades_closed);
    println!("  final_cash: {:.2}", report.final_cash);
    println!("  realized_pnl: {:.2}", report.realized_pnl);
    println!("  win_rate: {:.2}%", report.win_rate * 100.0);
    println!("  open_positions: {}", report.open_positions);
    println!("  open_exposure: {:.2}", report.open_exposure);
    println!();
    println!("Trade log");

    for log in report.logs {
        println!(
            "{} [{}] {} approved={} p_yes={:.3} p_no={:.3} yes_edge={:.3} no_edge={:.3}",
            log.market_id,
            log.category,
            log.action,
            log.approved,
            log.p_yes,
            log.p_no,
            log.yes_edge,
            log.no_edge
        );
        println!("  title: {}", log.title);
        println!("  predictor: {}", log.predictor);
        if let Some(stake) = log.stake {
            println!(
                "  stake: {:.2} quantity: {:.2} entry_price: {:.3}",
                stake,
                log.quantity.unwrap_or_default(),
                log.entry_price.unwrap_or_default()
            );
        }
        if let Some(outcome) = log.resolved_outcome {
            println!(
                "  resolved_outcome: {} pnl: {:.2}",
                outcome,
                log.pnl.unwrap_or_default()
            );
        }
        println!("  {}", log.reason);
        println!();
    }

    Ok(())
}

fn format_optional_f64(value: Option<f64>) -> String {
    value
        .map(|value| format!("{value:.3}"))
        .unwrap_or_else(|| "n/a".to_string())
}

fn truncate(value: &str, max_chars: usize) -> String {
    let char_count = value.chars().count();
    if char_count <= max_chars {
        return value.to_string();
    }

    if max_chars <= 3 {
        return value.chars().take(max_chars).collect();
    }

    let prefix = value.chars().take(max_chars - 3).collect::<String>();
    format!("{prefix}...")
}

fn load_markets(path: &Path) -> Result<Vec<Market>> {
    if !path.exists() {
        return Err(anyhow!(
            "market data file {} does not exist",
            path.display()
        ));
    }

    MarketLoader::load_path(path)
        .with_context(|| format!("failed to load market data from {}", path.display()))
}
