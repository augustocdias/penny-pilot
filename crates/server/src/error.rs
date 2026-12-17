//! The server's typed error boundary (ADR-0013). Use-cases return it; HTTP and, later, the
//! MCP tools map it to their own response.
//!
//! [`ApiError`] converts to [`laravel::Error`] by hand rather than deriving
//! `laravel::errors::Status`, so a field error keeps the keyed `errors` payload a 422 needs.

use laravel::validation::InvalidInput;

/// A use-case failure at the transport boundary.
#[derive(Debug)]
pub enum ApiError {
    /// A field breaks a domain rule; the transport answers 422 with its field.
    Invalid(InvalidInput),
    /// No live row has this id; the transport answers 404.
    Missing,
    /// The database could not be reached or the write failed; the transport answers 500.
    Database(laravel::Error),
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
        }
    }
}
