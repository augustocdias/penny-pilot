# Penny Pilot

Personal budget domain. A single user tracks transactions across accounts, classifies them into categories, and compares spend against budgets.

## Language

**Account**:
A named place that holds money, with a type (checking, credit card, investment). Each account holds a single currency.
_Avoid_: Wallet, ledger, pocket.

**Category**:
A hierarchical classification of a transaction (parent → child, e.g. Food → Groceries), used for budgeting and reporting.
_Avoid_: Tag, label, group.

**Credit card statement cycle**:
A credit card account's closing date and due date.
_Avoid_: Billing period, statement period.

**Currency**:
The denomination of the amounts held in an account. Different accounts may use different currencies; amounts in different currencies are never merged or converted, and reporting is per-currency.
_Avoid_: Unit, money type.

**Seed category**:
One of the small editable starter categories shipped with the app.
_Avoid_: Default category, preset.
