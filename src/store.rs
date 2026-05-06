use crate::{signals::SignalSnapshot, snapshots::MarketSnapshot};
use anyhow::{Context, Result};
use rusqlite::{params, Connection};
use std::path::Path;

pub struct SqliteStore {
    connection: Connection,
}

impl SqliteStore {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).with_context(|| {
                format!("failed to create database directory {}", parent.display())
            })?;
        }

        let connection = Connection::open(path)
            .with_context(|| format!("failed to open SQLite database {}", path.display()))?;
        let store = Self { connection };
        store.migrate()?;
        Ok(store)
    }

    pub fn migrate(&self) -> Result<()> {
        self.connection.execute_batch(
            r#"
            PRAGMA foreign_keys = ON;

            CREATE TABLE IF NOT EXISTS snapshots (
                fetched_at TEXT NOT NULL,
                source TEXT NOT NULL,
                path TEXT,
                market_count INTEGER NOT NULL,
                raw_json TEXT NOT NULL,
                inserted_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                PRIMARY KEY (fetched_at, source)
            );

            CREATE TABLE IF NOT EXISTS snapshot_markets (
                fetched_at TEXT NOT NULL,
                source TEXT NOT NULL,
                market_id TEXT NOT NULL,
                title TEXT NOT NULL,
                category TEXT,
                end_time TEXT NOT NULL,
                observed_at TEXT,
                resolved_outcome TEXT,
                yes_bid REAL NOT NULL,
                yes_ask REAL NOT NULL,
                no_bid REAL NOT NULL,
                no_ask REAL NOT NULL,
                liquidity REAL NOT NULL,
                volume REAL NOT NULL,
                raw_json TEXT NOT NULL,
                PRIMARY KEY (fetched_at, source, market_id),
                FOREIGN KEY (fetched_at, source)
                    REFERENCES snapshots(fetched_at, source)
                    ON DELETE CASCADE
            );

            CREATE INDEX IF NOT EXISTS idx_snapshot_markets_market_id
                ON snapshot_markets(market_id);
            CREATE INDEX IF NOT EXISTS idx_snapshot_markets_category
                ON snapshot_markets(category);

            CREATE TABLE IF NOT EXISTS signal_snapshots (
                fetched_at TEXT NOT NULL,
                source TEXT NOT NULL,
                path TEXT,
                signal_count INTEGER NOT NULL,
                raw_json TEXT NOT NULL,
                inserted_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                PRIMARY KEY (fetched_at, source)
            );

            CREATE TABLE IF NOT EXISTS external_signals (
                fetched_at TEXT NOT NULL,
                source TEXT NOT NULL,
                signal_source TEXT NOT NULL,
                category TEXT NOT NULL,
                key TEXT NOT NULL,
                label TEXT NOT NULL,
                observed_at TEXT NOT NULL,
                value REAL,
                unit TEXT,
                direction TEXT NOT NULL,
                probability_delta REAL NOT NULL,
                confidence REAL NOT NULL,
                raw_json TEXT NOT NULL,
                PRIMARY KEY (fetched_at, source, signal_source, category, key, observed_at),
                FOREIGN KEY (fetched_at, source)
                    REFERENCES signal_snapshots(fetched_at, source)
                    ON DELETE CASCADE
            );

            CREATE INDEX IF NOT EXISTS idx_external_signals_category
                ON external_signals(category);
            CREATE INDEX IF NOT EXISTS idx_external_signals_key
                ON external_signals(key);
            "#,
        )?;

        Ok(())
    }

    pub fn insert_snapshot(
        &mut self,
        snapshot: &MarketSnapshot,
        path: Option<&Path>,
    ) -> Result<()> {
        let transaction = self.connection.transaction()?;
        let fetched_at = snapshot.fetched_at.to_rfc3339();
        let raw_json = serde_json::to_string(snapshot)?;
        let path = path.map(|path| path.display().to_string());

        transaction.execute(
            r#"
            INSERT OR REPLACE INTO snapshots
                (fetched_at, source, path, market_count, raw_json)
            VALUES (?1, ?2, ?3, ?4, ?5)
            "#,
            params![
                fetched_at,
                &snapshot.source,
                path,
                snapshot.market_count as i64,
                raw_json
            ],
        )?;

        transaction.execute(
            "DELETE FROM snapshot_markets WHERE fetched_at = ?1 AND source = ?2",
            params![snapshot.fetched_at.to_rfc3339(), &snapshot.source],
        )?;

        for market in &snapshot.markets {
            transaction.execute(
                r#"
                INSERT INTO snapshot_markets
                    (fetched_at, source, market_id, title, category, end_time, observed_at,
                     resolved_outcome, yes_bid, yes_ask, no_bid, no_ask, liquidity, volume, raw_json)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
                "#,
                params![
                    snapshot.fetched_at.to_rfc3339(),
                    &snapshot.source,
                    &market.market_id,
                    &market.title,
                    market.category.map(|category| category.to_string()),
                    market.end_time.to_rfc3339(),
                    market.observed_at.map(|observed_at| observed_at.to_rfc3339()),
                    market.resolved_outcome.map(|outcome| outcome.to_string()),
                    market.yes_bid,
                    market.yes_ask,
                    market.no_bid,
                    market.no_ask,
                    market.liquidity,
                    market.volume,
                    serde_json::to_string(market)?,
                ],
            )?;
        }

        transaction.commit()?;
        Ok(())
    }

    pub fn snapshot_count(&self) -> Result<usize> {
        let count = self
            .connection
            .query_row("SELECT COUNT(*) FROM snapshots", [], |row| {
                row.get::<_, i64>(0)
            })?;
        Ok(count as usize)
    }

    pub fn market_row_count(&self) -> Result<usize> {
        let count =
            self.connection
                .query_row("SELECT COUNT(*) FROM snapshot_markets", [], |row| {
                    row.get::<_, i64>(0)
                })?;
        Ok(count as usize)
    }

    pub fn insert_signal_snapshot(
        &mut self,
        snapshot: &SignalSnapshot,
        path: Option<&Path>,
    ) -> Result<()> {
        let transaction = self.connection.transaction()?;
        let fetched_at = snapshot.fetched_at.to_rfc3339();
        let raw_json = serde_json::to_string(snapshot)?;
        let path = path.map(|path| path.display().to_string());

        transaction.execute(
            r#"
            INSERT OR REPLACE INTO signal_snapshots
                (fetched_at, source, path, signal_count, raw_json)
            VALUES (?1, ?2, ?3, ?4, ?5)
            "#,
            params![
                fetched_at,
                &snapshot.source,
                path,
                snapshot.signal_count as i64,
                raw_json
            ],
        )?;

        transaction.execute(
            "DELETE FROM external_signals WHERE fetched_at = ?1 AND source = ?2",
            params![snapshot.fetched_at.to_rfc3339(), &snapshot.source],
        )?;

        for signal in &snapshot.signals {
            transaction.execute(
                r#"
                INSERT OR REPLACE INTO external_signals
                    (fetched_at, source, signal_source, category, key, label, observed_at,
                     value, unit, direction, probability_delta, confidence, raw_json)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
                "#,
                params![
                    snapshot.fetched_at.to_rfc3339(),
                    &snapshot.source,
                    &signal.source,
                    signal.category.to_string(),
                    &signal.key,
                    &signal.label,
                    signal.observed_at.to_rfc3339(),
                    signal.value,
                    signal.unit.as_deref(),
                    format!("{:?}", signal.direction),
                    signal.probability_delta,
                    signal.confidence,
                    serde_json::to_string(signal)?,
                ],
            )?;
        }

        transaction.commit()?;
        Ok(())
    }

    pub fn signal_snapshot_count(&self) -> Result<usize> {
        let count =
            self.connection
                .query_row("SELECT COUNT(*) FROM signal_snapshots", [], |row| {
                    row.get::<_, i64>(0)
                })?;
        Ok(count as usize)
    }

    pub fn signal_row_count(&self) -> Result<usize> {
        let count =
            self.connection
                .query_row("SELECT COUNT(*) FROM external_signals", [], |row| {
                    row.get::<_, i64>(0)
                })?;
        Ok(count as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::SqliteStore;
    use crate::{
        schema::{Market, MarketCategory},
        signals::{ExternalSignal, SignalDirection, SignalSnapshot},
        snapshots::MarketSnapshot,
    };
    use chrono::{TimeZone, Utc};
    use serde_json::json;
    use std::{path::PathBuf, time::SystemTime};

    #[test]
    fn stores_snapshot_and_market_rows() {
        let unique = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let db_path =
            PathBuf::from(std::env::temp_dir()).join(format!("satearn_store_{unique}.db"));
        let market = Market {
            market_id: "db-market".to_string(),
            title: "Will this store?".to_string(),
            description: "Storage test".to_string(),
            category: None,
            end_time: Utc.with_ymd_and_hms(2026, 6, 1, 12, 0, 0).single().unwrap(),
            resolution_source: None,
            rules_text: None,
            settlement_notes: None,
            yes_bid: 0.40,
            yes_ask: 0.42,
            no_bid: 0.58,
            no_ask: 0.60,
            liquidity: 10_000.0,
            volume: 20_000.0,
            tags: vec![],
            observed_at: Some(Utc.with_ymd_and_hms(2026, 5, 1, 12, 0, 0).single().unwrap()),
            resolved_outcome: None,
            quote: None,
        };
        let snapshot = MarketSnapshot::new(
            "fixture",
            Utc.with_ymd_and_hms(2026, 5, 1, 12, 0, 0).single().unwrap(),
            vec![market],
        );

        let mut store = SqliteStore::open(&db_path).unwrap();
        store.insert_snapshot(&snapshot, None).unwrap();

        assert_eq!(store.snapshot_count().unwrap(), 1);
        assert_eq!(store.market_row_count().unwrap(), 1);

        drop(store);
        std::fs::remove_file(db_path).unwrap();
    }

    #[test]
    fn stores_signal_snapshots_and_rows() {
        let unique = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let db_path =
            PathBuf::from(std::env::temp_dir()).join(format!("satearn_signals_{unique}.db"));
        let fetched_at = Utc.with_ymd_and_hms(2026, 5, 1, 12, 0, 0).single().unwrap();
        let snapshot = SignalSnapshot::new(
            "fixture_signals",
            fetched_at,
            vec![ExternalSignal {
                source: "coingecko".to_string(),
                category: MarketCategory::Crypto,
                key: "bitcoin".to_string(),
                label: "Bitcoin price".to_string(),
                observed_at: fetched_at,
                value: Some(100_000.0),
                unit: Some("usd".to_string()),
                direction: SignalDirection::SupportsYes,
                probability_delta: 0.01,
                confidence: 0.7,
                keywords: vec!["btc".to_string()],
                metadata: json!({ "usd_24h_change_percent": 2.0 }),
            }],
        );

        let mut store = SqliteStore::open(&db_path).unwrap();
        store.insert_signal_snapshot(&snapshot, None).unwrap();

        assert_eq!(store.signal_snapshot_count().unwrap(), 1);
        assert_eq!(store.signal_row_count().unwrap(), 1);

        drop(store);
        std::fs::remove_file(db_path).unwrap();
    }
}
