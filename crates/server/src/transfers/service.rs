//! Transfer use-cases shared by the HTTP handlers and, later, the MCP tools (ADR-0013).

use laravel::validation::InvalidInput;
use penny_pilot_core::Violation;
use penny_pilot_core::transfers::{NewTransfer, Side, Transfer};
use penny_pilot_persistence::accounts::Accounts;
use penny_pilot_persistence::transactions::Transactions;
use penny_pilot_persistence::transfers::Transfers;

use crate::error::ApiError;

pub async fn list() -> laravel::Result<Vec<Transfer>> {
    Transfers.list().await
}

pub async fn find(id: i64) -> Result<Transfer, ApiError> {
    Transfers.find(id).await?.ok_or(ApiError::Missing)
}

/// Records a transfer and the legs whose side is known. A cross-currency transfer is only
/// accepted with its manual rate and the amount that lands in the destination, because the two
/// accounts hold different currencies (ADR-0001).
pub async fn create(transfer: NewTransfer) -> Result<Transfer, ApiError> {
    let source = Accounts
        .find(transfer.source_account_id)
        .await?
        .ok_or_else(|| {
            missing(
                "source_account_id",
                transfer.source_account_id,
                "source account",
            )
        })?;
    let dest = Accounts
        .find(transfer.dest_account_id)
        .await?
        .ok_or_else(|| {
            missing(
                "dest_account_id",
                transfer.dest_account_id,
                "destination account",
            )
        })?;

    let transfer = transfer
        .validate(&source.currency, &dest.currency)
        .map_err(invalid)?;

    Ok(Transfers.create(&transfer).await?)
}

/// Fills the pending leg. Without an id the counterpart is the one live transaction on the
/// pending account with the planned amount and date; with an id the user names it, which is
/// the override for an ambiguous or later-posted counterpart. A transfer that already has both
/// legs refuses a second fill (ADR-0002).
pub async fn fill(id: i64, transaction_id: Option<i64>) -> Result<Transfer, ApiError> {
    let transfer = find(id).await?;

    let Some(side) = transfer.pending() else {
        return Err(invalid(Violation::new(
            "pending",
            "This transfer already has both legs.",
        )));
    };

    let leg = match transaction_id {
        Some(transaction_id) => leg_of(&transfer, side, transaction_id).await?,
        None => matched(&transfer, side).await?,
    };

    Transfers.fill(id, side, leg).await?;

    find(id).await
}

/// The transaction the user named as the pending leg. It must sit on the pending account and
/// carry the amount the transfer plans for that side; the date is the user's call.
async fn leg_of(transfer: &Transfer, side: Side, transaction_id: i64) -> Result<i64, ApiError> {
    let transaction = Transactions
        .find(transaction_id)
        .await?
        .ok_or_else(|| {
            invalid(Violation::new(
                "transaction_id",
                format!("No transaction has id {transaction_id}."),
            ))
        })?;

    if transaction.account_id != transfer.account(side) {
        return Err(invalid(Violation::new(
            "transaction_id",
            "The transaction sits in another account than the pending side.",
        )));
    }

    if transaction.amount_minor != transfer.amount(side) {
        return Err(invalid(Violation::new(
            "transaction_id",
            format!(
                "The pending leg moves {} minor units, not {}.",
                transfer.amount(side),
                transaction.amount_minor
            ),
        )));
    }

    if Transfers.linked(transaction_id).await? {
        return Err(invalid(Violation::new(
            "transaction_id",
            "That transaction is already a leg of a transfer.",
        )));
    }

    Ok(transaction_id)
}

/// The counterpart the match found: exactly one live transaction on the pending account with
/// the planned amount and date, and not already on a transfer.
async fn matched(transfer: &Transfer, side: Side) -> Result<i64, ApiError> {
    let candidates = Transfers
        .candidates(transfer.account(side), transfer.amount(side), transfer.occurred_at)
        .await?;

    match candidates.as_slice() {
        [only] => Ok(*only),
        [] => Err(invalid(Violation::new(
            "transaction_id",
            "No transaction matches the pending leg by account, amount and date.",
        ))),
        _ => Err(invalid(Violation::new(
            "transaction_id",
            "More than one transaction matches the pending leg; name the one to use.",
        ))),
    }
}

fn missing(field: &'static str, id: i64, entity: &str) -> ApiError {
    ApiError::Invalid(InvalidInput::new().with(field, format!("No {entity} has id {id}.")))
}

fn invalid(violation: Violation) -> ApiError {
    ApiError::Invalid(InvalidInput::new().with(violation.field, violation.message))
}
