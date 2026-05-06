use crate::{features::MarketFeatures, schema::MarketCategory};

#[derive(Debug, Clone, Copy)]
pub struct CalibrationProfile {
    pub market_anchor_weight: f64,
    pub longshot_edge_cap: f64,
    pub wide_spread_shrink: f64,
    pub invalid_quote_shrink: f64,
}

impl CalibrationProfile {
    pub fn for_category(category: MarketCategory) -> Self {
        match category {
            MarketCategory::Crypto => Self {
                market_anchor_weight: 0.78,
                longshot_edge_cap: 0.035,
                wide_spread_shrink: 0.60,
                invalid_quote_shrink: 0.50,
            },
            MarketCategory::Politics => Self {
                market_anchor_weight: 0.80,
                longshot_edge_cap: 0.030,
                wide_spread_shrink: 0.62,
                invalid_quote_shrink: 0.50,
            },
            MarketCategory::Sports => Self {
                market_anchor_weight: 0.84,
                longshot_edge_cap: 0.020,
                wide_spread_shrink: 0.66,
                invalid_quote_shrink: 0.50,
            },
            MarketCategory::Macro => Self {
                market_anchor_weight: 0.82,
                longshot_edge_cap: 0.030,
                wide_spread_shrink: 0.64,
                invalid_quote_shrink: 0.50,
            },
            MarketCategory::Misc => Self {
                market_anchor_weight: 0.86,
                longshot_edge_cap: 0.020,
                wide_spread_shrink: 0.58,
                invalid_quote_shrink: 0.50,
            },
        }
    }
}

#[derive(Debug, Clone)]
pub struct CalibrationResult {
    pub probability: f64,
    pub confidence_delta: f64,
    pub notes: Vec<String>,
}

pub struct ProbabilityCalibrator {
    profile: CalibrationProfile,
}

impl ProbabilityCalibrator {
    pub fn new(profile: CalibrationProfile) -> Self {
        Self { profile }
    }

    pub fn calibrate_yes(
        &self,
        raw_probability: f64,
        features: &MarketFeatures,
    ) -> CalibrationResult {
        let mut probability = blend(
            raw_probability,
            features.implied_yes,
            self.profile.market_anchor_weight,
        );
        let mut confidence_delta = -0.02;
        let mut notes = vec![format!(
            "calibrated toward market-implied {:.3} with anchor weight {:.2}",
            features.implied_yes, self.profile.market_anchor_weight
        )];

        if features.yes_longshot {
            let cap = (features.yes_ask + self.profile.longshot_edge_cap).clamp(0.01, 0.99);
            if probability > cap {
                probability = cap;
                confidence_delta -= 0.08;
                notes.push(format!(
                    "YES longshot cap applied at ask {:.3} + {:.3}",
                    features.yes_ask, self.profile.longshot_edge_cap
                ));
            }
        }

        if features.no_longshot {
            let floor = (1.0 - features.no_ask - self.profile.longshot_edge_cap).clamp(0.01, 0.99);
            if probability < floor {
                probability = floor;
                confidence_delta -= 0.08;
                notes.push(format!(
                    "NO longshot cap applied at ask {:.3} + {:.3}",
                    features.no_ask, self.profile.longshot_edge_cap
                ));
            }
        }

        if features.max_side_spread.is_some_and(|spread| spread > 0.10) {
            probability = shrink_toward(
                probability,
                features.implied_yes,
                self.profile.wide_spread_shrink,
            );
            confidence_delta -= 0.06;
            notes.push("wide spread calibration shrank forecast toward market".to_string());
        }

        if !features.has_valid_quote {
            probability = shrink_toward(
                probability,
                features.implied_yes,
                self.profile.invalid_quote_shrink,
            );
            confidence_delta -= 0.10;
            notes.push("invalid quote calibration shrank forecast toward market".to_string());
        }

        if features.requires_manual_review {
            probability = shrink_toward(probability, features.implied_yes, 0.70);
            confidence_delta -= 0.06;
            notes.push("manual review calibration reduced conviction".to_string());
        }

        CalibrationResult {
            probability: probability.clamp(0.01, 0.99),
            confidence_delta,
            notes,
        }
    }
}

fn blend(raw: f64, anchor: f64, anchor_weight: f64) -> f64 {
    raw * (1.0 - anchor_weight) + anchor * anchor_weight
}

fn shrink_toward(value: f64, target: f64, factor: f64) -> f64 {
    target + (value - target) * factor
}

#[cfg(test)]
mod tests {
    use super::{CalibrationProfile, ProbabilityCalibrator};
    use crate::features::{CategoryFeatures, MarketFeatures, MiscFeatures};
    use crate::schema::MarketCategory;

    #[test]
    fn caps_yes_longshot_probability() {
        let features = MarketFeatures {
            category: MarketCategory::Misc,
            implied_yes: 0.01,
            implied_no: 0.99,
            yes_ask: 0.01,
            no_ask: 0.99,
            yes_spread: Some(0.001),
            no_spread: Some(0.001),
            max_side_spread: Some(0.001),
            combined_ask: Some(1.0),
            liquidity: 100_000.0,
            volume: 100_000.0,
            horizon_days: 30.0,
            has_official_source: false,
            requires_manual_review: false,
            has_valid_quote: true,
            yes_longshot: true,
            no_longshot: false,
            category_features: CategoryFeatures::Misc(MiscFeatures::default()),
        };
        let calibrator =
            ProbabilityCalibrator::new(CalibrationProfile::for_category(MarketCategory::Misc));
        let result = calibrator.calibrate_yes(0.30, &features);

        assert!(result.probability <= 0.031);
    }
}
