# One API surface; every client is a thin consumer

Penny Pilot has a single API as the source of truth, and every client — the gpui desktop, the MCP server, and the future web UI — is a thin consumer of that API rather than owning its own data access or business logic. The MCP server mirrors the full API surface (one MCP tool per API operation), and the desktop and web clients call the same endpoints.

## Considered Options

- **Desktop-first, API later** — rejected: it would bake logic into the desktop and force a rewrite when the API/MCP/web surfaces arrive.
- **Separate per-client surfaces** — rejected: MCP and API would drift, and the desktop would not get splits, queries, and future capabilities for free.
- **One API, thin clients** — chosen.

## Consequences

- The API is the single authority for data access and business rules (categories, splits, transfers, budgets, queries); clients add presentation only.
- MCP is kept in lockstep with the API — a new API operation becomes an MCP tool with no separate implementation.
- Build order: the server + API + MCP ship first as one service; desktop and web land later against the same API.
- Splits and any future capability are available to every surface the moment the API exposes them.
