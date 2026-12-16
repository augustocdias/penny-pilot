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
A movement of money between two of the user's own accounts, modeled as one transfer with two linked legs — a debit in the source account and a credit in the destination account. Excluded from spending and budget totals.
_Avoid_: Move, adjustment.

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
The canonical identity of the counterparty a transaction is made with (e.g. Starbucks, Amazon), normalized from the raw payee/description string. Auto-categorization keys its learned rules on this canonical merchant; the extraction/normalization mechanism is its own open decision.
_Avoid_: Payee, vendor.

**Merchant rule**:
A learned mapping from a canonical merchant to a category, created or updated each time the user confirms or corrects a categorization. Stored in a user-editable table; the deterministic first step of auto-categorization, applied before the model's suggestion.
_Avoid_: Pattern, heuristic.

**Uncategorized**:
A transaction of type income or expense with no category assigned — a real, saved state (category is nullable), surfaced in a review queue for later triage. Auto-categorization never silently assigns a category it is not confident in.
_Avoid_: Pending, unclassified, unassigned.
