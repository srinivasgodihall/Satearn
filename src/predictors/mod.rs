pub mod baseline;

use crate::{
    rules::ParsedRuleMetadata,
    schema::{Market, MarketCategory},
    signals::SignalBook,
};
use std::{collections::HashMap, sync::Arc};

#[derive(Debug, Clone)]
pub struct Prediction {
    pub model_name: String,
    pub p_yes: f64,
    pub p_no: f64,
    pub confidence: f64,
    pub rationale: String,
}

impl Prediction {
    pub fn new(
        model_name: impl Into<String>,
        p_yes: f64,
        confidence: f64,
        rationale: impl Into<String>,
    ) -> Self {
        let bounded = p_yes.clamp(0.01, 0.99);
        Self {
            model_name: model_name.into(),
            p_yes: bounded,
            p_no: 1.0 - bounded,
            confidence: confidence.clamp(0.0, 1.0),
            rationale: rationale.into(),
        }
    }
}

pub trait Predictor: Send + Sync {
    fn name(&self) -> &'static str;
    fn category(&self) -> MarketCategory;
    fn predict(&self, market: &Market, rules: &ParsedRuleMetadata) -> Prediction;

    fn predict_with_signals(
        &self,
        market: &Market,
        rules: &ParsedRuleMetadata,
        _signals: Option<&SignalBook>,
    ) -> Prediction {
        self.predict(market, rules)
    }
}

#[derive(Clone)]
pub struct PredictorRegistry {
    predictors: HashMap<MarketCategory, Arc<dyn Predictor>>,
    fallback: Arc<dyn Predictor>,
    signal_book: Option<Arc<SignalBook>>,
}

impl PredictorRegistry {
    pub fn new(fallback: Arc<dyn Predictor>) -> Self {
        Self {
            predictors: HashMap::new(),
            fallback,
            signal_book: None,
        }
    }

    pub fn with_signal_book(mut self, signal_book: SignalBook) -> Self {
        self.signal_book = Some(Arc::new(signal_book));
        self
    }

    pub fn register<P>(&mut self, predictor: P)
    where
        P: Predictor + 'static,
    {
        self.predictors
            .insert(predictor.category(), Arc::new(predictor));
    }

    pub fn predict(
        &self,
        category: MarketCategory,
        market: &Market,
        rules: &ParsedRuleMetadata,
    ) -> Prediction {
        self.predictors
            .get(&category)
            .unwrap_or(&self.fallback)
            .predict_with_signals(market, rules, self.signal_book.as_deref())
    }
}

impl Default for PredictorRegistry {
    fn default() -> Self {
        baseline::default_registry()
    }
}
