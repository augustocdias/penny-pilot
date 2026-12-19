//! Test doubles for the end-to-end suite (ADR-0014). They behave like the real port;
//! nothing here talks to a provider or a keychain.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use penny_pilot_core::ports::{BoxFuture, ModelProvider, SecretStore, Suggestion};
use penny_pilot_core::{Error, Result, Secret};

/// A classifier whose answer the test chooses.
#[derive(Debug, Clone)]
pub struct FakeModel {
    suggestion: Suggestion,
    answer: Option<String>,
}

impl FakeModel {
    pub fn new(category: impl Into<String>, confidence: f32) -> Self {
        Self {
            suggestion: Suggestion {
                category: category.into(),
                confidence,
            },
            answer: None,
        }
    }

    /// Also answer the reasoning role with a fixed text.
    pub fn answering(mut self, answer: impl Into<String>) -> Self {
        self.answer = Some(answer.into());
        self
    }
}

impl ModelProvider for FakeModel {
    fn name(&self) -> &'static str {
        "fake"
    }

    fn classify(&self, _merchant: &str) -> BoxFuture<'_, Result<Suggestion>> {
        let suggestion = self.suggestion.clone();
        Box::pin(async move { Ok(suggestion) })
    }

    fn answer(&self, _question: &str) -> BoxFuture<'_, Result<String>> {
        let answer = self.answer.clone();
        Box::pin(async move { answer.ok_or(Error::ModelNotConfigured) })
    }
}

/// An in-memory keychain, so a suite boots without a Secret Service daemon.
#[derive(Default)]
pub struct FakeSecretStore {
    values: Mutex<HashMap<String, Secret>>,
}

impl FakeSecretStore {
    pub fn with(key: &str, value: &str) -> Arc<Self> {
        let store = Self::default();
        store
            .values
            .lock()
            .expect("the fake store is not poisoned")
            .insert(key.to_owned(), Secret::new(value));

        Arc::new(store)
    }
}

impl SecretStore for FakeSecretStore {
    fn get(&self, key: &str) -> Result<Option<Secret>> {
        Ok(self
            .values
            .lock()
            .map_err(|_| Error::Backend("the fake keychain is poisoned".to_owned()))?
            .get(key)
            .cloned())
    }

    fn set(&self, key: &str, secret: &Secret) -> Result<()> {
        self.values
            .lock()
            .map_err(|_| Error::Backend("the fake keychain is poisoned".to_owned()))?
            .insert(key.to_owned(), secret.clone());

        Ok(())
    }
}
