use crate::schema::{BinarySide, MarketCategory, MarketOutcome};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone)]
pub struct EvaluationSample {
    pub category: MarketCategory,
    pub side: BinarySide,
    pub predicted_probability: f64,
    pub edge: f64,
    pub stake: f64,
    pub pnl: Option<f64>,
    pub outcome: Option<MarketOutcome>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EvaluationReport {
    pub closed_trades: usize,
    pub open_trades: usize,
    pub invalid_trades: usize,
    pub brier_score: f64,
    pub hit_rate: f64,
    pub average_edge: f64,
    pub realized_pnl: f64,
    pub staked: f64,
    pub roi: f64,
    pub category_rows: Vec<EvaluationCategoryRow>,
    pub edge_buckets: Vec<EvaluationEdgeBucket>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvaluationCategoryRow {
    pub category: MarketCategory,
    pub closed_trades: usize,
    pub open_trades: usize,
    pub brier_score: f64,
    pub hit_rate: f64,
    pub average_edge: f64,
    pub realized_pnl: f64,
    pub roi: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvaluationEdgeBucket {
    pub bucket: String,
    pub closed_trades: usize,
    pub open_trades: usize,
    pub brier_score: f64,
    pub hit_rate: f64,
    pub average_edge: f64,
    pub realized_pnl: f64,
    pub roi: f64,
}

pub fn evaluate_samples(samples: &[EvaluationSample]) -> EvaluationReport {
    let overall = MetricBuilder::from_samples(samples.iter());
    let mut category_builders: BTreeMap<MarketCategory, MetricBuilder> = BTreeMap::new();
    let mut bucket_builders: BTreeMap<String, MetricBuilder> = BTreeMap::new();

    for sample in samples {
        category_builders
            .entry(sample.category)
            .or_default()
            .push(sample);
        bucket_builders
            .entry(edge_bucket(sample.edge).to_string())
            .or_default()
            .push(sample);
    }

    EvaluationReport {
        closed_trades: overall.closed_trades,
        open_trades: overall.open_trades,
        invalid_trades: overall.invalid_trades,
        brier_score: overall.brier_score(),
        hit_rate: overall.hit_rate(),
        average_edge: overall.average_edge(),
        realized_pnl: overall.realized_pnl,
        staked: overall.staked,
        roi: overall.roi(),
        category_rows: category_builders
            .into_iter()
            .map(|(category, builder)| EvaluationCategoryRow {
                category,
                closed_trades: builder.closed_trades,
                open_trades: builder.open_trades,
                brier_score: builder.brier_score(),
                hit_rate: builder.hit_rate(),
                average_edge: builder.average_edge(),
                realized_pnl: builder.realized_pnl,
                roi: builder.roi(),
            })
            .collect(),
        edge_buckets: bucket_builders
            .into_iter()
            .map(|(bucket, builder)| EvaluationEdgeBucket {
                bucket,
                closed_trades: builder.closed_trades,
                open_trades: builder.open_trades,
                brier_score: builder.brier_score(),
                hit_rate: builder.hit_rate(),
                average_edge: builder.average_edge(),
                realized_pnl: builder.realized_pnl,
                roi: builder.roi(),
            })
            .collect(),
    }
}

fn edge_bucket(edge: f64) -> &'static str {
    match edge {
        value if value < 0.03 => "<3%",
        value if value < 0.05 => "3-5%",
        value if value < 0.10 => "5-10%",
        _ => "10%+",
    }
}

#[derive(Debug, Clone, Default)]
struct MetricBuilder {
    closed_trades: usize,
    open_trades: usize,
    invalid_trades: usize,
    wins: usize,
    brier_sum: f64,
    edge_sum: f64,
    sample_count: usize,
    realized_pnl: f64,
    staked: f64,
}

impl MetricBuilder {
    fn from_samples<'a>(samples: impl Iterator<Item = &'a EvaluationSample>) -> Self {
        let mut builder = Self::default();
        for sample in samples {
            builder.push(sample);
        }
        builder
    }

    fn push(&mut self, sample: &EvaluationSample) {
        self.edge_sum += sample.edge;
        self.sample_count += 1;

        let Some(outcome) = sample.outcome else {
            self.open_trades += 1;
            return;
        };

        if outcome == MarketOutcome::Invalid {
            self.invalid_trades += 1;
            return;
        }

        let actual = if sample.side.wins(outcome) { 1.0 } else { 0.0 };
        let error = sample.predicted_probability - actual;
        self.brier_sum += error * error;
        self.closed_trades += 1;
        self.staked += sample.stake;
        self.realized_pnl += sample.pnl.unwrap_or_default();

        if actual == 1.0 {
            self.wins += 1;
        }
    }

    fn brier_score(&self) -> f64 {
        if self.closed_trades == 0 {
            0.0
        } else {
            self.brier_sum / self.closed_trades as f64
        }
    }

    fn hit_rate(&self) -> f64 {
        if self.closed_trades == 0 {
            0.0
        } else {
            self.wins as f64 / self.closed_trades as f64
        }
    }

    fn average_edge(&self) -> f64 {
        if self.sample_count == 0 {
            0.0
        } else {
            self.edge_sum / self.sample_count as f64
        }
    }

    fn roi(&self) -> f64 {
        if self.staked <= 0.0 {
            0.0
        } else {
            self.realized_pnl / self.staked
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{evaluate_samples, EvaluationSample};
    use crate::schema::{BinarySide, MarketCategory, MarketOutcome};

    #[test]
    fn evaluates_closed_trades_by_category_and_edge_bucket() {
        let report = evaluate_samples(&[
            EvaluationSample {
                category: MarketCategory::Sports,
                side: BinarySide::Yes,
                predicted_probability: 0.70,
                edge: 0.05,
                stake: 100.0,
                pnl: Some(42.0),
                outcome: Some(MarketOutcome::Yes),
            },
            EvaluationSample {
                category: MarketCategory::Sports,
                side: BinarySide::No,
                predicted_probability: 0.60,
                edge: 0.11,
                stake: 100.0,
                pnl: Some(-100.0),
                outcome: Some(MarketOutcome::Yes),
            },
            EvaluationSample {
                category: MarketCategory::Crypto,
                side: BinarySide::Yes,
                predicted_probability: 0.20,
                edge: 0.04,
                stake: 50.0,
                pnl: None,
                outcome: None,
            },
        ]);

        assert_eq!(report.closed_trades, 2);
        assert_eq!(report.open_trades, 1);
        assert_eq!(report.category_rows.len(), 2);
        assert_eq!(report.edge_buckets.len(), 3);
        assert!(report.brier_score > 0.0);
        assert!(report.roi < 0.0);
    }
}
