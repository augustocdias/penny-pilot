//! Webhook delivery (ADR-0010, spec #25): the app posts an alert as JSON to every URL the user
//! stored, and no shared secret is part of v1.

use std::time::Duration;

use serde::Serialize;

/// How long one post may take before it counts as a failure. A receiver that never answers must not
/// hold a queue worker, which is also what bounds the wait before the next attempt.
const TIMEOUT: Duration = Duration::from_secs(30);

/// Posts an alert to a stored webhook URL.
pub struct WebhookSender {
    http: reqwest::Client,
}

impl WebhookSender {
    pub fn new() -> Self {
        // The adapters may be built before the framework installs its TLS provider, and reqwest here
        // has none of its own (see `model`).
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();

        Self {
            http: reqwest::Client::builder()
                .timeout(TIMEOUT)
                .build()
                .expect("the HTTP client builds"),
        }
    }

    /// Posts `body` as the JSON body of one request. A 2xx is a delivery; anything else is a failure
    /// the retry policy decides about.
    pub async fn send(&self, url: &str, body: &impl Serialize) -> Result<(), String> {
        let body = serde_json::to_string(body)
            .map_err(|error| format!("{url}: the alert is not JSON: {error}"))?;
        let response = self
            .http
            .post(url)
            .header("content-type", "application/json")
            .body(body)
            .send()
            .await
            .map_err(|error| format!("{url}: {error}"))?;
        let status = response.status();

        if !status.is_success() {
            return Err(format!("{url}: {status}"));
        }

        Ok(())
    }
}

impl Default for WebhookSender {
    fn default() -> Self {
        Self::new()
    }
}
