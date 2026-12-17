# Agent automation is gated by a per-tool trust level with an in-app approval queue

External agents drive Penny Pilot over its MCP surface (map #1 / #12): Hermes can record a transaction from an email notification, for example. That raises the "loop the human in only when required" question — which actions run silently, which need a human, and how a duplicate email avoids a duplicate transaction. We settle a static, per-tool trust model: each MCP tool is classified once, at design time, as `autonomous` (runs silently), `confirm` (the human approves in-app first), or `never` (omitted from the MCP tool list). Write idempotency uses an optional client idempotency key plus a natural-key safety net, with a source transaction id overriding the window when the source provides one. The MCP surface advertises safety through standard annotations plus a custom trust-level annotation.

## Considered Options

- **Two levels, nothing refused** — rejected: some operations (delete an account, restore a snapshot) must not be available to any external agent at all.
- **Per-agent trust in v1** — rejected: v1 auth mode `none` carries no agent identity, so there is no basis to trust different agents differently; the seam is reserved for later.
- **Amount thresholds on autonomous writes** — rejected: the trust level is a property of the operation, not the amount; keeping it static keeps the model predictable.

## Consequences

- Every mutating MCP tool accepts an optional idempotency key; the server stores it and returns the same result on replay. A natural-key match (account + amount + merchant within 24h) catches replays that lack a key, and a source transaction id dedups directly, ignoring the window.
- A `confirm` tool returns "needs approval" with an id; the operation is stored as a pending-approval entity (operation, parameters, id, 24h expiry) in a review queue, and the agent retries with the id once approved. An unapproved id expires after 24h and the operation is cancelled.
- The trust model gates MCP agent actions only; human desktop actions and internal auto-categorization (ADR-0003/0006/0007) are unaffected.
