use crate::{
    schema::MarketCategory,
    signals::{ExternalSignal, SignalDirection, SignalSnapshot},
};
use anyhow::{anyhow, bail, Context, Result};
use chrono::{DateTime, NaiveDate, Utc};
use reqwest::blocking::Client;
use serde::Deserialize;
use serde_json::json;
use std::collections::HashMap;

const USER_AGENT: &str = "satearn/0.1 external-signal-sync";
const COINGECKO_SIMPLE_PRICE_URL: &str = "https://api.coingecko.com/api/v3/simple/price";
const BLS_TIMESERIES_URL: &str = "https://api.bls.gov/publicAPI/v2/timeseries/data";
const THE_ODDS_API_URL: &str = "https://api.the-odds-api.com/v4/sports";
const NEWS_API_URL: &str = "https://newsapi.org/v2/everything";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExternalSignalSource {
    Crypto,
    Macro,
    Sports,
    Politics,
    News,
}

pub struct ExternalDataClient {
    http: Client,
}

impl ExternalDataClient {
    pub fn new() -> Result<Self> {
        let http = Client::builder()
            .user_agent(USER_AGENT)
            .build()
            .context("failed to build external data HTTP client")?;
        Ok(Self { http })
    }

    pub fn fetch_crypto_prices(&self, ids: &[String]) -> Result<SignalSnapshot> {
        let ids = if ids.is_empty() {
            vec![
                "bitcoin".to_string(),
                "ethereum".to_string(),
                "solana".to_string(),
            ]
        } else {
            ids.to_vec()
        };
        let fetched_at = Utc::now();
        let response = self
            .http
            .get(COINGECKO_SIMPLE_PRICE_URL)
            .query(&[
                ("ids", ids.join(",")),
                ("vs_currencies", "usd".to_string()),
                ("include_24hr_change", "true".to_string()),
            ])
            .send()
            .context("failed to fetch CoinGecko simple price data")?
            .error_for_status()
            .context("CoinGecko simple price returned an error status")?
            .json::<HashMap<String, CoinGeckoPrice>>()
            .context("failed to parse CoinGecko simple price response")?;

        Ok(parse_coingecko_prices(response, fetched_at))
    }

    pub fn fetch_bls_macro_series(&self, series_ids: &[String]) -> Result<SignalSnapshot> {
        let series_ids = if series_ids.is_empty() {
            vec!["CUUR0000SA0".to_string()]
        } else {
            series_ids.to_vec()
        };
        let fetched_at = Utc::now();
        let response = self
            .http
            .post(BLS_TIMESERIES_URL)
            .json(&json!({ "seriesid": series_ids }))
            .send()
            .context("failed to fetch BLS time-series data")?
            .error_for_status()
            .context("BLS time-series API returned an error status")?
            .json::<BlsResponse>()
            .context("failed to parse BLS time-series response")?;

        parse_bls_response(response, fetched_at)
    }

    pub fn fetch_sports_odds(&self, sport: &str, api_key: &str) -> Result<SignalSnapshot> {
        if api_key.trim().is_empty() {
            bail!("sports odds sync requires --api-key or THE_ODDS_API_KEY");
        }

        let fetched_at = Utc::now();
        let url = format!("{THE_ODDS_API_URL}/{sport}/odds");
        let response = self
            .http
            .get(url)
            .query(&[
                ("apiKey", api_key.to_string()),
                ("regions", "us".to_string()),
                ("markets", "h2h".to_string()),
                ("oddsFormat", "decimal".to_string()),
            ])
            .send()
            .context("failed to fetch sports odds")?
            .error_for_status()
            .context("sports odds API returned an error status")?
            .json::<Vec<SportsEvent>>()
            .context("failed to parse sports odds response")?;

        Ok(parse_sports_odds(response, fetched_at, sport))
    }

    pub fn fetch_news_events(&self, query: &str, api_key: &str) -> Result<SignalSnapshot> {
        self.fetch_news_events_for_category(query, api_key, MarketCategory::Misc, "news_events")
    }

    pub fn fetch_politics_news(&self, query: &str, api_key: &str) -> Result<SignalSnapshot> {
        let query = if query.trim().is_empty() {
            "election OR polling OR president OR congress OR nomination"
        } else {
            query
        };
        self.fetch_news_events_for_category(
            query,
            api_key,
            MarketCategory::Politics,
            "politics_news",
        )
    }

    pub fn fetch_business_news(&self, query: &str, api_key: &str) -> Result<SignalSnapshot> {
        let query = if query.trim().is_empty() {
            "merger OR acquisition OR antitrust OR IPO OR earnings OR bankruptcy"
        } else {
            query
        };
        self.fetch_news_events_for_category(query, api_key, MarketCategory::Misc, "business_news")
    }

    pub fn fetch_news_events_for_category(
        &self,
        query: &str,
        api_key: &str,
        category: MarketCategory,
        snapshot_source: &str,
    ) -> Result<SignalSnapshot> {
        if query.trim().is_empty() {
            bail!("news sync requires --query");
        }

        if api_key.trim().is_empty() {
            bail!("news sync requires --api-key or NEWS_API_KEY");
        }

        let fetched_at = Utc::now();
        let response = self
            .http
            .get(NEWS_API_URL)
            .query(&[
                ("q", query.to_string()),
                ("sortBy", "publishedAt".to_string()),
                ("pageSize", "50".to_string()),
                ("apiKey", api_key.to_string()),
            ])
            .send()
            .context("failed to fetch news events")?
            .error_for_status()
            .context("news API returned an error status")?
            .json::<NewsApiResponse>()
            .context("failed to parse news API response")?;

        Ok(parse_news_response(
            response,
            fetched_at,
            query,
            category,
            snapshot_source,
        ))
    }
}

#[derive(Debug, Deserialize)]
pub struct CoinGeckoPrice {
    #[serde(default)]
    usd: Option<f64>,
    #[serde(default, rename = "usd_24h_change")]
    usd_24h_change: Option<f64>,
}

pub fn parse_coingecko_prices(
    response: HashMap<String, CoinGeckoPrice>,
    fetched_at: DateTime<Utc>,
) -> SignalSnapshot {
    let signals = response
        .into_iter()
        .filter_map(|(id, price)| {
            let usd = price.usd?;
            let change = price.usd_24h_change.unwrap_or_default();
            let magnitude = (change.abs() / 100.0 * 0.20).clamp(0.002, 0.025);
            let direction = if change > 0.25 {
                SignalDirection::SupportsYes
            } else if change < -0.25 {
                SignalDirection::SupportsNo
            } else {
                SignalDirection::Neutral
            };
            let keywords = crypto_keywords(&id);

            Some(ExternalSignal {
                source: "coingecko".to_string(),
                category: MarketCategory::Crypto,
                key: id.clone(),
                label: format!("{id} USD spot and 24h momentum"),
                observed_at: fetched_at,
                value: Some(usd),
                unit: Some("usd".to_string()),
                direction,
                probability_delta: magnitude,
                confidence: 0.70,
                keywords,
                metadata: json!({
                    "usd_price": usd,
                    "usd_24h_change_percent": change
                }),
            })
        })
        .collect::<Vec<_>>();

    SignalSnapshot::new("coingecko_crypto_prices", fetched_at, signals)
}

fn crypto_keywords(id: &str) -> Vec<String> {
    match id {
        "bitcoin" => vec!["btc".to_string(), "bitcoin".to_string()],
        "ethereum" => vec!["eth".to_string(), "ethereum".to_string()],
        "solana" => vec!["sol".to_string(), "solana".to_string()],
        other => vec![other.to_string()],
    }
}

#[derive(Debug, Deserialize)]
pub struct BlsResponse {
    #[serde(default, rename = "Results")]
    results: Option<BlsResults>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    message: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
pub struct BlsResults {
    #[serde(default)]
    series: Vec<BlsSeries>,
}

#[derive(Debug, Deserialize)]
pub struct BlsSeries {
    #[serde(rename = "seriesID")]
    series_id: String,
    #[serde(default)]
    data: Vec<BlsObservation>,
}

#[derive(Debug, Deserialize)]
pub struct BlsObservation {
    year: String,
    period: String,
    #[serde(default, rename = "periodName")]
    _period_name: Option<String>,
    value: String,
}

pub fn parse_bls_response(
    response: BlsResponse,
    fetched_at: DateTime<Utc>,
) -> Result<SignalSnapshot> {
    if response
        .status
        .as_deref()
        .is_some_and(|status| status != "REQUEST_SUCCEEDED")
    {
        bail!(
            "BLS response status was not successful: {:?}",
            response.message.unwrap_or_default()
        );
    }

    let mut signals = Vec::new();
    let results = response
        .results
        .ok_or_else(|| anyhow!("BLS response did not include Results"))?;

    for series in results.series {
        let observations = series
            .data
            .iter()
            .filter_map(|observation| parse_bls_observation(observation).ok())
            .collect::<Vec<_>>();

        if observations.is_empty() {
            continue;
        }

        let latest = observations[0];
        let prior_year = observations.iter().find(|observation| {
            observation.year == latest.year - 1 && observation.period == latest.period
        });
        let yoy_percent = prior_year
            .map(|prior| ((latest.value / prior.value) - 1.0) * 100.0)
            .unwrap_or_default();
        let direction = if yoy_percent <= 3.0 {
            SignalDirection::SupportsYes
        } else {
            SignalDirection::SupportsNo
        };
        let probability_delta = ((3.0 - yoy_percent).abs() / 100.0).clamp(0.005, 0.025);

        signals.push(ExternalSignal {
            source: "bls".to_string(),
            category: MarketCategory::Macro,
            key: series.series_id.clone(),
            label: format!("BLS {} latest YoY estimate", series.series_id),
            observed_at: fetched_at,
            value: Some(yoy_percent),
            unit: Some("percent_yoy".to_string()),
            direction,
            probability_delta,
            confidence: 0.72,
            keywords: vec![
                "cpi".to_string(),
                "inflation".to_string(),
                "consumer price index".to_string(),
            ],
            metadata: json!({
                "latest_value": latest.value,
                "latest_year": latest.year,
                "latest_period": latest.period,
                "yoy_percent": yoy_percent
            }),
        });
    }

    Ok(SignalSnapshot::new("bls_macro_series", fetched_at, signals))
}

#[derive(Debug, Clone, Copy)]
struct ParsedBlsObservation {
    year: i32,
    period: u32,
    value: f64,
}

fn parse_bls_observation(observation: &BlsObservation) -> Result<ParsedBlsObservation> {
    let period = observation
        .period
        .trim_start_matches('M')
        .parse::<u32>()
        .context("invalid BLS period")?;
    Ok(ParsedBlsObservation {
        year: observation.year.parse().context("invalid BLS year")?,
        period,
        value: observation.value.parse().context("invalid BLS value")?,
    })
}

#[derive(Debug, Deserialize)]
pub struct SportsEvent {
    id: String,
    #[serde(default)]
    sport_key: String,
    #[serde(default)]
    home_team: String,
    #[serde(default)]
    away_team: String,
    #[serde(default)]
    commence_time: Option<String>,
    #[serde(default)]
    bookmakers: Vec<Bookmaker>,
}

#[derive(Debug, Deserialize)]
pub struct Bookmaker {
    #[serde(default)]
    title: String,
    #[serde(default)]
    markets: Vec<SportsMarket>,
}

#[derive(Debug, Deserialize)]
pub struct SportsMarket {
    #[serde(default)]
    key: String,
    #[serde(default)]
    outcomes: Vec<SportsOutcome>,
}

#[derive(Debug, Deserialize)]
pub struct SportsOutcome {
    name: String,
    price: f64,
}

pub fn parse_sports_odds(
    events: Vec<SportsEvent>,
    fetched_at: DateTime<Utc>,
    sport: &str,
) -> SignalSnapshot {
    let mut signals = Vec::new();

    for event in events {
        let h2h_outcomes = event
            .bookmakers
            .iter()
            .flat_map(|bookmaker| {
                bookmaker
                    .markets
                    .iter()
                    .filter(|market| market.key == "h2h")
                    .flat_map(|market| {
                        market
                            .outcomes
                            .iter()
                            .map(|outcome| (bookmaker.title.as_str(), outcome))
                    })
            })
            .collect::<Vec<_>>();

        if h2h_outcomes.is_empty() {
            continue;
        }

        let mut probabilities: HashMap<&str, Vec<f64>> = HashMap::new();
        for (_, outcome) in h2h_outcomes {
            if outcome.price > 1.0 {
                probabilities
                    .entry(outcome.name.as_str())
                    .or_default()
                    .push(1.0 / outcome.price);
            }
        }

        for (team, implied_values) in probabilities {
            let consensus = implied_values.iter().sum::<f64>() / implied_values.len() as f64;
            signals.push(ExternalSignal {
                source: "the_odds_api".to_string(),
                category: MarketCategory::Sports,
                key: team.to_string(),
                label: format!("Consensus sportsbook implied probability for {team}"),
                observed_at: fetched_at,
                value: Some(consensus),
                unit: Some("probability".to_string()),
                direction: SignalDirection::Neutral,
                probability_delta: 0.0,
                confidence: 0.78,
                keywords: team_keywords(team),
                metadata: json!({
                    "event_id": event.id,
                    "sport": if event.sport_key.is_empty() { sport } else { &event.sport_key },
                    "home_team": event.home_team,
                    "away_team": event.away_team,
                    "commence_time": event.commence_time,
                    "consensus_yes_probability": consensus
                }),
            });
        }
    }

    SignalSnapshot::new("sports_odds", fetched_at, signals)
}

fn team_keywords(team: &str) -> Vec<String> {
    let normalized = team.to_ascii_lowercase();
    let mut keywords = vec![normalized.clone()];
    if let Some(last_word) = normalized.split_whitespace().last() {
        keywords.push(last_word.to_string());
    }
    keywords
}

#[derive(Debug, Deserialize)]
pub struct NewsApiResponse {
    #[serde(default)]
    articles: Vec<NewsArticle>,
}

#[derive(Debug, Deserialize)]
pub struct NewsArticle {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default, rename = "publishedAt")]
    published_at: Option<String>,
    #[serde(default)]
    source: Option<NewsSource>,
}

#[derive(Debug, Deserialize)]
pub struct NewsSource {
    #[serde(default)]
    name: Option<String>,
}

pub fn parse_news_response(
    response: NewsApiResponse,
    fetched_at: DateTime<Utc>,
    query: &str,
    category: MarketCategory,
    snapshot_source: &str,
) -> SignalSnapshot {
    let mut signals = Vec::new();

    for (index, article) in response.articles.into_iter().enumerate() {
        let title = article
            .title
            .unwrap_or_else(|| "untitled article".to_string());
        let description = article.description.unwrap_or_default();
        let observed_at = article
            .published_at
            .as_deref()
            .and_then(parse_rfc3339)
            .unwrap_or(fetched_at);
        let source_name = article
            .source
            .and_then(|source| source.name)
            .unwrap_or_else(|| "unknown".to_string());
        let official_or_confirmed = text_contains_any(
            &format!("{title} {description}"),
            &["official", "confirmed", "announced", "court", "agency"],
        );

        signals.push(ExternalSignal {
            source: "news_api".to_string(),
            category,
            key: query.to_string(),
            label: title.clone(),
            observed_at,
            value: None,
            unit: None,
            direction: if official_or_confirmed {
                SignalDirection::SupportsYes
            } else {
                SignalDirection::Neutral
            },
            probability_delta: if official_or_confirmed { 0.025 } else { 0.0 },
            confidence: if official_or_confirmed { 0.55 } else { 0.35 },
            keywords: news_keywords(query, &title),
            metadata: json!({
                "article_index": index,
                "source": source_name,
                "description": description
            }),
        });
    }

    SignalSnapshot::new(snapshot_source, fetched_at, signals)
}

fn parse_rfc3339(value: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|datetime| datetime.with_timezone(&Utc))
}

fn text_contains_any(text: &str, needles: &[&str]) -> bool {
    let normalized = text.to_ascii_lowercase();
    needles.iter().any(|needle| normalized.contains(needle))
}

fn news_keywords(query: &str, title: &str) -> Vec<String> {
    let mut keywords = vec![query.to_string()];
    let text = format!("{query} {title}").to_ascii_lowercase();
    let stopwords = [
        "about", "after", "before", "from", "have", "into", "news", "over", "that", "their",
        "this", "will", "with",
    ];

    for word in text
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { ' ' })
        .collect::<String>()
        .split_whitespace()
    {
        if word.len() <= 3 || stopwords.contains(&word) {
            continue;
        }

        if !keywords.iter().any(|keyword| keyword == word) {
            keywords.push(word.to_string());
        }

        if keywords.len() >= 12 {
            break;
        }
    }

    keywords
}

#[derive(Debug, Deserialize)]
pub struct PollingCsvRow {
    #[serde(default, alias = "candidate_name", alias = "answer", alias = "choice")]
    candidate: String,
    #[serde(
        default,
        alias = "candidate_pct",
        alias = "percentage",
        alias = "support"
    )]
    pct: Option<f64>,
    #[serde(default, alias = "poll_end_date", alias = "date")]
    end_date: Option<String>,
    #[serde(default, rename = "office_type")]
    _office_type: Option<String>,
}

pub fn parse_polling_csv(csv_text: &str, fetched_at: DateTime<Utc>) -> Result<SignalSnapshot> {
    let mut reader = csv::Reader::from_reader(csv_text.as_bytes());
    let mut grouped: HashMap<String, Vec<PollingCsvRow>> = HashMap::new();

    for row in reader.deserialize::<PollingCsvRow>() {
        let row = row.context("failed to parse polling CSV row")?;
        if row.candidate.trim().is_empty() || row.pct.is_none() {
            continue;
        }
        grouped.entry(row.candidate.clone()).or_default().push(row);
    }

    let mut signals = Vec::new();
    for (candidate, rows) in grouped {
        let values = rows.iter().filter_map(|row| row.pct).collect::<Vec<_>>();
        if values.is_empty() {
            continue;
        }
        let average = values.iter().sum::<f64>() / values.len() as f64;
        let observed_at = rows
            .iter()
            .filter_map(|row| row.end_date.as_deref().and_then(parse_poll_date))
            .max()
            .unwrap_or(fetched_at);

        signals.push(ExternalSignal {
            source: "polling_csv".to_string(),
            category: MarketCategory::Politics,
            key: candidate.clone(),
            label: format!("Polling average for {candidate}"),
            observed_at,
            value: Some(average),
            unit: Some("percent".to_string()),
            direction: if average >= 20.0 {
                SignalDirection::SupportsYes
            } else {
                SignalDirection::SupportsNo
            },
            probability_delta: ((average - 20.0).abs() / 100.0).clamp(0.005, 0.035),
            confidence: 0.60,
            keywords: candidate_keywords(&candidate),
            metadata: json!({
                "average_percent": average,
                "poll_count": values.len()
            }),
        });
    }

    Ok(SignalSnapshot::new("polling_csv", fetched_at, signals))
}

fn candidate_keywords(candidate: &str) -> Vec<String> {
    let normalized = candidate.to_ascii_lowercase();
    let mut keywords = vec![normalized.clone()];
    keywords.extend(
        normalized
            .split_whitespace()
            .filter(|part| part.len() > 2)
            .map(ToString::to_string),
    );
    keywords
}

fn parse_poll_date(value: &str) -> Option<DateTime<Utc>> {
    NaiveDate::parse_from_str(value, "%Y-%m-%d")
        .ok()
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .map(|datetime| DateTime::<Utc>::from_naive_utc_and_offset(datetime, Utc))
}

#[cfg(test)]
mod tests {
    use super::{
        parse_bls_response, parse_coingecko_prices, parse_news_response, parse_polling_csv,
        BlsResponse, CoinGeckoPrice, NewsApiResponse, NewsArticle, NewsSource,
    };
    use crate::{schema::MarketCategory, signals::SignalDirection};
    use chrono::{TimeZone, Utc};
    use std::collections::HashMap;

    #[test]
    fn parses_coingecko_prices_into_crypto_signals() {
        let fetched_at = Utc.with_ymd_and_hms(2026, 5, 1, 12, 0, 0).single().unwrap();
        let response = HashMap::from([(
            "bitcoin".to_string(),
            CoinGeckoPrice {
                usd: Some(101_000.0),
                usd_24h_change: Some(4.2),
            },
        )]);

        let snapshot = parse_coingecko_prices(response, fetched_at);

        assert_eq!(snapshot.signal_count, 1);
        assert_eq!(snapshot.signals[0].category, MarketCategory::Crypto);
        assert_eq!(snapshot.signals[0].direction, SignalDirection::SupportsYes);
    }

    #[test]
    fn parses_bls_response_into_macro_signal() {
        let fetched_at = Utc.with_ymd_and_hms(2026, 5, 1, 12, 0, 0).single().unwrap();
        let response: BlsResponse =
            serde_json::from_str(include_str!("../../tests/fixtures/bls_cpi.json")).unwrap();

        let snapshot = parse_bls_response(response, fetched_at).unwrap();

        assert_eq!(snapshot.signal_count, 1);
        assert_eq!(snapshot.signals[0].category, MarketCategory::Macro);
        assert!(
            snapshot.signals[0].metadata["yoy_percent"]
                .as_f64()
                .unwrap()
                > 0.0
        );
    }

    #[test]
    fn parses_polling_csv_into_politics_signals() {
        let fetched_at = Utc.with_ymd_and_hms(2026, 5, 1, 12, 0, 0).single().unwrap();
        let snapshot = parse_polling_csv(
            "candidate,pct,end_date,office_type\nAlexandria Ocasio-Cortez,23.5,2026-04-15,president\n",
            fetched_at,
        )
        .unwrap();

        assert_eq!(snapshot.signal_count, 1);
        assert_eq!(snapshot.signals[0].category, MarketCategory::Politics);
    }

    #[test]
    fn parses_news_response_into_requested_category() {
        let fetched_at = Utc.with_ymd_and_hms(2026, 5, 1, 12, 0, 0).single().unwrap();
        let response = NewsApiResponse {
            articles: vec![NewsArticle {
                title: Some("Official election commission confirms nomination filing".to_string()),
                description: Some("The agency announced the candidate filing update.".to_string()),
                published_at: Some("2026-05-01T10:00:00Z".to_string()),
                source: Some(NewsSource {
                    name: Some("Fixture News".to_string()),
                }),
            }],
        };

        let snapshot = parse_news_response(
            response,
            fetched_at,
            "election nomination",
            MarketCategory::Politics,
            "politics_news",
        );

        assert_eq!(snapshot.source, "politics_news");
        assert_eq!(snapshot.signal_count, 1);
        assert_eq!(snapshot.signals[0].category, MarketCategory::Politics);
        assert!(snapshot.signals[0].probability_delta > 0.0);
    }
}
