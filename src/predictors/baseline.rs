use crate::{
    calibration::{CalibrationProfile, ProbabilityCalibrator},
    features::{CategoryFeatures, FeatureBuilder},
    predictors::{Prediction, Predictor, PredictorRegistry},
    rules::ParsedRuleMetadata,
    schema::{Market, MarketCategory},
    signals::SignalBook,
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
            name: "crypto_calibrated_v2",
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
            name: "politics_calibrated_v2",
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
            name: "sports_calibrated_v2",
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
            name: "macro_calibrated_v2",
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
            name: "misc_calibrated_v2",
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
        heuristic_predict(self, market, rules, None)
    }

    fn predict_with_signals(
        &self,
        market: &Market,
        rules: &ParsedRuleMetadata,
        signals: Option<&SignalBook>,
    ) -> Prediction {
        heuristic_predict(self, market, rules, signals)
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
    signals: Option<&SignalBook>,
) -> Prediction {
    let features = FeatureBuilder::build(market, rules);
    let mut prob = features.implied_yes;
    let text = normalize_text(&market.text_blob());
    let tokens = tokenize(&text);
    let horizon_days = features.horizon_days;
    let combined_spread =
        features.yes_spread.unwrap_or_default() + features.no_spread.unwrap_or_default();
    let mut confidence = predictor.profile.confidence_floor;
    let mut rationale = vec![format!("base {:.3} from normalized midpoint odds", prob)];

    if features.liquidity < 25_000.0 {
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
        && features.liquidity >= 35_000.0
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

    let (feature_delta, feature_confidence, feature_note) = category_feature_adjustment(&features);
    if feature_delta.abs() > 0.0 {
        prob = (prob + feature_delta).clamp(0.01, 0.99);
        confidence += feature_confidence;
        rationale.push(feature_note);
    }

    if let Some(signals) = signals {
        let signal_impact = signals.impact_for_market(market);
        if signal_impact.matched_signals > 0 {
            prob = (prob + signal_impact.probability_delta).clamp(0.01, 0.99);
            confidence += signal_impact.confidence_delta;
            rationale.push(format!(
                "external signals matched {} source observation(s) for net p_yes adjustment {:+.3}",
                signal_impact.matched_signals, signal_impact.probability_delta
            ));
            rationale.extend(signal_impact.notes);
        }
    }

    let calibration =
        ProbabilityCalibrator::new(CalibrationProfile::for_category(predictor.category));
    let calibrated = calibration.calibrate_yes(prob, &features);
    prob = calibrated.probability;
    confidence += calibrated.confidence_delta;
    rationale.extend(calibrated.notes);

    confidence = confidence.clamp(0.15, 0.95);

    Prediction::new(
        predictor.name(),
        prob,
        confidence,
        format!("{}: {}", predictor.name(), rationale.join("; ")),
    )
}

fn category_feature_adjustment(features: &crate::features::MarketFeatures) -> (f64, f64, String) {
    match &features.category_features {
        CategoryFeatures::Crypto(crypto) => {
            if crypto.mentions_price_target {
                (
                    -0.015,
                    -0.02,
                    "crypto price-target feature penalizes noisy threshold market".to_string(),
                )
            } else if crypto.mentions_etf_or_sec || crypto.mentions_airdrop_or_launch {
                (
                    0.010,
                    0.01,
                    "crypto catalyst feature adds modest conviction".to_string(),
                )
            } else {
                (0.0, 0.0, String::new())
            }
        }
        CategoryFeatures::Politics(politics) => {
            if politics.mentions_polling {
                (
                    -0.010,
                    -0.02,
                    "politics polling feature reduces conviction".to_string(),
                )
            } else if politics.mentions_certification || politics.mentions_election {
                (
                    0.008,
                    0.01,
                    "politics official-election feature adds modest conviction".to_string(),
                )
            } else {
                (0.0, 0.0, String::new())
            }
        }
        CategoryFeatures::Sports(sports) => {
            if sports.mentions_season_or_series {
                (
                    -0.010,
                    -0.01,
                    "sports season/series feature reduces long-horizon conviction".to_string(),
                )
            } else if sports.mentions_final_or_championship || sports.mentions_team_win {
                (
                    0.006,
                    0.01,
                    "sports decisive-event feature adds modest conviction".to_string(),
                )
            } else {
                (0.0, 0.0, String::new())
            }
        }
        CategoryFeatures::Macro(macro_features) => {
            if macro_features.mentions_forecast_or_consensus {
                (
                    -0.010,
                    -0.01,
                    "macro forecast feature reduces conviction".to_string(),
                )
            } else if macro_features.mentions_inflation_or_cpi
                || macro_features.mentions_rates_or_fed
            {
                (
                    0.006,
                    0.01,
                    "macro official-release feature adds modest conviction".to_string(),
                )
            } else {
                (0.0, 0.0, String::new())
            }
        }
        CategoryFeatures::Misc(misc) => {
            if misc.mentions_rumor_language {
                (
                    -0.015,
                    -0.02,
                    "misc rumor-language feature reduces conviction".to_string(),
                )
            } else if misc.mentions_court_or_legal || misc.mentions_official_announcement {
                (
                    0.006,
                    0.01,
                    "misc objective-resolution feature adds modest conviction".to_string(),
                )
            } else {
                (0.0, 0.0, String::new())
            }
        }
    }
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
