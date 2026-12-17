# Penny Pilot

Personal budget domain. A single user tracks transactions across accounts, classifies them into categories, and compares spend against budgets.

## Language

**Account**:
A named place that holds money, with a type (checking, credit card, investment). Each account holds a single currency.
_Avoid_: Wallet, ledger, pocket.

**Category**:
A hierarchical classification of an income or expense transaction (parent → child, e.g. Food → Groceries), used for budgeting and reporting. Transfers have no category.
_Avoid_: Tag, label, group.

**Transaction type**:
The direction of a transaction: income, expense, or transfer. The type sets the sign and decides whether the transaction feeds budgets and spend totals.
_Avoid_: Kind, flow, direction.

**Transfer**:
A movement of money between two of the user's own accounts, modeled as one transfer with two linked legs — a debit in the source account and a credit in the destination account. Excluded from spending and budget totals. A leg may be **pending** (unfilled) when only one side is known, until the counterpart arrives.
_Avoid_: Move, adjustment.

**Pending leg**:
One side of a transfer whose counterpart has not yet arrived. The transfer exists with the pending leg unfilled; it is filled later when the counterpart transaction is matched by amount, date, and source/destination, with manual override.
_Avoid_: Missing leg, half-transfer.

**Split**:
A transaction of type income or expense allocated across multiple categories. Each allocation (split line) names one category and an amount; the lines sum to the transaction amount.
_Avoid_: Multi-category entry, allocation.

**Scheduled transaction**:
A recurring rule (amount, category, cadence, next date) that projects an "upcoming/planned" entry. It counts as committed against budgets but is never auto-posted; the real transaction is logged manually when it happens.
_Avoid_: Auto-entry, standing order.

**Committed spend**:
A category's actual spend plus its projected scheduled transactions for the period. Budget "remaining" is the budget minus committed spend.
_Avoid_: Planned, projected, pending.

**Budget**:
A per-category spending target over a monthly period, compared against actual (and committed) spend. Parent-category totals are derived as the sum of their children.
_Avoid_: Limit, allowance, goal.

**Budget rollover**:
The carrying of a category's unused surplus into the next month. Computed on the fly for display; a toggle changes the visualization without altering stored budget state.
_Avoid_: Carry-forward balance.

**Credit card statement cycle**:
A credit card account's closing date and due date.
_Avoid_: Billing period, statement period.

**Currency**:
The denomination of the amounts held in an account. Different accounts may use different currencies; amounts are never merged or converted for reporting, and reporting is per-currency. A cross-currency transfer records a manual exchange rate for that single transfer only.
_Avoid_: Unit, money type.

**Seed category**:
One of the small editable starter categories shipped with the app.
_Avoid_: Default category, preset.

**Merchant**:
The canonical identity of the counterparty a transaction is made with (e.g. Starbucks, Amazon). A stored entity — an id plus a canonical name — resolved from the transaction's source fields by merchant patterns, and when none match, by the model (optionally researching the web). Merchant rules key on the merchant id.
_Avoid_: Payee, vendor.

**Merchant pattern**:
A regex that matches a transaction's source fields and resolves them to a merchant (by id), taught by a human or the model. Stored in a separate patterns table; several patterns may resolve to the same merchant.
_Avoid_: Alias, mapping.

**Merchant rule**:
A learned mapping from a merchant (by id) to a category, created or updated each time the user confirms or corrects a categorization. Stored in a user-editable table; the deterministic first step of auto-categorization, applied before the model's suggestion.
_Avoid_: Heuristic.

**Source fields**:
The un-normalized fields a transaction's source provides (name/payee, description, memo, reference), which vary by source — a credit card gives less than a bank statement. Stored as structured named fields, preserved verbatim; merchant extraction consumes everything available.
_Avoid_: Raw description, statement text.

**Source transaction id**:
A transaction identifier supplied by the source (a bank, credit card) and stored in the source fields. When present, it is the deduplication key for agent-initiated writes, matching directly regardless of the natural-key window.
_Avoid_: External id, provider reference.

**Confidence threshold**:
The user-configurable gate (default 0.7) that a model's self-reported confidence must meet for auto-categorization to be applied automatically; below it the transaction stays uncategorized. Applies only to the model suggestion, never to deterministic merchant rules.
_Avoid_: Cutoff, minimum confidence, certainty level.

**Uncategorized**:
A transaction of type income or expense with no category assigned — a real, saved state (category is nullable), surfaced in a review queue for later triage. An entry may be saved without a category (manual entry or batch ingest), which triggers auto-categorization; when the model is not confident, the transaction stays uncategorized rather than being silently assigned.
_Avoid_: Unclassified, unassigned.

**Pending categorization**:
A transaction saved without a category whose auto-categorization has not run yet because no model is configured or reachable. Its background job is parked and fires automatically once a model becomes available (on configuration change). Distinct from _uncategorized_, which means the model ran but stayed below the confidence threshold.
_Avoid_: Queued, deferred, awaiting classification.

**Forecast**:
A projection of future spend, per category and aggregate, produced on demand and shown as two separate projections: a trailing 3-month average and a linear-regression trend line.
_Avoid_: Prediction, budget guess.

**Insight**:
A recurring summary the user reads without asking: a weekly (trailing 7-day) spend total with its top categories, over-budget flags, and spend versus last month. Computed on demand — no stored entity — and surfaced in the desktop or via API/MCP.
_Avoid_: Report, digest, notification.

**Alert**:
A raised notice when a spend condition is met — over-budget, approaching budget, unusual large spend, or an upcoming scheduled transaction. Delivered in-app (desktop) and optionally to a webhook, and readable via API/MCP. Fires once per condition per period and carries read/dismiss state.
_Avoid_: Notification, warning.

**Webhook**:
A per-user configured HTTP endpoint the app POSTs an alert to when it fires: a single URL, a JSON body per event (event type, alert id, category, currency, amount, timestamp), and retries with backoff. Each household configures its own webhook; there is no shared-secret header in v1.
_Avoid_: Push notification, callback.

**Trust level**:
A per-tool classification on the MCP surface that decides whether an external agent's action runs silently, needs a human, or is refused: `autonomous`, `confirm`, or `never`. Set once per operation at design time, not per request.
_Avoid_: Permission, safety level, authorization mode.

**Pending approval**:
A stored request for a human to approve a `confirm`-level agent operation, carrying the operation, its parameters, an id, and a 24-hour expiry, surfaced in a review queue. The agent retries with the id once the human approves.
_Avoid_: Confirmation dialog, approval token, pending action.

**Unusual large spend**:
An expense that exceeds a multiple (3×) of its category's trailing 3-month average. Until enough history exists, a configured absolute threshold is used instead.
_Avoid_: Anomaly, outlier, big purchase.

**Snapshot**:
A consistent, point-in-time copy of the entire database, produced by the backup command and used to restore. Stored as a single file.
_Avoid_: Backup file, dump, export.

**Backup backend**:
A destination that receives every snapshot. In v1 this is a local directory; cloud services (S3, Google Drive, iCloud) are designed for and added later.
_Avoid_: Backup target, sink, storage.

**User**:
A person with an identity, signed in via Google or Apple. A user belongs to one household or is isolated (no household). Distinct from _Account_, which holds money.
_Avoid_: Account, login, profile, member.

**Auth mode**:
The server's authentication configuration: `none` (open, no identity), `single` (one user), or `multi` (households). Clients read the current mode from the discovery endpoint.
_Avoid_: Auth level, access mode, security setting.

**Household**:
A shared budget space — one user creates it and others join by invite; its accounts, transactions, categories and budgets live in their own SQLite file. A user without a household is **isolated**, with their own SQLite file.
_Avoid_: Group, family, workspace, team.

**Session token**:
The signed, stateless JWT the server issues after Google/Apple sign-in; clients present it as a Bearer token on API and MCP requests. No server-side session store.
_Avoid_: Cookie, session id, API key.

**Audit log**:
The immutable record of who did what and when, per entity — who created or changed each account, transaction and so on. Separate from access control, which is by household scope.
_Avoid_: Changelog, history, revision.