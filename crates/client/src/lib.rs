//! Typed HTTP client for the Penny Pilot API (reqwest, ADR-0013). The desktop shell is its
//! only consumer, so it depends on `api` and never on `server` (ADR-0004).

use std::time::Duration;

use penny_pilot_api::Discovery;
use reqwest::Url;
use reqwest::header::HeaderValue;

/// A server that never answers must not hold the desktop: the window opens in seconds.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("`{0}` is not a server URL")]
    Url(String),
    #[error("the stored token is not a valid HTTP header value")]
    Token,
    #[error("the request to `{0}` timed out")]
    Timeout(String),
    #[error("`{0}` did not answer with a discovery payload")]
    Payload(String),
    #[error("the request failed: {0}")]
    Transport(#[from] reqwest::Error),
    #[error("the server answered {0}")]
    Status(u16),
}

pub type Result<T> = std::result::Result<T, Error>;

/// The API a desktop or agent client calls (ADR-0004).
/// limit: blocking calls on the thread that opens the window; revisit when the desktop
/// needs SSE or any work that cannot wait for the answer.
pub struct Client {
    http: reqwest::blocking::Client,
    base: Url,
    token: Option<String>,
}

impl Client {
    /// A client for the server at `server_url`, sending `token` as a bearer on every call
    /// when it has one (ADR-0009). A pasted token often carries surrounding whitespace; a
    /// token that cannot be an HTTP header value is refused here, before any request.
    pub fn new(server_url: &str, token: Option<String>) -> Result<Self> {
        let mut base = Url::parse(server_url).map_err(|_| Error::Url(server_url.to_owned()))?;
        // `Url::parse("localhost:8787")` reads `localhost` as the scheme, so the host is
        // the only check that separates a server URL from what a person typed by mistake.
        if !base.has_host() {
            return Err(Error::Url(server_url.to_owned()));
        }
        // `Url::join` replaces the last segment unless the base path ends in a slash.
        if !base.path().ends_with('/') {
            base.set_path(&format!("{}/", base.path()));
        }

        let token = token
            .map(|token| token.trim().to_owned())
            .filter(|token| !token.is_empty());
        if let Some(token) = &token {
            HeaderValue::from_str(token).map_err(|_| Error::Token)?;
        }

        Ok(Self {
            http: reqwest::blocking::Client::builder()
                .connect_timeout(CONNECT_TIMEOUT)
                .timeout(REQUEST_TIMEOUT)
                .build()?,
            base,
            token,
        })
    }

    /// What the server expects from a client (ADR-0009). Answering it is what proves the
    /// connection.
    pub fn discovery(&self) -> Result<Discovery> {
        let url = self
            .base
            .join("api/discovery")
            .map_err(|_| Error::Url(self.base.to_string()))?;
        let mut request = self.http.get(url.clone());
        if let Some(token) = &self.token {
            request = request.bearer_auth(token);
        }

        // reqwest prints a timeout as "error sending request", which names no cause.
        let response = request.send().map_err(|error| {
            if error.is_timeout() {
                Error::Timeout(url.to_string())
            } else {
                Error::Transport(error)
            }
        })?;
        let status = response.status();
        if !status.is_success() {
            return Err(Error::Status(status.as_u16()));
        }

        response.json().map_err(|_| Error::Payload(url.to_string()))
    }
}
