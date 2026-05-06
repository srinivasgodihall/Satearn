use crate::{
    resolution::{ResolutionAuditRecord, ResolutionAuditStatus, ResolutionRecord},
    schema::{Market, MarketCategory, MarketOutcome, QuoteQuality},
    snapshots::MarketSnapshot,
};
use anyhow::{anyhow, bail, Context, Result};
use chrono::{DateTime, Utc};
use reqwest::{blocking::Client, StatusCode};
use serde::{de::Error as DeError, Deserialize, Deserializer, Serialize};
use std::{
    collections::{BTreeSet, HashMap},
    str::FromStr,
    time::Duration,
};

const DEFAULT_GAMMA_BASE_URL: &str = "https://gamma-api.polymarket.com";
const DEFAULT_CLOB_BASE_URL: &str = "https://clob.polymarket.com";
const DEFAULT_PAGE_LIMIT: usize = 500;
const DEFAULT_BOOK_BATCH_SIZE: usize = 500;
const RESOLUTION_WIN_PRICE_THRESHOLD: f64 = 0.99;
const RESOLUTION_LOSS_PRICE_THRESHOLD: f64 = 0.01;
pub const SNAPSHOT_SOURCE: &str = "polymarket_gamma_clob";

#[derive(Debug, Clone)]
pub struct PolymarketClient {
    http: Client,
    gamma_base_url: String,
    clob_base_url: String,
    page_limit: usize,
    book_batch_size: usize,
    market_limit: Option<usize>,
}

impl PolymarketClient {
    pub fn new() -> Result<Self> {
        let http = Client::builder()
            .timeout(Duration::from_secs(30))
            .user_agent("satearn/0.1.0")
            .build()
            .context("failed to build HTTP client")?;

        Ok(Self {
            http,
            gamma_base_url: DEFAULT_GAMMA_BASE_URL.to_string(),
            clob_base_url: DEFAULT_CLOB_BASE_URL.to_string(),
            page_limit: DEFAULT_PAGE_LIMIT,
            book_batch_size: DEFAULT_BOOK_BATCH_SIZE,
            market_limit: None,
        })
    }

    pub fn with_market_limit(mut self, market_limit: Option<usize>) -> Self {
        self.market_limit = market_limit.filter(|limit| *limit > 0);
        self
    }

    pub fn fetch_active_markets(&self) -> Result<PolymarketSyncResult> {
        let fetched_at = Utc::now();
        let raw_markets = self.fetch_gamma_markets()?;
        let raw_market_count = raw_markets.len();
        let token_ids = collect_token_ids(&raw_markets);
        let books_by_token = self.fetch_books_by_token(&token_ids)?;
        let normalized = normalize_markets(&raw_markets, &books_by_token, fetched_at);
        let normalized_market_count = normalized.len();

        Ok(PolymarketSyncResult {
            fetched_at,
            raw_market_count,
            normalized_market_count,
            skipped_market_count: raw_market_count.saturating_sub(normalized_market_count),
            markets: normalized,
        })
    }

    pub fn fetch_resolutions_for_market_ids(
        &self,
        market_ids: &[String],
    ) -> Result<PolymarketResolutionSyncResult> {
        let fetched_at = Utc::now();
        let mut resolutions = Vec::new();
        let mut unresolved_market_ids = Vec::new();
        let mut missing_market_ids = Vec::new();
        let mut audit = Vec::new();
        let mut seen = BTreeSet::new();

        for market_id in market_ids {
            if !seen.insert(market_id.clone()) {
                continue;
            }

            match self.fetch_gamma_market_by_id(market_id)? {
                Some(raw_market) => {
                    match infer_binary_resolution_with_audit(&raw_market, fetched_at) {
                        (Some(resolution), audit_record) => {
                            resolutions.push(resolution);
                            audit.push(audit_record);
                        }
                        (None, audit_record) => {
                            unresolved_market_ids.push(market_id.clone());
                            audit.push(audit_record);
                        }
                    }
                }
                None => {
                    missing_market_ids.push(market_id.clone());
                    audit.push(ResolutionAuditRecord {
                        market_id: market_id.clone(),
                        status: ResolutionAuditStatus::Missing,
                        detail: "Gamma market lookup returned 404".to_string(),
                    });
                }
            }
        }

        Ok(PolymarketResolutionSyncResult {
            fetched_at,
            markets_checked: seen.len(),
            resolutions,
            unresolved_market_ids,
            missing_market_ids,
            audit,
        })
    }

    fn fetch_gamma_markets(&self) -> Result<Vec<GammaMarket>> {
        let mut all_markets = Vec::new();
        let mut after_cursor: Option<String> = None;
        let mut seen_cursors = BTreeSet::new();

        loop {
            let mut request = self
                .http
                .get(format!("{}/markets/keyset", self.gamma_base_url));
            let page_limit = self
                .market_limit
                .map(|limit| limit.saturating_sub(all_markets.len()).min(self.page_limit))
                .unwrap_or(self.page_limit);

            if page_limit == 0 {
                break;
            }

            request = request.query(&[
                ("limit", page_limit.to_string()),
                ("closed", "false".to_string()),
                ("include_tag", "true".to_string()),
            ]);

            if let Some(cursor) = &after_cursor {
                request = request.query(&[("after_cursor", cursor)]);
            }

            let response = request
                .send()
                .context("failed to fetch Polymarket markets from Gamma API")?
                .error_for_status()
                .context("Gamma API returned an error for /markets/keyset")?;

            let page: GammaMarketsPage = response
                .json()
                .context("failed to decode Gamma API market response")?;

            if page.markets.is_empty() {
                break;
            }

            all_markets.extend(page.markets.into_iter().filter(is_active_market));

            if let Some(limit) = self.market_limit {
                if all_markets.len() >= limit {
                    all_markets.truncate(limit);
                    break;
                }
            }

            match page.next_cursor.filter(|cursor| !cursor.trim().is_empty()) {
                Some(next_cursor) => {
                    if !seen_cursors.insert(next_cursor.clone()) {
                        bail!("Gamma API returned a repeated cursor while paging markets");
                    }
                    after_cursor = Some(next_cursor);
                }
                None => break,
            }
        }

        Ok(all_markets)
    }

    fn fetch_gamma_market_by_id(&self, market_id: &str) -> Result<Option<GammaMarket>> {
        let response = self
            .http
            .get(format!("{}/markets/{}", self.gamma_base_url, market_id))
            .send()
            .with_context(|| format!("failed to fetch Polymarket market {market_id}"))?;

        if response.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }

        let market = response
            .error_for_status()
            .with_context(|| format!("Gamma API returned an error for market {market_id}"))?
            .json()
            .with_context(|| format!("failed to decode Gamma API market {market_id}"))?;

        Ok(Some(market))
    }

    fn fetch_books_by_token(&self, token_ids: &[String]) -> Result<HashMap<String, ClobBook>> {
        let mut books = HashMap::new();

        for chunk in token_ids.chunks(self.book_batch_size) {
            let request_body = chunk
                .iter()
                .map(|token_id| ClobBookRequest {
                    token_id: token_id.clone(),
                })
                .collect::<Vec<_>>();

            let response = self
                .http
                .post(format!("{}/books", self.clob_base_url))
                .json(&request_body)
                .send()
                .context("failed to fetch Polymarket order books from CLOB API")?
                .error_for_status()
                .context("CLOB API returned an error for /books")?;

            let batch_books: Vec<ClobBook> = response
                .json()
                .context("failed to decode CLOB order book response")?;

            for book in batch_books {
                books.insert(book.asset_id.clone(), book);
            }
        }

        Ok(books)
    }
}

#[derive(Debug, Clone)]
pub struct PolymarketSyncResult {
    pub fetched_at: DateTime<Utc>,
    pub raw_market_count: usize,
    pub normalized_market_count: usize,
    pub skipped_market_count: usize,
    pub markets: Vec<Market>,
}

#[derive(Debug, Clone)]
pub struct PolymarketResolutionSyncResult {
    pub fetched_at: DateTime<Utc>,
    pub markets_checked: usize,
    pub resolutions: Vec<ResolutionRecord>,
    pub unresolved_market_ids: Vec<String>,
    pub missing_market_ids: Vec<String>,
    pub audit: Vec<ResolutionAuditRecord>,
}

impl PolymarketSyncResult {
    pub fn into_snapshot(self) -> MarketSnapshot {
        MarketSnapshot::new(SNAPSHOT_SOURCE, self.fetched_at, self.markets)
    }
}

fn is_active_market(market: &GammaMarket) -> bool {
    if market.closed.unwrap_or(false) || market.archived.unwrap_or(false) {
        return false;
    }

    market.active.unwrap_or(false)
        || market.accepting_orders.unwrap_or(false)
        || market.enable_order_book.unwrap_or(false)
}

fn collect_token_ids(markets: &[GammaMarket]) -> Vec<String> {
    let mut token_ids = BTreeSet::new();

    for market in markets {
        for token_id in parse_string_array(market.clob_token_ids.as_deref()) {
            if !token_id.trim().is_empty() {
                token_ids.insert(token_id);
            }
        }
    }

    token_ids.into_iter().collect()
}

fn normalize_markets(
    raw_markets: &[GammaMarket],
    books_by_token: &HashMap<String, ClobBook>,
    fetched_at: DateTime<Utc>,
) -> Vec<Market> {
    raw_markets
        .iter()
        .filter_map(|raw_market| normalize_market(raw_market, books_by_token, fetched_at).ok())
        .collect()
}

fn normalize_market(
    raw_market: &GammaMarket,
    books_by_token: &HashMap<String, ClobBook>,
    fetched_at: DateTime<Utc>,
) -> Result<Market> {
    let market_id = raw_market
        .id
        .clone()
        .ok_or_else(|| anyhow!("market missing id"))?;
    let title = clean_string(raw_market.question.clone())
        .or_else(|| {
            raw_market
                .events
                .iter()
                .find_map(|event| clean_string(event.title.clone()))
        })
        .ok_or_else(|| anyhow!("market {market_id} missing question"))?;
    let end_time = first_datetime(
        raw_market.end_date_iso.as_deref(),
        raw_market.end_date.as_deref(),
        raw_market
            .events
            .iter()
            .filter_map(|event| event.end_date.as_deref()),
    )
    .ok_or_else(|| anyhow!("market {market_id} missing end time"))?;

    let market_description = clean_string(raw_market.description.clone());
    let event_description = raw_market
        .events
        .iter()
        .find_map(|event| clean_string(event.description.clone()));
    let description = market_description
        .clone()
        .or_else(|| event_description.clone())
        .unwrap_or_else(|| title.clone());

    let rules_text = select_rules_text(market_description.as_deref(), event_description.as_deref());
    let resolution_source = clean_string(raw_market.resolution_source.clone()).or_else(|| {
        raw_market
            .events
            .iter()
            .find_map(|event| clean_string(event.resolution_source.clone()))
    });
    let category = select_category(raw_market);
    let tags = collect_tags(raw_market);
    let pricing = extract_binary_prices(raw_market, books_by_token);
    let quote = build_quote_quality(&pricing);
    let settlement_notes = build_settlement_notes(raw_market, resolution_source.as_deref());
    let liquidity = raw_market
        .liquidity_num
        .or_else(|| raw_market.liquidity.as_deref().and_then(parse_f64))
        .unwrap_or(0.0);
    let volume = raw_market
        .volume_num
        .or_else(|| raw_market.volume.as_deref().and_then(parse_f64))
        .unwrap_or(0.0);

    Ok(Market {
        market_id,
        title,
        description,
        category,
        end_time,
        resolution_source,
        rules_text,
        settlement_notes,
        yes_bid: pricing.yes_bid,
        yes_ask: pricing.yes_ask,
        no_bid: pricing.no_bid,
        no_ask: pricing.no_ask,
        liquidity,
        volume,
        tags,
        observed_at: Some(fetched_at),
        resolved_outcome: None,
        quote: Some(quote),
    })
}

fn select_rules_text(
    market_description: Option<&str>,
    event_description: Option<&str>,
) -> Option<String> {
    match (market_description, event_description) {
        (Some(market_description), Some(event_description))
            if market_description != event_description =>
        {
            Some(event_description.to_string())
        }
        (None, Some(event_description)) => Some(event_description.to_string()),
        _ => None,
    }
}

fn select_category(raw_market: &GammaMarket) -> Option<MarketCategory> {
    let raw_category = raw_market
        .category
        .as_deref()
        .or_else(|| {
            raw_market
                .events
                .iter()
                .find_map(|event| event.category.as_deref())
        })
        .or_else(|| {
            raw_market
                .events
                .iter()
                .find_map(|event| event.subcategory.as_deref())
        });

    normalize_category(raw_category)
}

fn normalize_category(raw_category: Option<&str>) -> Option<MarketCategory> {
    let category = clean_string(raw_category.map(ToOwned::to_owned))?;
    let normalized = category.to_ascii_lowercase();

    if let Ok(category) = MarketCategory::from_str(&normalized) {
        return Some(category);
    }

    if contains_any(&normalized, &["crypto", "bitcoin", "ethereum", "defi"]) {
        Some(MarketCategory::Crypto)
    } else if contains_any(
        &normalized,
        &["politics", "election", "government", "policy", "political"],
    ) {
        Some(MarketCategory::Politics)
    } else if contains_any(&normalized, &["sports", "sport", "nba", "nfl", "soccer"]) {
        Some(MarketCategory::Sports)
    } else if contains_any(
        &normalized,
        &[
            "macro",
            "economics",
            "economic",
            "inflation",
            "rates",
            "fed",
        ],
    ) {
        Some(MarketCategory::Macro)
    } else if contains_any(&normalized, &["news", "world", "misc"]) {
        Some(MarketCategory::Misc)
    } else {
        None
    }
}

fn collect_tags(raw_market: &GammaMarket) -> Vec<String> {
    let mut tags = BTreeSet::new();

    for value in raw_market
        .tags
        .iter()
        .flat_map(tag_candidates)
        .chain(raw_market.events.iter().flat_map(event_tag_candidates))
        .chain(raw_market.category.iter().cloned())
        .chain(
            raw_market
                .events
                .iter()
                .filter_map(|event| event.category.clone()),
        )
        .chain(
            raw_market
                .events
                .iter()
                .filter_map(|event| event.subcategory.clone()),
        )
    {
        let cleaned = value.trim();
        if !cleaned.is_empty() {
            tags.insert(cleaned.to_string());
        }
    }

    tags.into_iter().collect()
}

fn tag_candidates(tag: &GammaTag) -> Vec<String> {
    [tag.label.clone(), tag.slug.clone()]
        .into_iter()
        .flatten()
        .collect()
}

fn event_tag_candidates(event: &GammaEvent) -> Vec<String> {
    event.tags.iter().flat_map(tag_candidates).collect()
}

fn build_settlement_notes(
    raw_market: &GammaMarket,
    resolution_source: Option<&str>,
) -> Option<String> {
    let mut notes = Vec::new();

    if let Some(resolution_source) = resolution_source {
        notes.push(format!("Resolution source: {resolution_source}"));
    }

    let outcomes = parse_string_array(raw_market.outcomes.as_deref());
    if outcomes.len() == 2
        && (!outcomes[0].eq_ignore_ascii_case("yes") || !outcomes[1].eq_ignore_ascii_case("no"))
    {
        notes.push(format!(
            "Raw outcomes from Polymarket: {} / {}",
            outcomes[0], outcomes[1]
        ));
    }

    (!notes.is_empty()).then(|| notes.join(" | "))
}

fn extract_binary_prices(
    raw_market: &GammaMarket,
    books_by_token: &HashMap<String, ClobBook>,
) -> BinaryPrices {
    let outcomes = parse_string_array(raw_market.outcomes.as_deref());
    let token_ids = parse_string_array(raw_market.clob_token_ids.as_deref());
    let outcome_prices = parse_float_array(raw_market.outcome_prices.as_deref());
    let mapping = build_binary_mapping(&outcomes, &token_ids);

    let yes_book = mapping
        .yes_token_id
        .as_deref()
        .and_then(|token_id| books_by_token.get(token_id));
    let no_book = mapping
        .no_token_id
        .as_deref()
        .and_then(|token_id| books_by_token.get(token_id));

    let yes_mid = mapping
        .yes_index
        .and_then(|index| outcome_prices.get(index).copied());
    let no_mid = mapping
        .no_index
        .and_then(|index| outcome_prices.get(index).copied());

    let has_yes_book = yes_book.is_some();
    let has_no_book = no_book.is_some();
    let has_gamma_fallback = raw_market.best_bid.is_some()
        || raw_market.best_ask.is_some()
        || yes_mid.is_some()
        || no_mid.is_some();
    let source = match (has_yes_book, has_no_book, has_gamma_fallback) {
        (true, true, _) => "clob_book",
        (true, false, _) | (false, true, _) => "partial_clob_book",
        (false, false, true) => "gamma_fallback",
        (false, false, false) => "missing",
    };

    BinaryPrices {
        yes_bid: yes_book
            .and_then(|book| book.best_bid())
            .or(raw_market.best_bid)
            .or(yes_mid)
            .unwrap_or(0.0),
        yes_ask: yes_book
            .and_then(|book| book.best_ask())
            .or(raw_market.best_ask)
            .or(yes_mid)
            .unwrap_or(0.0),
        no_bid: no_book
            .and_then(|book| book.best_bid())
            .or(no_mid)
            .unwrap_or(0.0),
        no_ask: no_book
            .and_then(|book| book.best_ask())
            .or(no_mid)
            .unwrap_or(0.0),
        has_yes_book,
        has_no_book,
        source: source.to_string(),
    }
}

#[cfg(test)]
fn infer_binary_resolution(
    raw_market: &GammaMarket,
    fetched_at: DateTime<Utc>,
) -> Option<ResolutionRecord> {
    infer_binary_resolution_with_audit(raw_market, fetched_at).0
}

fn infer_binary_resolution_with_audit(
    raw_market: &GammaMarket,
    fetched_at: DateTime<Utc>,
) -> (Option<ResolutionRecord>, ResolutionAuditRecord) {
    let market_id = raw_market
        .id
        .clone()
        .unwrap_or_else(|| "unknown".to_string());

    if !raw_market.closed.unwrap_or(false) {
        return (
            None,
            ResolutionAuditRecord {
                market_id,
                status: ResolutionAuditStatus::Open,
                detail: "market is not closed".to_string(),
            },
        );
    }

    let outcomes = parse_string_array(raw_market.outcomes.as_deref());
    let prices = parse_float_array(raw_market.outcome_prices.as_deref());
    let Some(yes_index) = outcomes
        .iter()
        .position(|outcome| outcome.eq_ignore_ascii_case("yes"))
    else {
        return (
            None,
            ResolutionAuditRecord {
                market_id,
                status: ResolutionAuditStatus::NonBinary,
                detail: format!("outcomes are not binary YES/NO: {}", outcomes.join("/")),
            },
        );
    };
    let Some(no_index) = outcomes
        .iter()
        .position(|outcome| outcome.eq_ignore_ascii_case("no"))
    else {
        return (
            None,
            ResolutionAuditRecord {
                market_id,
                status: ResolutionAuditStatus::NonBinary,
                detail: format!("outcomes are not binary YES/NO: {}", outcomes.join("/")),
            },
        );
    };
    let Some(yes_price) = prices.get(yes_index).copied() else {
        return (
            None,
            ResolutionAuditRecord {
                market_id,
                status: ResolutionAuditStatus::Ambiguous,
                detail: "missing YES outcome price".to_string(),
            },
        );
    };
    let Some(no_price) = prices.get(no_index).copied() else {
        return (
            None,
            ResolutionAuditRecord {
                market_id,
                status: ResolutionAuditStatus::Ambiguous,
                detail: "missing NO outcome price".to_string(),
            },
        );
    };
    let outcome = if yes_price >= RESOLUTION_WIN_PRICE_THRESHOLD
        && no_price <= RESOLUTION_LOSS_PRICE_THRESHOLD
    {
        MarketOutcome::Yes
    } else if no_price >= RESOLUTION_WIN_PRICE_THRESHOLD
        && yes_price <= RESOLUTION_LOSS_PRICE_THRESHOLD
    {
        MarketOutcome::No
    } else {
        return (
            None,
            ResolutionAuditRecord {
                market_id,
                status: ResolutionAuditStatus::Ambiguous,
                detail: format!(
                    "closed binary market has ambiguous outcome prices yes={yes_price:.6} no={no_price:.6}"
                ),
            },
        );
    };

    let resolution = ResolutionRecord {
        market_id: market_id.clone(),
        outcome,
        source: "polymarket_gamma_outcome_prices".to_string(),
        resolved_at: raw_market
            .closed_time
            .as_deref()
            .and_then(parse_datetime)
            .or(Some(fetched_at)),
        confidence: yes_price.max(no_price).clamp(0.0, 1.0),
    };

    (
        Some(resolution),
        ResolutionAuditRecord {
            market_id,
            status: ResolutionAuditStatus::Resolved,
            detail: format!("resolved from outcome prices yes={yes_price:.6} no={no_price:.6}"),
        },
    )
}

fn build_quote_quality(pricing: &BinaryPrices) -> QuoteQuality {
    let yes_spread = price_spread(pricing.yes_bid, pricing.yes_ask);
    let no_spread = price_spread(pricing.no_bid, pricing.no_ask);
    let combined_ask =
        valid_price(pricing.yes_ask).and_then(|yes| valid_price(pricing.no_ask).map(|no| yes + no));
    let combined_bid =
        valid_price(pricing.yes_bid).and_then(|yes| valid_price(pricing.no_bid).map(|no| yes + no));
    let mut warnings = Vec::new();

    if !pricing.has_yes_book || !pricing.has_no_book {
        warnings.push("missing complete CLOB book".to_string());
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

    let has_valid_book = pricing.has_yes_book
        && pricing.has_no_book
        && yes_spread.is_some()
        && no_spread.is_some()
        && combined_ask.is_some_and(|value| value <= 1.25)
        && combined_bid.is_some_and(|value| value >= 0.75);

    QuoteQuality {
        source: pricing.source.clone(),
        has_valid_book,
        yes_spread,
        no_spread,
        combined_ask,
        combined_bid,
        warning: (!warnings.is_empty()).then(|| warnings.join("; ")),
    }
}

fn build_binary_mapping(outcomes: &[String], token_ids: &[String]) -> BinaryMapping {
    let mut mapping = BinaryMapping::default();

    for (index, outcome) in outcomes.iter().enumerate() {
        let token_id = token_ids.get(index).cloned();
        match outcome.to_ascii_lowercase().as_str() {
            "yes" => {
                mapping.yes_index = Some(index);
                mapping.yes_token_id = token_id;
            }
            "no" => {
                mapping.no_index = Some(index);
                mapping.no_token_id = token_id;
            }
            _ => {}
        }
    }

    if mapping.yes_index.is_none() && outcomes.len() >= 1 {
        mapping.yes_index = Some(0);
        mapping.yes_token_id = token_ids.first().cloned();
    }

    if mapping.no_index.is_none() && outcomes.len() >= 2 {
        mapping.no_index = Some(1);
        mapping.no_token_id = token_ids.get(1).cloned();
    }

    mapping
}

fn parse_string_array(raw: Option<&str>) -> Vec<String> {
    let Some(raw) = raw.map(str::trim).filter(|raw| !raw.is_empty()) else {
        return Vec::new();
    };

    serde_json::from_str::<Vec<String>>(raw).unwrap_or_else(|_| {
        raw.trim_matches(|ch| ch == '[' || ch == ']')
            .split(',')
            .map(|value| value.trim().trim_matches('"').to_string())
            .filter(|value| !value.is_empty())
            .collect()
    })
}

fn parse_float_array(raw: Option<&str>) -> Vec<f64> {
    parse_string_array(raw)
        .into_iter()
        .filter_map(|value| parse_f64(&value))
        .collect()
}

fn first_datetime<'a>(
    primary: Option<&'a str>,
    secondary: Option<&'a str>,
    fallbacks: impl IntoIterator<Item = &'a str>,
) -> Option<DateTime<Utc>> {
    primary
        .into_iter()
        .chain(secondary)
        .chain(fallbacks)
        .find_map(parse_datetime)
}

fn parse_datetime(raw: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(raw)
        .or_else(|_| DateTime::parse_from_str(raw, "%Y-%m-%d %H:%M:%S%#z"))
        .ok()
        .map(|date_time| date_time.with_timezone(&Utc))
}

fn parse_f64(raw: &str) -> Option<f64> {
    raw.trim().parse::<f64>().ok()
}

fn clean_string(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn contains_any(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| haystack.contains(needle))
}

#[derive(Debug, Default)]
struct BinaryMapping {
    yes_index: Option<usize>,
    no_index: Option<usize>,
    yes_token_id: Option<String>,
    no_token_id: Option<String>,
}

#[derive(Debug, Default)]
struct BinaryPrices {
    yes_bid: f64,
    yes_ask: f64,
    no_bid: f64,
    no_ask: f64,
    has_yes_book: bool,
    has_no_book: bool,
    source: String,
}

#[derive(Debug, Deserialize)]
struct GammaMarketsPage {
    #[serde(default)]
    markets: Vec<GammaMarket>,
    #[serde(default)]
    next_cursor: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct GammaMarket {
    #[serde(default, deserialize_with = "deserialize_option_string")]
    id: Option<String>,
    #[serde(default)]
    question: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    resolution_source: Option<String>,
    #[serde(default)]
    end_date: Option<String>,
    #[serde(default)]
    end_date_iso: Option<String>,
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    liquidity: Option<String>,
    #[serde(default, deserialize_with = "deserialize_option_f64")]
    liquidity_num: Option<f64>,
    #[serde(default)]
    volume: Option<String>,
    #[serde(default, deserialize_with = "deserialize_option_f64")]
    volume_num: Option<f64>,
    #[serde(default)]
    outcomes: Option<String>,
    #[serde(default)]
    outcome_prices: Option<String>,
    #[serde(default)]
    active: Option<bool>,
    #[serde(default)]
    closed: Option<bool>,
    #[serde(default)]
    closed_time: Option<String>,
    #[serde(default)]
    archived: Option<bool>,
    #[serde(default)]
    enable_order_book: Option<bool>,
    #[serde(default)]
    accepting_orders: Option<bool>,
    #[serde(default)]
    clob_token_ids: Option<String>,
    #[serde(default, deserialize_with = "deserialize_option_f64")]
    best_bid: Option<f64>,
    #[serde(default, deserialize_with = "deserialize_option_f64")]
    best_ask: Option<f64>,
    #[serde(default)]
    tags: Vec<GammaTag>,
    #[serde(default)]
    events: Vec<GammaEvent>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct GammaEvent {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    resolution_source: Option<String>,
    #[serde(default)]
    end_date: Option<String>,
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    subcategory: Option<String>,
    #[serde(default)]
    tags: Vec<GammaTag>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct GammaTag {
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    slug: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct ClobBookRequest {
    token_id: String,
}

#[derive(Debug, Deserialize)]
struct ClobBook {
    asset_id: String,
    #[serde(default)]
    bids: Vec<ClobOrderLevel>,
    #[serde(default)]
    asks: Vec<ClobOrderLevel>,
}

impl ClobBook {
    fn best_bid(&self) -> Option<f64> {
        self.bids
            .iter()
            .filter_map(|level| level.price)
            .filter(|price| is_valid_price(*price))
            .max_by(|left, right| left.partial_cmp(right).unwrap_or(std::cmp::Ordering::Equal))
    }

    fn best_ask(&self) -> Option<f64> {
        self.asks
            .iter()
            .filter_map(|level| level.price)
            .filter(|price| is_valid_price(*price))
            .min_by(|left, right| left.partial_cmp(right).unwrap_or(std::cmp::Ordering::Equal))
    }
}

#[derive(Debug, Deserialize)]
struct ClobOrderLevel {
    #[serde(default, deserialize_with = "deserialize_option_f64")]
    price: Option<f64>,
}

fn deserialize_option_string<'de, D>(
    deserializer: D,
) -> std::result::Result<Option<String>, D::Error>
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
    Ok(value.map(|value| match value {
        Value::String(value) => value,
        Value::Integer(value) => value.to_string(),
        Value::Unsigned(value) => value.to_string(),
        Value::Float(value) => value.to_string(),
    }))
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

#[cfg(test)]
mod tests {
    use super::{
        infer_binary_resolution, normalize_market, parse_datetime, parse_string_array, ClobBook,
        GammaMarket, GammaMarketsPage, HashMap, MarketCategory, MarketOutcome, Utc,
    };
    use crate::adapters::polymarket::parse_float_array;

    const GAMMA_FIXTURE: &str = include_str!("../../tests/fixtures/polymarket_markets_keyset.json");
    const BOOKS_FIXTURE: &str = include_str!("../../tests/fixtures/polymarket_books.json");

    #[test]
    fn gamma_fixture_deserializes() {
        let page: GammaMarketsPage = serde_json::from_str(GAMMA_FIXTURE).unwrap();
        assert_eq!(page.markets.len(), 2);
        assert_eq!(page.next_cursor.as_deref(), Some("cursor_2"));
        assert_eq!(
            page.markets[0].question.as_deref(),
            Some("Will Bitcoin close above $100,000 on June 30, 2026?")
        );
        assert_eq!(
            parse_string_array(page.markets[0].clob_token_ids.as_deref()),
            vec!["yes-token-btc".to_string(), "no-token-btc".to_string()]
        );
        assert_eq!(
            parse_float_array(page.markets[0].outcome_prices.as_deref()),
            vec![0.44, 0.56]
        );
    }

    #[test]
    fn normalization_maps_books_into_binary_market_schema() {
        let page: GammaMarketsPage = serde_json::from_str(GAMMA_FIXTURE).unwrap();
        let books: Vec<ClobBook> = serde_json::from_str(BOOKS_FIXTURE).unwrap();
        let books_by_token = books
            .into_iter()
            .map(|book| (book.asset_id.clone(), book))
            .collect::<HashMap<_, _>>();

        let market = normalize_market(&page.markets[0], &books_by_token, Utc::now()).unwrap();

        assert_eq!(market.market_id, "101");
        assert_eq!(
            market.title,
            "Will Bitcoin close above $100,000 on June 30, 2026?"
        );
        assert_eq!(market.category, Some(MarketCategory::Crypto));
        assert_eq!(market.yes_bid, 0.43);
        assert_eq!(market.yes_ask, 0.45);
        assert_eq!(market.no_bid, 0.55);
        assert_eq!(market.no_ask, 0.57);
        assert_eq!(
            market.quote.as_ref().map(|quote| quote.source.as_str()),
            Some("clob_book")
        );
        assert_eq!(
            market.quote.as_ref().map(|quote| quote.has_valid_book),
            Some(true)
        );
        assert!((market.max_side_spread().unwrap() - 0.02).abs() < 1e-9);
        assert_eq!(market.observed_at.is_some(), true);
        assert!(market
            .settlement_notes
            .as_deref()
            .unwrap_or_default()
            .contains("Resolution source"));
    }

    #[test]
    fn infers_binary_resolution_from_closed_outcome_prices() {
        let raw_market: GammaMarket = serde_json::from_str(
            r#"{
                "id": "resolved-yes",
                "question": "Will this resolve yes?",
                "closed": true,
                "closedTime": "2026-04-25 12:00:00+00",
                "outcomes": "[\"Yes\", \"No\"]",
                "outcomePrices": "[\"0.999998\", \"0.000002\"]"
            }"#,
        )
        .unwrap();

        let resolution = infer_binary_resolution(&raw_market, Utc::now()).unwrap();

        assert_eq!(resolution.market_id, "resolved-yes");
        assert_eq!(resolution.outcome, MarketOutcome::Yes);
        assert!(resolution.confidence > 0.99);
        assert!(resolution.resolved_at.is_some());
    }

    #[test]
    fn skips_ambiguous_or_non_binary_resolution_data() {
        let ambiguous: GammaMarket = serde_json::from_str(
            r#"{
                "id": "ambiguous",
                "closed": true,
                "outcomes": "[\"Yes\", \"No\"]",
                "outcomePrices": "[\"0\", \"0\"]"
            }"#,
        )
        .unwrap();
        let non_binary: GammaMarket = serde_json::from_str(
            r#"{
                "id": "non-binary",
                "closed": true,
                "outcomes": "[\"A\", \"B\"]",
                "outcomePrices": "[\"1\", \"0\"]"
            }"#,
        )
        .unwrap();

        assert!(infer_binary_resolution(&ambiguous, Utc::now()).is_none());
        assert!(infer_binary_resolution(&non_binary, Utc::now()).is_none());
    }

    #[test]
    fn parses_gamma_closed_time_format() {
        let parsed = parse_datetime("2026-04-25 12:00:00+00").unwrap();

        assert_eq!(parsed.to_rfc3339(), "2026-04-25T12:00:00+00:00");
    }
}
