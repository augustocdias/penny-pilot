//! Interfaces that external I/O implements (ADR-0013). Persistence and adapters depend
//! on these; nothing here talks to the outside world.

use std::future::Future;
use std::pin::Pin;

use chrono::NaiveDate;

use crate::ask::Query;
use crate::{Error, Result, Secret};

/// A boxed future, so a port needs no async-trait dependency.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A model's opinion about one uncategorized transaction (ADR-0006).
#[derive(Debug, Clone, PartialEq)]
pub struct Suggestion {
    pub category: String,
    pub confidence: f32,
}

/// One model behind the two roles of ADR-0003: a fast classifier and a capable reasoner.
/// `Error::ModelNotConfigured` tells the caller to park its work instead of guessing.
pub trait ModelProvider: Send + Sync + 'static {
    fn name(&self) -> &'static str;

    /// Classify a canonical merchant name against the categories the user has, so the answer
    /// names one of them instead of a name the app cannot place.
    fn classify(&self, merchant: &str, categories: &[String]) -> BoxFuture<'_, Result<Suggestion>>;

    /// Write the query behind a plain-language question, which the app answers from its own
    /// data (ADR-0003). `today` is what "last month" counts back from.
    fn interpret(&self, question: &str, today: NaiveDate) -> BoxFuture<'_, Result<Query>>;

    /// Answer a plain-language question about the user's own budget data.
    fn answer(&self, question: &str) -> BoxFuture<'_, Result<String>>;
}

/// Secrets live in the OS keychain, never in `config.toml` or the database (ADR-0010).
pub trait SecretStore: Send + Sync + 'static {
    fn get(&self, key: &str) -> Result<Option<Secret>>;
    fn set(&self, key: &str, secret: &Secret) -> Result<()>;
}

/// The classifier role for an application that has no model yet (ADR-0007).
pub struct NotConfigured;

impl ModelProvider for NotConfigured {
    fn name(&self) -> &'static str {
        "none"
    }

    fn classify(
        &self,
        _merchant: &str,
        _categories: &[String],
    ) -> BoxFuture<'_, Result<Suggestion>> {
        Box::pin(async { Err(Error::ModelNotConfigured) })
    }

    fn interpret(&self, _question: &str, _today: NaiveDate) -> BoxFuture<'_, Result<Query>> {
        Box::pin(async { Err(Error::ModelNotConfigured) })
    }

    fn answer(&self, _question: &str) -> BoxFuture<'_, Result<String>> {
        Box::pin(async { Err(Error::ModelNotConfigured) })
    }
}
