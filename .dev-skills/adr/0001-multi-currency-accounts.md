# Multi-currency accounts

**Status:** accepted

Penny Pilot supports accounts in different currencies (e.g. a EUR checking account and a USD account). Each account holds a single currency. Amounts are never merged or converted across currencies: budgets, reports and Q&A answers are per-currency, so there is no exchange-rate or base-currency machinery.

## Considered Options

- **Single currency (EUR)** — simplest, but cannot represent a USD account. Rejected.
- **Base currency + exchange rates** — allows combined totals, but needs rate storage and updates for a single user who never mixes currencies. Rejected as unneeded complexity.
- **Multi-currency, per-account, per-currency reporting** — chosen.

## Consequences

No cross-currency aggregation in v1. Retrofitting combined totals later would require introducing exchange rates and a base currency.
