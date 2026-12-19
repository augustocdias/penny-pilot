//! Where the desktop reaches its server. The server URL is the desktop's only setting,
//! outside the server's own config split (ADR-0010).

/// Points the desktop at a server other than the local default.
pub const SERVER_URL_ENV: &str = "PENNY_PILOT_SERVER_URL";

/// The bearer token the desktop sends, in the OS keychain (ADR-0009, ADR-0010).
pub const TOKEN_KEY: &str = "api_token";

const DEFAULT_SERVER_URL: &str = "http://127.0.0.1:8787";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionConfig {
    pub server_url: String,
}

impl ConnectionConfig {
    /// `$PENNY_PILOT_SERVER_URL`, or the server `serve` binds by default.
    pub fn from_env() -> Self {
        Self::resolve(std::env::var(SERVER_URL_ENV).ok())
    }

    pub fn resolve(configured: Option<String>) -> Self {
        Self {
            server_url: configured.unwrap_or_else(|| DEFAULT_SERVER_URL.to_owned()),
        }
    }
}
