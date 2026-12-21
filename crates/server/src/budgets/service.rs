//! Budget use-cases shared by the HTTP handlers and, later, the MCP tools (ADR-0013). Each write
//! runs in one transaction, so the tree it checks cannot change before it writes.

use std::collections::HashMap;

use laravel_currency::Currency;
use penny_pilot_core::Violation;
use penny_pilot_core::accounts::Account;
use penny_pilot_core::budgets::{self, Budget, BudgetView, NewBudget, Period, Spend};
use penny_pilot_core::scheduled;
use penny_pilot_core::spend::expenses;
use penny_pilot_core::transactions::Transaction;
use penny_pilot_persistence::accounts::Accounts;
use penny_pilot_persistence::budgets::Budgets;
use penny_pilot_persistence::categories::Categories;
use penny_pilot_persistence::config::RuntimeConfigs;
use penny_pilot_persistence::scheduled::ScheduledTransactions;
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
        if let Some(stored) = Budgets.find(category.id, &period).await?
            && stored.currency != budget.currency
        {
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

        Budgets.save(&budget).await?;

        Ok(())
    })
    .await?;

    Ok(budget.into_budget())
}

/// The targets of one month in one currency, with the spend that month recorded, what the
/// scheduled rules project for it, and, when the stored toggle asks for it, the surplus earlier
/// months left over.
pub async fn view(period: Period, currency: Currency) -> Result<BudgetView, ApiError> {
    let rollover = RuntimeConfigs.get().await?.budget_rollover;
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
    let projected = projected(period, currency).await?;

    budgets::view(
        &categories,
        &budgets,
        &spend,
        &projected,
        period,
        currency,
        rollover,
    )
    .map_err(ApiError::invalid)
}

/// What the scheduled rules project for `period` in `currency`, one total per category: an
/// occurrence spends on the category its rule names. Nothing is stored; a rule only commits.
async fn projected(period: Period, currency: Currency) -> Result<Vec<Spend>, ApiError> {
    // limit: a rule keeps projecting every date it still names, whether or not the real payment
    // was logged; the client advances `next_date` through PUT. Revisit when a transaction can be
    // matched to the occurrence it settles.
    let rules =
        crate::scheduled::service::in_currency(ScheduledTransactions.list().await?, Some(currency));
    let occurrences = scheduled::upcoming(&rules, period.first_day(), period.last_day())
        .map_err(ApiError::invalid)?;

    Ok(occurrences
        .into_iter()
        .map(|occurrence| Spend {
            category_id: occurrence.category_id,
            period: Period::of(occurrence.due_on),
            amount_minor: occurrence.amount_minor,
        })
        .collect())
}

pub async fn remove(period: Period, category_id: i64) -> Result<(), ApiError> {
    if Budgets.delete(category_id, &period.as_key()).await? {
        return Ok(());
    }

    Err(ApiError::Missing)
}

/// Adds up the expenses the accounts of `currency` recorded, one total per category and month:
/// a split spends on each category it names, a plain transaction on its own. The alert rules read
/// the same totals, so a budget and its alerts never disagree.
pub(crate) fn spend(
    transactions: &[Transaction],
    accounts: &[Account],
    currency: Currency,
) -> Vec<Spend> {
    let mut totals: HashMap<(i64, Period), i64> = HashMap::new();
    for expense in expenses(transactions, accounts, currency) {
        let Some(category_id) = expense.category_id else {
            continue;
        };

        *totals
            .entry((category_id, Period::of(expense.day)))
            .or_default() += expense.amount_minor;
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
