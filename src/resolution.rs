use crate::{schema::MarketOutcome, snapshots::MarketSnapshot};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolutionRecord {
    pub market_id: String,
    pub outcome: MarketOutcome,
    pub source: String,
    #[serde(default)]
    pub resolved_at: Option<DateTime<Utc>>,
    pub confidence: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolutionAuditRecord {
    pub market_id: String,
    pub status: ResolutionAuditStatus,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResolutionAuditStatus {
    Resolved,
    Open,
    Ambiguous,
    NonBinary,
    Missing,
}

#[derive(Debug, Clone)]
pub struct ResolutionApplyOptions {
    pub overwrite_existing: bool,
}

#[derive(Debug, Clone, Default)]
pub struct SnapshotResolutionUpdate {
    pub markets_updated: usize,
    pub conflicts: usize,
}

pub fn collect_unresolved_market_ids(
    snapshots: &[MarketSnapshot],
    include_resolved: bool,
) -> Vec<String> {
    let mut market_ids = BTreeSet::new();

    for snapshot in snapshots {
        for market in &snapshot.markets {
            if include_resolved || market.resolved_outcome.is_none() {
                market_ids.insert(market.market_id.clone());
            }
        }
    }

    market_ids.into_iter().collect()
}

pub fn apply_resolutions(
    snapshot: &mut MarketSnapshot,
    resolutions: &HashMap<String, ResolutionRecord>,
    options: &ResolutionApplyOptions,
) -> SnapshotResolutionUpdate {
    let mut update = SnapshotResolutionUpdate::default();

    for market in &mut snapshot.markets {
        let Some(resolution) = resolutions.get(&market.market_id) else {
            continue;
        };

        match market.resolved_outcome {
            Some(existing) if existing == resolution.outcome => {}
            Some(_) if !options.overwrite_existing => {
                update.conflicts += 1;
            }
            _ => {
                market.resolved_outcome = Some(resolution.outcome);
                update.markets_updated += 1;
            }
        }
    }

    update
}

#[cfg(test)]
mod tests {
    use super::{
        apply_resolutions, collect_unresolved_market_ids, ResolutionApplyOptions, ResolutionRecord,
    };
    use crate::{
        schema::{Market, MarketOutcome},
        snapshots::MarketSnapshot,
    };
    use chrono::{TimeZone, Utc};
    use std::collections::HashMap;

    fn sample_market(market_id: &str, resolved_outcome: Option<MarketOutcome>) -> Market {
        Market {
            market_id: market_id.to_string(),
            title: format!("Market {market_id}"),
            description: "Sample market".to_string(),
            category: None,
            end_time: Utc.with_ymd_and_hms(2026, 5, 1, 12, 0, 0).single().unwrap(),
            resolution_source: None,
            rules_text: None,
            settlement_notes: None,
            yes_bid: 0.45,
            yes_ask: 0.47,
            no_bid: 0.53,
            no_ask: 0.55,
            liquidity: 10_000.0,
            volume: 20_000.0,
            tags: vec![],
            observed_at: Some(Utc.with_ymd_and_hms(2026, 4, 1, 12, 0, 0).single().unwrap()),
            resolved_outcome,
            quote: None,
        }
    }

    #[test]
    fn collects_only_unresolved_market_ids_by_default() {
        let snapshot = MarketSnapshot::new(
            "fixture",
            Utc.with_ymd_and_hms(2026, 4, 1, 12, 0, 0).single().unwrap(),
            vec![
                sample_market("mkt-1", None),
                sample_market("mkt-2", Some(MarketOutcome::No)),
            ],
        );

        let ids = collect_unresolved_market_ids(&[snapshot], false);

        assert_eq!(ids, vec!["mkt-1".to_string()]);
    }

    #[test]
    fn applies_resolution_without_overwriting_conflicts() {
        let mut snapshot = MarketSnapshot::new(
            "fixture",
            Utc.with_ymd_and_hms(2026, 4, 1, 12, 0, 0).single().unwrap(),
            vec![
                sample_market("mkt-1", None),
                sample_market("mkt-2", Some(MarketOutcome::No)),
            ],
        );
        let resolutions = HashMap::from([
            (
                "mkt-1".to_string(),
                ResolutionRecord {
                    market_id: "mkt-1".to_string(),
                    outcome: MarketOutcome::Yes,
                    source: "fixture".to_string(),
                    resolved_at: None,
                    confidence: 0.99,
                },
            ),
            (
                "mkt-2".to_string(),
                ResolutionRecord {
                    market_id: "mkt-2".to_string(),
                    outcome: MarketOutcome::Yes,
                    source: "fixture".to_string(),
                    resolved_at: None,
                    confidence: 0.99,
                },
            ),
        ]);

        let update = apply_resolutions(
            &mut snapshot,
            &resolutions,
            &ResolutionApplyOptions {
                overwrite_existing: false,
            },
        );

        assert_eq!(update.markets_updated, 1);
        assert_eq!(update.conflicts, 1);
        assert_eq!(
            snapshot.markets[0].resolved_outcome,
            Some(MarketOutcome::Yes)
        );
        assert_eq!(
            snapshot.markets[1].resolved_outcome,
            Some(MarketOutcome::No)
        );
    }
}
