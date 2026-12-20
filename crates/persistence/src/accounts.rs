//! The account repository: live rows as `core::accounts::Account` (ADR-0013).

use laravel::db::{self, col, values};
use laravel_currency::Currency;
use penny_pilot_core::Result;
use penny_pilot_core::accounts::{Account, AccountType, NewAccount, Violation};

/// The columns every read names, in the order [`stored`] decodes them.
const COLUMNS: [&str; 6] = [
    "id",
    "name",
    "account_type",
    "currency",
    "statement_closing_day",
    "statement_due_day",
];

type Stored = (i64, String, String, String, Option<i64>, Option<i64>);

pub struct Accounts;

impl Accounts {
    /// Every live account, in creation order.
    pub async fn list(&self) -> laravel::Result<Vec<Account>> {
        self.read(true).await
    }

    /// Every account, soft-deleted included, so spend that points at a deleted account still
    /// resolves the currency it was recorded in (spec #25).
    pub async fn including_deleted(&self) -> laravel::Result<Vec<Account>> {
        self.read(false).await
    }

    /// Reads every account, dropping the soft-deleted ones when `live_only` is set.
    async fn read(&self, live_only: bool) -> laravel::Result<Vec<Account>> {
        let mut query = db::table("account").select(COLUMNS);
        if live_only {
            query = query.filter(col("deleted_at").is_null());
        }

        let rows = query.order_by("id").get::<Stored>().await?;

        Ok(rows.into_iter().map(stored).collect::<Result<Vec<_>>>()?)
    }

    pub async fn find(&self, id: i64) -> laravel::Result<Option<Account>> {
        let row = db::table("account")
            .select(COLUMNS)
            .filter(col("id").eq(id))
            .filter(col("deleted_at").is_null())
            .first::<Stored>()
            .await?;

        Ok(row.map(stored).transpose()?)
    }

    pub async fn create(&self, account: &NewAccount) -> laravel::Result<Account> {
        let id = db::table("account")
            .insert_get_id(
                values! {
                    name: account.name.as_str(),
                    account_type: account.account_type.as_str(),
                    currency: account.currency.code(),
                    statement_closing_day: day(account.statement_closing_day),
                    statement_due_day: day(account.statement_due_day),
                    created_at: db::raw!("CURRENT_TIMESTAMP"),
                    updated_at: db::raw!("CURRENT_TIMESTAMP")
                },
                "id",
            )
            .await?;

        Ok(account.clone().into_account(id))
    }

    /// Replaces the fields of a live row and reports whether one changed, so the caller can
    /// answer 404.
    pub async fn update(&self, id: i64, account: &NewAccount) -> laravel::Result<bool> {
        let changed = db::table("account")
            .filter(col("id").eq(id))
            .filter(col("deleted_at").is_null())
            .update(values! {
                name: account.name.as_str(),
                account_type: account.account_type.as_str(),
                currency: account.currency.code(),
                statement_closing_day: day(account.statement_closing_day),
                statement_due_day: day(account.statement_due_day),
                updated_at: db::raw!("CURRENT_TIMESTAMP")
            })
            .await?;

        Ok(changed > 0)
    }

    /// Marks the row instead of removing it, so history that points at the account keeps
    /// resolving (spec #25).
    pub async fn soft_delete(&self, id: i64) -> laravel::Result<bool> {
        let result = db::query!(
            "UPDATE account SET deleted_at = CURRENT_TIMESTAMP, updated_at = CURRENT_TIMESTAMP \
             WHERE id = {id} AND deleted_at IS NULL"
        )
        .statement()
        .await?;

        Ok(result.rows_affected() > 0)
    }
}

/// A row as a domain account. A row whose type, currency or days no longer pass the rules is
/// refused instead of served, so a hand-edited database cannot answer with an invalid account.
///
/// limit: one unreadable row therefore fails the whole list with a 500, until a repair path
/// exists; revisit when the backup restore or a migration can fix rows.
fn stored(row: Stored) -> Result<Account> {
    let (id, name, account_type, currency, closing_day, due_day) = row;

    let account = Account::new(
        id,
        name,
        AccountType::parse(&account_type)?,
        Currency::of(&currency).map_err(|error| Violation::new("currency", error.to_string()))?,
        statement_day("statement_closing_day", closing_day)?,
        statement_day("statement_due_day", due_day)?,
    );

    Ok(account.validate()?)
}

/// SQLite stores an integer; a value outside a day's range is refused rather than wrapped.
fn statement_day(field: &'static str, day: Option<i64>) -> Result<Option<u8>> {
    day.map(|day| {
        u8::try_from(day)
            .map_err(|_| Violation::new(field, format!("`{day}` is not a statement day.")))
    })
    .transpose()
    .map_err(Into::into)
}

fn day(day: Option<u8>) -> Option<i64> {
    day.map(i64::from)
}
