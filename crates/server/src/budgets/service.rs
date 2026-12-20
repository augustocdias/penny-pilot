//! Budget use-cases shared by the HTTP handlers and, later, the MCP tools (ADR-0013). Each write
//! runs in one transaction, so the tree it checks cannot change before it writes.

use std::collections::{HashMap, HashSet};

use laravel_currency::Currency;
use penny_pilot_core::Violation;
use penny_pilot_core::accounts::Account;
use penny_pilot_core::budgets::{self, Budget, BudgetView, NewBudget, Period, Spend};
use penny_pilot_core::transactions::{Transaction, TransactionType};
use penny_pilot_persistence::accounts::Accounts;
use penny_pilot_persistence::budgets::Budgets;
use penny_pilot_persistence::categories::Categories;
use penny_pilot_persistence::transactions::Transactions;

use crate::error::{ApiError, atomically, refuse};

/// Writes a monthly target. A category with children takes its total from them, so its own
/// target would never show and is refused instead of stored.
pub async fn save(budget: NewBudget) -> Result<Budget, ApiError> {
    let period = budget.period.as_key();

    atomically(async |failure| {
        let categories = Categories.list().await?;
        let Some(category) = categories
            .iter()
            .find(|category| category.id == budget.category_id)
        else {
            return Err(refuse(
                failure,
                ApiError::invalid(Violation::new(
                    "category_id",
                    format!("No category has id {}.", budget.category_id),
                )),
            ));
        };

        if categories
            .iter()
            .any(|other| other.parent_id == Some(category.id))
        {
            return Err(refuse(
                failure,
                ApiError::invalid(Violation::new(
                    "category_id",
                    "A category with children takes its budget total from them.",
                )),
            ));
        }

        // The stored row keeps its currency: reading the same amount in another one would
        // silently change what the target means.
        if let Some(stored) = Budgets.find(category.id, &period).await? {
            if stored.currency != budget.currency {
                return Err(refuse(
                    failure,
                    ApiError::invalid(Violation::new(
                        "currency",
                        format!(
                            "This month already holds a budget in {}; remove it before setting one in another currency.",
                            stored.currency.code()
                        ),
                    )),
                ));
            }
        }

        Budgets.save(&budget).await?;

        Ok(())
    })
    .await?;

    Ok(budget.into_budget())
}

/// The targets of one month in one currency, with the spend that month recorded and, when
/// asked, the surplus earlier months left over.
pub async fn view(
    period: Period,
    currency: Currency,
    rollover: bool,
) -> Result<BudgetView, ApiError> {
    let categories = Categories.list().await?;
    let budgets = Budgets.list(currency.code()).await?;

    // A rollover view reads every month back to the first target stored; without the toggle the
    // requested month alone answers it, even when a target exists for a later month only.
    let first = budgets
        .iter()
        .map(|budget| budget.period)
        .min()
        .unwrap_or(period)
        .first_day();
    let from = if rollover {
        first.min(period.first_day())
    } else {
        period.first_day()
    };
    let transactions = Transactions
        .between_dates(from, period.next().first_day())
        .await?;
    let accounts = Accounts.list().await?;
    let spend = spend(&transactions, &accounts, currency);

    budgets::view(&categories, &budgets, &spend, period, currency, rollover)
        .map_err(ApiError::invalid)
}

pub async fn remove(period: Period, category_id: i64) -> Result<(), ApiError> {
    if Budgets.delete(category_id, &period.as_key()).await? {
        return Ok(());
    }

    Err(ApiError::Missing)
}

/// Adds up the expenses the accounts of `currency` recorded, one total per category and month:
/// a split spends on each category it names, a plain transaction on its own.
fn spend(transactions: &[Transaction], accounts: &[Account], currency: Currency) -> Vec<Spend> {
    let accounts: HashSet<i64> = accounts
        .iter()
        .filter(|account| account.currency == currency)
        .map(|account| account.id)
        .collect();

    let mut totals: HashMap<(i64, Period), i64> = HashMap::new();
    for transaction in transactions {
        if transaction.transaction_type != TransactionType::Expense {
            continue;
        }

        if !accounts.contains(&transaction.account_id) {
            continue;
        }

        let month = Period::of(transaction.occurred_at);
        if transaction.splits.is_empty() {
            if let Some(category_id) = transaction.category_id {
                *totals.entry((category_id, month)).or_default() += transaction.amount_minor;
            }
        } else {
            for split in &transaction.splits {
                *totals.entry((split.category_id, month)).or_default() += split.amount_minor;
            }
        }
    }

    totals
        .into_iter()
        .map(|((category_id, period), amount_minor)| Spend {
            category_id,
            period,
            amount_minor,
        })
        .collect()
}
