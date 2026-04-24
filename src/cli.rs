use crate::{
    adapters::polymarket::PolymarketClient,
    classify::MarketClassifier,
    ingestion::MarketLoader,
    paper::{PaperTrader, SimulationConfig},
    portfolio::RiskLimits,
    predictors::PredictorRegistry,
    rules::RuleParser,
    schema::Market,
    strategy::{StrategyConfig, StrategyEngine},
};
use anyhow::{anyhow, bail, Context, Result};
use clap::{Parser, Subcommand};
use std::path::{Path, PathBuf};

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
    SyncMarkets {
        #[arg(long, conflicts_with = "out_dir")]
        out: Option<PathBuf>,
        #[arg(long, conflicts_with = "out")]
        out_dir: Option<PathBuf>,
        #[arg(long)]
        limit: Option<usize>,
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
        market_id: Option<String>,
        #[arg(long, default_value_t = 0.02)]
        execution_buffer: f64,
        #[arg(long, default_value_t = 0.03)]
        min_edge: f64,
    },
    Simulate {
        #[arg(long, default_value = DEFAULT_DATA_PATH)]
        data: PathBuf,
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
    },
}

pub fn run() -> Result<()> {
    let cli = Cli::parse();

    match cli.command {
        Commands::SyncMarkets {
            out,
            out_dir,
            limit,
        } => sync_markets(out.as_deref(), out_dir.as_deref(), limit),
        Commands::Inspect { data, limit } => inspect(&data, limit),
        Commands::Classify { data } => classify(&data),
        Commands::Decide {
            data,
            market_id,
            execution_buffer,
            min_edge,
        } => decide(&data, market_id.as_deref(), execution_buffer, min_edge),
        Commands::Simulate {
            data,
            bankroll,
            max_position,
            max_category_exposure,
            max_open_positions,
            min_liquidity,
            min_edge,
            execution_buffer,
        } => simulate(
            &data,
            bankroll,
            max_position,
            max_category_exposure,
            max_open_positions,
            min_liquidity,
            min_edge,
            execution_buffer,
        ),
    }
}

fn sync_markets(out: Option<&Path>, out_dir: Option<&Path>, limit: Option<usize>) -> Result<()> {
    let client = PolymarketClient::new()?.with_market_limit(limit);
    let sync_result = client.fetch_active_markets()?;
    let snapshot = sync_result.clone().into_snapshot();

    if let Some(path) = out {
        snapshot.write_path(path)?;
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

fn decide(
    path: &Path,
    market_id: Option<&str>,
    execution_buffer: f64,
    min_edge: f64,
) -> Result<()> {
    let markets = load_markets(path)?;
    let classifier = MarketClassifier::default();
    let predictors = PredictorRegistry::default();
    let strategy = StrategyEngine::new(StrategyConfig {
        execution_buffer,
        minimum_edge_threshold: min_edge,
    });

    let selected = if let Some(market_id) = market_id {
        markets
            .into_iter()
            .filter(|market| market.market_id == market_id)
            .collect::<Vec<_>>()
    } else {
        markets
    };

    if selected.is_empty() {
        bail!("no markets matched the supplied filter");
    }

    for market in selected {
        let category = classifier.classify(&market);
        let market = market.with_category(category);
        let rules = RuleParser::parse(&market);
        let prediction = predictors.predict(category, &market, &rules);
        let decision = strategy.evaluate(&market, &prediction);

        println!("{} [{}]", market.market_id, category);
        println!("  title: {}", market.title);
        println!("  predictor: {}", prediction.model_name);
        println!(
            "  p_yes {:.3} p_no {:.3} confidence {:.2}",
            prediction.p_yes, prediction.p_no, prediction.confidence
        );
        println!(
            "  yes_edge {:.3} no_edge {:.3} action {}",
            decision.yes_edge, decision.no_edge, decision.action
        );
        println!("  rules: {}", rules.settlement_summary);
        println!("  rationale: {}", prediction.rationale);
        println!();
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn simulate(
    path: &Path,
    bankroll: f64,
    max_position: f64,
    max_category_exposure: f64,
    max_open_positions: usize,
    min_liquidity: f64,
    min_edge: f64,
    execution_buffer: f64,
) -> Result<()> {
    let markets = load_markets(path)?;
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
        },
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
