use crate::{
    schema::{BinarySide, Market, MarketCategory, MarketOutcome},
    strategy::{TradeAction, TradeDecision},
};
use anyhow::{anyhow, Result};
use chrono::{DateTime, Utc};
use std::collections::HashMap;

#[derive(Debug, Clone)]
pub struct RiskLimits {
    pub max_position_per_market: f64,
    pub max_exposure_per_category: f64,
    pub max_total_open_positions: usize,
    pub min_market_liquidity: f64,
    pub min_edge_threshold: f64,
    pub require_valid_quote: bool,
    pub max_side_spread: Option<f64>,
    pub min_trade_probability: f64,
    pub longshot_price_threshold: f64,
    pub min_longshot_probability: f64,
    pub min_longshot_confidence: f64,
    pub max_longshot_stake_fraction: f64,
}

impl Default for RiskLimits {
    fn default() -> Self {
        Self {
            max_position_per_market: 250.0,
            max_exposure_per_category: 750.0,
            max_total_open_positions: 12,
            min_market_liquidity: 10_000.0,
            min_edge_threshold: 0.03,
            require_valid_quote: true,
            max_side_spread: Some(0.25),
            min_trade_probability: 0.06,
            longshot_price_threshold: 0.05,
            min_longshot_probability: 0.12,
            min_longshot_confidence: 0.55,
            max_longshot_stake_fraction: 0.35,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ApprovedTrade {
    pub market_id: String,
    pub title: String,
    pub category: MarketCategory,
    pub side: BinarySide,
    pub price: f64,
    pub stake: f64,
    pub quantity: f64,
    pub predicted_probability: f64,
    pub edge: f64,
}

#[derive(Debug, Clone)]
pub struct Position {
    pub market_id: String,
    pub title: String,
    pub category: MarketCategory,
    pub side: BinarySide,
    pub entry_price: f64,
    pub stake: f64,
    pub quantity: f64,
    pub entered_at: DateTime<Utc>,
    pub predicted_probability: f64,
    pub edge: f64,
}

#[derive(Debug, Clone)]
pub struct ClosedPosition {
    pub market_id: String,
    pub title: String,
    pub category: MarketCategory,
    pub side: BinarySide,
    pub entry_price: f64,
    pub stake: f64,
    pub quantity: f64,
    pub entered_at: DateTime<Utc>,
    pub resolved_at: DateTime<Utc>,
    pub outcome: MarketOutcome,
    pub payout: f64,
    pub pnl: f64,
}

#[derive(Debug, Clone)]
pub struct Portfolio {
    pub starting_bankroll: f64,
    cash: f64,
    open_positions: HashMap<String, Position>,
    closed_positions: Vec<ClosedPosition>,
}

impl Portfolio {
    pub fn new(starting_bankroll: f64) -> Self {
        Self {
            starting_bankroll,
            cash: starting_bankroll,
            open_positions: HashMap::new(),
            closed_positions: Vec::new(),
        }
    }

    pub fn cash(&self) -> f64 {
        self.cash
    }

    pub fn open_position(&mut self, trade: ApprovedTrade, entered_at: DateTime<Utc>) -> Result<()> {
        if self.open_positions.contains_key(&trade.market_id) {
            return Err(anyhow!(
                "position for market {} is already open",
                trade.market_id
            ));
        }

        if self.cash + 1e-9 < trade.stake {
            return Err(anyhow!(
                "insufficient cash to open position for market {}",
                trade.market_id
            ));
        }

        self.cash -= trade.stake;
        self.open_positions.insert(
            trade.market_id.clone(),
            Position {
                market_id: trade.market_id,
                title: trade.title,
                category: trade.category,
                side: trade.side,
                entry_price: trade.price,
                stake: trade.stake,
                quantity: trade.quantity,
                entered_at,
                predicted_probability: trade.predicted_probability,
                edge: trade.edge,
            },
        );

        Ok(())
    }

    pub fn resolve_position(
        &mut self,
        market_id: &str,
        outcome: MarketOutcome,
        resolved_at: DateTime<Utc>,
    ) -> Option<ClosedPosition> {
        let position = self.open_positions.remove(market_id)?;
        let payout = match outcome {
            MarketOutcome::Invalid => position.stake,
            _ if position.side.wins(outcome) => position.quantity,
            _ => 0.0,
        };
        let pnl = payout - position.stake;
        self.cash += payout;

        let closed = ClosedPosition {
            market_id: position.market_id,
            title: position.title,
            category: position.category,
            side: position.side,
            entry_price: position.entry_price,
            stake: position.stake,
            quantity: position.quantity,
            entered_at: position.entered_at,
            resolved_at,
            outcome,
            payout,
            pnl,
        };

        self.closed_positions.push(closed.clone());
        Some(closed)
    }

    pub fn has_open_position(&self, market_id: &str) -> bool {
        self.open_positions.contains_key(market_id)
    }

    pub fn open_positions_count(&self) -> usize {
        self.open_positions.len()
    }

    pub fn open_exposure(&self) -> f64 {
        self.open_positions
            .values()
            .map(|position| position.stake)
            .sum()
    }

    pub fn category_exposure(&self, category: MarketCategory) -> f64 {
        self.open_positions
            .values()
            .filter(|position| position.category == category)
            .map(|position| position.stake)
            .sum()
    }

    pub fn realized_pnl(&self) -> f64 {
        self.closed_positions
            .iter()
            .map(|position| position.pnl)
            .sum()
    }

    pub fn win_rate(&self) -> f64 {
        let completed = self
            .closed_positions
            .iter()
            .filter(|position| position.outcome != MarketOutcome::Invalid)
            .count();

        if completed == 0 {
            return 0.0;
        }

        let wins = self
            .closed_positions
            .iter()
            .filter(|position| position.pnl > 0.0)
            .count();

        wins as f64 / completed as f64
    }

    pub fn closed_positions(&self) -> &[ClosedPosition] {
        &self.closed_positions
    }

    pub fn open_positions(&self) -> impl Iterator<Item = &Position> {
        self.open_positions.values()
    }
}

#[derive(Debug, Clone)]
pub struct RiskEngine {
    limits: RiskLimits,
}

impl RiskEngine {
    pub fn new(limits: RiskLimits) -> Self {
        Self { limits }
    }

    pub fn approve(
        &self,
        portfolio: &Portfolio,
        market: &Market,
        decision: &TradeDecision,
    ) -> std::result::Result<ApprovedTrade, String> {
        let side = decision
            .side()
            .ok_or_else(|| "strategy returned NO_TRADE".to_string())?;

        if market.liquidity < self.limits.min_market_liquidity {
            return Err(format!(
                "market liquidity {:.0} is below minimum {:.0}",
                market.liquidity, self.limits.min_market_liquidity
            ));
        }

        if self.limits.require_valid_quote && !market.has_valid_quote() {
            return Err(format!(
                "quote failed sanity checks{}",
                market
                    .quote_warning()
                    .map(|warning| format!(": {warning}"))
                    .unwrap_or_default()
            ));
        }

        if let Some(max_side_spread) = self.limits.max_side_spread {
            match market.max_side_spread() {
                Some(spread) if spread <= max_side_spread => {}
                Some(spread) => {
                    return Err(format!(
                        "max side spread {:.3} exceeds limit {:.3}",
                        spread, max_side_spread
                    ));
                }
                None => return Err("quote spread is unavailable".to_string()),
            }
        }

        if decision.selected_edge < self.limits.min_edge_threshold {
            return Err(format!(
                "edge {:.3} is below risk threshold {:.3}",
                decision.selected_edge, self.limits.min_edge_threshold
            ));
        }

        if portfolio.has_open_position(&market.market_id) {
            return Err("position already open for this market".to_string());
        }

        if portfolio.open_positions_count() >= self.limits.max_total_open_positions {
            return Err(format!(
                "max total open positions {} reached",
                self.limits.max_total_open_positions
            ));
        }

        let category = market.effective_category();
        let category_room =
            self.limits.max_exposure_per_category - portfolio.category_exposure(category);
        if category_room <= 0.0 {
            return Err(format!("category exposure limit reached for {}", category));
        }

        let price = match decision.action {
            TradeAction::BuyYes => market.yes_ask,
            TradeAction::BuyNo => market.no_ask,
            TradeAction::NoTrade => return Err("strategy returned NO_TRADE".to_string()),
        };

        if !(0.0..1.0).contains(&price) {
            return Err(format!("invalid tradable price {:.3}", price));
        }

        let predicted_probability = match side {
            BinarySide::Yes => decision.p_yes,
            BinarySide::No => decision.p_no,
        };

        if predicted_probability < self.limits.min_trade_probability {
            return Err(format!(
                "predicted probability {:.3} is below minimum {:.3}",
                predicted_probability, self.limits.min_trade_probability
            ));
        }

        let is_longshot = price <= self.limits.longshot_price_threshold;
        if is_longshot {
            if predicted_probability < self.limits.min_longshot_probability {
                return Err(format!(
                    "longshot probability {:.3} is below minimum {:.3}",
                    predicted_probability, self.limits.min_longshot_probability
                ));
            }

            if decision.confidence < self.limits.min_longshot_confidence {
                return Err(format!(
                    "longshot confidence {:.2} is below minimum {:.2}",
                    decision.confidence, self.limits.min_longshot_confidence
                ));
            }
        }

        let max_stake = self
            .limits
            .max_position_per_market
            .min(category_room)
            .min(portfolio.cash());

        if max_stake <= 0.0 {
            return Err("no bankroll available for a new position".to_string());
        }

        let edge_scale =
            (decision.selected_edge / (self.limits.min_edge_threshold * 2.0)).clamp(0.25, 1.0);
        let longshot_cap = if is_longshot {
            self.limits.max_position_per_market * self.limits.max_longshot_stake_fraction
        } else {
            self.limits.max_position_per_market
        };
        let stake = (self.limits.max_position_per_market * edge_scale)
            .min(longshot_cap)
            .min(max_stake);

        if stake < price {
            return Err("stake is too small relative to contract price".to_string());
        }

        Ok(ApprovedTrade {
            market_id: market.market_id.clone(),
            title: market.title.clone(),
            category,
            side,
            price,
            stake,
            quantity: stake / price,
            predicted_probability,
            edge: decision.selected_edge,
        })
    }
}
