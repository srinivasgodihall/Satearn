use crate::schema::Market;
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MarketSnapshot {
    pub fetched_at: DateTime<Utc>,
    pub source: String,
    pub market_count: usize,
    pub markets: Vec<Market>,
}

impl MarketSnapshot {
    pub fn new(source: impl Into<String>, fetched_at: DateTime<Utc>, markets: Vec<Market>) -> Self {
        let market_count = markets.len();
        Self {
            fetched_at,
            source: source.into(),
            market_count,
            markets,
        }
    }

    pub fn read_path(path: &Path) -> Result<Self> {
        let file = File::open(path)
            .with_context(|| format!("failed to open snapshot file {}", path.display()))?;
        Self::read_reader(BufReader::new(file))
    }

    pub fn read_reader<R: Read>(reader: R) -> Result<Self> {
        let snapshot =
            serde_json::from_reader(reader).context("failed to parse market snapshot JSON")?;
        Ok(snapshot)
    }

    pub fn write_path(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).with_context(|| {
                format!("failed to create snapshot directory {}", parent.display())
            })?;
        }

        let file = File::create(path)
            .with_context(|| format!("failed to create snapshot file {}", path.display()))?;
        self.write_writer(BufWriter::new(file))
    }

    pub fn write_writer<W: Write>(&self, writer: W) -> Result<()> {
        serde_json::to_writer_pretty(writer, self).context("failed to serialize market snapshot")
    }
}

#[derive(Debug, Clone)]
pub struct SnapshotSummary {
    pub path: PathBuf,
    pub fetched_at: DateTime<Utc>,
    pub source: String,
    pub market_count: usize,
}

pub fn list_snapshot_summaries(directory: &Path) -> Result<Vec<SnapshotSummary>> {
    let mut summaries = Vec::new();

    if !directory.exists() {
        return Ok(summaries);
    }

    for entry in fs::read_dir(directory)
        .with_context(|| format!("failed to read snapshot directory {}", directory.display()))?
    {
        let path = entry
            .with_context(|| format!("failed to read entry in {}", directory.display()))?
            .path();

        if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }

        if let Ok(snapshot) = MarketSnapshot::read_path(&path) {
            summaries.push(SnapshotSummary {
                path,
                fetched_at: snapshot.fetched_at,
                source: snapshot.source,
                market_count: snapshot.market_count,
            });
        }
    }

    summaries.sort_by(|left, right| right.fetched_at.cmp(&left.fetched_at));
    Ok(summaries)
}

#[cfg(test)]
mod tests {
    use super::{list_snapshot_summaries, MarketSnapshot};
    use crate::schema::Market;
    use chrono::{TimeZone, Utc};
    use std::{fs, path::PathBuf, time::SystemTime};

    fn sample_market() -> Market {
        Market {
            market_id: "snapshot-market".to_string(),
            title: "Will rates be cut?".to_string(),
            description: "Sample snapshot market".to_string(),
            category: None,
            end_time: Utc
                .with_ymd_and_hms(2026, 6, 30, 18, 0, 0)
                .single()
                .unwrap(),
            resolution_source: Some("Official source".to_string()),
            rules_text: Some("Sample rules".to_string()),
            settlement_notes: None,
            yes_bid: 0.44,
            yes_ask: 0.47,
            no_bid: 0.51,
            no_ask: 0.54,
            liquidity: 10_000.0,
            volume: 50_000.0,
            tags: vec!["macro".to_string()],
            observed_at: Some(
                Utc.with_ymd_and_hms(2026, 4, 24, 12, 0, 0)
                    .single()
                    .unwrap(),
            ),
            resolved_outcome: None,
            quote: None,
        }
    }

    #[test]
    fn snapshot_roundtrip_preserves_markets() {
        let snapshot = MarketSnapshot::new(
            "fixture",
            Utc.with_ymd_and_hms(2026, 4, 24, 12, 30, 0)
                .single()
                .unwrap(),
            vec![sample_market()],
        );

        let unique = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = PathBuf::from(std::env::temp_dir())
            .join(format!("satearn_snapshot_roundtrip_{unique}.json"));

        snapshot.write_path(&path).unwrap();
        let loaded = MarketSnapshot::read_path(&path).unwrap();

        assert_eq!(loaded.source, "fixture");
        assert_eq!(loaded.market_count, 1);
        assert_eq!(loaded.markets.len(), 1);
        assert_eq!(loaded.markets[0].market_id, "snapshot-market");

        fs::remove_file(path).unwrap();
    }

    #[test]
    fn snapshot_summaries_list_newest_first_and_skip_invalid_files() {
        let unique = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory =
            PathBuf::from(std::env::temp_dir()).join(format!("satearn_snapshot_list_{unique}"));
        fs::create_dir_all(&directory).unwrap();

        let older = MarketSnapshot::new(
            "fixture",
            Utc.with_ymd_and_hms(2026, 4, 24, 12, 0, 0)
                .single()
                .unwrap(),
            vec![sample_market()],
        );
        let newer = MarketSnapshot::new(
            "fixture",
            Utc.with_ymd_and_hms(2026, 4, 25, 12, 0, 0)
                .single()
                .unwrap(),
            vec![sample_market(), sample_market()],
        );

        older.write_path(&directory.join("older.json")).unwrap();
        newer.write_path(&directory.join("newer.json")).unwrap();
        fs::write(directory.join("not_a_snapshot.json"), "{}").unwrap();

        let summaries = list_snapshot_summaries(&directory).unwrap();
        assert_eq!(summaries.len(), 2);
        assert_eq!(summaries[0].market_count, 2);
        assert_eq!(summaries[1].market_count, 1);

        fs::remove_dir_all(directory).unwrap();
    }
}
