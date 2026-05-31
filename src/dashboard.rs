use crate::{
    adapters::{kalshi::KalshiClient, polymarket::PolymarketClient},
    backtest::{BacktestConfig, Backtester},
    classify::MarketClassifier,
    competition::{
        run_strategy_comparison, run_stress_test, CompetitionConfig, StrategyComparisonRow,
        StressScenarioRow,
    },
    ingestion::MarketLoader,
    portfolio::{Portfolio, RiskEngine, RiskLimits},
    predictors::PredictorRegistry,
    rules::RuleParser,
    schema::{Market, MarketCategory},
    signals::{load_signal_book, signal_counts_by_category, SignalBook},
    snapshots::{list_snapshot_summaries, MarketSnapshot, SnapshotSummary},
    strategy::{StrategyConfig, StrategyEngine, TradeAction},
};
use anyhow::{anyhow, bail, Context, Result};
use axum::{
    extract::{Query, State},
    http::{header, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::get,
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
    net::SocketAddr,
    path::{Path, PathBuf},
    str::FromStr,
    sync::Arc,
    thread,
    time::Duration,
};

const INDEX_HTML: &str = include_str!("../ui/index.html");
const STYLES_CSS: &str = include_str!("../ui/styles.css");
const APP_JS: &str = include_str!("../ui/app.js");

#[derive(Debug, Clone)]
pub struct DashboardConfig {
    pub host: String,
    pub port: u16,
    pub data_path: PathBuf,
    pub signals_path: Option<PathBuf>,
    pub snapshots_path: PathBuf,
    pub live: Option<DashboardLiveConfig>,
}

#[derive(Debug, Clone)]
pub struct DashboardLiveConfig {
    pub source: DashboardLiveSource,
    pub limit: Option<usize>,
    pub refresh_seconds: u64,
    pub kalshi_status: String,
    pub kalshi_series_ticker: Option<String>,
}

#[derive(Debug, Clone, Copy)]
pub enum DashboardLiveSource {
    Polymarket,
    Kalshi,
}

impl std::fmt::Display for DashboardLiveSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let label = match self {
            Self::Polymarket => "polymarket",
            Self::Kalshi => "kalshi",
        };
        write!(f, "{label}")
    }
}

#[derive(Debug, Clone)]
struct DashboardState {
    data_path: PathBuf,
    signals_path: Option<PathBuf>,
    snapshots_path: PathBuf,
}

pub fn serve_blocking(config: DashboardConfig) -> Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("failed to build dashboard runtime")?;
    runtime.block_on(serve(config))
}

pub async fn serve(config: DashboardConfig) -> Result<()> {
    let address = format!("{}:{}", config.host, config.port)
        .parse::<SocketAddr>()
        .context("failed to parse dashboard listen address")?;
    let data_path = config.data_path.clone();
    let signals_path = config.signals_path.clone();
    let snapshots_path = config.snapshots_path.clone();
    let state = Arc::new(DashboardState {
        data_path: config.data_path,
        signals_path: config.signals_path,
        snapshots_path: config.snapshots_path,
    });

    if let Some(live) = config.live.clone() {
        start_live_refresher(state.clone(), live);
    }

    let app = Router::new()
        .route("/", get(index))
        .route("/styles.css", get(styles))
        .route("/app.js", get(app_js))
        .route("/health", get(health))
        .route("/api/overview", get(api_overview))
        .route("/api/markets", get(api_markets))
        .route("/api/decisions", get(api_decisions))
        .route("/api/signals", get(api_signals))
        .route("/api/backtest", get(api_backtest))
        .route("/api/compare", get(api_compare))
        .route("/api/stress", get(api_stress))
        .with_state(state);
    let listener = tokio::net::TcpListener::bind(address)
        .await
        .with_context(|| format!("failed to bind dashboard at http://{address}"))?;

    println!("Satearn dashboard");
    println!("  url: http://{address}");
    println!("  data: {}", data_path.display());
    if let Some(signals_path) = signals_path {
        println!("  signals: {}", signals_path.display());
    }
    println!("  snapshots: {}", snapshots_path.display());
    if let Some(live) = config.live {
        println!(
            "  live: {} every {}s limit={}",
            live.source,
            live.refresh_seconds.max(10),
            live.limit
                .map(|limit| limit.to_string())
                .unwrap_or_else(|| "none".to_string())
        );
    }

    axum::serve(listener, app)
        .await
        .context("dashboard server failed")
}

fn start_live_refresher(state: Arc<DashboardState>, live: DashboardLiveConfig) {
    thread::spawn(move || loop {
        match sync_live_snapshot(&state, &live) {
            Ok(summary) => {
                println!(
                    "Live {} sync: {} markets -> {}",
                    live.source,
                    summary.market_count,
                    summary.latest_path.display()
                );
            }
            Err(error) => {
                eprintln!("Live {} sync failed: {error:#}", live.source);
            }
        }

        thread::sleep(Duration::from_secs(live.refresh_seconds.max(10)));
    });
}

fn sync_live_snapshot(
    state: &DashboardState,
    live: &DashboardLiveConfig,
) -> Result<LiveSyncSummary> {
    let snapshot = match live.source {
        DashboardLiveSource::Polymarket => PolymarketClient::new()?
            .with_market_limit(live.limit)
            .fetch_active_markets()?
            .into_snapshot(),
        DashboardLiveSource::Kalshi => KalshiClient::new()?
            .with_market_limit(live.limit)
            .with_status(live.kalshi_status.clone())
            .with_series_ticker(live.kalshi_series_ticker.clone())
            .fetch_markets()?
            .into_snapshot(),
    };

    std::fs::create_dir_all(&state.snapshots_path).with_context(|| {
        format!(
            "failed to create live snapshot directory {}",
            state.snapshots_path.display()
        )
    })?;
    let timestamped_path = state.snapshots_path.join(format!(
        "{}_{}.json",
        live.source,
        snapshot.fetched_at.format("%Y%m%dT%H%M%SZ")
    ));

    snapshot.write_path(&timestamped_path)?;
    snapshot.write_path(&state.data_path)?;

    Ok(LiveSyncSummary {
        market_count: snapshot.market_count,
        latest_path: state.data_path.clone(),
    })
}

#[derive(Debug)]
struct LiveSyncSummary {
    market_count: usize,
    latest_path: PathBuf,
}

async fn index() -> Html<&'static str> {
    Html(INDEX_HTML)
}

async fn styles() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
        STYLES_CSS,
    )
}

async fn app_js() -> impl IntoResponse {
    (
        [(
            header::CONTENT_TYPE,
            "application/javascript; charset=utf-8",
        )],
        APP_JS,
    )
}

async fn health() -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok",
        generated_at: Utc::now(),
    })
}

async fn api_overview(
    State(state): State<Arc<DashboardState>>,
) -> Result<Json<OverviewResponse>, DashboardError> {
    Ok(Json(build_overview(&state)?))
}

async fn api_markets(
    State(state): State<Arc<DashboardState>>,
    Query(query): Query<MarketQuery>,
) -> Result<Json<MarketsResponse>, DashboardError> {
    Ok(Json(build_markets(&state, &query)?))
}

async fn api_decisions(
    State(state): State<Arc<DashboardState>>,
    Query(query): Query<DecisionQuery>,
) -> Result<Json<DecisionsResponse>, DashboardError> {
    Ok(Json(build_decisions(&state, &query)?))
}

async fn api_signals(
    State(state): State<Arc<DashboardState>>,
    Query(query): Query<SignalQuery>,
) -> Result<Json<SignalsResponse>, DashboardError> {
    Ok(Json(build_signals(&state, &query)?))
}

async fn api_backtest(
    State(state): State<Arc<DashboardState>>,
    Query(query): Query<BacktestQuery>,
) -> Result<Json<BacktestUiResponse>, DashboardError> {
    Ok(Json(build_backtest(&state, &query)?))
}

async fn api_compare(
    State(state): State<Arc<DashboardState>>,
) -> Result<Json<StrategyComparisonUiResponse>, DashboardError> {
    Ok(Json(build_strategy_comparison(&state)?))
}

async fn api_stress(
    State(state): State<Arc<DashboardState>>,
) -> Result<Json<StressTestUiResponse>, DashboardError> {
    Ok(Json(build_stress_test(&state)?))
}

#[derive(Debug, Serialize)]
struct HealthResponse {
    status: &'static str,
    generated_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct OverviewResponse {
    generated_at: DateTime<Utc>,
    data_path: String,
    signals_path: Option<String>,
    snapshots_path: String,
    market_count: usize,
    signal_count: usize,
    valid_quote_count: usize,
    resolved_count: usize,
    category_counts: Vec<CategoryCount>,
    action_counts: Vec<ActionCount>,
    top_edge: Option<f64>,
    average_edge: f64,
    signal_counts: Vec<CategoryCount>,
    latest_snapshot_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Serialize)]
pub struct CategoryCount {
    label: String,
    count: usize,
}

#[derive(Debug, Serialize)]
pub struct ActionCount {
    action: String,
    count: usize,
}

#[derive(Debug, Deserialize)]
pub struct MarketQuery {
    limit: Option<usize>,
    category: Option<String>,
    query: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct MarketsResponse {
    markets: Vec<MarketRow>,
}

#[derive(Debug, Serialize)]
pub struct MarketRow {
    market_id: String,
    title: String,
    category: String,
    end_time: DateTime<Utc>,
    yes_bid: f64,
    yes_ask: f64,
    no_bid: f64,
    no_ask: f64,
    liquidity: f64,
    volume: f64,
    quote_valid: bool,
    max_spread: Option<f64>,
    resolved: bool,
}

#[derive(Debug, Deserialize)]
pub struct DecisionQuery {
    top: Option<usize>,
    category: Option<String>,
    min_edge: Option<f64>,
    execution_buffer: Option<f64>,
    min_liquidity: Option<f64>,
    max_spread: Option<f64>,
    require_valid_quote: Option<bool>,
    only_trades: Option<bool>,
}

#[derive(Debug, Serialize)]
pub struct DecisionsResponse {
    decisions: Vec<DecisionRow>,
    generated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DecisionRow {
    market_id: String,
    title: String,
    category: String,
    action: String,
    selected_edge: f64,
    yes_edge: f64,
    no_edge: f64,
    p_yes: f64,
    p_no: f64,
    confidence: f64,
    yes_ask: f64,
    no_ask: f64,
    liquidity: f64,
    volume: f64,
    max_spread: Option<f64>,
    quote_valid: bool,
    end_time: DateTime<Utc>,
    predictor: String,
    signal_matches: usize,
    signal_delta: f64,
    signal_notes: Vec<String>,
    risk_approved: bool,
    risk_reason: String,
    rationale: String,
    rules_summary: String,
}

#[derive(Debug, Deserialize)]
pub struct SignalQuery {
    limit: Option<usize>,
    category: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct SignalsResponse {
    signals: Vec<SignalRow>,
    counts: Vec<CategoryCount>,
    total: usize,
}

#[derive(Debug, Serialize)]
pub struct SignalRow {
    source: String,
    category: String,
    key: String,
    label: String,
    observed_at: DateTime<Utc>,
    value: Option<f64>,
    unit: Option<String>,
    direction: String,
    probability_delta: f64,
    confidence: f64,
    keywords: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct BacktestQuery {
    limit: Option<usize>,
    min_liquidity: Option<f64>,
    min_edge: Option<f64>,
    execution_buffer: Option<f64>,
    max_spread: Option<f64>,
    max_open_positions: Option<usize>,
}

#[derive(Debug, Serialize)]
pub struct BacktestUiResponse {
    summary: BacktestSummary,
    diagnostics: BacktestDiagnosticsRow,
    evaluation: BacktestEvaluation,
    evaluation_categories: Vec<BacktestEvaluationCategory>,
    edge_buckets: Vec<BacktestEdgeBucket>,
    categories: Vec<BacktestCategoryRow>,
    checkpoints: Vec<BacktestCheckpoint>,
    trades: Vec<BacktestTradeRow>,
}

#[derive(Debug, Serialize)]
pub struct BacktestSummary {
    snapshot_count: usize,
    unique_markets_seen: usize,
    decisions_evaluated: usize,
    trades_opened: usize,
    trades_closed: usize,
    final_cash: f64,
    realized_pnl: f64,
    unrealized_pnl: f64,
    final_equity: f64,
    max_drawdown: f64,
    win_rate: f64,
    open_positions: usize,
    open_exposure: f64,
}

#[derive(Debug, Serialize)]
pub struct BacktestDiagnosticsRow {
    strategy_no_trade: usize,
    trade_candidates: usize,
    risk_rejected: usize,
    rejection_reasons: Vec<BacktestRejectionReasonRow>,
}

#[derive(Debug, Serialize)]
pub struct BacktestRejectionReasonRow {
    reason: String,
    count: usize,
}

#[derive(Debug, Serialize)]
pub struct BacktestEvaluation {
    closed_trades: usize,
    open_trades: usize,
    invalid_trades: usize,
    brier_score: f64,
    hit_rate: f64,
    average_edge: f64,
    realized_pnl: f64,
    staked: f64,
    roi: f64,
}

#[derive(Debug, Serialize)]
pub struct BacktestEvaluationCategory {
    category: String,
    closed_trades: usize,
    open_trades: usize,
    brier_score: f64,
    hit_rate: f64,
    average_edge: f64,
    realized_pnl: f64,
    roi: f64,
}

#[derive(Debug, Serialize)]
pub struct BacktestEdgeBucket {
    bucket: String,
    closed_trades: usize,
    open_trades: usize,
    brier_score: f64,
    hit_rate: f64,
    average_edge: f64,
    realized_pnl: f64,
    roi: f64,
}

#[derive(Debug, Serialize)]
pub struct BacktestCategoryRow {
    category: String,
    trades_opened: usize,
    trades_closed: usize,
    realized_pnl: f64,
    open_positions: usize,
    open_exposure: f64,
    win_rate: f64,
}

#[derive(Debug, Serialize)]
pub struct BacktestCheckpoint {
    fetched_at: DateTime<Utc>,
    market_count: usize,
    trades_opened: usize,
    trades_closed: usize,
    cash: f64,
    mark_value: f64,
    equity: f64,
    drawdown: f64,
}

#[derive(Debug, Serialize)]
pub struct BacktestTradeRow {
    market_id: String,
    title: String,
    category: String,
    side: String,
    entry_price: f64,
    stake: f64,
    edge: f64,
    opened_at: DateTime<Utc>,
    resolved_outcome: Option<String>,
    pnl: Option<f64>,
}

#[derive(Debug, Serialize)]
pub struct StrategyComparisonUiResponse {
    rows: Vec<StrategyComparisonRow>,
}

#[derive(Debug, Serialize)]
pub struct StressTestUiResponse {
    rows: Vec<StressScenarioRow>,
}

fn build_overview(state: &DashboardState) -> Result<OverviewResponse> {
    let markets = load_markets(&state.data_path)?;
    let signal_book = load_optional_signal_book(state.signals_path.as_deref())?;
    let decisions = compute_decisions(
        state,
        &DecisionQuery {
            top: None,
            category: None,
            min_edge: Some(0.03),
            execution_buffer: Some(0.02),
            min_liquidity: Some(0.0),
            max_spread: None,
            require_valid_quote: Some(false),
            only_trades: Some(false),
        },
    )?;
    let mut category_counts = BTreeMap::new();
    let classifier = MarketClassifier::default();
    let mut valid_quote_count = 0;
    let mut resolved_count = 0;

    for market in &markets {
        *category_counts
            .entry(classifier.classify(market))
            .or_insert(0) += 1;
        if market.has_valid_quote() {
            valid_quote_count += 1;
        }
        if market.resolved_outcome.is_some() {
            resolved_count += 1;
        }
    }

    let mut action_counts = BTreeMap::new();
    for decision in &decisions.decisions {
        *action_counts.entry(decision.action.clone()).or_insert(0) += 1;
    }

    let top_edge = decisions.decisions.first().map(|row| row.selected_edge);
    let average_edge = if decisions.decisions.is_empty() {
        0.0
    } else {
        decisions
            .decisions
            .iter()
            .map(|row| row.selected_edge)
            .sum::<f64>()
            / decisions.decisions.len() as f64
    };
    let signal_counts = signal_book
        .as_ref()
        .map(|book| category_counts_vec(signal_counts_by_category(book.signals())))
        .unwrap_or_default();
    let latest_snapshot_at = latest_snapshot(&state.snapshots_path)
        .ok()
        .flatten()
        .map(|summary| summary.fetched_at);

    Ok(OverviewResponse {
        generated_at: Utc::now(),
        data_path: state.data_path.display().to_string(),
        signals_path: state
            .signals_path
            .as_ref()
            .map(|path| path.display().to_string()),
        snapshots_path: state.snapshots_path.display().to_string(),
        market_count: markets.len(),
        signal_count: signal_book
            .as_ref()
            .map(SignalBook::len)
            .unwrap_or_default(),
        valid_quote_count,
        resolved_count,
        category_counts: category_counts_vec(category_counts),
        action_counts: action_counts
            .into_iter()
            .map(|(action, count)| ActionCount { action, count })
            .collect(),
        top_edge,
        average_edge,
        signal_counts,
        latest_snapshot_at,
    })
}

fn build_markets(state: &DashboardState, query: &MarketQuery) -> Result<MarketsResponse> {
    let markets = load_markets(&state.data_path)?;
    let classifier = MarketClassifier::default();
    let category_filter = parse_optional_category(query.category.as_deref())?;
    let text_query = query.query.as_deref().map(str::to_ascii_lowercase);
    let limit = query.limit.unwrap_or(100).min(1_000);
    let mut rows = Vec::new();

    for market in markets {
        let category = classifier.classify(&market);
        if category_filter.is_some_and(|expected| expected != category) {
            continue;
        }

        if let Some(text_query) = &text_query {
            if !market.text_blob().to_ascii_lowercase().contains(text_query) {
                continue;
            }
        }

        let quote_valid = market.has_valid_quote();
        let max_spread = market.max_side_spread();
        rows.push(MarketRow {
            market_id: market.market_id,
            title: market.title,
            category: category.to_string(),
            end_time: market.end_time,
            yes_bid: market.yes_bid,
            yes_ask: market.yes_ask,
            no_bid: market.no_bid,
            no_ask: market.no_ask,
            liquidity: market.liquidity,
            volume: market.volume,
            quote_valid,
            max_spread,
            resolved: market.resolved_outcome.is_some(),
        });
    }

    rows.sort_by(|left, right| {
        right
            .liquidity
            .partial_cmp(&left.liquidity)
            .unwrap_or(Ordering::Equal)
    });
    rows.truncate(limit);

    Ok(MarketsResponse { markets: rows })
}

fn build_decisions(state: &DashboardState, query: &DecisionQuery) -> Result<DecisionsResponse> {
    let decisions = compute_decisions(state, query)?;
    Ok(decisions)
}

fn build_signals(state: &DashboardState, query: &SignalQuery) -> Result<SignalsResponse> {
    let Some(signal_book) = load_optional_signal_book(state.signals_path.as_deref())? else {
        return Ok(SignalsResponse {
            signals: Vec::new(),
            counts: Vec::new(),
            total: 0,
        });
    };
    let category_filter = parse_optional_category(query.category.as_deref())?;
    let limit = query.limit.unwrap_or(100).min(1_000);
    let mut rows = signal_book
        .signals()
        .iter()
        .filter(|signal| category_filter.is_none_or(|category| category == signal.category))
        .map(|signal| SignalRow {
            source: signal.source.clone(),
            category: signal.category.to_string(),
            key: signal.key.clone(),
            label: signal.label.clone(),
            observed_at: signal.observed_at,
            value: signal.value,
            unit: signal.unit.clone(),
            direction: format!("{:?}", signal.direction),
            probability_delta: signal.probability_delta,
            confidence: signal.confidence,
            keywords: signal.keywords.clone(),
        })
        .collect::<Vec<_>>();

    rows.sort_by_key(|row| std::cmp::Reverse(row.observed_at));
    rows.truncate(limit);

    Ok(SignalsResponse {
        counts: category_counts_vec(signal_counts_by_category(signal_book.signals())),
        total: signal_book.len(),
        signals: rows,
    })
}

fn build_backtest(state: &DashboardState, query: &BacktestQuery) -> Result<BacktestUiResponse> {
    let snapshots = load_backtest_snapshots(&state.snapshots_path, query.limit)?;
    let backtester = Backtester::new(BacktestConfig {
        starting_bankroll: 10_000.0,
        strategy: StrategyConfig {
            execution_buffer: query.execution_buffer.unwrap_or(0.02),
            minimum_edge_threshold: query.min_edge.unwrap_or(0.03),
        },
        risk: RiskLimits {
            max_position_per_market: 250.0,
            max_exposure_per_category: 750.0,
            max_total_open_positions: query.max_open_positions.unwrap_or(12),
            min_market_liquidity: query.min_liquidity.unwrap_or(0.0),
            min_edge_threshold: query.min_edge.unwrap_or(0.03),
            require_valid_quote: true,
            max_side_spread: Some(query.max_spread.unwrap_or(0.25)),
            ..crate::portfolio::RiskLimits::default()
        },
        signal_book: load_optional_signal_book(state.signals_path.as_deref())?,
    });
    let report = backtester.run_with_paths(snapshots)?;

    Ok(BacktestUiResponse {
        summary: BacktestSummary {
            snapshot_count: report.snapshot_count,
            unique_markets_seen: report.unique_markets_seen,
            decisions_evaluated: report.decisions_evaluated,
            trades_opened: report.trades_opened,
            trades_closed: report.trades_closed,
            final_cash: report.final_cash,
            realized_pnl: report.realized_pnl,
            unrealized_pnl: report.unrealized_pnl,
            final_equity: report.final_equity,
            max_drawdown: report.max_drawdown,
            win_rate: report.win_rate,
            open_positions: report.open_positions,
            open_exposure: report.open_exposure,
        },
        diagnostics: BacktestDiagnosticsRow {
            strategy_no_trade: report.diagnostics.strategy_no_trade,
            trade_candidates: report.diagnostics.trade_candidates,
            risk_rejected: report.diagnostics.risk_rejected,
            rejection_reasons: report
                .diagnostics
                .rejection_reasons
                .into_iter()
                .map(|row| BacktestRejectionReasonRow {
                    reason: row.reason,
                    count: row.count,
                })
                .collect(),
        },
        evaluation: BacktestEvaluation {
            closed_trades: report.evaluation.closed_trades,
            open_trades: report.evaluation.open_trades,
            invalid_trades: report.evaluation.invalid_trades,
            brier_score: report.evaluation.brier_score,
            hit_rate: report.evaluation.hit_rate,
            average_edge: report.evaluation.average_edge,
            realized_pnl: report.evaluation.realized_pnl,
            staked: report.evaluation.staked,
            roi: report.evaluation.roi,
        },
        evaluation_categories: report
            .evaluation
            .category_rows
            .into_iter()
            .map(|row| BacktestEvaluationCategory {
                category: row.category.to_string(),
                closed_trades: row.closed_trades,
                open_trades: row.open_trades,
                brier_score: row.brier_score,
                hit_rate: row.hit_rate,
                average_edge: row.average_edge,
                realized_pnl: row.realized_pnl,
                roi: row.roi,
            })
            .collect(),
        edge_buckets: report
            .evaluation
            .edge_buckets
            .into_iter()
            .map(|row| BacktestEdgeBucket {
                bucket: row.bucket,
                closed_trades: row.closed_trades,
                open_trades: row.open_trades,
                brier_score: row.brier_score,
                hit_rate: row.hit_rate,
                average_edge: row.average_edge,
                realized_pnl: row.realized_pnl,
                roi: row.roi,
            })
            .collect(),
        categories: report
            .category_stats
            .into_iter()
            .map(|row| BacktestCategoryRow {
                category: row.category.to_string(),
                trades_opened: row.trades_opened,
                trades_closed: row.trades_closed,
                realized_pnl: row.realized_pnl,
                open_positions: row.open_positions,
                open_exposure: row.open_exposure,
                win_rate: row.win_rate,
            })
            .collect(),
        checkpoints: report
            .snapshot_logs
            .into_iter()
            .rev()
            .take(16)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .map(|row| BacktestCheckpoint {
                fetched_at: row.fetched_at,
                market_count: row.market_count,
                trades_opened: row.trades_opened,
                trades_closed: row.trades_closed,
                cash: row.cash,
                mark_value: row.mark_value,
                equity: row.equity,
                drawdown: row.drawdown,
            })
            .collect(),
        trades: report
            .trade_logs
            .into_iter()
            .rev()
            .take(20)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .map(|row| BacktestTradeRow {
                market_id: row.market_id,
                title: row.title,
                category: row.category.to_string(),
                side: row.side.to_string(),
                entry_price: row.entry_price,
                stake: row.stake,
                edge: row.edge,
                opened_at: row.opened_at,
                resolved_outcome: row.resolved_outcome.map(|outcome| outcome.to_string()),
                pnl: row.pnl,
            })
            .collect(),
    })
}

fn build_strategy_comparison(state: &DashboardState) -> Result<StrategyComparisonUiResponse> {
    let report = run_strategy_comparison(&CompetitionConfig {
        snapshots_path: state.snapshots_path.clone(),
        signals_path: state.signals_path.clone(),
        bankroll: 10_000.0,
    })?;

    Ok(StrategyComparisonUiResponse { rows: report.rows })
}

fn build_stress_test(state: &DashboardState) -> Result<StressTestUiResponse> {
    let report = run_stress_test(&CompetitionConfig {
        snapshots_path: state.snapshots_path.clone(),
        signals_path: state.signals_path.clone(),
        bankroll: 10_000.0,
    })?;

    Ok(StressTestUiResponse { rows: report.rows })
}

fn compute_decisions(state: &DashboardState, query: &DecisionQuery) -> Result<DecisionsResponse> {
    let markets = load_markets(&state.data_path)?;
    let signal_book = load_optional_signal_book(state.signals_path.as_deref())?;
    let classifier = MarketClassifier::default();
    let predictors = match signal_book.clone() {
        Some(signal_book) => PredictorRegistry::default().with_signal_book(signal_book),
        None => PredictorRegistry::default(),
    };
    let strategy = StrategyEngine::new(StrategyConfig {
        execution_buffer: query.execution_buffer.unwrap_or(0.02),
        minimum_edge_threshold: query.min_edge.unwrap_or(0.03),
    });
    let category_filter = parse_optional_category(query.category.as_deref())?;
    let min_liquidity = query.min_liquidity.unwrap_or(0.0);
    let require_valid_quote = query.require_valid_quote.unwrap_or(false);
    let max_spread = query.max_spread;
    let only_trades = query.only_trades.unwrap_or(false);
    let risk = RiskEngine::new(RiskLimits {
        min_market_liquidity: min_liquidity,
        min_edge_threshold: query.min_edge.unwrap_or(0.03),
        require_valid_quote: query.require_valid_quote.unwrap_or(true),
        max_side_spread: Some(max_spread.unwrap_or(0.25)),
        ..RiskLimits::default()
    });
    let risk_portfolio = Portfolio::new(10_000.0);
    let mut rows = Vec::new();

    for market in markets {
        let category = classifier.classify(&market);
        if category_filter.is_some_and(|expected| expected != category) {
            continue;
        }

        let market = market.with_category(category);
        if market.liquidity < min_liquidity {
            continue;
        }

        if require_valid_quote && !market.has_valid_quote() {
            continue;
        }

        if let Some(max_spread) = max_spread {
            if !market
                .max_side_spread()
                .is_some_and(|spread| spread <= max_spread)
            {
                continue;
            }
        }

        let rules = RuleParser::parse(&market);
        let signal_impact = signal_book
            .as_ref()
            .map(|signals| signals.impact_for_market(&market))
            .unwrap_or_default();
        let prediction = predictors.predict(category, &market, &rules);
        let decision = strategy.evaluate(&market, &prediction);
        let (risk_approved, risk_reason) = match risk.approve(&risk_portfolio, &market, &decision) {
            Ok(approved) => (
                true,
                format!(
                    "passes single-trade risk gate; stake {:.2} at {:.3}",
                    approved.stake, approved.price
                ),
            ),
            Err(reason) => (false, reason),
        };

        if only_trades && decision.action == TradeAction::NoTrade {
            continue;
        }

        rows.push(DecisionRow {
            market_id: market.market_id.clone(),
            title: market.title.clone(),
            category: category.to_string(),
            action: decision.action.to_string(),
            selected_edge: decision.selected_edge,
            yes_edge: decision.yes_edge,
            no_edge: decision.no_edge,
            p_yes: prediction.p_yes,
            p_no: prediction.p_no,
            confidence: prediction.confidence,
            yes_ask: market.yes_ask,
            no_ask: market.no_ask,
            liquidity: market.liquidity,
            volume: market.volume,
            max_spread: market.max_side_spread(),
            quote_valid: market.has_valid_quote(),
            end_time: market.end_time,
            predictor: prediction.model_name,
            signal_matches: signal_impact.matched_signals,
            signal_delta: signal_impact.probability_delta,
            signal_notes: signal_impact.notes.into_iter().take(3).collect(),
            risk_approved,
            risk_reason,
            rationale: prediction.rationale,
            rules_summary: rules.settlement_summary,
        });
    }

    rows.sort_by(|left, right| {
        right
            .selected_edge
            .partial_cmp(&left.selected_edge)
            .unwrap_or(Ordering::Equal)
    });
    if let Some(top) = query.top {
        rows.truncate(top.min(500));
    }

    Ok(DecisionsResponse {
        decisions: rows,
        generated_at: Utc::now(),
    })
}

fn load_markets(path: &Path) -> Result<Vec<Market>> {
    if !path.exists() {
        bail!("market data file {} does not exist", path.display());
    }

    MarketLoader::load_path(path)
        .with_context(|| format!("failed to load market data from {}", path.display()))
}

fn load_optional_signal_book(path: Option<&Path>) -> Result<Option<SignalBook>> {
    let Some(path) = path else {
        return Ok(None);
    };

    if !path.exists() {
        return Ok(None);
    }

    Ok(Some(load_signal_book(path)?))
}

fn parse_optional_category(value: Option<&str>) -> Result<Option<MarketCategory>> {
    value
        .filter(|value| !value.trim().is_empty() && *value != "all")
        .map(MarketCategory::from_str)
        .transpose()
        .map_err(|error| anyhow!(error))
}

fn category_counts_vec(counts: BTreeMap<MarketCategory, usize>) -> Vec<CategoryCount> {
    counts
        .into_iter()
        .map(|(category, count)| CategoryCount {
            label: category.to_string(),
            count,
        })
        .collect()
}

fn latest_snapshot(path: &Path) -> Result<Option<SnapshotSummary>> {
    if !path.exists() {
        return Ok(None);
    }

    Ok(list_snapshot_summaries(path)?.into_iter().next())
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

#[derive(Debug)]
struct DashboardError(anyhow::Error);

impl<E> From<E> for DashboardError
where
    E: Into<anyhow::Error>,
{
    fn from(error: E) -> Self {
        Self(error.into())
    }
}

impl IntoResponse for DashboardError {
    fn into_response(self) -> Response {
        let status = StatusCode::INTERNAL_SERVER_ERROR;
        let body = Json(serde_json::json!({
            "error": self.0.to_string()
        }));
        (status, body).into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::{build_decisions, DashboardState, DecisionQuery};
    use std::path::PathBuf;

    #[test]
    fn builds_dashboard_decisions_from_sample_data() {
        let state = DashboardState {
            data_path: PathBuf::from("data/sample_markets.json"),
            signals_path: Some(PathBuf::from("data/sample_signals.json")),
            snapshots_path: PathBuf::from("data/snapshots"),
        };
        let response = build_decisions(
            &state,
            &DecisionQuery {
                top: Some(5),
                category: None,
                min_edge: Some(0.03),
                execution_buffer: Some(0.02),
                min_liquidity: Some(0.0),
                max_spread: None,
                require_valid_quote: Some(false),
                only_trades: Some(false),
            },
        )
        .unwrap();

        assert!(!response.decisions.is_empty());
        assert!(response.decisions.len() <= 5);
    }
}
