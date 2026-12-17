# Money is integer minor units via laravel-currency

Penny Pilot represents money with the `laravel-currency` crate's `Money` type: an `i64` of minor units plus an ISO 4217 currency code. The crate's `Money`/`Currency` types are used directly; the `CurrencyServiceProvider` is **not** registered, so there is no `currency_exchange_rates` table and no daily `currency:refresh` job — exchange rates are informational, recorded manually per cross-currency transfer.

Amounts whose currency is fixed by a related row store a plain `i64` column and inherit the currency: a transaction stores `amount_minor` and inherits `currency` from its account, reconstructing the `Money` at read time with `Money::of_minor(amount, account.currency)`. Tables with no account to inherit from (`budget`, `scheduled_tx`, `alert`) store an explicit `currency` column.

## Considered Options

- **REAL (float)** — rejected: binary floating point cannot represent cents exactly, so sums drift.
- **Exact decimal as TEXT** — rejected: not directly summable/comparable in SQL without casting.
- **Integer minor units** (chosen) — exact, sums and compares directly in SQL; the currency's minor-unit exponent (JPY=0, USD=2, KWD=3) comes from ISO 4217, handled by the crate.

## Consequences

- `Money` refuses to mix currencies (`CurrencyMismatch`), so amounts are never silently merged; reporting stays per-currency, consistent with ADR-0001.
- Cross-currency conversion happens only on a transfer, which records the manual rate and fee; there is no stored exchange-rate table and no background refresh.
- Inheriting currency (plain `i64` + account lookup) needs no workaround on the Rust side — the `Money` is built at read time from `Money::of_minor(amount, currency)`, not via the `#[embed]` two-column macro.
- `i64` caps an amount at ~9.2e18 minor units — a non-issue for personal finance.
