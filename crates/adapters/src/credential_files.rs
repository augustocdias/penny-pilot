use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::Arc;

use penny_pilot_core::ports::SecretStore;
use penny_pilot_core::{Error, Result, Secret};

/// Secrets read from a directory of files, one file per key: systemd's credential directory,
/// filled from encrypted secrets at deploy time (ADR-0010). Read-only: whoever deploys the
/// files owns them, so onboarding must reuse a key that is already there.
pub struct CredentialFiles {
    dir: PathBuf,
}

impl CredentialFiles {
    /// The variable systemd sets for a unit with `LoadCredential=`.
    pub const ENV: &'static str = "CREDENTIALS_DIRECTORY";

    pub fn new(dir: impl Into<PathBuf>) -> Arc<Self> {
        Arc::new(Self { dir: dir.into() })
    }

    /// The store for `$CREDENTIALS_DIRECTORY`, when the process runs with one.
    pub fn from_env() -> Option<Arc<Self>> {
        std::env::var_os(Self::ENV)
            .filter(|dir| !dir.is_empty())
            .map(Self::new)
    }
}

impl SecretStore for CredentialFiles {
    fn get(&self, key: &str) -> Result<Option<Secret>> {
        // A key is one file name; anything that could leave the directory is a bug upstream.
        if key.is_empty() || key.contains(['/', '\\']) || key == "." || key == ".." {
            return Err(Error::Invalid(format!("`{key}` is not a credential name.")));
        }

        let path = self.dir.join(key);
        match std::fs::read_to_string(&path) {
            Ok(value) => {
                let value = value.trim_end_matches(['\n', '\r']);
                Ok((!value.is_empty()).then(|| Secret::new(value)))
            }
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(Error::Backend(format!(
                "the credential file {} is unreadable: {error}",
                path.display()
            ))),
        }
    }

    fn set(&self, key: &str, _secret: &Secret) -> Result<()> {
        Err(Error::Invalid(format!(
            "`{key}` comes from a deployed credential file in {}; change it there, not through the app.",
            self.dir.display()
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store_with(files: &[(&str, &str)]) -> (tempfile::TempDir, Arc<CredentialFiles>) {
        let dir = tempfile::tempdir().unwrap();
        for (name, content) in files {
            std::fs::write(dir.path().join(name), content).unwrap();
        }
        let store = CredentialFiles::new(dir.path());
        (dir, store)
    }

    #[test]
    fn reads_a_key_without_its_trailing_newline() {
        let (_dir, store) = store_with(&[("anthropic_api_key", "sk-test\n")]);
        let secret = store.get("anthropic_api_key").unwrap().unwrap();
        assert_eq!(secret.expose(), "sk-test");
    }

    #[test]
    fn a_missing_or_empty_file_is_no_key() {
        let (_dir, store) = store_with(&[("openai_api_key", "\n")]);
        assert!(store.get("anthropic_api_key").unwrap().is_none());
        assert!(store.get("openai_api_key").unwrap().is_none());
    }

    #[test]
    fn refuses_names_that_leave_the_directory() {
        let (_dir, store) = store_with(&[]);
        for key in ["", ".", "..", "../etc/passwd", "a/b"] {
            assert!(matches!(store.get(key), Err(Error::Invalid(_))), "{key:?}");
        }
    }

    #[test]
    fn refuses_writes() {
        let (dir, store) = store_with(&[]);
        let result = store.set("anthropic_api_key", &Secret::new("sk-new"));
        assert!(matches!(result, Err(Error::Invalid(_))));
        assert!(!dir.path().join("anthropic_api_key").exists());
    }
}
