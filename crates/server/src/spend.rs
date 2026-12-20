//! Which spend counts against a category, in the one place the budget view and the weekly insight
//! both read it (ADR-0012): only expenses, only the accounts of one currency, a split on each
//! category it names and a plain expense on its own. A transfer and income never count.

use std::collections::HashSet;

use laravel_currency::Currency;
use penny_pilot_core::accounts::Account;
use penny_pilot_core::budgets::DaySpend;
use penny_pilot_core::transactions::{Transaction, TransactionType};

/// Every expense the accounts of `currency` recorded, one line per category it was allocated to.
pub(crate) fn expenses(
    transactions: &[Transaction],
    accounts: &[Account],
    currency: Currency,
) -> Vec<DaySpend> {
    let accounts: HashSet<i64> = accounts
        .iter()
        .filter(|account| account.currency == currency)
        .map(|account| account.id)
        .collect();

    let mut expenses = Vec::new();
    for transaction in transactions {
        if transaction.transaction_type != TransactionType::Expense {
            continue;
        }

        if !accounts.contains(&transaction.account_id) {
            continue;
        }

        if transaction.splits.is_empty() {
            expenses.push(DaySpend {
                category_id: transaction.category_id,
                day: transaction.occurred_at,
                amount_minor: transaction.amount_minor,
            });
            continue;
        }

        for split in &transaction.splits {
            expenses.push(DaySpend {
                category_id: Some(split.category_id),
                day: transaction.occurred_at,
                amount_minor: split.amount_minor,
            });
        }
    }

    expenses
}
