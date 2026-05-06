use crate::schema::{BinarySide, MarketCategory};
use anyhow::{bail, Result};
use chrono::{DateTime, Utc};

#[derive(Debug, Clone)]
pub struct ExecutionOrder {
    pub market_id: String,
    pub title: String,
    pub category: MarketCategory,
    pub side: BinarySide,
    pub limit_price: f64,
    pub stake: f64,
    pub quantity: f64,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub enum ExecutionStatus {
    Preview,
    Rejected,
}

#[derive(Debug, Clone)]
pub struct ExecutionReport {
    pub status: ExecutionStatus,
    pub order: ExecutionOrder,
    pub message: String,
}

pub trait ExecutionAdapter {
    fn submit_order(&self, order: ExecutionOrder) -> Result<ExecutionReport>;
}

pub struct PreviewExecutionAdapter;

impl ExecutionAdapter for PreviewExecutionAdapter {
    fn submit_order(&self, order: ExecutionOrder) -> Result<ExecutionReport> {
        Ok(ExecutionReport {
            status: ExecutionStatus::Preview,
            order,
            message: "preview only; no live order was placed".to_string(),
        })
    }
}

pub struct LiveExecutionDisabledAdapter;

impl ExecutionAdapter for LiveExecutionDisabledAdapter {
    fn submit_order(&self, _order: ExecutionOrder) -> Result<ExecutionReport> {
        bail!("live execution is intentionally disabled; implement a dedicated authenticated adapter before enabling real orders")
    }
}
