//! The classifier role for the configured provider.
//!
//! Provider adapters land with the model-provider ticket; until then every configuration
//! resolves to [`core::ports::NotConfigured`], which reports `ModelNotConfigured` so
//! callers park their work instead of guessing (ADR-0007).

use std::sync::Arc;

use penny_pilot_core::ports::{ModelProvider, NotConfigured};

/// The model providers a `config.toml` may name (ADR-0006).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    #[default]
    None,
    Openai,
    Anthropic,
    Ollama,
}

impl Provider {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Openai => "openai",
            Self::Anthropic => "anthropic",
            Self::Ollama => "ollama",
        }
    }

    /// The keychain entry this provider needs; `None` when it needs no secret.
    pub fn secret_key(self) -> Option<&'static str> {
        match self {
            Self::None | Self::Ollama => None,
            Self::Openai => Some("openai_api_key"),
            Self::Anthropic => Some("anthropic_api_key"),
        }
    }
}

/// The application's model ports, shared by HTTP handlers, jobs and commands.
pub struct Models {
    classifier: Arc<dyn ModelProvider>,
}

impl Models {
    /// What a configuration resolves to: no adapter yet, so categorization parks.
    pub fn from_provider(_provider: Provider) -> Self {
        Self {
            classifier: Arc::new(NotConfigured),
        }
    }

    /// The test seam: an end-to-end suite injects a controllable adapter (ADR-0014).
    pub fn with_classifier(classifier: impl ModelProvider) -> Self {
        Self {
            classifier: Arc::new(classifier),
        }
    }

    pub fn classifier(&self) -> &dyn ModelProvider {
        self.classifier.as_ref()
    }
}
