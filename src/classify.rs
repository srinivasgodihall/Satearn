use crate::schema::{Market, MarketCategory};

#[derive(Debug, Clone)]
pub struct MarketClassifier {
    rules: Vec<(MarketCategory, Vec<&'static str>)>,
}

impl Default for MarketClassifier {
    fn default() -> Self {
        Self {
            rules: vec![
                (
                    MarketCategory::Crypto,
                    vec![
                        "bitcoin",
                        "btc",
                        "ethereum",
                        "eth",
                        "solana",
                        "crypto",
                        "blockchain",
                        "token",
                        "etf",
                        "stablecoin",
                        "defi",
                    ],
                ),
                (
                    MarketCategory::Politics,
                    vec![
                        "election",
                        "president",
                        "senate",
                        "governor",
                        "mayor",
                        "parliament",
                        "budget",
                        "coalition",
                        "campaign",
                        "vote",
                        "ballot",
                        "poll",
                        "approval rating",
                    ],
                ),
                (
                    MarketCategory::Sports,
                    vec![
                        " vs ",
                        "cup",
                        "championship",
                        "playoff",
                        "nfl",
                        "nba",
                        "mlb",
                        "nhl",
                        "goal",
                        "touchdown",
                        "fa cup",
                        "overtime",
                        "penalties",
                    ],
                ),
                (
                    MarketCategory::Macro,
                    vec![
                        "cpi",
                        "inflation",
                        "federal reserve",
                        "fed",
                        "rate cut",
                        "rate hike",
                        "gdp",
                        "payrolls",
                        "unemployment",
                        "yield",
                        "economy",
                        "economic",
                        "recession",
                        "macro",
                    ],
                ),
            ],
        }
    }
}

impl MarketClassifier {
    pub fn classify(&self, market: &Market) -> MarketCategory {
        if let Some(category) = market.category {
            return category;
        }

        let text = normalize_text(&market.text_blob());
        let tokens = tokenize(&text);
        let mut best_category = MarketCategory::Misc;
        let mut best_score = 0_i32;

        for (category, keywords) in &self.rules {
            let score = keywords
                .iter()
                .filter(|keyword| matches_keyword(&text, &tokens, keyword))
                .count() as i32;

            if score > best_score {
                best_category = *category;
                best_score = score;
            }
        }

        if best_score == 0 {
            MarketCategory::Misc
        } else {
            best_category
        }
    }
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
