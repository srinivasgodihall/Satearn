use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use std::{fmt, str::FromStr};
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MarketCategory {
    Crypto,
    Politics,
    Sports,
    Macro,
    Misc,
}

impl Default for MarketCategory {
    fn default() -> Self {
        Self::Misc
    }
}

impl fmt::Display for MarketCategory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self {
            Self::Crypto => "crypto",
            Self::Politics => "politics",
            Self::Sports => "sports",
            Self::Macro => "macro",
            Self::Misc => "misc",
        };
        write!(f, "{label}")
    }
}

#[derive(Debug, Error)]
#[error("unknown market category: {0}")]
pub struct ParseMarketCategoryError(String);

impl FromStr for MarketCategory {
    type Err = ParseMarketCategoryError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let normalized = value.trim().to_ascii_lowercase();
        match normalized.as_str() {
            "crypto" => Ok(Self::Crypto),
            "politics" | "political" => Ok(Self::Politics),
            "sports" | "sport" => Ok(Self::Sports),
            "macro" | "economics" | "macro_economics" | "macro / economics" => Ok(Self::Macro),
            "misc" | "news" | "news_misc" | "news / miscellaneous" | "miscellaneous" => {
                Ok(Self::Misc)
            }
            other => Err(ParseMarketCategoryError(other.to_string())),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MarketOutcome {
    Yes,
    No,
    Invalid,
}

impl fmt::Display for MarketOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self {
            Self::Yes => "yes",
            Self::No => "no",
            Self::Invalid => "invalid",
        };
        write!(f, "{label}")
    }
}

#[derive(Debug, Error)]
#[error("unknown market outcome: {0}")]
pub struct ParseMarketOutcomeError(String);

impl FromStr for MarketOutcome {
    type Err = ParseMarketOutcomeError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let normalized = value.trim().to_ascii_lowercase();
        match normalized.as_str() {
            "yes" => Ok(Self::Yes),
            "no" => Ok(Self::No),
            "invalid" => Ok(Self::Invalid),
            other => Err(ParseMarketOutcomeError(other.to_string())),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BinarySide {
    Yes,
    No,
}

impl BinarySide {
    pub fn wins(self, outcome: MarketOutcome) -> bool {
        matches!(
            (self, outcome),
            (BinarySide::Yes, MarketOutcome::Yes) | (BinarySide::No, MarketOutcome::No)
        )
    }
}

impl fmt::Display for BinarySide {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self {
            Self::Yes => "YES",
            Self::No => "NO",
        };
        write!(f, "{label}")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Market {
    pub market_id: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub category: Option<MarketCategory>,
    pub end_time: DateTime<Utc>,
    #[serde(default)]
    pub resolution_source: Option<String>,
    #[serde(default)]
    pub rules_text: Option<String>,
    #[serde(default)]
    pub settlement_notes: Option<String>,
    pub yes_bid: f64,
    pub yes_ask: f64,
    pub no_bid: f64,
    pub no_ask: f64,
    #[serde(default)]
    pub liquidity: f64,
    #[serde(default)]
    pub volume: f64,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub observed_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub resolved_outcome: Option<MarketOutcome>,
}

impl Market {
    pub fn effective_category(&self) -> MarketCategory {
        self.category.unwrap_or_default()
    }

    pub fn effective_observed_at(&self) -> DateTime<Utc> {
        self.observed_at
            .unwrap_or_else(|| self.end_time - Duration::hours(24))
    }

    pub fn yes_mid(&self) -> f64 {
        midpoint(self.yes_bid, self.yes_ask)
    }

    pub fn no_mid(&self) -> f64 {
        midpoint(self.no_bid, self.no_ask)
    }

    pub fn normalized_implied_yes(&self) -> f64 {
        let total = (self.yes_mid() + self.no_mid()).max(0.000_001);
        (self.yes_mid() / total).clamp(0.01, 0.99)
    }

    pub fn normalized_implied_no(&self) -> f64 {
        1.0 - self.normalized_implied_yes()
    }

    pub fn tradable_price(&self, side: BinarySide) -> f64 {
        match side {
            BinarySide::Yes => self.yes_ask,
            BinarySide::No => self.no_ask,
        }
    }

    pub fn with_category(mut self, category: MarketCategory) -> Self {
        self.category = Some(category);
        self
    }

    pub fn text_blob(&self) -> String {
        let mut parts = vec![self.title.clone(), self.description.clone()];

        if let Some(rules) = &self.rules_text {
            parts.push(rules.clone());
        }

        if let Some(notes) = &self.settlement_notes {
            parts.push(notes.clone());
        }

        if !self.tags.is_empty() {
            parts.push(self.tags.join(" "));
        }

        parts.join(" ")
    }
}

fn midpoint(bid: f64, ask: f64) -> f64 {
    if bid > 0.0 && ask > 0.0 {
        (bid + ask) / 2.0
    } else {
        bid.max(ask).clamp(0.0, 1.0)
    }
}
