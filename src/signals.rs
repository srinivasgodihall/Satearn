use crate::schema::{Market, MarketCategory};
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignalDirection {
    SupportsYes,
    SupportsNo,
    Neutral,
}

impl SignalDirection {
    pub fn signed_delta(self, magnitude: f64) -> f64 {
        match self {
            Self::SupportsYes => magnitude.abs(),
            Self::SupportsNo => -magnitude.abs(),
            Self::Neutral => 0.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExternalSignal {
    pub source: String,
    pub category: MarketCategory,
    pub key: String,
    pub label: String,
    pub observed_at: DateTime<Utc>,
    #[serde(default)]
    pub value: Option<f64>,
    #[serde(default)]
    pub unit: Option<String>,
    pub direction: SignalDirection,
    pub probability_delta: f64,
    pub confidence: f64,
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(default)]
    pub metadata: Value,
}

impl ExternalSignal {
    pub fn sanitized(mut self) -> Self {
        self.probability_delta = self.probability_delta.clamp(-0.20, 0.20);
        self.confidence = self.confidence.clamp(0.0, 1.0);
        self.key = normalize_key(&self.key);
        self.keywords = self
            .keywords
            .into_iter()
            .map(|keyword| normalize_key(&keyword))
            .filter(|keyword| !keyword.is_empty())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignalSnapshot {
    pub fetched_at: DateTime<Utc>,
    pub source: String,
    pub signal_count: usize,
    pub signals: Vec<ExternalSignal>,
}

impl SignalSnapshot {
    pub fn new(
        source: impl Into<String>,
        fetched_at: DateTime<Utc>,
        signals: Vec<ExternalSignal>,
    ) -> Self {
        let signals = signals
            .into_iter()
            .map(ExternalSignal::sanitized)
            .collect::<Vec<_>>();
        Self {
            fetched_at,
            source: source.into(),
            signal_count: signals.len(),
            signals,
        }
    }

    pub fn read_path(path: &Path) -> Result<Self> {
        let file = std::fs::File::open(path)
            .with_context(|| format!("failed to open signal file {}", path.display()))?;
        serde_json::from_reader(file)
            .with_context(|| format!("failed to parse signal file {}", path.display()))
    }

    pub fn write_path(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).with_context(|| {
                format!("failed to create signal directory {}", parent.display())
            })?;
        }

        let file = std::fs::File::create(path)
            .with_context(|| format!("failed to create signal file {}", path.display()))?;
        serde_json::to_writer_pretty(file, self)
            .with_context(|| format!("failed to write signal file {}", path.display()))
    }
}

pub fn combine_latest_signal_snapshots(
    snapshots: impl IntoIterator<Item = SignalSnapshot>,
) -> Option<SignalSnapshot> {
    let mut latest_by_source = BTreeMap::new();

    for snapshot in snapshots {
        latest_by_source
            .entry(snapshot.source.clone())
            .and_modify(|existing: &mut SignalSnapshot| {
                if snapshot.fetched_at > existing.fetched_at {
                    *existing = snapshot.clone();
                }
            })
            .or_insert(snapshot);
    }

    if latest_by_source.is_empty() {
        return None;
    }

    let fetched_at = latest_by_source
        .values()
        .map(|snapshot| snapshot.fetched_at)
        .max()
        .expect("latest_by_source is not empty");
    let signals = latest_by_source
        .into_values()
        .flat_map(|snapshot| snapshot.signals)
        .collect::<Vec<_>>();

    Some(SignalSnapshot::new(
        "combined_external_signals",
        fetched_at,
        signals,
    ))
}

#[derive(Debug, Clone, Default)]
pub struct SignalBook {
    signals: Vec<ExternalSignal>,
}

#[derive(Debug, Clone, Default)]
pub struct SignalImpact {
    pub probability_delta: f64,
    pub confidence_delta: f64,
    pub matched_signals: usize,
    pub notes: Vec<String>,
}

impl SignalBook {
    pub fn new(signals: Vec<ExternalSignal>) -> Self {
        Self {
            signals: signals.into_iter().map(ExternalSignal::sanitized).collect(),
        }
    }

    pub fn from_snapshot(snapshot: SignalSnapshot) -> Self {
        Self::new(snapshot.signals)
    }

    pub fn from_snapshots(snapshots: impl IntoIterator<Item = SignalSnapshot>) -> Self {
        Self::new(
            snapshots
                .into_iter()
                .flat_map(|snapshot| snapshot.signals)
                .collect(),
        )
    }

    pub fn is_empty(&self) -> bool {
        self.signals.is_empty()
    }

    pub fn len(&self) -> usize {
        self.signals.len()
    }

    pub fn signals(&self) -> &[ExternalSignal] {
        &self.signals
    }

    pub fn impact_for_market(&self, market: &Market) -> SignalImpact {
        let category = market.effective_category();
        let text = normalize_key(&market.text_blob());
        let observed_at = market.effective_observed_at();
        let mut impact = SignalImpact::default();
        let mut seen = BTreeSet::new();

        for signal in &self.signals {
            if signal.category != category {
                continue;
            }

            let match_quality = signal_match_quality(signal, &text);
            if match_quality <= 0.0 {
                continue;
            }

            let freshness = freshness_weight(signal.observed_at, observed_at);
            if freshness <= 0.0 {
                continue;
            }

            let mut delta = market_aware_delta(signal, market, &text);
            delta *= signal.confidence * freshness * match_quality;

            if delta.abs() < 0.000_5 {
                continue;
            }

            let key = format!("{}:{}", signal.source, signal.key);
            if !seen.insert(key) {
                continue;
            }

            impact.probability_delta += delta;
            impact.confidence_delta += (0.015 * signal.confidence * freshness).min(0.03);
            impact.matched_signals += 1;
            impact.notes.push(format!(
                "{} {} signal {} adjusts p_yes by {:+.3} (match {:.0}%)",
                signal.source,
                signal.key,
                signal.label,
                delta,
                match_quality * 100.0
            ));
        }

        impact.probability_delta = impact.probability_delta.clamp(-0.08, 0.08);
        impact.confidence_delta = impact.confidence_delta.clamp(0.0, 0.08);
        impact
    }
}

fn signal_match_quality(signal: &ExternalSignal, normalized_text: &str) -> f64 {
    let mut terms = vec![signal.key.as_str()];
    terms.extend(signal.keywords.iter().map(String::as_str));
    let market_tokens = relevant_tokens(normalized_text)
        .into_iter()
        .collect::<BTreeSet<_>>();
    let mut best: f64 = 0.0;

    for term in terms.into_iter().filter(|term| !term.is_empty()) {
        let normalized_term = normalize_key(term);
        if normalized_term.is_empty() {
            continue;
        }

        let term_weight = term_relevance_weight(signal, &normalized_term);
        if phrase_contains(normalized_text, &normalized_term) {
            let quality = if normalized_term.split_whitespace().count() >= 2 {
                1.0
            } else {
                0.70
            };
            best = best.max(quality * term_weight);
            continue;
        }

        let term_tokens = relevant_tokens(&normalized_term);
        if term_tokens.is_empty() {
            continue;
        }

        let matched = term_tokens
            .iter()
            .filter(|token| market_tokens.contains(*token))
            .count();
        let ratio = matched as f64 / term_tokens.len() as f64;

        let quality = match term_tokens.len() {
            1 if matched == 1 => 0.55,
            2 if ratio >= 1.0 => 0.90,
            2 if ratio >= 0.5 => 0.45,
            _ if ratio >= 0.75 => 0.85,
            _ if ratio >= 0.50 => 0.55,
            _ => 0.0,
        };
        best = best.max(quality * term_weight);
    }

    best
}

fn market_aware_delta(signal: &ExternalSignal, market: &Market, normalized_text: &str) -> f64 {
    if let Some(delta) = crypto_momentum_delta(signal, normalized_text) {
        return delta;
    }

    if let Some(delta) = macro_threshold_delta(signal, normalized_text) {
        return delta;
    }

    if let Some(delta) = consensus_probability_delta(signal, market) {
        return delta;
    }

    signal
        .direction
        .signed_delta(signal.probability_delta.abs())
        .clamp(-0.20, 0.20)
}

fn crypto_momentum_delta(signal: &ExternalSignal, normalized_text: &str) -> Option<f64> {
    if signal.category != MarketCategory::Crypto {
        return None;
    }

    let change = metadata_f64(signal, "usd_24h_change_percent")?;
    let magnitude = (change.abs() / 100.0 * 0.20).clamp(0.002, 0.025);
    let positive_price_event = contains_any(normalized_text, &["above", "hit", "greater than"]);
    let negative_price_event = contains_any(normalized_text, &["below", "under", "less than"]);

    if positive_price_event {
        Some(if change >= 0.0 { magnitude } else { -magnitude })
    } else if negative_price_event {
        Some(if change >= 0.0 { -magnitude } else { magnitude })
    } else {
        Some(if change >= 0.0 {
            magnitude * 0.5
        } else {
            -magnitude * 0.5
        })
    }
}

fn macro_threshold_delta(signal: &ExternalSignal, normalized_text: &str) -> Option<f64> {
    if signal.category != MarketCategory::Macro {
        return None;
    }

    let actual = metadata_f64(signal, "yoy_percent")?;
    let threshold = extract_percent_threshold(normalized_text)?;
    let below_event = contains_any(normalized_text, &["below", "under", "less than"]);
    let above_event = contains_any(normalized_text, &["above", "over", "greater than"]);
    let distance = ((threshold - actual).abs() / 2.0).clamp(0.005, 0.04);

    if below_event {
        Some(if actual < threshold {
            distance
        } else {
            -distance
        })
    } else if above_event {
        Some(if actual > threshold {
            distance
        } else {
            -distance
        })
    } else {
        None
    }
}

fn consensus_probability_delta(signal: &ExternalSignal, market: &Market) -> Option<f64> {
    let consensus = metadata_f64(signal, "consensus_yes_probability")?;
    Some(((consensus - market.normalized_implied_yes()) * 0.35).clamp(-0.06, 0.06))
}

fn freshness_weight(signal_at: DateTime<Utc>, observed_at: DateTime<Utc>) -> f64 {
    let age_hours = (observed_at - signal_at).num_hours();

    if age_hours < 0 {
        return 0.90;
    }

    match age_hours {
        0..=24 => 1.0,
        25..=168 => 0.75,
        169..=720 => 0.45,
        _ => 0.20,
    }
}

fn metadata_f64(signal: &ExternalSignal, key: &str) -> Option<f64> {
    signal.metadata.get(key).and_then(Value::as_f64)
}

fn extract_percent_threshold(text: &str) -> Option<f64> {
    let bytes = text.as_bytes();

    for (index, byte) in bytes.iter().enumerate() {
        if *byte != b'%' {
            continue;
        }

        let mut start = index;
        while start > 0 {
            let prev = bytes[start - 1];
            if prev.is_ascii_digit() || prev == b'.' {
                start -= 1;
            } else {
                break;
            }
        }

        if start < index {
            if let Ok(value) = text[start..index].parse::<f64>() {
                return Some(value);
            }
        }
    }

    None
}

fn contains_any(text: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| text.contains(needle))
}

fn phrase_contains(normalized_text: &str, normalized_term: &str) -> bool {
    let padded_text = format!(" {normalized_text} ");
    let padded_term = format!(" {normalized_term} ");
    padded_text.contains(&padded_term)
}

fn relevant_tokens(value: &str) -> Vec<String> {
    value
        .split_whitespace()
        .filter(|token| token.len() >= 4)
        .filter(|token| !SIGNAL_STOPWORDS.contains(token))
        .map(ToString::to_string)
        .collect()
}

fn term_relevance_weight(signal: &ExternalSignal, normalized_term: &str) -> f64 {
    let token_count = normalized_term.split_whitespace().count();
    let normalized_key = normalize_key(&signal.key);

    if signal.source == "news_api" && normalized_term == normalized_key && token_count >= 3 {
        return 0.45;
    }

    if token_count >= 5 {
        0.65
    } else {
        1.0
    }
}

const SIGNAL_STOPWORDS: &[&str] = &[
    "about",
    "after",
    "before",
    "between",
    "business",
    "candidate",
    "court",
    "from",
    "market",
    "merger",
    "news",
    "official",
    "president",
    "presidential",
    "probability",
    "signal",
    "team",
    "that",
    "this",
    "will",
    "with",
];

fn normalize_key(value: &str) -> String {
    value
        .to_ascii_lowercase()
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '%' || ch == '.' {
                ch
            } else {
                ' '
            }
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn load_signal_book(path: &Path) -> Result<SignalBook> {
    if path.is_dir() {
        let snapshots = list_signal_snapshot_paths(path)?
            .into_iter()
            .map(|path| SignalSnapshot::read_path(&path))
            .collect::<Result<Vec<_>>>()?;
        return Ok(SignalBook::from_snapshots(snapshots));
    }

    Ok(SignalBook::from_snapshot(SignalSnapshot::read_path(path)?))
}

pub fn list_signal_snapshot_paths(path: &Path) -> Result<Vec<PathBuf>> {
    if path.is_file() {
        return Ok(vec![path.to_path_buf()]);
    }

    let mut paths = std::fs::read_dir(path)
        .with_context(|| format!("failed to read signal directory {}", path.display()))?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        })
        .filter(|path| {
            !path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(is_signal_alias_file)
        })
        .collect::<Vec<_>>();
    paths.sort();
    Ok(paths)
}

fn is_signal_alias_file(name: &str) -> bool {
    matches!(name, "latest.json" | "combined_latest.json")
}

pub fn signal_counts_by_category(signals: &[ExternalSignal]) -> BTreeMap<MarketCategory, usize> {
    let mut counts = BTreeMap::new();

    for signal in signals {
        *counts.entry(signal.category).or_insert(0) += 1;
    }

    counts
}

#[cfg(test)]
mod tests {
    use super::{
        combine_latest_signal_snapshots, signal_counts_by_category, ExternalSignal, SignalBook,
        SignalDirection, SignalSnapshot,
    };
    use crate::schema::{Market, MarketCategory};
    use chrono::{TimeZone, Utc};
    use serde_json::json;

    fn crypto_market() -> Market {
        Market {
            market_id: "btc-above".to_string(),
            title: "Will Bitcoin close above $100,000?".to_string(),
            description: "BTC price threshold".to_string(),
            category: Some(MarketCategory::Crypto),
            end_time: Utc.with_ymd_and_hms(2026, 6, 1, 12, 0, 0).single().unwrap(),
            resolution_source: None,
            rules_text: None,
            settlement_notes: None,
            yes_bid: 0.40,
            yes_ask: 0.42,
            no_bid: 0.58,
            no_ask: 0.60,
            liquidity: 25_000.0,
            volume: 50_000.0,
            tags: vec![],
            observed_at: Some(Utc.with_ymd_and_hms(2026, 5, 1, 12, 0, 0).single().unwrap()),
            resolved_outcome: None,
            quote: None,
        }
    }

    #[test]
    fn signal_book_matches_market_and_returns_impact() {
        let signal = ExternalSignal {
            source: "coingecko".to_string(),
            category: MarketCategory::Crypto,
            key: "bitcoin".to_string(),
            label: "Bitcoin 24h momentum".to_string(),
            observed_at: Utc.with_ymd_and_hms(2026, 5, 1, 10, 0, 0).single().unwrap(),
            value: Some(105_000.0),
            unit: Some("usd".to_string()),
            direction: SignalDirection::SupportsYes,
            probability_delta: 0.01,
            confidence: 0.8,
            keywords: vec!["btc".to_string()],
            metadata: json!({ "usd_24h_change_percent": 5.0 }),
        };
        let book = SignalBook::new(vec![signal]);
        let impact = book.impact_for_market(&crypto_market());

        assert_eq!(impact.matched_signals, 1);
        assert!(impact.probability_delta > 0.0);
    }

    #[test]
    fn signal_snapshot_counts_categories() {
        let snapshot = SignalSnapshot::new(
            "fixture",
            Utc.with_ymd_and_hms(2026, 5, 1, 12, 0, 0).single().unwrap(),
            vec![ExternalSignal {
                source: "fixture".to_string(),
                category: MarketCategory::Politics,
                key: "aoc".to_string(),
                label: "Poll average".to_string(),
                observed_at: Utc.with_ymd_and_hms(2026, 5, 1, 12, 0, 0).single().unwrap(),
                value: Some(18.0),
                unit: Some("percent".to_string()),
                direction: SignalDirection::SupportsYes,
                probability_delta: 0.02,
                confidence: 0.6,
                keywords: vec!["alexandria ocasio cortez".to_string()],
                metadata: json!({}),
            }],
        );

        let counts = signal_counts_by_category(&snapshot.signals);
        assert_eq!(counts.get(&MarketCategory::Politics), Some(&1));
    }

    #[test]
    fn combines_latest_snapshot_per_source() {
        let older = Utc.with_ymd_and_hms(2026, 5, 1, 12, 0, 0).single().unwrap();
        let newer = Utc.with_ymd_and_hms(2026, 5, 1, 13, 0, 0).single().unwrap();
        let old_snapshot = SignalSnapshot::new(
            "sports_odds",
            older,
            vec![ExternalSignal {
                source: "fixture".to_string(),
                category: MarketCategory::Sports,
                key: "old".to_string(),
                label: "Old signal".to_string(),
                observed_at: older,
                value: None,
                unit: None,
                direction: SignalDirection::Neutral,
                probability_delta: 0.0,
                confidence: 0.5,
                keywords: vec![],
                metadata: json!({}),
            }],
        );
        let new_snapshot = SignalSnapshot::new(
            "sports_odds",
            newer,
            vec![ExternalSignal {
                source: "fixture".to_string(),
                category: MarketCategory::Sports,
                key: "new".to_string(),
                label: "New signal".to_string(),
                observed_at: newer,
                value: None,
                unit: None,
                direction: SignalDirection::Neutral,
                probability_delta: 0.0,
                confidence: 0.5,
                keywords: vec![],
                metadata: json!({}),
            }],
        );

        let combined = combine_latest_signal_snapshots(vec![old_snapshot, new_snapshot]).unwrap();

        assert_eq!(combined.source, "combined_external_signals");
        assert_eq!(combined.fetched_at, newer);
        assert_eq!(combined.signal_count, 1);
        assert_eq!(combined.signals[0].key, "new");
    }
}
