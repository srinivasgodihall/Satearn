use chrono::{Duration, TimeZone, Utc};
use satearn::{
    classify::MarketClassifier,
    ingestion::MarketLoader,
    paper::{PaperTrader, SimulationConfig},
    portfolio::RiskLimits,
    predictors::Prediction,
    schema::{Market, MarketCategory, MarketOutcome},
    strategy::{StrategyConfig, StrategyEngine, TradeAction},
};

fn sample_market(title: &str) -> Market {
    Market {
        market_id: "sample-market".to_string(),
        title: title.to_string(),
        description: "Sample market".to_string(),
        category: None,
        end_time: Utc
            .with_ymd_and_hms(2026, 1, 10, 12, 0, 0)
            .single()
            .unwrap(),
        resolution_source: Some("Official source".to_string()),
        rules_text: Some("This market resolves according to the official source.".to_string()),
        settlement_notes: None,
        yes_bid: 0.55,
        yes_ask: 0.58,
        no_bid: 0.39,
        no_ask: 0.42,
        liquidity: 50_000.0,
        volume: 100_000.0,
        tags: vec![],
        observed_at: Some(Utc.with_ymd_and_hms(2026, 1, 1, 12, 0, 0).single().unwrap()),
        resolved_outcome: None,
    }
}

#[test]
fn classifier_detects_crypto_market() {
    let classifier = MarketClassifier::default();
    let market = sample_market("Will Bitcoin close above $100,000 next month?");
    assert_eq!(classifier.classify(&market), MarketCategory::Crypto);
}

#[test]
fn strategy_returns_buy_yes_when_edge_clears_threshold() {
    let market = Market {
        yes_ask: 0.60,
        no_ask: 0.42,
        ..sample_market("Will parliament pass the budget?")
    };
    let prediction = Prediction::new("test", 0.68, 0.8, "test");
    let engine = StrategyEngine::new(StrategyConfig {
        execution_buffer: 0.01,
        minimum_edge_threshold: 0.03,
    });

    let decision = engine.evaluate(&market, &prediction);
    assert_eq!(decision.action, TradeAction::BuyYes);
}

#[test]
fn paper_trader_opens_and_resolves_profitable_trade() {
    let observed_at = Utc.with_ymd_and_hms(2026, 1, 20, 9, 0, 0).single().unwrap();
    let market = Market {
        market_id: "mkt-politics-test".to_string(),
        title: "Will parliament pass the coalition budget before the deadline?".to_string(),
        description: "Binary market on a coalition budget vote.".to_string(),
        category: None,
        end_time: observed_at + Duration::days(10),
        resolution_source: Some("Official parliamentary vote tally".to_string()),
        rules_text: Some(
            "This market resolves to YES if parliament officially passes the budget.".to_string(),
        ),
        settlement_notes: Some("Only the official vote tally counts.".to_string()),
        yes_bid: 0.63,
        yes_ask: 0.66,
        no_bid: 0.33,
        no_ask: 0.36,
        liquidity: 90_000.0,
        volume: 200_000.0,
        tags: vec![
            "politics".to_string(),
            "parliament".to_string(),
            "budget".to_string(),
        ],
        observed_at: Some(observed_at),
        resolved_outcome: Some(MarketOutcome::Yes),
    };

    let trader = PaperTrader::new(SimulationConfig {
        starting_bankroll: 1_000.0,
        strategy: StrategyConfig {
            execution_buffer: 0.01,
            minimum_edge_threshold: 0.01,
        },
        risk: RiskLimits {
            max_position_per_market: 100.0,
            max_exposure_per_category: 200.0,
            max_total_open_positions: 5,
            min_market_liquidity: 1_000.0,
            min_edge_threshold: 0.01,
        },
    });

    let report = trader.simulate(&[market]).unwrap();
    assert_eq!(report.trades_opened, 1);
    assert_eq!(report.trades_closed, 1);
    assert!(report.realized_pnl > 0.0);
    assert!(report.final_cash > 1_000.0);
}

#[test]
fn loader_accepts_snapshot_envelope_json() {
    let fixture = include_str!("fixtures/market_snapshot.json");
    let markets = MarketLoader::load_json_reader(fixture.as_bytes()).unwrap();

    assert_eq!(markets.len(), 1);
    assert_eq!(markets[0].market_id, "snapshot-macro-001");
    assert_eq!(markets[0].category, Some(MarketCategory::Macro));
}
