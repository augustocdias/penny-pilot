//! The three native provider adapters — OpenAI, Anthropic, Ollama — behind one shared trait
//! (ADR-0006).
//!
//! Each keeps its provider's own wire shape: OpenAI Structured Outputs, Anthropic tool use
//! with a system prompt, Ollama's JSON mode with a keep-alive. An Ollama classifier may instead
//! be a System One decision model, asked one choice question over the categories. A role with no model name
//! resolves to [`NotConfigured`], so nothing leaves the machine until the user picks a model.

use std::sync::Arc;
use std::time::Duration;

use chrono::NaiveDate;
use penny_pilot_core::ask::Query;
use penny_pilot_core::ports::{BoxFuture, ModelProvider, NotConfigured, Suggestion};
use penny_pilot_core::{Error, Result, Secret};
use serde_json::{Value, json};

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

    /// Reads the code `config.toml` and the API share. `None` when this version does not know
    /// it, so a caller refuses an unknown provider instead of guessing one.
    pub fn parse(code: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|provider| provider.as_str() == code)
    }

    /// Every provider, so `parse`, `as_str` and serde cannot drift apart.
    pub const ALL: [Self; 4] = [Self::None, Self::Openai, Self::Anthropic, Self::Ollama];

    /// The keychain entry this provider needs; `None` when it needs no secret.
    pub fn secret_key(self) -> Option<&'static str> {
        match self {
            Self::None | Self::Ollama => None,
            Self::Openai => Some("openai_api_key"),
            Self::Anthropic => Some("anthropic_api_key"),
        }
    }

    /// Where the provider listens when `model.endpoint` is not set.
    fn default_endpoint(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Openai => "https://api.openai.com/v1",
            Self::Anthropic => "https://api.anthropic.com",
            Self::Ollama => "http://127.0.0.1:11434",
        }
    }
}

/// The request shape the classifier role sends. `Systemone` is the System One decision API
/// (`/v1/systemone`), which decision models such as Clef answer with a probability per
/// category instead of generated text; only the Ollama provider serves it.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ClassifierSchema {
    #[default]
    Chat,
    Systemone,
}

impl ClassifierSchema {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::Systemone => "systemone",
        }
    }
}

/// The `[model]` section as the adapters read it: the provider, where it listens, and the
/// model each role uses (ADR-0003). `endpoint` is the base each provider's own paths hang
/// off, so OpenAI includes `/v1` and Anthropic does not.
#[derive(Debug, Default, Clone)]
pub struct ModelSettings {
    pub provider: Provider,
    pub endpoint: Option<String>,
    pub classifier_model: Option<String>,
    pub reasoning_model: Option<String>,
    pub classifier_schema: ClassifierSchema,
}

/// The application's model ports, shared by HTTP handlers, jobs and commands.
pub struct Models {
    classifier: Arc<dyn ModelProvider>,
    reasoning: Arc<dyn ModelProvider>,
}

impl Default for Models {
    fn default() -> Self {
        Self::from_settings(&ModelSettings::default(), None)
    }
}

impl Models {
    /// Resolve each role from the configuration. A role without a model name, or a provider
    /// without its key, is [`NotConfigured`]: the app calls nothing out of the box.
    pub fn from_settings(settings: &ModelSettings, api_key: Option<&Secret>) -> Self {
        let classifier = settings.classifier_model.as_deref();
        Self {
            classifier: match (settings.classifier_schema, settings.provider, classifier) {
                (ClassifierSchema::Systemone, Provider::Ollama, Some(model)) => {
                    Arc::new(SystemOne {
                        http: http_client(),
                        base: base_url(settings),
                        model: model.to_owned(),
                    })
                }
                // The configuration refuses `systemone` with any other provider.
                (ClassifierSchema::Systemone, _, _) | (ClassifierSchema::Chat, _, _) => {
                    adapter(settings, classifier, api_key)
                }
            },
            reasoning: adapter(settings, settings.reasoning_model.as_deref(), api_key),
        }
    }

    /// The test seam: an end-to-end suite injects a controllable adapter (ADR-0014).
    pub fn with_classifier(classifier: impl ModelProvider) -> Self {
        Self {
            classifier: Arc::new(classifier),
            reasoning: Arc::new(NotConfigured),
        }
    }

    /// The same seam for the reasoning role.
    pub fn with_reasoning(reasoning: impl ModelProvider) -> Self {
        Self {
            classifier: Arc::new(NotConfigured),
            reasoning: Arc::new(reasoning),
        }
    }

    pub fn classifier(&self) -> &dyn ModelProvider {
        self.classifier.as_ref()
    }

    pub fn reasoning(&self) -> &dyn ModelProvider {
        self.reasoning.as_ref()
    }
}

/// One role's adapter, or [`NotConfigured`] when the configuration names no model for it.
fn adapter(
    settings: &ModelSettings,
    model: Option<&str>,
    key: Option<&Secret>,
) -> Arc<dyn ModelProvider> {
    let Some(model) = model else {
        return Arc::new(NotConfigured);
    };
    let base = base_url(settings);
    let model = model.to_owned();
    let http = http_client();

    match (settings.provider, key) {
        (Provider::Openai, Some(key)) => Arc::new(Openai {
            http,
            base,
            model,
            key: key.clone(),
        }),
        (Provider::Anthropic, Some(key)) => Arc::new(Anthropic {
            http,
            base,
            model,
            key: key.clone(),
        }),
        (Provider::Ollama, _) => Arc::new(Ollama { http, base, model }),
        (Provider::None, _) | (Provider::Openai | Provider::Anthropic, None) => {
            Arc::new(NotConfigured)
        }
    }
}

/// The provider's base URL, without a trailing slash.
fn base_url(settings: &ModelSettings) -> String {
    settings
        .endpoint
        .as_deref()
        .unwrap_or_else(|| settings.provider.default_endpoint())
        .trim_end_matches('/')
        .to_owned()
}

fn http_client() -> reqwest::Client {
    // The adapters may be built before the framework installs its TLS provider, and reqwest
    // here has none of its own, so install the provider the framework uses. A stalled
    // provider must not park a queue job forever, so every call has a deadline.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    reqwest::Client::builder()
        .timeout(Duration::from_secs(60))
        .build()
        .expect("the HTTP client builds")
}

/// What the classifier role is asked for, whichever wire shape carries it (ADR-0006).
fn suggestion_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["category", "confidence"],
        "properties": {
            "category": {
                "type": "string",
                "description": "The category name that fits the merchant."
            },
            "confidence": {
                "type": "number",
                "description": "The model's own certainty in that category, from 0 to 1."
            }
        }
    })
}

const CLASSIFY_SYSTEM: &str = "You categorize bank transactions. Answer with one JSON object \
    {\"category\": <category name>, \"confidence\": <0 to 1>} and nothing else. The category is one \
    of the categories the user has, spelled as given. The confidence is your own certainty in \
    the category.";

/// The classifier's question: the merchant and the categories the answer may name, so the model
/// picks one the app can place instead of inventing a name (ADR-0006).
fn classify_prompt(merchant: &str, categories: &[String]) -> String {
    format!(
        "Merchant: {}\nCategories: {}",
        merchant.trim(),
        categories.join(", ")
    )
}

const ANSWER_SYSTEM: &str = "You answer questions about the user's own budget. Be brief and \
    name the amounts and currencies you use.";

/// What the reasoning role writes before anything is counted: the query behind the question
/// (ADR-0003). The schema carries every property, as a strict one must, and `category_id` takes
/// null when the question names none.
fn query_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["kind", "from", "to", "category_id"],
        "properties": {
            "kind": {
                "type": "string",
                "enum": ["spend", "by_category", "month_over_month", "forecast"],
                "description": "spend: one total for the months. by_category: every category's \
                    spend. month_over_month: the month in `to` against the month before it. \
                    forecast: the month after the months named."
            },
            "from": {
                "type": "string",
                "description": "The first month the question reads, as YYYY-MM."
            },
            "to": {
                "type": "string",
                "description": "The last month the question reads, as YYYY-MM; the same as \
                    `from` when the question names one month."
            },
            "category_id": {
                "type": ["integer", "null"],
                "description": "Narrows a spend question to one category and the categories \
                    below it; null when the question names none."
            }
        }
    })
}

const INTERPRET_SYSTEM: &str = "You turn one plain-language question about the user's own \
    budget into the query that answers it. Answer with one JSON object and nothing else.";

/// The question with the day it was asked, so a relative month resolves against real dates.
fn asked(question: &str, today: NaiveDate) -> String {
    format!("{} Today is {}.", question.trim(), today.format("%Y-%m-%d"))
}

fn interpreted(text: &str) -> Result<Query> {
    serde_json::from_str(text)
        .map_err(|error| Error::Backend(format!("the model did not answer with a query: {error}")))
}

#[derive(serde::Deserialize)]
struct WireSuggestion {
    category: String,
    confidence: f32,
}

fn suggested(text: &str) -> Result<Suggestion> {
    let wire: WireSuggestion = serde_json::from_str(text).map_err(|error| {
        Error::Backend(format!(
            "the model did not answer with a suggestion: {error}"
        ))
    })?;

    if !(0.0..=1.0).contains(&wire.confidence) {
        return Err(Error::Backend(format!(
            "the model reported a confidence outside 0 to 1: {}",
            wire.confidence
        )));
    }

    Ok(Suggestion {
        category: wire.category,
        confidence: wire.confidence,
    })
}

fn unexpected(reply: &Value) -> Error {
    Error::Backend(format!("the provider answered without an answer: {reply}"))
}

/// The text blocks of a Messages reply, which is where every non-tool answer lands.
fn text_of(reply: &Value) -> Result<String> {
    let answer: String = reply["content"]
        .as_array()
        .ok_or_else(|| unexpected(reply))?
        .iter()
        .filter_map(|block| block["text"].as_str())
        .collect();

    if answer.is_empty() {
        return Err(unexpected(reply));
    }

    Ok(answer)
}

/// Send one JSON request and read its JSON reply, so each adapter states only its own shape.
async fn post_json(
    http: &reqwest::Client,
    url: &str,
    headers: Vec<(&'static str, String)>,
    body: Value,
) -> Result<Value> {
    let mut request = http.post(url).header("content-type", "application/json");
    for (name, value) in headers {
        request = request.header(name, value);
    }

    let response = request
        .body(body.to_string())
        .send()
        .await
        .map_err(|error| Error::Backend(format!("{url}: {error}")))?;
    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|error| Error::Backend(format!("{url}: {error}")))?;

    if !status.is_success() {
        return Err(Error::Backend(format!("{url}: {status}: {text}")));
    }

    serde_json::from_str(&text)
        .map_err(|error| Error::Backend(format!("{url}: the reply is not JSON: {error}")))
}

struct Openai {
    http: reqwest::Client,
    base: String,
    model: String,
    key: Secret,
}

impl Openai {
    fn headers(&self) -> Vec<(&'static str, String)> {
        vec![("authorization", format!("Bearer {}", self.key.expose()))]
    }
}

impl ModelProvider for Openai {
    fn name(&self) -> &'static str {
        "openai"
    }

    fn classify(&self, merchant: &str, categories: &[String]) -> BoxFuture<'_, Result<Suggestion>> {
        let body = json!({
            "model": self.model,
            "messages": [
                { "role": "system", "content": CLASSIFY_SYSTEM },
                { "role": "user", "content": classify_prompt(merchant, categories) },
            ],
            "response_format": {
                "type": "json_schema",
                "json_schema": {
                    "name": "suggestion",
                    "strict": true,
                    "schema": suggestion_schema(),
                },
            },
        });
        let url = format!("{}/chat/completions", self.base);

        Box::pin(async move {
            let reply = post_json(&self.http, &url, self.headers(), body).await?;
            let content = reply["choices"][0]["message"]["content"]
                .as_str()
                .ok_or_else(|| unexpected(&reply))?;

            suggested(content)
        })
    }

    fn answer(&self, question: &str) -> BoxFuture<'_, Result<String>> {
        let body = json!({
            "model": self.model,
            "messages": [
                { "role": "system", "content": ANSWER_SYSTEM },
                { "role": "user", "content": question },
            ],
        });
        let url = format!("{}/chat/completions", self.base);

        Box::pin(async move {
            let reply = post_json(&self.http, &url, self.headers(), body).await?;

            reply["choices"][0]["message"]["content"]
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| unexpected(&reply))
        })
    }

    fn interpret(&self, question: &str, today: NaiveDate) -> BoxFuture<'_, Result<Query>> {
        let body = json!({
            "model": self.model,
            "messages": [
                { "role": "system", "content": INTERPRET_SYSTEM },
                { "role": "user", "content": asked(question, today) },
            ],
            "response_format": {
                "type": "json_schema",
                "json_schema": {
                    "name": "query",
                    "strict": true,
                    "schema": query_schema(),
                },
            },
        });
        let url = format!("{}/chat/completions", self.base);

        Box::pin(async move {
            let reply = post_json(&self.http, &url, self.headers(), body).await?;
            let content = reply["choices"][0]["message"]["content"]
                .as_str()
                .ok_or_else(|| unexpected(&reply))?;

            interpreted(content)
        })
    }
}

struct Anthropic {
    http: reqwest::Client,
    base: String,
    model: String,
    key: Secret,
}

impl Anthropic {
    fn headers(&self) -> Vec<(&'static str, String)> {
        vec![
            ("x-api-key", self.key.expose().to_owned()),
            ("anthropic-version", "2026-10-21".to_owned()),
        ]
    }
}

impl ModelProvider for Anthropic {
    fn name(&self) -> &'static str {
        "anthropic"
    }

    fn classify(&self, merchant: &str, categories: &[String]) -> BoxFuture<'_, Result<Suggestion>> {
        // Forced tool use answers 400 on the newest Claude models, so the schema goes
        // through structured outputs, which every model accepts.
        let body = json!({
            "model": self.model,
            "max_tokens": 1024,
            "system": CLASSIFY_SYSTEM,
            "messages": [{ "role": "user", "content": classify_prompt(merchant, categories) }],
            "output_config": {
                "format": {
                    "type": "json_schema",
                    "schema": suggestion_schema(),
                },
            },
        });
        let url = format!("{}/v1/messages", self.base);

        Box::pin(async move {
            let reply = post_json(&self.http, &url, self.headers(), body).await?;

            suggested(&text_of(&reply)?)
        })
    }

    fn answer(&self, question: &str) -> BoxFuture<'_, Result<String>> {
        let body = json!({
            "model": self.model,
            "max_tokens": 2048,
            "system": ANSWER_SYSTEM,
            "messages": [{ "role": "user", "content": question }],
        });
        let url = format!("{}/v1/messages", self.base);

        Box::pin(async move {
            let reply = post_json(&self.http, &url, self.headers(), body).await?;

            text_of(&reply)
        })
    }

    fn interpret(&self, question: &str, today: NaiveDate) -> BoxFuture<'_, Result<Query>> {
        let body = json!({
            "model": self.model,
            "max_tokens": 1024,
            "system": INTERPRET_SYSTEM,
            "messages": [{ "role": "user", "content": asked(question, today) }],
            "output_config": {
                "format": {
                    "type": "json_schema",
                    "schema": query_schema(),
                },
            },
        });
        let url = format!("{}/v1/messages", self.base);

        Box::pin(async move {
            let reply = post_json(&self.http, &url, self.headers(), body).await?;

            interpreted(&text_of(&reply)?)
        })
    }
}

struct Ollama {
    http: reqwest::Client,
    base: String,
    model: String,
}

impl ModelProvider for Ollama {
    fn name(&self) -> &'static str {
        "ollama"
    }

    fn classify(&self, merchant: &str, categories: &[String]) -> BoxFuture<'_, Result<Suggestion>> {
        // JSON mode, plus a keep-alive so the local model stays loaded between transactions.
        let body = json!({
            "model": self.model,
            "messages": [
                { "role": "system", "content": CLASSIFY_SYSTEM },
                { "role": "user", "content": classify_prompt(merchant, categories) },
            ],
            "stream": false,
            "format": "json",
            "keep_alive": "5m",
        });
        let url = format!("{}/api/chat", self.base);

        Box::pin(async move {
            let reply = post_json(&self.http, &url, Vec::new(), body).await?;
            let content = reply["message"]["content"]
                .as_str()
                .ok_or_else(|| unexpected(&reply))?;

            suggested(content)
        })
    }

    fn answer(&self, question: &str) -> BoxFuture<'_, Result<String>> {
        let body = json!({
            "model": self.model,
            "messages": [
                { "role": "system", "content": ANSWER_SYSTEM },
                { "role": "user", "content": question },
            ],
            "stream": false,
            "keep_alive": "5m",
        });
        let url = format!("{}/api/chat", self.base);

        Box::pin(async move {
            let reply = post_json(&self.http, &url, Vec::new(), body).await?;

            reply["message"]["content"]
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| unexpected(&reply))
        })
    }

    fn interpret(&self, question: &str, today: NaiveDate) -> BoxFuture<'_, Result<Query>> {
        let body = json!({
            "model": self.model,
            "messages": [
                { "role": "system", "content": INTERPRET_SYSTEM },
                { "role": "user", "content": format!(
                    "{}\nAnswer with one JSON object holding kind, from, to and category_id.",
                    asked(question, today),
                ) },
            ],
            "stream": false,
            "format": "json",
            "keep_alive": "5m",
        });
        let url = format!("{}/api/chat", self.base);

        Box::pin(async move {
            let reply = post_json(&self.http, &url, Vec::new(), body).await?;
            let content = reply["message"]["content"]
                .as_str()
                .ok_or_else(|| unexpected(&reply))?;

            interpreted(content)
        })
    }
}

/// A System One decision model behind Ollama's `/v1/systemone`, for the classifier role only.
/// It scores every category in one pass and generates no text, so the suggestion is the
/// likeliest category and the confidence that category's probability.
struct SystemOne {
    http: reqwest::Client,
    base: String,
    model: String,
}

/// The one question a classification asks, named in the request and the answer.
const SYSTEMONE_QUESTION: &str = "category";

impl ModelProvider for SystemOne {
    fn name(&self) -> &'static str {
        "ollama"
    }

    fn classify(&self, merchant: &str, categories: &[String]) -> BoxFuture<'_, Result<Suggestion>> {
        // Option keys are the category names; a repeated name is one option, as the answer
        // names a category and cannot tell two of the same name apart.
        let criteria: serde_json::Map<String, Value> = categories
            .iter()
            .filter(|name| !name.trim().is_empty())
            .map(|name| (name.clone(), Value::Null))
            .collect();
        let options = criteria.len();
        let body = json!({
            "model": self.model,
            "state": merchant.trim(),
            "questions": {
                SYSTEMONE_QUESTION: {
                    "type": "choice",
                    "instructions": "Which of the user's spending categories fits a bank transaction from this merchant?",
                    "criteria": criteria,
                },
            },
            "keep_alive": "5m",
        });
        let url = format!("{}/v1/systemone", self.base);

        Box::pin(async move {
            // A choice needs two options; with fewer there is nothing for the model to decide.
            if options < 2 {
                return Err(Error::Invalid(
                    "a System One classification needs at least two categories".to_owned(),
                ));
            }
            let reply = post_json(&self.http, &url, Vec::new(), body).await?;
            chosen(&reply)
        })
    }

    fn interpret(&self, _question: &str, _today: NaiveDate) -> BoxFuture<'_, Result<Query>> {
        Box::pin(async { Err(systemone_only_classifies()) })
    }

    fn answer(&self, _question: &str) -> BoxFuture<'_, Result<String>> {
        Box::pin(async { Err(systemone_only_classifies()) })
    }
}

fn systemone_only_classifies() -> Error {
    Error::Invalid("a System One model only answers the classifier role".to_owned())
}

/// The likeliest category of a System One choice answer, with its probability.
fn chosen(reply: &Value) -> Result<Suggestion> {
    let answer = &reply["answers"][SYSTEMONE_QUESTION];
    let category = answer["choice"].as_str().ok_or_else(|| unexpected(reply))?;
    let probability = answer["probabilities"][category]
        .as_f64()
        .ok_or_else(|| unexpected(reply))?;

    if !(0.0..=1.0).contains(&probability) {
        return Err(Error::Backend(format!(
            "the model reported a probability outside 0 to 1: {probability}"
        )));
    }

    Ok(Suggestion {
        category: category.to_owned(),
        // A probability fits f32's precision for a threshold comparison.
        #[expect(clippy::cast_possible_truncation, reason = "a probability from 0 to 1")]
        confidence: probability as f32,
    })
}
