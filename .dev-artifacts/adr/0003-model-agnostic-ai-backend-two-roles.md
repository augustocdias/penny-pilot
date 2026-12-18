# AI calls use a user-chosen model, run wherever the user decides

Penny Pilot's agentic features — auto-categorization and plain-language Q&A — are model-agnostic: which model answers and where it runs (a remote API such as OpenAI, or a local model such as Ollama) is user configuration, not an app decision. Transaction data (merchant names, categories, amounts) is sent to whatever model is configured, so the privacy of those calls is the user's responsibility, not a guarantee the app makes. Two model roles exist: a fast, cheap classifier for auto-categorization, and a capable reasoning model for Q&A.

## Considered Options

- **Local model only** — keeps data on the machine by construction. Rejected: it forbids the user from choosing a remote model, and the user explicitly wants the choice.
- **One model for everything** — simplest. Rejected: auto-categorization wants low latency and low cost, while Q&A wants a capable model; a single model cannot cheaply be both.
- **User-chosen model, two roles** — chosen.

## Consequences

- A provider abstraction (provider + model + endpoint/key) with two configurable slots: a classifier (the auto-categorization fallback) and a reasoning model (Q&A query-writing and answer composition).
- No hard local-privacy guarantee: the app sends transaction data to the configured model; where it goes is the user's decision.
- The two roles are independently configurable — a local classifier with a remote reasoning model, a single model for both, or anything in between.
