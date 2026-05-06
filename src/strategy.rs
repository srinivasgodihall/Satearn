use crate::{
    predictors::Prediction,
    schema::{BinarySide, Market},
};
use std::fmt;

#[derive(Debug, Clone)]
pub struct StrategyConfig {
    pub execution_buffer: f64,
    pub minimum_edge_threshold: f64,
}

impl Default for StrategyConfig {
    fn default() -> Self {
        Self {
            execution_buffer: 0.02,
            minimum_edge_threshold: 0.03,
        }
    }
}

#[derive(Debug, Clone)]
pub struct StrategyEngine {
    config: StrategyConfig,
}

impl StrategyEngine {
    pub fn new(config: StrategyConfig) -> Self {
        Self { config }
    }

    pub fn evaluate(&self, market: &Market, prediction: &Prediction) -> TradeDecision {
        let yes_edge = prediction.p_yes - market.yes_ask - self.config.execution_buffer;
        let no_edge = prediction.p_no - market.no_ask - self.config.execution_buffer;
        let threshold = self.config.minimum_edge_threshold;

        let action = match (yes_edge >= threshold, no_edge >= threshold) {
            (true, false) => TradeAction::BuyYes,
            (false, true) => TradeAction::BuyNo,
            (true, true) if yes_edge >= no_edge => TradeAction::BuyYes,
            (true, true) => TradeAction::BuyNo,
            _ => TradeAction::NoTrade,
        };

        let selected_edge = match action {
            TradeAction::BuyYes => yes_edge,
            TradeAction::BuyNo => no_edge,
            TradeAction::NoTrade => yes_edge.max(no_edge),
        };

        let rationale = match action {
            TradeAction::BuyYes => format!(
                "BUY_YES because p_yes {:.3} clears ask {:.3} by {:.3} after buffer {:.3}",
                prediction.p_yes, market.yes_ask, yes_edge, self.config.execution_buffer
            ),
            TradeAction::BuyNo => format!(
                "BUY_NO because p_no {:.3} clears ask {:.3} by {:.3} after buffer {:.3}",
                prediction.p_no, market.no_ask, no_edge, self.config.execution_buffer
            ),
            TradeAction::NoTrade => format!(
                "NO_TRADE because yes_edge {:.3} and no_edge {:.3} are below threshold {:.3}",
                yes_edge, no_edge, threshold
            ),
        };

        TradeDecision {
            action,
            p_yes: prediction.p_yes,
            p_no: prediction.p_no,
            confidence: prediction.confidence,
            yes_edge,
            no_edge,
            selected_edge,
            rationale,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TradeAction {
    BuyYes,
    BuyNo,
    NoTrade,
}

impl fmt::Display for TradeAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self {
            Self::BuyYes => "BUY_YES",
            Self::BuyNo => "BUY_NO",
            Self::NoTrade => "NO_TRADE",
        };
        write!(f, "{label}")
    }
}

#[derive(Debug, Clone)]
pub struct TradeDecision {
    pub action: TradeAction,
    pub p_yes: f64,
    pub p_no: f64,
    pub confidence: f64,
    pub yes_edge: f64,
    pub no_edge: f64,
    pub selected_edge: f64,
    pub rationale: String,
}

impl TradeDecision {
    pub fn side(&self) -> Option<BinarySide> {
        match self.action {
            TradeAction::BuyYes => Some(BinarySide::Yes),
            TradeAction::BuyNo => Some(BinarySide::No),
            TradeAction::NoTrade => None,
        }
    }
}
