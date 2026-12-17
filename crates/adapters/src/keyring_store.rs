use std::sync::Arc;

use keyring::Entry;
use penny_pilot_core::ports::SecretStore;
use penny_pilot_core::{Error, Result, Secret};

/// The OS keychain: macOS Keychain, Linux Secret Service. The only place secrets are
/// read from or written to (ADR-0010).
pub struct KeyringStore {
    service: String,
}

impl KeyringStore {
    const SERVICE: &'static str = "penny-pilot";

    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            service: Self::SERVICE.to_owned(),
        })
    }

    fn entry(&self, key: &str) -> Result<Entry> {
        // On Linux, a missing Secret Service daemon surfaces here rather than at the first
        // read, so the operator sees the real cause.
        if let Err(error) = Entry::store_status() {
            return Err(backend("the OS keychain", error));
        }

        Entry::new(&self.service, key).map_err(|error| backend("the OS keychain", error))
    }
}

impl SecretStore for KeyringStore {
    fn get(&self, key: &str) -> Result<Option<Secret>> {
        match self.entry(key)?.get_password() {
            Ok(value) => Ok(Some(Secret::new(value))),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(backend("the OS keychain", error)),
        }
    }

    fn set(&self, key: &str, secret: &Secret) -> Result<()> {
        self.entry(key)?
            .set_password(secret.expose())
            .map_err(|error| backend("the OS keychain", error))
    }
}

fn backend(what: &'static str, error: impl std::fmt::Display) -> Error {
    Error::Backend(format!("{what} is unavailable: {error}"))
}
