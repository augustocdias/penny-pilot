//! Which spend counts against a category, in the one place the budget view and the weekly insight
//! both read it (ADR-0012): only expenses, only the accounts of one currency, a split on each
//! category it names and a plain expense on its own. A transfer and income never count, so one
//! purchase never lands on two categories at its full amount.

use std::collections::HashSet;

use laravel_currency::Currency;

use crate::accounts::Account;
use crate::budgets::DaySpend;
use crate::transactions::{Transaction, TransactionType};

/// Every expense the accounts of `currency` recorded, one line per category it was allocated to.
pub fn expenses(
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

#[cfg(test)]
mod tests {
    use chrono::NaiveDate;
    use laravel_currency::Currency;

    use super::*;
    use crate::accounts::AccountType;
    use crate::transactions::{SplitLine, Transaction};

    fn eur() -> Currency {
        Currency::of("EUR").expect("EUR is a currency")
    }

    fn account(id: i64, currency: Currency) -> Account {
        Account::new(id, "Everyday", AccountType::Checking, currency, None, None)
    }

    fn day(text: &str) -> NaiveDate {
        NaiveDate::parse_from_str(text, "%Y-%m-%d").expect("a calendar day")
    }

    fn transaction(
        id: i64,
        transaction_type: TransactionType,
        amount_minor: i64,
        account_id: i64,
        category_id: Option<i64>,
        splits: Vec<SplitLine>,
    ) -> Transaction {
        Transaction {
            id,
            transaction_type,
            amount_minor,
            occurred_at: day("2026-12-18"),
            account_id,
            category_id,
            note: None,
            merchant_id: None,
            splits,
            source: None,
        }
    }

    #[test]
    fn only_an_expense_of_the_named_currency_counts() {
        let accounts = [
            account(1, eur()),
            account(2, Currency::of("USD").expect("USD")),
        ];
        let transactions = [
            transaction(1, TransactionType::Expense, 3_000, 1, Some(7), vec![]),
            transaction(2, TransactionType::Income, 90_000, 1, Some(7), vec![]),
            transaction(3, TransactionType::Transfer, 5_000, 1, None, vec![]),
            transaction(4, TransactionType::Expense, 8_000, 2, Some(7), vec![]),
        ];

        let expenses = super::expenses(&transactions, &accounts, eur());

        assert_eq!(
            expenses,
            [DaySpend {
                category_id: Some(7),
                day: day("2026-12-18"),
                amount_minor: 3_000,
            }]
        );
    }

    #[test]
    fn a_split_counts_on_each_category_it_names_and_an_expense_without_one_counts_none() {
        let accounts = [account(1, eur())];
        let transactions = [
            transaction(
                1,
                TransactionType::Expense,
                6_000,
                1,
                None,
                vec![
                    SplitLine {
                        category_id: 2,
                        amount_minor: 2_000,
                    },
                    SplitLine {
                        category_id: 3,
                        amount_minor: 4_000,
                    },
                ],
            ),
            transaction(2, TransactionType::Expense, 1_000, 1, None, vec![]),
        ];

        let expenses = super::expenses(&transactions, &accounts, eur());

        let amounts: Vec<(Option<i64>, i64)> = expenses
            .iter()
            .map(|line| (line.category_id, line.amount_minor))
            .collect();
        assert_eq!(amounts, [(Some(2), 2_000), (Some(3), 4_000), (None, 1_000)]);
    }
}
