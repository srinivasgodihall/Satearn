use crate::{
    rules::ParsedRuleMetadata,
    schema::{Market, MarketCategory},
};

#[derive(Debug, Clone)]
pub struct MarketFeatures {
    pub category: MarketCategory,
    pub implied_yes: f64,
    pub implied_no: f64,
    pub yes_ask: f64,
    pub no_ask: f64,
    pub yes_spread: Option<f64>,
    pub no_spread: Option<f64>,
    pub max_side_spread: Option<f64>,
    pub combined_ask: Option<f64>,
    pub liquidity: f64,
    pub volume: f64,
    pub horizon_days: f64,
    pub has_official_source: bool,
    pub requires_manual_review: bool,
    pub has_valid_quote: bool,
    pub yes_longshot: bool,
    pub no_longshot: bool,
    pub category_features: CategoryFeatures,
}

#[derive(Debug, Clone)]
pub enum CategoryFeatures {
    Crypto(CryptoFeatures),
    Politics(PoliticsFeatures),
    Sports(SportsFeatures),
    Macro(MacroFeatures),
    Misc(MiscFeatures),
}

#[derive(Debug, Clone, Default)]
pub struct CryptoFeatures {
    pub mentions_price_target: bool,
    pub mentions_etf_or_sec: bool,
    pub mentions_airdrop_or_launch: bool,
}

#[derive(Debug, Clone, Default)]
pub struct PoliticsFeatures {
    pub mentions_election: bool,
    pub mentions_polling: bool,
    pub mentions_certification: bool,
}

#[derive(Debug, Clone, Default)]
pub struct SportsFeatures {
    pub mentions_final_or_championship: bool,
    pub mentions_season_or_series: bool,
    pub mentions_team_win: bool,
}

#[derive(Debug, Clone, Default)]
pub struct MacroFeatures {
    pub mentions_inflation_or_cpi: bool,
    pub mentions_rates_or_fed: bool,
    pub mentions_forecast_or_consensus: bool,
}

#[derive(Debug, Clone, Default)]
pub struct MiscFeatures {
    pub mentions_court_or_legal: bool,
    pub mentions_rumor_language: bool,
    pub mentions_official_announcement: bool,
}

pub struct FeatureBuilder;

impl FeatureBuilder {
    pub fn build(market: &Market, rules: &ParsedRuleMetadata) -> MarketFeatures {
        let category = market.effective_category();
        let text = normalize_text(&market.text_blob());
        let horizon_hours = (market.end_time - market.effective_observed_at())
            .num_hours()
            .max(0) as f64;
        let horizon_days = horizon_hours / 24.0;

        MarketFeatures {
            category,
            implied_yes: market.normalized_implied_yes(),
            implied_no: market.normalized_implied_no(),
            yes_ask: market.yes_ask,
            no_ask: market.no_ask,
            yes_spread: market.yes_spread(),
            no_spread: market.no_spread(),
            max_side_spread: market.max_side_spread(),
            combined_ask: market.combined_ask(),
            liquidity: market.liquidity,
            volume: market.volume,
            horizon_days,
            has_official_source: rules.has_official_source,
            requires_manual_review: rules.requires_manual_review,
            has_valid_quote: market.has_valid_quote(),
            yes_longshot: market.yes_ask <= 0.05,
            no_longshot: market.no_ask <= 0.05,
            category_features: category_features(category, &text),
        }
    }
}

fn category_features(category: MarketCategory, text: &str) -> CategoryFeatures {
    match category {
        MarketCategory::Crypto => CategoryFeatures::Crypto(CryptoFeatures {
            mentions_price_target: contains_any(text, &["above", "below", "price", "market cap"]),
            mentions_etf_or_sec: contains_any(text, &["etf", "sec", "approval"]),
            mentions_airdrop_or_launch: contains_any(text, &["airdrop", "launch", "token"]),
        }),
        MarketCategory::Politics => CategoryFeatures::Politics(PoliticsFeatures {
            mentions_election: contains_any(text, &["election", "nomination", "president"]),
            mentions_polling: contains_any(text, &["poll", "approval", "survey"]),
            mentions_certification: contains_any(text, &["certified", "official results"]),
        }),
        MarketCategory::Sports => CategoryFeatures::Sports(SportsFeatures {
            mentions_final_or_championship: contains_any(
                text,
                &["final", "championship", "cup", "playoff"],
            ),
            mentions_season_or_series: contains_any(text, &["season", "series"]),
            mentions_team_win: contains_any(text, &[" win ", "winner", "beat"]),
        }),
        MarketCategory::Macro => CategoryFeatures::Macro(MacroFeatures {
            mentions_inflation_or_cpi: contains_any(text, &["cpi", "inflation"]),
            mentions_rates_or_fed: contains_any(text, &["federal reserve", "fed", "rates"]),
            mentions_forecast_or_consensus: contains_any(
                text,
                &["forecast", "consensus", "estimate"],
            ),
        }),
        MarketCategory::Misc => CategoryFeatures::Misc(MiscFeatures {
            mentions_court_or_legal: contains_any(text, &["court", "judge", "lawsuit", "legal"]),
            mentions_rumor_language: contains_any(text, &["rumor", "reportedly", "sources say"]),
            mentions_official_announcement: contains_any(
                text,
                &["official announcement", "official"],
            ),
        }),
    }
}

fn contains_any(text: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| text.contains(needle))
}

fn normalize_text(text: &str) -> String {
    let mut normalized = String::with_capacity(text.len() + 2);
    normalized.push(' ');
    normalized.extend(text.to_ascii_lowercase().chars().map(|ch| {
        if ch.is_ascii_alphanumeric() || ch == '$' {
            ch
        } else {
            ' '
        }
    }));
    normalized.push(' ');
    normalized
}

#[cfg(test)]
mod tests {
    use super::{CategoryFeatures, FeatureBuilder};
    use crate::{
        rules::RuleParser,
        schema::{Market, MarketCategory},
    };
    use chrono::{TimeZone, Utc};

    #[test]
    fn extracts_crypto_price_features() {
        let market = Market {
            market_id: "feature-crypto".to_string(),
            title: "Will Bitcoin price be above $100k?".to_string(),
            description: "Official Coinbase BTC price target market".to_string(),
            category: Some(MarketCategory::Crypto),
            end_time: Utc.with_ymd_and_hms(2026, 6, 1, 12, 0, 0).single().unwrap(),
            resolution_source: Some("Coinbase".to_string()),
            rules_text: None,
            settlement_notes: None,
            yes_bid: 0.20,
            yes_ask: 0.22,
            no_bid: 0.78,
            no_ask: 0.80,
            liquidity: 50_000.0,
            volume: 100_000.0,
            tags: vec![],
            observed_at: Some(Utc.with_ymd_and_hms(2026, 5, 1, 12, 0, 0).single().unwrap()),
            resolved_outcome: None,
            quote: None,
        };
        let rules = RuleParser::parse(&market);
        let features = FeatureBuilder::build(&market, &rules);

        assert_eq!(features.category, MarketCategory::Crypto);
        assert!(matches!(
            features.category_features,
            CategoryFeatures::Crypto(ref crypto) if crypto.mentions_price_target
        ));
    }
}
