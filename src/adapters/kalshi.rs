use crate::{
    schema::{Market, MarketCategory, MarketOutcome, QuoteQuality},
    snapshots::MarketSnapshot,
};
use anyhow::{anyhow, bail, Context, Result};
use chrono::{DateTime, Utc};
use reqwest::blocking::Client;
use serde::{de::Error as DeError, Deserialize, Deserializer};
use std::{collections::BTreeSet, str::FromStr, time::Duration};

const DEFAULT_KALSHI_BASE_URL: &str = "https://external-api.kalshi.com/trade-api/v2";
const DEFAULT_PAGE_LIMIT: usize = 1_000;
pub const SNAPSHOT_SOURCE: &str = "kalshi_public_markets";

#[derive(Debug, Clone)]
pub struct KalshiClient {
    http: Client,
    base_url: String,
    page_limit: usize,
    market_limit: Option<usize>,
    status: String,
    series_ticker: Option<String>,
}

impl KalshiClient {
    pub fn new() -> Result<Self> {
        let http = Client::builder()
            .timeout(Duration::from_secs(30))
            .user_agent("satearn/0.1.6")
            .build()
            .context("failed to build HTTP client")?;

        Ok(Self {
            http,
            base_url: DEFAULT_KALSHI_BASE_URL.to_string(),
            page_limit: DEFAULT_PAGE_LIMIT,
            market_limit: None,
            status: "open".to_string(),
            series_ticker: None,
        })
    }

    pub fn with_market_limit(mut self, market_limit: Option<usize>) -> Self {
        self.market_limit = market_limit.filter(|limit| *limit > 0);
        self
    }

    pub fn with_status(mut self, status: impl Into<String>) -> Self {
        self.status = status.into();
        self
    }

    pub fn with_series_ticker(mut self, series_ticker: Option<String>) -> Self {
        self.series_ticker = series_ticker.filter(|value| !value.trim().is_empty());
        self
    }

    pub fn fetch_markets(&self) -> Result<KalshiSyncResult> {
        let fetched_at = Utc::now();
        let raw_markets = self.fetch_raw_markets()?;
        let raw_market_count = raw_markets.len();
        let normalized = normalize_markets(&raw_markets, fetched_at);
        let normalized_market_count = normalized.len();

        Ok(KalshiSyncResult {
            fetched_at,
            raw_market_count,
            normalized_market_count,
            skipped_market_count: raw_market_count.saturating_sub(normalized_market_count),
            markets: normalized,
        })
    }

    fn fetch_raw_markets(&self) -> Result<Vec<KalshiMarket>> {
        let mut all_markets = Vec::new();
        let mut cursor: Option<String> = None;
        let mut seen_cursors = BTreeSet::new();

        loop {
            let page_limit = self
                .market_limit
                .map(|limit| limit.saturating_sub(all_markets.len()).min(self.page_limit))
                .unwrap_or(self.page_limit);

            if page_limit == 0 {
                break;
            }

            let mut request = self.http.get(format!("{}/markets", self.base_url)).query(&[
                ("limit", page_limit.to_string()),
                ("status", self.status.clone()),
                ("mve_filter", "exclude".to_string()),
            ]);

            if let Some(cursor) = &cursor {
                request = request.query(&[("cursor", cursor)]);
            }

            if let Some(series_ticker) = &self.series_ticker {
                request = request.query(&[("series_ticker", series_ticker)]);
            }

            let response = request
                .send()
                .context("failed to fetch Kalshi markets")?
                .error_for_status()
                .context("Kalshi API returned an error for /markets")?;

            let page: KalshiMarketsPage = response
                .json()
                .context("failed to decode Kalshi market response")?;

            if page.markets.is_empty() {
                break;
            }

            all_markets.extend(page.markets.into_iter().filter(is_supported_market));

            if let Some(limit) = self.market_limit {
                if all_markets.len() >= limit {
                    all_markets.truncate(limit);
                    break;
                }
            }

            match page.cursor.filter(|cursor| !cursor.trim().is_empty()) {
                Some(next_cursor) => {
                    if !seen_cursors.insert(next_cursor.clone()) {
                        bail!("Kalshi API returned a repeated cursor while paging markets");
                    }
                    cursor = Some(next_cursor);
                }
                None => break,
            }
        }

        Ok(all_markets)
    }
}

#[derive(Debug, Clone)]
pub struct KalshiSyncResult {
    pub fetched_at: DateTime<Utc>,
    pub raw_market_count: usize,
    pub normalized_market_count: usize,
    pub skipped_market_count: usize,
    pub markets: Vec<Market>,
}

impl KalshiSyncResult {
    pub fn into_snapshot(self) -> MarketSnapshot {
        MarketSnapshot::new(SNAPSHOT_SOURCE, self.fetched_at, self.markets)
    }
}

fn is_supported_market(market: &KalshiMarket) -> bool {
    market
        .market_type
        .as_deref()
        .map(|market_type| market_type.eq_ignore_ascii_case("binary"))
        .unwrap_or(true)
}

fn normalize_markets(raw_markets: &[KalshiMarket], fetched_at: DateTime<Utc>) -> Vec<Market> {
    raw_markets
        .iter()
        .filter_map(|raw_market| normalize_market(raw_market, fetched_at).ok())
        .collect()
}

fn normalize_market(raw_market: &KalshiMarket, fetched_at: DateTime<Utc>) -> Result<Market> {
    let ticker = clean_string(raw_market.ticker.clone())
        .ok_or_else(|| anyhow!("Kalshi market missing ticker"))?;
    let title = clean_string(raw_market.title.clone())
        .or_else(|| clean_string(raw_market.subtitle.clone()))
        .or_else(|| clean_string(raw_market.yes_sub_title.clone()))
        .unwrap_or_else(|| ticker.clone());
    let end_time = first_datetime([
        raw_market.close_time.as_deref(),
        raw_market.expiration_time.as_deref(),
        raw_market.latest_expiration_time.as_deref(),
        raw_market.expected_expiration_time.as_deref(),
    ])
    .ok_or_else(|| anyhow!("Kalshi market {ticker} missing close/expiration time"))?;
    let prices = extract_prices(raw_market);
    let quote = build_quote_quality(&prices);
    let description = build_description(raw_market, &title);
    let rules_text = build_rules_text(raw_market);
    let settlement_notes = build_settlement_notes(raw_market);
    let category = normalize_category(raw_market);
    let tags = collect_tags(raw_market, category);

    Ok(Market {
        market_id: format!("kalshi:{ticker}"),
        title,
        description,
        category,
        end_time,
        resolution_source: Some("Kalshi settlement rules".to_string()),
        rules_text,
        settlement_notes,
        yes_bid: prices.yes_bid,
        yes_ask: prices.yes_ask,
        no_bid: prices.no_bid,
        no_ask: prices.no_ask,
        liquidity: raw_market
            .liquidity_dollars
            .or(raw_market.liquidity)
            .unwrap_or(0.0),
        volume: raw_market
            .volume_fp
            .or(raw_market.volume)
            .or(raw_market.volume_24h_fp)
            .or(raw_market.volume_24h)
            .unwrap_or(0.0),
        tags,
        observed_at: Some(fetched_at),
        resolved_outcome: raw_market.result.as_deref().and_then(parse_outcome),
        quote: Some(quote),
    })
}

fn build_description(raw_market: &KalshiMarket, fallback: &str) -> String {
    let mut parts = Vec::new();

    for value in [
        raw_market.subtitle.as_deref(),
        raw_market.yes_sub_title.as_deref(),
        raw_market.no_sub_title.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        let value = value.trim();
        if !value.is_empty() && !parts.iter().any(|part| part == value) {
            parts.push(value.to_string());
        }
    }

    if parts.is_empty() {
        fallback.to_string()
    } else {
        parts.join(" | ")
    }
}

fn build_rules_text(raw_market: &KalshiMarket) -> Option<String> {
    let mut rules = Vec::new();

    for value in [
        raw_market.rules_primary.as_deref(),
        raw_market.rules_secondary.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        let value = value.trim();
        if !value.is_empty() {
            rules.push(value.to_string());
        }
    }

    (!rules.is_empty()).then(|| rules.join("\n\n"))
}

fn build_settlement_notes(raw_market: &KalshiMarket) -> Option<String> {
    let mut notes = Vec::new();

    if let Some(event_ticker) = clean_string(raw_market.event_ticker.clone()) {
        notes.push(format!("Kalshi event: {event_ticker}"));
    }

    if let Some(series_ticker) = clean_string(raw_market.series_ticker.clone()) {
        notes.push(format!("Kalshi series: {series_ticker}"));
    }

    if let Some(status) = clean_string(raw_market.status.clone()) {
        notes.push(format!("Status: {status}"));
    }

    if let Some(condition) = clean_string(raw_market.early_close_condition.clone()) {
        notes.push(format!("Early close condition: {condition}"));
    }

    if let Some(result) = clean_string(raw_market.result.clone()) {
        notes.push(format!("Result: {result}"));
    }

    (!notes.is_empty()).then(|| notes.join(" | "))
}

fn normalize_category(raw_market: &KalshiMarket) -> Option<MarketCategory> {
    let mut text = [
        raw_market.category.as_deref(),
        raw_market.series_ticker.as_deref(),
        raw_market.event_ticker.as_deref(),
        raw_market.title.as_deref(),
        raw_market.subtitle.as_deref(),
        raw_market.rules_primary.as_deref(),
        raw_market.rules_secondary.as_deref(),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" ");

    text.make_ascii_lowercase();

    if let Some(category) = raw_market
        .category
        .as_deref()
        .and_then(|category| MarketCategory::from_str(category).ok())
    {
        return Some(category);
    }

    if contains_any(
        &text,
        &["crypto", "bitcoin", "btc", "ethereum", "eth", "solana"],
    ) {
        Some(MarketCategory::Crypto)
    } else if contains_any(
        &text,
        &[
            "election",
            "elections",
            "politics",
            "president",
            "senate",
            "congress",
            "government",
            "nomination",
        ],
    ) {
        Some(MarketCategory::Politics)
    } else if contains_any(
        &text,
        &[
            "sports",
            "nfl",
            "nba",
            "mlb",
            "nhl",
            "soccer",
            "football",
            "tennis",
            "world cup",
        ],
    ) {
        Some(MarketCategory::Sports)
    } else if contains_any(
        &text,
        &[
            "economics",
            "economic",
            "financial",
            "finance",
            "fed",
            "federal reserve",
            "inflation",
            "cpi",
            "gdp",
            "unemployment",
            "rates",
            "treasury",
        ],
    ) {
        Some(MarketCategory::Macro)
    } else {
        None
    }
}

fn collect_tags(raw_market: &KalshiMarket, category: Option<MarketCategory>) -> Vec<String> {
    let mut tags = BTreeSet::new();
    tags.insert("kalshi".to_string());

    if let Some(category) = category {
        tags.insert(category.to_string());
    }

    for value in [
        raw_market.category.as_deref(),
        raw_market.series_ticker.as_deref(),
        raw_market.event_ticker.as_deref(),
        raw_market.status.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        let value = value.trim();
        if !value.is_empty() {
            tags.insert(value.to_string());
        }
    }

    tags.into_iter().collect()
}

fn extract_prices(raw_market: &KalshiMarket) -> BinaryPrices {
    let yes_bid = raw_market.yes_bid_dollars.unwrap_or_else(|| {
        raw_market
            .no_ask_dollars
            .map(inverse_price)
            .unwrap_or_default()
    });
    let yes_ask = raw_market.yes_ask_dollars.unwrap_or_else(|| {
        raw_market
            .no_bid_dollars
            .map(inverse_price)
            .unwrap_or_default()
    });
    let no_bid = raw_market.no_bid_dollars.unwrap_or_else(|| {
        raw_market
            .yes_ask_dollars
            .map(inverse_price)
            .unwrap_or_default()
    });
    let no_ask = raw_market.no_ask_dollars.unwrap_or_else(|| {
        raw_market
            .yes_bid_dollars
            .map(inverse_price)
            .unwrap_or_default()
    });

    BinaryPrices {
        yes_bid,
        yes_ask,
        no_bid,
        no_ask,
        has_complete_quotes: raw_market.yes_bid_dollars.is_some()
            && raw_market.yes_ask_dollars.is_some()
            && raw_market.no_bid_dollars.is_some()
            && raw_market.no_ask_dollars.is_some(),
    }
}

fn build_quote_quality(pricing: &BinaryPrices) -> QuoteQuality {
    let yes_spread = price_spread(pricing.yes_bid, pricing.yes_ask);
    let no_spread = price_spread(pricing.no_bid, pricing.no_ask);
    let combined_ask =
        valid_price(pricing.yes_ask).and_then(|yes| valid_price(pricing.no_ask).map(|no| yes + no));
    let combined_bid =
        valid_price(pricing.yes_bid).and_then(|yes| valid_price(pricing.no_bid).map(|no| yes + no));
    let mut warnings = Vec::new();

    if !pricing.has_complete_quotes {
        warnings.push("missing one or more Kalshi top-of-book fields".to_string());
    }

    if yes_spread.is_none() {
        warnings.push("invalid YES bid/ask".to_string());
    }

    if no_spread.is_none() {
        warnings.push("invalid NO bid/ask".to_string());
    }

    if combined_ask.is_some_and(|value| value > 1.25) {
        warnings.push("combined ask is far above 1.00".to_string());
    }

    if combined_bid.is_some_and(|value| value < 0.75) {
        warnings.push("combined bid is far below 1.00".to_string());
    }

    if yes_spread
        .into_iter()
        .chain(no_spread)
        .any(|spread| spread > 0.25)
    {
        warnings.push("wide side spread".to_string());
    }

    QuoteQuality {
        source: "kalshi_markets".to_string(),
        has_valid_book: pricing.has_complete_quotes
            && yes_spread.is_some()
            && no_spread.is_some()
            && combined_ask.is_some_and(|value| value <= 1.25)
            && combined_bid.is_some_and(|value| value >= 0.75),
        yes_spread,
        no_spread,
        combined_ask,
        combined_bid,
        warning: (!warnings.is_empty()).then(|| warnings.join("; ")),
    }
}

fn first_datetime<'a>(values: impl IntoIterator<Item = Option<&'a str>>) -> Option<DateTime<Utc>> {
    values.into_iter().flatten().find_map(parse_datetime)
}

fn parse_datetime(raw: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|date_time| date_time.with_timezone(&Utc))
}

fn parse_outcome(value: &str) -> Option<MarketOutcome> {
    match value.trim().to_ascii_lowercase().as_str() {
        "yes" => Some(MarketOutcome::Yes),
        "no" => Some(MarketOutcome::No),
        "invalid" => Some(MarketOutcome::Invalid),
        _ => None,
    }
}

fn clean_string(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn contains_any(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| haystack.contains(needle))
}

fn inverse_price(price: f64) -> f64 {
    (1.0 - price).clamp(0.0, 1.0)
}

fn is_valid_price(price: f64) -> bool {
    price.is_finite() && (0.0..=1.0).contains(&price)
}

fn valid_price(price: f64) -> Option<f64> {
    is_valid_price(price).then_some(price)
}

fn price_spread(bid: f64, ask: f64) -> Option<f64> {
    let bid = valid_price(bid)?;
    let ask = valid_price(ask)?;
    (ask >= bid).then_some(ask - bid)
}

#[derive(Debug, Default)]
struct BinaryPrices {
    yes_bid: f64,
    yes_ask: f64,
    no_bid: f64,
    no_ask: f64,
    has_complete_quotes: bool,
}

#[derive(Debug, Deserialize)]
struct KalshiMarketsPage {
    #[serde(default)]
    markets: Vec<KalshiMarket>,
    #[serde(default)]
    cursor: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
struct KalshiMarket {
    #[serde(default)]
    ticker: Option<String>,
    #[serde(default)]
    event_ticker: Option<String>,
    #[serde(default)]
    series_ticker: Option<String>,
    #[serde(default)]
    market_type: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    subtitle: Option<String>,
    #[serde(default)]
    yes_sub_title: Option<String>,
    #[serde(default)]
    no_sub_title: Option<String>,
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    close_time: Option<String>,
    #[serde(default)]
    latest_expiration_time: Option<String>,
    #[serde(default)]
    expected_expiration_time: Option<String>,
    #[serde(default)]
    expiration_time: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default, deserialize_with = "deserialize_option_f64")]
    yes_bid_dollars: Option<f64>,
    #[serde(default, deserialize_with = "deserialize_option_f64")]
    yes_ask_dollars: Option<f64>,
    #[serde(default, deserialize_with = "deserialize_option_f64")]
    no_bid_dollars: Option<f64>,
    #[serde(default, deserialize_with = "deserialize_option_f64")]
    no_ask_dollars: Option<f64>,
    #[serde(default, deserialize_with = "deserialize_option_f64")]
    liquidity_dollars: Option<f64>,
    #[serde(default, deserialize_with = "deserialize_option_f64")]
    liquidity: Option<f64>,
    #[serde(default, deserialize_with = "deserialize_option_f64")]
    volume_fp: Option<f64>,
    #[serde(default, deserialize_with = "deserialize_option_f64")]
    volume: Option<f64>,
    #[serde(default, deserialize_with = "deserialize_option_f64")]
    volume_24h_fp: Option<f64>,
    #[serde(default, deserialize_with = "deserialize_option_f64")]
    volume_24h: Option<f64>,
    #[serde(default)]
    result: Option<String>,
    #[serde(default)]
    rules_primary: Option<String>,
    #[serde(default)]
    rules_secondary: Option<String>,
    #[serde(default)]
    early_close_condition: Option<String>,
}

fn deserialize_option_f64<'de, D>(deserializer: D) -> std::result::Result<Option<f64>, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Value {
        String(String),
        Integer(i64),
        Unsigned(u64),
        Float(f64),
    }

    let value = Option::<Value>::deserialize(deserializer)?;
    match value {
        Some(Value::String(value)) => value
            .trim()
            .parse::<f64>()
            .map(Some)
            .map_err(D::Error::custom),
        Some(Value::Integer(value)) => Ok(Some(value as f64)),
        Some(Value::Unsigned(value)) => Ok(Some(value as f64)),
        Some(Value::Float(value)) => Ok(Some(value)),
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::{normalize_market, KalshiMarketsPage, MarketCategory, Utc};

    const KALSHI_MARKETS_FIXTURE: &str = include_str!("../../tests/fixtures/kalshi_markets.json");

    #[test]
    fn kalshi_fixture_deserializes() {
        let page: KalshiMarketsPage = serde_json::from_str(KALSHI_MARKETS_FIXTURE).unwrap();

        assert_eq!(page.markets.len(), 2);
        assert_eq!(page.cursor.as_deref(), Some("next-cursor"));
        assert_eq!(
            page.markets[0].ticker.as_deref(),
            Some("KXBTC-26JUN30-T100000")
        );
    }

    #[test]
    fn normalization_maps_kalshi_market_into_binary_schema() {
        let page: KalshiMarketsPage = serde_json::from_str(KALSHI_MARKETS_FIXTURE).unwrap();
        let market = normalize_market(&page.markets[0], Utc::now()).unwrap();

        assert_eq!(market.market_id, "kalshi:KXBTC-26JUN30-T100000");
        assert_eq!(
            market.title,
            "Will Bitcoin be above $100,000 on Jun 30, 2026?"
        );
        assert_eq!(market.category, Some(MarketCategory::Crypto));
        assert_eq!(market.yes_bid, 0.43);
        assert_eq!(market.yes_ask, 0.45);
        assert_eq!(market.no_bid, 0.55);
        assert_eq!(market.no_ask, 0.57);
        assert_eq!(
            market.quote.as_ref().map(|quote| quote.source.as_str()),
            Some("kalshi_markets")
        );
        assert_eq!(
            market.quote.as_ref().map(|quote| quote.has_valid_book),
            Some(true)
        );
        assert!(market.tags.contains(&"kalshi".to_string()));
    }

    #[test]
    fn normalization_accepts_legacy_liquidity_and_volume_fields() {
        let raw_market = serde_json::from_str(
            r#"{
                "ticker": "KXFED-26JUN-CUT",
                "market_type": "binary",
                "title": "Will the Fed cut rates in June 2026?",
                "category": "Economics",
                "close_time": "2026-06-17T18:00:00Z",
                "yes_bid_dollars": "0.4400",
                "yes_ask_dollars": "0.4600",
                "no_bid_dollars": "0.5400",
                "no_ask_dollars": "0.5600",
                "liquidity": 12345,
                "volume": 67890
            }"#,
        )
        .unwrap();

        let market = normalize_market(&raw_market, Utc::now()).unwrap();

        assert_eq!(market.category, Some(MarketCategory::Macro));
        assert_eq!(market.liquidity, 12_345.0);
        assert_eq!(market.volume, 67_890.0);
    }
}
