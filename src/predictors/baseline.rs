use crate::{
    predictors::{Prediction, Predictor, PredictorRegistry},
    rules::ParsedRuleMetadata,
    schema::{Market, MarketCategory},
};
use std::sync::Arc;

#[derive(Debug, Clone)]
struct HeuristicPredictor {
    category: MarketCategory,
    name: &'static str,
    profile: PredictorProfile,
}

#[derive(Debug, Clone, Copy)]
struct PredictorProfile {
    favorite_push: f64,
    decisive_push: f64,
    low_liquidity_shrink: f64,
    long_horizon_shrink: f64,
    noisy_shrink: f64,
    extreme_shrink: f64,
    long_horizon_days: f64,
    confidence_floor: f64,
    noisy_keywords: &'static [&'static str],
    decisive_keywords: &'static [&'static str],
}

impl HeuristicPredictor {
    fn crypto() -> Self {
        Self {
            category: MarketCategory::Crypto,
            name: "crypto_baseline",
            profile: PredictorProfile {
                favorite_push: 0.04,
                decisive_push: 0.03,
                low_liquidity_shrink: 0.72,
                long_horizon_shrink: 0.78,
                noisy_shrink: 0.78,
                extreme_shrink: 0.90,
                long_horizon_days: 45.0,
                confidence_floor: 0.48,
                noisy_keywords: &["above", "below", "target", "price"],
                decisive_keywords: &["approval", "launch", "halving", "sec", "etf"],
            },
        }
    }

    fn politics() -> Self {
        Self {
            category: MarketCategory::Politics,
            name: "politics_baseline",
            profile: PredictorProfile {
                favorite_push: 0.05,
                decisive_push: 0.03,
                low_liquidity_shrink: 0.76,
                long_horizon_shrink: 0.82,
                noisy_shrink: 0.82,
                extreme_shrink: 0.92,
                long_horizon_days: 60.0,
                confidence_floor: 0.50,
                noisy_keywords: &["poll", "approval", "debate", "primary"],
                decisive_keywords: &["parliament", "budget", "official results", "certified"],
            },
        }
    }

    fn sports() -> Self {
        Self {
            category: MarketCategory::Sports,
            name: "sports_baseline",
            profile: PredictorProfile {
                favorite_push: 0.05,
                decisive_push: 0.03,
                low_liquidity_shrink: 0.80,
                long_horizon_shrink: 0.88,
                noisy_shrink: 0.90,
                extreme_shrink: 0.94,
                long_horizon_days: 14.0,
                confidence_floor: 0.55,
                noisy_keywords: &["season", "series"],
                decisive_keywords: &["final", "championship", "cup", "playoff", "match"],
            },
        }
    }

    fn macro_events() -> Self {
        Self {
            category: MarketCategory::Macro,
            name: "macro_baseline",
            profile: PredictorProfile {
                favorite_push: 0.04,
                decisive_push: 0.03,
                low_liquidity_shrink: 0.78,
                long_horizon_shrink: 0.84,
                noisy_shrink: 0.84,
                extreme_shrink: 0.93,
                long_horizon_days: 30.0,
                confidence_floor: 0.52,
                noisy_keywords: &["forecast", "consensus", "estimate"],
                decisive_keywords: &[
                    "cpi",
                    "inflation",
                    "federal reserve",
                    "rate cut",
                    "rate hike",
                    "payrolls",
                    "gdp",
                ],
            },
        }
    }

    fn misc() -> Self {
        Self {
            category: MarketCategory::Misc,
            name: "misc_baseline",
            profile: PredictorProfile {
                favorite_push: 0.03,
                decisive_push: 0.02,
                low_liquidity_shrink: 0.72,
                long_horizon_shrink: 0.78,
                noisy_shrink: 0.76,
                extreme_shrink: 0.90,
                long_horizon_days: 21.0,
                confidence_floor: 0.42,
                noisy_keywords: &["rumor", "reportedly", "sources say"],
                decisive_keywords: &["court", "official announcement", "agency", "license"],
            },
        }
    }
}

impl Predictor for HeuristicPredictor {
    fn name(&self) -> &'static str {
        self.name
    }

    fn category(&self) -> MarketCategory {
        self.category
    }

    fn predict(&self, market: &Market, rules: &ParsedRuleMetadata) -> Prediction {
        heuristic_predict(self, market, rules)
    }
}

pub fn default_registry() -> PredictorRegistry {
    let fallback: Arc<dyn Predictor> = Arc::new(HeuristicPredictor::misc());
    let mut registry = PredictorRegistry::new(fallback);
    registry.register(HeuristicPredictor::crypto());
    registry.register(HeuristicPredictor::politics());
    registry.register(HeuristicPredictor::sports());
    registry.register(HeuristicPredictor::macro_events());
    registry.register(HeuristicPredictor::misc());
    registry
}

fn heuristic_predict(
    predictor: &HeuristicPredictor,
    market: &Market,
    rules: &ParsedRuleMetadata,
) -> Prediction {
    let mut prob = market.normalized_implied_yes();
    let text = normalize_text(&market.text_blob());
    let tokens = tokenize(&text);
    let horizon_hours = (market.end_time - market.effective_observed_at())
        .num_hours()
        .max(0) as f64;
    let horizon_days = horizon_hours / 24.0;
    let combined_spread =
        (market.yes_ask - market.yes_bid).abs() + (market.no_ask - market.no_bid).abs();
    let mut confidence = predictor.profile.confidence_floor;
    let mut rationale = vec![format!("base {:.3} from normalized midpoint odds", prob)];

    if market.liquidity < 25_000.0 {
        prob = shrink_toward_even(prob, predictor.profile.low_liquidity_shrink);
        confidence -= 0.05;
        rationale.push("low liquidity shrinks the forecast toward 50/50".to_string());
    } else {
        confidence += 0.10;
        rationale.push("liquidity is sufficient for a market-informed prior".to_string());
    }

    if horizon_days > predictor.profile.long_horizon_days {
        prob = shrink_toward_even(prob, predictor.profile.long_horizon_shrink);
        confidence -= 0.05;
        rationale.push(format!(
            "long horizon ({horizon_days:.0}d) reduces conviction"
        ));
    } else {
        confidence += 0.05;
        rationale.push("event horizon is short enough to trust the tape more".to_string());
    }

    if combined_spread > 0.08 {
        prob = shrink_toward_even(prob, 0.90);
        confidence -= 0.03;
        rationale.push("wide combined spread reduces confidence".to_string());
    } else {
        confidence += 0.04;
        rationale.push("combined spread is reasonably tight".to_string());
    }

    if rules.requires_manual_review {
        prob = shrink_toward_even(prob, 0.88);
        confidence -= 0.05;
        rationale.push("manual-review flags reduce conviction".to_string());
    }

    if rules.has_official_source
        && horizon_days <= predictor.profile.long_horizon_days
        && market.liquidity >= 35_000.0
    {
        if prob > 0.55 {
            prob = (prob + predictor.profile.favorite_push).clamp(0.02, 0.98);
            rationale.push(
                "official source and short horizon reinforce the market favorite".to_string(),
            );
        } else if prob < 0.45 {
            prob = (prob - predictor.profile.favorite_push).clamp(0.02, 0.98);
            rationale.push(
                "official source and short horizon reinforce the market favorite".to_string(),
            );
        }
        confidence += 0.08;
    }

    if contains_any(&text, &tokens, predictor.profile.noisy_keywords) {
        prob = shrink_toward_even(prob, predictor.profile.noisy_shrink);
        confidence -= 0.04;
        rationale.push("category-specific noisy wording shrinks the forecast".to_string());
    }

    if contains_any(&text, &tokens, predictor.profile.decisive_keywords) {
        if prob >= 0.5 {
            prob = (prob + predictor.profile.decisive_push).clamp(0.02, 0.98);
        } else {
            prob = (prob - predictor.profile.decisive_push).clamp(0.02, 0.98);
        }
        confidence += 0.04;
        rationale.push("decisive keywords reinforce the current lean".to_string());
    }

    if prob > 0.80 || prob < 0.20 {
        prob = shrink_toward_even(prob, predictor.profile.extreme_shrink);
        rationale.push("extreme probabilities are trimmed slightly".to_string());
    }

    if matches!(rules.source_type.as_deref(), Some("newswire")) {
        confidence += 0.02;
    }

    confidence = confidence.clamp(0.15, 0.95);

    Prediction::new(
        predictor.name(),
        prob,
        confidence,
        format!("{}: {}", predictor.name(), rationale.join("; ")),
    )
}

fn shrink_toward_even(probability: f64, factor: f64) -> f64 {
    0.5 + (probability - 0.5) * factor
}

fn contains_any(text: &str, tokens: &[&str], needles: &[&str]) -> bool {
    needles
        .iter()
        .any(|needle| matches_keyword(text, tokens, needle))
}

fn normalize_text(text: &str) -> String {
    text.to_ascii_lowercase()
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { ' ' })
        .collect()
}

fn tokenize(text: &str) -> Vec<&str> {
    text.split_whitespace().collect()
}

fn matches_keyword(text: &str, tokens: &[&str], keyword: &str) -> bool {
    if keyword.contains(' ') {
        text.contains(keyword)
    } else {
        tokens.iter().any(|token| *token == keyword)
    }
}
