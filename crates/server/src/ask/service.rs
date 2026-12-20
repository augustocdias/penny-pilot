//! Answering one plain-language question (spec #25, ADR-0003): the reasoning model writes the
//! query, the app counts the spend, and the model words the answer from what was counted.

use std::collections::BTreeSet;

use chrono::NaiveDate;
use laravel_currency::Currency;
use penny_pilot_adapters::model::Models;
use penny_pilot_api::AskReply;
use penny_pilot_core::ask::{self, Recorded};
use penny_pilot_core::budgets::Period;
use penny_pilot_core::spend::expenses;
use penny_pilot_persistence::accounts::Accounts;
use penny_pilot_persistence::categories::Categories;
use penny_pilot_persistence::transactions::Transactions;

use crate::error::ApiError;

pub async fn answer(models: &Models, question: &str) -> Result<AskReply, ApiError> {
    let reasoning = models.reasoning();
    let query = reasoning
        .interpret(question, today())
        .await
        .map_err(ApiError::Model)?;
    let months = query.months().map_err(ApiError::invalid)?;

    let first = months.first().copied().expect("a question reads a month");
    let last = months.last().copied().expect("a question reads a month");
    let transactions = Transactions
        .between_dates(first.first_day(), last.next().first_day())
        .await?;
    let accounts = Accounts.including_deleted().await?;
    let categories = Categories.list().await?;

    let currencies: Vec<Currency> = accounts
        .iter()
        .map(|account| account.currency)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let records: Vec<Recorded> = currencies
        .iter()
        .flat_map(|currency| {
            expenses(&transactions, &accounts, *currency)
                .into_iter()
                .map(move |line| Recorded {
                    currency: *currency,
                    category_id: line.category_id,
                    period: Period::of(line.day),
                    amount_minor: line.amount_minor,
                })
        })
        .collect();
    let data =
        ask::answer(&query, &records, &categories, &currencies).map_err(ApiError::invalid)?;
    let answer = reasoning
        .answer(&grounded(question, &data))
        .await
        .map_err(ApiError::Model)?;

    Ok(AskReply {
        query,
        answer,
        data,
    })
}

/// The question with the day it was asked, and the spend the app counted for it, so the model
/// words an answer from real numbers instead of guessing (ADR-0003).
fn grounded(question: &str, data: &ask::Data) -> String {
    format!(
        "Question: {question}\nThe data that answers it, in minor units per currency:\n{}\n\
         Answer in one or two plain sentences using only these amounts.",
        serde_json::to_string(data).expect("the answer data serializes")
    )
}

/// The machine's own calendar day, which is the day the user asks on.
fn today() -> NaiveDate {
    chrono::Local::now().date_naive()
}
