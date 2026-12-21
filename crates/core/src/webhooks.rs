//! Webhooks (ADR-0010): the per-user HTTP endpoint the app posts an alert to. A webhook is its URL
//! alone; a shared secret is not part of v1.

use serde::Serialize;

use crate::Violation;

/// A stored webhook.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Webhook {
    pub id: i64,
    pub url: String,
}

/// A requested webhook, before it is stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewWebhook {
    pub url: String,
}

impl NewWebhook {
    /// Only an `http` or `https` address with a host is a webhook.
    ///
    /// limit: the scheme and host are checked, not the whole URL; an address this version stores but
    /// cannot parse is refused by the post, which spends the alert's attempts on it.
    pub fn validate(self) -> Result<Self, Violation> {
        let address = self
            .url
            .strip_prefix("https://")
            .or_else(|| self.url.strip_prefix("http://"));

        let host = address
            .and_then(|rest| rest.split(['/', '?', '#']).next())
            .unwrap_or_default();

        // Credentials in the authority would ride into the SQLite file and every snapshot of it,
        // where ADR-0010 keeps secrets out.
        if host.is_empty() || host.contains('@') || self.url.chars().any(char::is_whitespace) {
            return Err(Violation::new(
                "url",
                "A webhook URL is an `http` or `https` address without credentials.",
            ));
        }

        Ok(self)
    }

    pub fn into_webhook(self, id: i64) -> Webhook {
        Webhook { id, url: self.url }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(url: &str) -> NewWebhook {
        NewWebhook {
            url: url.to_owned(),
        }
    }

    #[test]
    fn an_http_address_with_a_host_is_a_webhook() {
        for accepted in [
            "https://example.test/hooks/penny",
            "http://127.0.0.1:8787/hook",
            "https://example.test",
        ] {
            assert!(
                url(accepted).validate().is_ok(),
                "`{accepted}` is a webhook"
            );
        }
    }

    #[test]
    fn an_address_that_is_not_http_with_a_host_is_refused() {
        for refused in [
            "example.test/hooks",
            "ftp://example.test/hooks",
            "https://",
            "https://?hook",
            "https://exa mple.test/hook",
            "",
        ] {
            let error = url(refused)
                .validate()
                .expect_err("an address without a host is refused");

            assert_eq!(error.field, "url");
        }
    }

    #[test]
    fn a_url_that_carries_credentials_is_refused() {
        let error = url("https://user:pass@example.test/hooks/penny")
            .validate()
            .expect_err("a credential would ride into the database and its snapshots");

        assert_eq!(error.field, "url");
    }

    #[test]
    fn a_stored_webhook_keeps_the_url_it_was_created_with() {
        let webhook = url("https://example.test/hooks/penny").into_webhook(7);

        assert_eq!(webhook.id, 7);
        assert_eq!(webhook.url, "https://example.test/hooks/penny");
    }
}
