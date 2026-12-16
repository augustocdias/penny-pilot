# Transactions are typed; transfers are two linked legs

Every transaction carries a **type** — income, expense, or transfer — orthogonal to its category. Income and expense are classified by hierarchical categories (e.g. Salary, Food → Groceries); a transfer has no category. A transfer moves money between two of the user's own accounts and is modeled as one transfer with two linked legs: a debit in the source account and a credit in the destination account, joined by a transfer id. Transfers are excluded from spending and budget totals. An income or expense transaction may split across multiple categories via allocation lines that sum to its amount.

## Considered Options

- **Category-only (no type)** — `Income` and `Transfers` as ordinary categories. Rejected: a category on a single-account transaction cannot express the two-sided movement of a transfer, and income/expense is a sign (direction), not a classification.
- **Type + category** — chosen.

## Consequences

- `Income` and `Transfers` are removed from the seed-category list; income is classified by categories such as `Salary` and `Interest`.
- The sign of a transaction derives from its type, not its category.
- Only income and expense feed budgets and spend totals; transfers do not.
