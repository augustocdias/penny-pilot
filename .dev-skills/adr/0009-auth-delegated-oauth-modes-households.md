# Auth is delegated OAuth with configurable modes and per-household databases

Auth is designed toward but not shipped in v1: the server runs in a configurable **auth mode** — `none` (open), `single`, or `multi` — and in `multi` mode users sign in via **Google or Apple** (no local passwords) and organize into **households**. A household is one shared budget space whose data lives in its own SQLite file; an isolated user has their own file. The server issues a **stateless signed JWT** after sign-in; API and MCP requests present it as a Bearer token, and the webhook's shared secret stays independent.

## Considered Options

- **Shared bearer token** (the earlier plan) — rejected: a single token cannot express per-user isolation or household membership.
- **Local OAuth with own password store** — rejected: the user wants to avoid handling passwords, so identity is delegated to Google/Apple.
- **One SQLite file with a tenant column** — rejected in favor of a SQLite file per household/isolated user, matching the "isolate or share" model and keeping each scope's data physically separate.
- **Server-side session store** — rejected for a stateless JWT (nothing to store or revoke server-side; self-hosted single machine).
- **Ownership column for access control** — rejected: access is by household scope, not per-entity ownership; a full immutable audit log records who created/changed what.

## Consequences

- v1 ships mode `none`; it reserves the seam only: one auth middleware that no-ops, a discovery endpoint reporting the mode, and a `created_by` column.
- Multi-user and bank sync move from "out of scope" to "designed toward."
- Identity egress (Google/Apple sign-in) is a new egress point beyond the LLM, webhook, and cloud backups in ADR-0003.
- MCP clients cannot run an interactive sign-in, so the desktop issues a bearer token the user pastes into the MCP client config.
