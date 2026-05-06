use chrono::{Duration, TimeZone, Utc};
use satearn::{
    classify::MarketClassifier,
    ingestion::MarketLoader,
    paper::{PaperTrader, SimulationConfig},
    portfolio::{Portfolio, RiskEngine, RiskLimits},
    predictors::{Prediction, PredictorRegistry},
    rules::RuleParser,
    schema::{Market, MarketCategory, MarketOutcome, QuoteQuality},
    signals::{ExternalSignal, SignalBook, SignalDirection},
    strategy::{StrategyConfig, StrategyEngine, TradeAction},
};
use serde_json::json;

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
        quote: None,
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
        yes_bid: 0.58,
        yes_ask: 0.60,
        no_bid: 0.40,
        no_ask: 0.42,
        liquidity: 90_000.0,
        volume: 200_000.0,
        tags: vec![
            "politics".to_string(),
            "parliament".to_string(),
            "budget".to_string(),
        ],
        observed_at: Some(observed_at),
        resolved_outcome: Some(MarketOutcome::Yes),
        quote: None,
    };

    let trader = PaperTrader::new(SimulationConfig {
        starting_bankroll: 1_000.0,
        strategy: StrategyConfig {
            execution_buffer: 0.0,
            // Force an entry so this test exercises paper fill/resolve mechanics,
            // not the calibrated predictor's trade selectivity.
            minimum_edge_threshold: -0.05,
        },
        risk: RiskLimits {
            max_position_per_market: 100.0,
            max_exposure_per_category: 200.0,
            max_total_open_positions: 5,
            min_market_liquidity: 1_000.0,
            min_edge_threshold: -0.05,
            require_valid_quote: true,
            max_side_spread: Some(0.25),
            ..RiskLimits::default()
        },
        signal_book: None,
    });

    let report = trader.simulate(&[market]).unwrap();
    assert_eq!(report.trades_opened, 1);
    assert_eq!(report.trades_closed, 1);
    assert!(report.realized_pnl > 0.0);
    assert!(report.final_cash > 1_000.0);
}

#[test]
fn risk_rejects_invalid_quote_when_required() {
    let market = Market {
        yes_bid: 0.01,
        yes_ask: 0.99,
        no_bid: 0.01,
        no_ask: 0.99,
        quote: Some(QuoteQuality {
            source: "clob_book".to_string(),
            has_valid_book: false,
            yes_spread: Some(0.98),
            no_spread: Some(0.98),
            combined_ask: Some(1.98),
            combined_bid: Some(0.02),
            warning: Some("combined ask is far above 1.00".to_string()),
        }),
        ..sample_market("Will this bad book be filtered?")
    };
    let prediction = Prediction::new("test", 0.99, 0.9, "test");
    let strategy = StrategyEngine::new(StrategyConfig {
        execution_buffer: 0.0,
        minimum_edge_threshold: 0.0,
    });
    let decision = strategy.evaluate(&market, &prediction);
    let risk = RiskEngine::new(RiskLimits {
        min_edge_threshold: 0.0,
        require_valid_quote: true,
        max_side_spread: Some(0.25),
        ..RiskLimits::default()
    });
    let portfolio = Portfolio::new(1_000.0);

    let rejection = risk.approve(&portfolio, &market, &decision).unwrap_err();
    assert!(rejection.contains("quote failed sanity checks"));
}

#[test]
fn risk_rejects_low_confidence_longshot() {
    let market = Market {
        yes_bid: 0.009,
        yes_ask: 0.010,
        no_bid: 0.980,
        no_ask: 0.990,
        liquidity: 100_000.0,
        ..sample_market("Will a longshot happen?")
    };
    let prediction = Prediction::new("test", 0.13, 0.40, "test");
    let strategy = StrategyEngine::new(StrategyConfig {
        execution_buffer: 0.0,
        minimum_edge_threshold: 0.03,
    });
    let decision = strategy.evaluate(&market, &prediction);
    let risk = RiskEngine::new(RiskLimits::default());
    let portfolio = Portfolio::new(1_000.0);

    let rejection = risk.approve(&portfolio, &market, &decision).unwrap_err();
    assert!(rejection.contains("longshot confidence"));
}

#[test]
fn loader_accepts_snapshot_envelope_json() {
    let fixture = include_str!("fixtures/market_snapshot.json");
    let markets = MarketLoader::load_json_reader(fixture.as_bytes()).unwrap();

    assert_eq!(markets.len(), 1);
    assert_eq!(markets[0].market_id, "snapshot-macro-001");
    assert_eq!(markets[0].category, Some(MarketCategory::Macro));
}

#[test]
fn predictor_uses_external_signal_book_when_supplied() {
    let market = sample_market("Will Bitcoin close above $100,000 next month?")
        .with_category(MarketCategory::Crypto);
    let rules = RuleParser::parse(&market);
    let baseline = PredictorRegistry::default().predict(MarketCategory::Crypto, &market, &rules);
    let signal_book = SignalBook::new(vec![ExternalSignal {
        source: "coingecko".to_string(),
        category: MarketCategory::Crypto,
        key: "bitcoin".to_string(),
        label: "Bitcoin positive momentum".to_string(),
        observed_at: Utc.with_ymd_and_hms(2026, 1, 1, 10, 0, 0).single().unwrap(),
        value: Some(105_000.0),
        unit: Some("usd".to_string()),
        direction: SignalDirection::SupportsYes,
        probability_delta: 0.02,
        confidence: 0.9,
        keywords: vec!["btc".to_string()],
        metadata: json!({ "usd_24h_change_percent": 8.0 }),
    }]);
    let with_signals = PredictorRegistry::default()
        .with_signal_book(signal_book)
        .predict(MarketCategory::Crypto, &market, &rules);

    assert!(with_signals.p_yes > baseline.p_yes);
    assert!(with_signals.rationale.contains("external signals"));
}
