# Multi-currency accounts

**Status:** accepted (amended 2026-12-16)

Penny Pilot supports accounts in different currencies (e.g. a EUR checking account and a USD account). Each account holds a single currency. Amounts are never merged or converted across currencies for reporting: budgets, reports and Q&A answers are per-currency, so there is no base-currency machinery.

## Considered Options

- **Single currency (EUR)** — simplest, but cannot represent a USD account. Rejected.
- **Base currency + exchange rates** — allows combined totals, but needs rate storage and updates for a single user who never mixes currencies. Rejected as unneeded complexity.
- **Multi-currency, per-account, per-currency reporting** — chosen.

## Consequences

No cross-currency aggregation in v1; budgets, reports and Q&A stay per-currency. Retrofitting combined totals later would require introducing a base currency and automatic rate updates.

## Amendment (2026-12-16)

Cross-currency transfers are allowed: a transfer between accounts of different currencies records a manual exchange rate entered by the user at transfer time. The rate applies to that single transfer only and does not introduce base-currency aggregation. See ADR-0002 for the transfer model.
