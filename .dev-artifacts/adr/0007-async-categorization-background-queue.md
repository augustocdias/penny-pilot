# Auto-categorization runs asynchronously through a durable background queue

When a transaction is saved without a category (manual entry or batch ingest), its auto-categorization runs as a background job on a durable queue (database driver) processed by a `queue:work` worker, so saving a transaction never blocks on a model call. Each transaction gets its own job (one job per transaction for batch imports), keeping items independently retriable and idempotent. A transaction awaiting the model is a distinct state — pending categorization — from one the model classified below the confidence threshold (uncategorized, ADR-0006). A pending job fires only when a model is configured and reachable: saving a model configuration enqueues parked jobs, and each job self-checks at start.

## Considered Options

- **Synchronous, blocking categorization** — simplest. Rejected: it couples entry latency to a model call and re-introduces the "entry never blocks" product rule (#5) that backgrounding exists to honor.
- **Background queue with graceful degrade to uncategorized on failure** — rejected: a model outage would silently leave transactions uncategorized, conflating "model unavailable" with "model not confident".
- **Durable background queue with a pending state that parks until a model is available** — chosen.

## Consequences

- Adds a queue table and a `queue:work` worker process to the runtime topology; the app runs as supervised services (a `serve` process for the API and the MCP server over HTTP/SSE, a worker, and a scheduler). The MCP server is served over HTTP/SSE by the same always-on process as the API (per ADR-0004's one-surface principle), not over stdio.
- "Pending" and "uncategorized" are separate states with different UX: pending resolves automatically when a model appears; uncategorized surfaces in the review queue for the user to triage.
