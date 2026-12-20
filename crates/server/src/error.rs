//! The server's typed error boundary (ADR-0013). Use-cases return it; HTTP and, later, the
//! MCP tools map it to their own response.
//!
//! [`ApiError`] converts to [`laravel::Error`] by hand rather than deriving
//! `laravel::errors::Status`, so a field error keeps the keyed `errors` payload a 422 needs.

use laravel::validation::InvalidInput;
use laravel_currency::Currency;
use penny_pilot_core::Violation;

/// A use-case failure at the transport boundary.
#[derive(Debug)]
pub enum ApiError {
    /// A field breaks a domain rule; the transport answers 422 with its field.
    Invalid(InvalidInput),
    /// No live row has this id; the transport answers 404.
    Missing,
    /// The database could not be reached or the write failed; the transport answers 500.
    Database(laravel::Error),
    /// The reasoning model could not answer: no model is configured, or its reply broke a rule.
    Model(penny_pilot_core::Error),
}

impl ApiError {
    /// A request field that breaks a rule, keyed so the transport answers 422 with that field.
    pub fn invalid(violation: Violation) -> Self {
        Self::Invalid(InvalidInput::new().with(violation.field, violation.message))
    }
}

/// Reads the ISO 4217 code a client sends. Every endpoint that takes a currency reads it here,
/// so an unknown code answers 422 keyed on `currency` wherever it appears.
pub(crate) fn read_currency(code: &str) -> Result<Currency, ApiError> {
    Currency::of(code)
        .map_err(|error| ApiError::invalid(Violation::new("currency", error.to_string())))
}

impl From<laravel::Error> for ApiError {
    fn from(error: laravel::Error) -> Self {
        Self::Database(error)
    }
}

impl From<ApiError> for laravel::Error {
    fn from(error: ApiError) -> Self {
        match error {
            ApiError::Invalid(input) => input.into(),
            ApiError::Missing => laravel::abort(404),
            ApiError::Database(error) => error,
            ApiError::Model(penny_pilot_core::Error::ModelNotConfigured) => {
                laravel::abort_with(503, "No reasoning model is configured.")
            }
            ApiError::Model(error) => laravel::abort_with(502, error.to_string()),
        }
    }
}

/// Runs `work` in one write transaction and returns the domain failure it carried out, so a rule
/// checked before a write cannot be broken by another writer in between.
///
/// A transaction only rolls back on a [`laravel::Error`], so [`refuse`] stores the failure and
/// returns a sentinel whose status never reaches the client.
pub(crate) async fn atomically<T>(
    work: impl AsyncFnOnce(&mut Option<ApiError>) -> laravel::Result<T>,
) -> Result<T, ApiError> {
    let mut failure = None;
    let outcome = laravel::db::transaction(async |_| work(&mut failure).await).await;

    match failure {
        Some(error) => Err(error),
        None => outcome.map_err(ApiError::from),
    }
}

pub(crate) fn refuse(failure: &mut Option<ApiError>, error: ApiError) -> laravel::Error {
    *failure = Some(error);
    laravel::abort(422)
}
