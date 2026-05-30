use crate::{
    schema::{Market, MarketCategory, MarketOutcome, QuoteQuality},
    signals::{ExternalSignal, SignalDirection, SignalSnapshot},
    snapshots::MarketSnapshot,
};
use anyhow::{Context, Result};
use chrono::{DateTime, TimeZone, Utc};
use serde_json::json;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct DemoDatasetSummary {
    pub root: PathBuf,
    pub snapshots_dir: PathBuf,
    pub signals_dir: PathBuf,
    pub active_snapshot: PathBuf,
    pub combined_signals: PathBuf,
    pub snapshot_count: usize,
    pub market_count: usize,
    pub signal_count: usize,
}

#[derive(Debug, Clone, Copy)]
struct DemoQuote {
    yes_bid: f64,
    yes_ask: f64,
    no_bid: f64,
    no_ask: f64,
}

#[derive(Debug, Clone, Copy)]
struct DemoMarketSpec {
    market_id: &'static str,
    title: &'static str,
    description: &'static str,
    category: MarketCategory,
    resolution_source: &'static str,
    rules_text: &'static str,
    tags: &'static [&'static str],
    liquidity: f64,
    volume: f64,
    outcome: MarketOutcome,
    quotes: [DemoQuote; 4],
}

pub fn write_demo_dataset(root: &Path) -> Result<DemoDatasetSummary> {
    let snapshots_dir = root.join("snapshots");
    let signals_dir = root.join("signals");
    std::fs::create_dir_all(&snapshots_dir)
        .with_context(|| format!("failed to create {}", snapshots_dir.display()))?;
    std::fs::create_dir_all(&signals_dir)
        .with_context(|| format!("failed to create {}", signals_dir.display()))?;

    let observed_times = [
        utc(2026, 5, 1, 12, 0, 0),
        utc(2026, 5, 2, 12, 0, 0),
        utc(2026, 5, 3, 12, 0, 0),
        utc(2026, 5, 4, 18, 0, 0),
    ];
    let end_time = utc(2026, 5, 4, 16, 0, 0);
    let specs = demo_market_specs();
    let snapshot_names = [
        "demo_20260501T120000Z.json",
        "demo_20260502T120000Z.json",
        "demo_20260503T120000Z.json",
        "demo_20260504T180000Z_resolved.json",
    ];

    for (index, observed_at) in observed_times.into_iter().enumerate() {
        let markets = specs
            .iter()
            .map(|spec| market_from_spec(spec, index, observed_at, end_time))
            .collect::<Vec<_>>();
        let snapshot = MarketSnapshot::new("satearn_capstone_demo", observed_at, markets);
        snapshot.write_path(&snapshots_dir.join(snapshot_names[index]))?;

        if index == 1 {
            snapshot.write_path(&snapshots_dir.join("latest_active.json"))?;
        }
    }

    let signal_snapshot = demo_signal_snapshot(utc(2026, 5, 2, 10, 30, 0));
    let combined_signals = signals_dir.join("combined_latest.json");
    signal_snapshot.write_path(&combined_signals)?;
    signal_snapshot.write_path(&signals_dir.join("latest.json"))?;

    write_demo_readme(root)?;

    Ok(DemoDatasetSummary {
        root: root.to_path_buf(),
        snapshots_dir,
        signals_dir,
        active_snapshot: root.join("snapshots").join("latest_active.json"),
        combined_signals,
        snapshot_count: 4,
        market_count: specs.len(),
        signal_count: signal_snapshot.signal_count,
    })
}

fn market_from_spec(
    spec: &DemoMarketSpec,
    quote_index: usize,
    observed_at: DateTime<Utc>,
    end_time: DateTime<Utc>,
) -> Market {
    let quote = spec.quotes[quote_index];
    Market {
        market_id: spec.market_id.to_string(),
        title: spec.title.to_string(),
        description: spec.description.to_string(),
        category: Some(spec.category),
        end_time,
        resolution_source: Some(spec.resolution_source.to_string()),
        rules_text: Some(spec.rules_text.to_string()),
        settlement_notes: Some(
            "Synthetic capstone demo market with deterministic resolution.".to_string(),
        ),
        yes_bid: quote.yes_bid,
        yes_ask: quote.yes_ask,
        no_bid: quote.no_bid,
        no_ask: quote.no_ask,
        liquidity: spec.liquidity,
        volume: spec.volume,
        tags: spec.tags.iter().map(|tag| tag.to_string()).collect(),
        observed_at: Some(observed_at),
        resolved_outcome: (quote_index == 3).then_some(spec.outcome),
        quote: Some(QuoteQuality {
            source: "capstone_demo_book".to_string(),
            has_valid_book: true,
            yes_spread: Some(quote.yes_ask - quote.yes_bid),
            no_spread: Some(quote.no_ask - quote.no_bid),
            combined_ask: Some(quote.yes_ask + quote.no_ask),
            combined_bid: Some(quote.yes_bid + quote.no_bid),
            warning: None,
        }),
    }
}

fn demo_signal_snapshot(fetched_at: DateTime<Utc>) -> SignalSnapshot {
    SignalSnapshot::new(
        "combined_external_signals",
        fetched_at,
        vec![
            signal(
                MarketCategory::Crypto,
                "bitcoin",
                "Bitcoin spot momentum supports upside",
                SignalDirection::SupportsYes,
                0.024,
                0.74,
                &["btc", "bitcoin", "coinbase"],
                json!({ "usd_24h_change_percent": 6.4 }),
                fetched_at,
            ),
            signal(
                MarketCategory::Crypto,
                "solana etf",
                "ETF filing desk notes delayed approval window",
                SignalDirection::SupportsNo,
                0.021,
                0.68,
                &["solana", "etf", "sec"],
                json!({ "source_type": "news_verification" }),
                fetched_at,
            ),
            signal(
                MarketCategory::Politics,
                "coalition budget",
                "Official whip count indicates budget passage",
                SignalDirection::SupportsYes,
                0.026,
                0.70,
                &["budget", "parliament", "coalition"],
                json!({ "confirmed_votes": 64 }),
                fetched_at,
            ),
            signal(
                MarketCategory::Politics,
                "alexandria ocasio cortez",
                "Polling average remains below nomination threshold",
                SignalDirection::SupportsNo,
                0.022,
                0.66,
                &["aoc", "alexandria", "ocasio", "cortez", "nomination"],
                json!({ "average_percent": 8.5 }),
                fetched_at,
            ),
            signal(
                MarketCategory::Sports,
                "team alpha",
                "Sportsbook consensus favors Team Alpha",
                SignalDirection::Neutral,
                0.0,
                0.78,
                &["team alpha", "championship", "final"],
                json!({ "consensus_yes_probability": 0.74 }),
                fetched_at,
            ),
            signal(
                MarketCategory::Sports,
                "team delta",
                "Sportsbook consensus fades Team Delta",
                SignalDirection::Neutral,
                0.0,
                0.78,
                &["team delta", "series", "playoff"],
                json!({ "consensus_yes_probability": 0.24 }),
                fetched_at,
            ),
            signal(
                MarketCategory::Macro,
                "cpi",
                "Inflation nowcast below threshold",
                SignalDirection::SupportsYes,
                0.018,
                0.72,
                &["cpi", "inflation", "below"],
                json!({ "yoy_percent": 2.6 }),
                fetched_at,
            ),
            signal(
                MarketCategory::Macro,
                "federal reserve",
                "FOMC preview lowers cut probability",
                SignalDirection::SupportsNo,
                0.018,
                0.70,
                &["federal reserve", "fed", "rates"],
                json!({ "source_type": "macro_calendar" }),
                fetched_at,
            ),
            signal(
                MarketCategory::Misc,
                "merger",
                "Court docket indicates merger approval",
                SignalDirection::SupportsYes,
                0.023,
                0.62,
                &["court", "merger", "approval"],
                json!({ "source_type": "court_docket" }),
                fetched_at,
            ),
            signal(
                MarketCategory::Misc,
                "hurricane",
                "Forecast guidance lowers landfall risk",
                SignalDirection::SupportsNo,
                0.017,
                0.58,
                &["hurricane", "florida", "landfall"],
                json!({ "source_type": "weather_model" }),
                fetched_at,
            ),
        ],
    )
}

#[allow(clippy::too_many_arguments)]
fn signal(
    category: MarketCategory,
    key: &str,
    label: &str,
    direction: SignalDirection,
    probability_delta: f64,
    confidence: f64,
    keywords: &[&str],
    metadata: serde_json::Value,
    observed_at: DateTime<Utc>,
) -> ExternalSignal {
    ExternalSignal {
        source: "capstone_demo".to_string(),
        category,
        key: key.to_string(),
        label: label.to_string(),
        observed_at,
        value: None,
        unit: None,
        direction,
        probability_delta,
        confidence,
        keywords: keywords.iter().map(|keyword| keyword.to_string()).collect(),
        metadata,
    }
}

fn demo_market_specs() -> Vec<DemoMarketSpec> {
    vec![
        yes_market(
            "demo-crypto-btc",
            "Will Bitcoin close above $100,000 in the demo window?",
            "Synthetic BTC threshold market for the capstone demo.",
            MarketCategory::Crypto,
            "Coinbase BTC/USD close",
            "This market resolves YES if the official Coinbase BTC/USD close is above 100,000.",
            &["crypto", "bitcoin", "official"],
            140_000.0,
            620_000.0,
        ),
        no_market(
            "demo-crypto-sol-etf",
            "Will the SEC approve a spot Solana ETF in the demo window?",
            "Synthetic ETF approval market for the capstone demo.",
            MarketCategory::Crypto,
            "SEC approval notice",
            "This market resolves YES if the SEC posts an official spot Solana ETF approval notice.",
            &["crypto", "solana", "etf", "sec"],
            96_000.0,
            410_000.0,
        ),
        yes_market(
            "demo-politics-budget",
            "Will parliament pass the coalition budget before the deadline?",
            "Synthetic parliamentary vote market.",
            MarketCategory::Politics,
            "Official parliamentary vote tally",
            "This market resolves YES if parliament officially passes the coalition budget.",
            &["politics", "budget", "parliament"],
            82_000.0,
            260_000.0,
        ),
        no_market(
            "demo-politics-nomination",
            "Will Alexandria Ocasio-Cortez win the demo presidential nomination?",
            "Synthetic nomination market.",
            MarketCategory::Politics,
            "Official party convention results",
            "This market resolves YES if Alexandria Ocasio-Cortez is certified as nominee.",
            &["politics", "nomination", "election"],
            110_000.0,
            530_000.0,
        ),
        yes_market(
            "demo-sports-alpha",
            "Will Team Alpha win the demo championship final?",
            "Synthetic sports final market.",
            MarketCategory::Sports,
            "Official league final result",
            "This market resolves YES if Team Alpha is declared the official championship winner.",
            &["sports", "team alpha", "final", "championship"],
            120_000.0,
            570_000.0,
        ),
        no_market(
            "demo-sports-delta",
            "Will Team Delta win the demo playoff series?",
            "Synthetic playoff series market.",
            MarketCategory::Sports,
            "Official league series result",
            "This market resolves YES if Team Delta wins the official playoff series.",
            &["sports", "team delta", "series", "playoff"],
            115_000.0,
            455_000.0,
        ),
        yes_market(
            "demo-macro-cpi",
            "Will demo CPI YoY be below 2.8%?",
            "Synthetic inflation release market.",
            MarketCategory::Macro,
            "Official BLS CPI release",
            "This market resolves YES if the official CPI year-over-year reading is below 2.8%.",
            &["macro", "cpi", "inflation"],
            132_000.0,
            590_000.0,
        ),
        no_market(
            "demo-macro-fed",
            "Will the Federal Reserve cut rates in the demo meeting?",
            "Synthetic FOMC decision market.",
            MarketCategory::Macro,
            "Official FOMC statement",
            "This market resolves YES if the target range is lower after the FOMC statement.",
            &["macro", "fed", "rates"],
            151_000.0,
            680_000.0,
        ),
        yes_market(
            "demo-misc-merger",
            "Will a federal court approve the demo merger?",
            "Synthetic legal event market.",
            MarketCategory::Misc,
            "Federal court docket",
            "This market resolves YES if the federal court docket shows final merger approval.",
            &["misc", "court", "merger"],
            72_000.0,
            210_000.0,
        ),
        no_market(
            "demo-misc-hurricane",
            "Will a hurricane make demo landfall in Florida?",
            "Synthetic weather event market.",
            MarketCategory::Misc,
            "National Hurricane Center advisory",
            "This market resolves YES if the National Hurricane Center confirms hurricane landfall.",
            &["misc", "hurricane", "florida"],
            67_000.0,
            180_000.0,
        ),
        balanced_market(
            "demo-risk-balanced",
            "Will the demo tech IPO price above its range?",
            MarketCategory::Misc,
            MarketOutcome::No,
            &["misc", "ipo", "business"],
        ),
        longshot_market(
            "demo-risk-longshot",
            "Will the demo underdog win every remaining game?",
            MarketCategory::Sports,
            MarketOutcome::No,
            &["sports", "underdog", "season"],
        ),
    ]
}

fn yes_market(
    market_id: &'static str,
    title: &'static str,
    description: &'static str,
    category: MarketCategory,
    resolution_source: &'static str,
    rules_text: &'static str,
    tags: &'static [&'static str],
    liquidity: f64,
    volume: f64,
) -> DemoMarketSpec {
    DemoMarketSpec {
        market_id,
        title,
        description,
        category,
        resolution_source,
        rules_text,
        tags,
        liquidity,
        volume,
        outcome: MarketOutcome::Yes,
        quotes: [
            DemoQuote {
                yes_bid: 0.55,
                yes_ask: 0.57,
                no_bid: 0.20,
                no_ask: 0.22,
            },
            DemoQuote {
                yes_bid: 0.62,
                yes_ask: 0.64,
                no_bid: 0.14,
                no_ask: 0.16,
            },
            DemoQuote {
                yes_bid: 0.78,
                yes_ask: 0.80,
                no_bid: 0.08,
                no_ask: 0.10,
            },
            DemoQuote {
                yes_bid: 0.99,
                yes_ask: 1.00,
                no_bid: 0.00,
                no_ask: 0.01,
            },
        ],
    }
}

fn no_market(
    market_id: &'static str,
    title: &'static str,
    description: &'static str,
    category: MarketCategory,
    resolution_source: &'static str,
    rules_text: &'static str,
    tags: &'static [&'static str],
    liquidity: f64,
    volume: f64,
) -> DemoMarketSpec {
    DemoMarketSpec {
        market_id,
        title,
        description,
        category,
        resolution_source,
        rules_text,
        tags,
        liquidity,
        volume,
        outcome: MarketOutcome::No,
        quotes: [
            DemoQuote {
                yes_bid: 0.20,
                yes_ask: 0.22,
                no_bid: 0.55,
                no_ask: 0.57,
            },
            DemoQuote {
                yes_bid: 0.14,
                yes_ask: 0.16,
                no_bid: 0.62,
                no_ask: 0.64,
            },
            DemoQuote {
                yes_bid: 0.08,
                yes_ask: 0.10,
                no_bid: 0.78,
                no_ask: 0.80,
            },
            DemoQuote {
                yes_bid: 0.00,
                yes_ask: 0.01,
                no_bid: 0.99,
                no_ask: 1.00,
            },
        ],
    }
}

fn balanced_market(
    market_id: &'static str,
    title: &'static str,
    category: MarketCategory,
    outcome: MarketOutcome,
    tags: &'static [&'static str],
) -> DemoMarketSpec {
    DemoMarketSpec {
        market_id,
        title,
        description: "Synthetic balanced market included to show NO_TRADE behavior.",
        category,
        resolution_source: "Official demo source",
        rules_text: "This market resolves according to the official synthetic demo source.",
        tags,
        liquidity: 58_000.0,
        volume: 122_000.0,
        outcome,
        quotes: [
            DemoQuote {
                yes_bid: 0.47,
                yes_ask: 0.50,
                no_bid: 0.49,
                no_ask: 0.52,
            },
            DemoQuote {
                yes_bid: 0.45,
                yes_ask: 0.48,
                no_bid: 0.51,
                no_ask: 0.54,
            },
            DemoQuote {
                yes_bid: 0.40,
                yes_ask: 0.43,
                no_bid: 0.57,
                no_ask: 0.60,
            },
            DemoQuote {
                yes_bid: 0.00,
                yes_ask: 0.01,
                no_bid: 0.99,
                no_ask: 1.00,
            },
        ],
    }
}

fn longshot_market(
    market_id: &'static str,
    title: &'static str,
    category: MarketCategory,
    outcome: MarketOutcome,
    tags: &'static [&'static str],
) -> DemoMarketSpec {
    DemoMarketSpec {
        market_id,
        title,
        description: "Synthetic longshot market included to show risk rejection.",
        category,
        resolution_source: "Official demo source",
        rules_text: "This market resolves according to the official synthetic demo source.",
        tags,
        liquidity: 85_000.0,
        volume: 320_000.0,
        outcome,
        quotes: [
            DemoQuote {
                yes_bid: 0.01,
                yes_ask: 0.02,
                no_bid: 0.94,
                no_ask: 0.96,
            },
            DemoQuote {
                yes_bid: 0.02,
                yes_ask: 0.03,
                no_bid: 0.93,
                no_ask: 0.95,
            },
            DemoQuote {
                yes_bid: 0.01,
                yes_ask: 0.02,
                no_bid: 0.96,
                no_ask: 0.98,
            },
            DemoQuote {
                yes_bid: 0.00,
                yes_ask: 0.01,
                no_bid: 0.99,
                no_ask: 1.00,
            },
        ],
    }
}

fn write_demo_readme(root: &Path) -> Result<()> {
    let contents = r#"# Satearn Capstone Demo Data

This folder is generated by `cargo run -- demo-data`.

It contains synthetic Polymarket-style snapshots and external signals designed to demonstrate:

- market normalization
- category classification
- rule parsing
- signal matching
- prediction and calibration
- strategy decisions
- risk approvals and rejections
- paper backtesting
- resolved outcomes and evaluation metrics

The data is deterministic and offline. It is not real market data and should not be used for live trading.
"#;

    std::fs::write(root.join("README.md"), contents)
        .with_context(|| format!("failed to write {}", root.join("README.md").display()))
}

fn utc(year: i32, month: u32, day: u32, hour: u32, minute: u32, second: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(year, month, day, hour, minute, second)
        .single()
        .expect("valid demo timestamp")
}

#[cfg(test)]
mod tests {
    use super::write_demo_dataset;
    use std::{path::PathBuf, time::SystemTime};

    #[test]
    fn writes_demo_dataset() {
        let unique = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = PathBuf::from(std::env::temp_dir()).join(format!("satearn_demo_{unique}"));

        let summary = write_demo_dataset(&root).unwrap();

        assert_eq!(summary.snapshot_count, 4);
        assert!(summary.active_snapshot.exists());
        assert!(summary.combined_signals.exists());
        assert!(summary.market_count >= 10);
        assert!(summary.signal_count >= 8);

        std::fs::remove_dir_all(root).unwrap();
    }
}
