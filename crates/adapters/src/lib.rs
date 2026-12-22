//! External I/O behind `core`'s ports: the OS keychain or credential files, model providers, backup
//! backends and the webhook sender (ADR-0013).
//!
//! The skeleton ships the keychain store and the model seam. The test doubles the
//! end-to-end suite injects live in `penny-pilot-test-support`.

pub mod backup;
pub mod credential_files;
pub mod keyring_store;
pub mod model;
pub mod webhook;
