use crate::schema::Market;
use std::collections::BTreeSet;

#[derive(Debug, Clone)]
pub struct ParsedRuleMetadata {
    pub settlement_summary: String,
    pub resolution_source: Option<String>,
    pub source_type: Option<String>,
    pub key_terms: Vec<String>,
    pub manual_review_flags: Vec<String>,
    pub has_official_source: bool,
    pub requires_manual_review: bool,
}

pub struct RuleParser;

impl RuleParser {
    pub fn parse(market: &Market) -> ParsedRuleMetadata {
        let combined_text = [
            Some(market.description.as_str()),
            market.rules_text.as_deref(),
            market.settlement_notes.as_deref(),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" ");

        let sentences = split_sentences(&combined_text);
        let settlement_sentences = sentences
            .iter()
            .filter(|sentence| is_settlement_sentence(sentence))
            .cloned()
            .collect::<Vec<_>>();

        let settlement_summary = if settlement_sentences.is_empty() {
            fallback_summary(&combined_text, &market.title)
        } else {
            settlement_sentences
                .into_iter()
                .take(2)
                .collect::<Vec<_>>()
                .join(" ")
        };

        let source_probe = format!(
            "{} {}",
            market.resolution_source.clone().unwrap_or_default(),
            combined_text
        )
        .to_ascii_lowercase();

        let source_type = detect_source_type(&source_probe);
        let manual_review_flags = collect_manual_review_flags(&combined_text);
        let has_official_source = matches!(
            source_type.as_deref(),
            Some("exchange")
                | Some("government")
                | Some("regulator")
                | Some("election_authority")
                | Some("sports_league")
                | Some("court")
                | Some("company_filing")
        );

        ParsedRuleMetadata {
            settlement_summary,
            resolution_source: market.resolution_source.clone(),
            source_type,
            key_terms: collect_key_terms(&market.text_blob()),
            requires_manual_review: !manual_review_flags.is_empty(),
            manual_review_flags,
            has_official_source,
        }
    }
}

fn split_sentences(text: &str) -> Vec<String> {
    let chars = text.chars().collect::<Vec<_>>();
    let mut sentences = Vec::new();
    let mut current = String::new();

    for (index, ch) in chars.iter().enumerate() {
        let prev_is_digit = index > 0 && chars[index - 1].is_ascii_digit();
        let next_is_digit = index + 1 < chars.len() && chars[index + 1].is_ascii_digit();
        let is_decimal_point = *ch == '.' && prev_is_digit && next_is_digit;

        if matches!(ch, ';' | '\n') || (*ch == '.' && !is_decimal_point) {
            let trimmed = current.trim();
            if !trimmed.is_empty() {
                sentences.push(trimmed.to_string());
            }
            current.clear();
        } else {
            current.push(*ch);
        }
    }

    let trimmed = current.trim();
    if !trimmed.is_empty() {
        sentences.push(trimmed.to_string());
    }

    sentences
}

fn is_settlement_sentence(sentence: &str) -> bool {
    let lower = sentence.to_ascii_lowercase();
    [
        "resolve",
        "settle",
        "official",
        "source",
        "according",
        "winner",
        "result",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

fn fallback_summary(text: &str, title: &str) -> String {
    let source = if text.trim().is_empty() { title } else { text };
    let clipped = source.trim().chars().take(180).collect::<String>();
    if source.chars().count() > 180 {
        format!("{clipped}...")
    } else {
        clipped
    }
}

fn detect_source_type(text: &str) -> Option<String> {
    let normalized = normalize_text(text);
    let tokens = tokenize(&normalized);

    let source_type = if contains_any(&normalized, &tokens, &["coinbase", "kraken", "binance"]) {
        "exchange"
    } else if contains_any(&normalized, &tokens, &["sec", "commission", "regulator"]) {
        "regulator"
    } else if contains_any(
        &normalized,
        &tokens,
        &["federal reserve", "bls", "bea", "treasury", "ministry"],
    ) {
        "government"
    } else if contains_any(
        &normalized,
        &tokens,
        &["election commission", "electoral", "certified results"],
    ) {
        "election_authority"
    } else if contains_any(
        &normalized,
        &tokens,
        &["nfl", "fifa", "uefa", "fa cup", "league"],
    ) {
        "sports_league"
    } else if contains_any(&normalized, &tokens, &["court", "docket", "judge"]) {
        "court"
    } else if contains_any(&normalized, &tokens, &["10 k", "8 k", "company filing"]) {
        "company_filing"
    } else if contains_any(
        &normalized,
        &tokens,
        &["reuters", "associated press", "bloomberg", "ap"],
    ) {
        "newswire"
    } else {
        return None;
    };

    Some(source_type.to_string())
}

fn collect_manual_review_flags(text: &str) -> Vec<String> {
    let lower = text.to_ascii_lowercase();
    let patterns = [
        ("subject to dispute", "subject to dispute"),
        ("editorial discretion", "editorial discretion"),
        ("manual review", "manual review"),
        ("ambiguous", "ambiguity risk"),
        ("exception", "exception handling"),
    ];

    patterns
        .iter()
        .filter_map(|(needle, label)| lower.contains(needle).then(|| (*label).to_string()))
        .collect()
}

fn collect_key_terms(text: &str) -> Vec<String> {
    let lower = text.to_ascii_lowercase();
    let keywords = [
        "official",
        "election",
        "budget",
        "parliament",
        "bitcoin",
        "etf",
        "cpi",
        "inflation",
        "federal reserve",
        "court",
        "league",
        "championship",
    ];

    let mut found = BTreeSet::new();
    for keyword in keywords {
        if lower.contains(keyword) {
            found.insert(keyword.to_string());
        }
    }

    found.into_iter().collect()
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
