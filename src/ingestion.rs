use crate::{
    schema::{Market, MarketCategory, MarketOutcome},
    snapshots::MarketSnapshot,
};
use anyhow::{anyhow, Context, Result};
use serde::Deserialize;
use std::{fs::File, io::BufReader, io::Read, path::Path};

pub struct MarketLoader;

impl MarketLoader {
    pub fn load_path(path: &Path) -> Result<Vec<Market>> {
        let file = File::open(path)
            .with_context(|| format!("failed to open data file {}", path.display()))?;
        let reader = BufReader::new(file);
        let extension = path
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.to_ascii_lowercase());

        match extension.as_deref() {
            Some("json") => Self::load_json_reader(reader),
            Some("csv") => Self::load_csv_reader(reader),
            _ => Err(anyhow!(
                "unsupported market data format for {} (expected .json or .csv)",
                path.display()
            )),
        }
    }

    pub fn load_json_reader<R: Read>(reader: R) -> Result<Vec<Market>> {
        let mut buffer = Vec::new();
        let mut reader = BufReader::new(reader);
        reader
            .read_to_end(&mut buffer)
            .context("failed to read JSON market data")?;

        if let Ok(snapshot) = serde_json::from_slice::<MarketSnapshot>(&buffer) {
            return Ok(snapshot.markets);
        }

        let markets = serde_json::from_slice(&buffer).context(
            "failed to parse JSON market data (expected either Vec<Market> or MarketSnapshot)",
        )?;
        Ok(markets)
    }

    pub fn load_csv_reader<R: Read>(reader: R) -> Result<Vec<Market>> {
        let mut csv_reader = csv::Reader::from_reader(reader);
        let mut markets = Vec::new();

        for record in csv_reader.deserialize::<CsvMarketRecord>() {
            let record = record.context("failed to deserialize CSV market row")?;
            markets.push(record.try_into()?);
        }

        Ok(markets)
    }
}

#[derive(Debug, Deserialize)]
struct CsvMarketRecord {
    market_id: String,
    title: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    category: Option<String>,
    end_time: chrono::DateTime<chrono::Utc>,
    #[serde(default)]
    resolution_source: Option<String>,
    #[serde(default)]
    rules_text: Option<String>,
    #[serde(default)]
    settlement_notes: Option<String>,
    yes_bid: f64,
    yes_ask: f64,
    no_bid: f64,
    no_ask: f64,
    #[serde(default)]
    liquidity: f64,
    #[serde(default)]
    volume: f64,
    #[serde(default)]
    tags: Option<String>,
    #[serde(default)]
    observed_at: Option<chrono::DateTime<chrono::Utc>>,
    #[serde(default)]
    resolved_outcome: Option<String>,
}

impl TryFrom<CsvMarketRecord> for Market {
    type Error = anyhow::Error;

    fn try_from(record: CsvMarketRecord) -> Result<Self> {
        Ok(Market {
            market_id: record.market_id,
            title: record.title,
            description: record.description,
            category: parse_optional_category(record.category.as_deref())?,
            end_time: record.end_time,
            resolution_source: record.resolution_source,
            rules_text: record.rules_text,
            settlement_notes: record.settlement_notes,
            yes_bid: record.yes_bid,
            yes_ask: record.yes_ask,
            no_bid: record.no_bid,
            no_ask: record.no_ask,
            liquidity: record.liquidity,
            volume: record.volume,
            tags: split_tags(record.tags),
            observed_at: record.observed_at,
            resolved_outcome: parse_optional_outcome(record.resolved_outcome.as_deref())?,
            quote: None,
        })
    }
}

fn parse_optional_category(value: Option<&str>) -> Result<Option<MarketCategory>> {
    match value.map(str::trim).filter(|value| !value.is_empty()) {
        Some(raw) => Ok(Some(raw.parse()?)),
        None => Ok(None),
    }
}

fn parse_optional_outcome(value: Option<&str>) -> Result<Option<MarketOutcome>> {
    match value.map(str::trim).filter(|value| !value.is_empty()) {
        Some(raw) => Ok(Some(raw.parse()?)),
        None => Ok(None),
    }
}

fn split_tags(raw: Option<String>) -> Vec<String> {
    raw.unwrap_or_default()
        .split('|')
        .map(str::trim)
        .filter(|tag| !tag.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}
