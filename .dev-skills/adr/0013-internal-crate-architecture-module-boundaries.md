# Internal crate architecture, module boundaries, and runtime composition

**Status:** accepted

Penny Pilot's earlier four-crate sketch is refined into a seven-crate Cargo workspace with strict hexagonal dependency direction, a single binary, an application-service layer shared by HTTP and MCP, a typed API-error boundary, and structured logging. The crates are: `core` (pure domain), `persistence` (SQLite), `adapters` (external I/O), `server` (the Laravel Rust application: HTTP + MCP + CLI), `api` (transport DTOs), `client` (typed HTTP/SSE client), and `app` (gpui desktop).

## Considered Options

- **Four crates (`core`/`server`/`adapters`/`app`)** — the earlier sketch. Rejected as too coarse: persistence, transport DTOs, and the shared API client each need their own home to keep dependencies pointed the right way.
- **Persistence inside `adapters`** — rejected in favor of a dedicated `persistence` crate, so local SQLite (the framework DB layer) stays separate from external network adapters (model providers, backup backends).
- **Separate binaries per service** — rejected for one binary with clap subcommands sharing a single bootstrap for config, SQLite, and provider adapters, so the three services cannot drift.
- **DTOs in `core` or owned by `client`** — rejected: `core` must stay transport-free, and `server` depending on a "client" crate inverts the dependency. A neutral `api` crate holds the transport DTOs.
- **Typed `ApiError` vs per-type status mapping in `with_errors`** — a typed `ApiError` in `server` wins: explicit and testable, and Laravel Rust forbids deriving `Status` on a type defined in another crate anyway.

## Consequences

- **Dependency direction:** `core` depends on nothing but pure-domain crates (serde, thiserror, laravel-currency, chrono). `persistence` and `adapters` depend on `core` and implement its `ports` traits. `server` depends on `core`, `persistence`, `adapters`, and `api`. `client` depends on `api` (+ reqwest). `app` depends on `client` (+ gpui).
- **`core` layout:** one module per aggregate (accounts, transactions, categories, budgets, merchants, alerts, users), each holding its entities and rules, plus a shared `ports` module of trait interfaces.
- **Runtime composition:** one binary, subcommands `serve` (API + MCP over HTTP/SSE), `queue:work`, `schedule:run`; a shared `bootstrap` module loads config.toml, opens SQLite (WAL + busy_timeout), and builds the provider adapters; each subcommand assembles its own services on top.
- **Application-service layer:** each operation is one use-case function in `server`; HTTP handlers and MCP tools both call it (one MCP tool per operation, ADR-0004).
- **DTO mapping:** `persistence` returns `core` domain types directly; the `api` crate adds a DTO only where the wire shape differs (pagination envelopes, computed reports/forecasts, omitted fields); otherwise it derives/re-exports the `core` type.
- **Errors:** `core::Error` (thiserror, no HTTP status), `persistence::Error` and per-adapter errors, `server::ApiError` (derives `laravel::errors::Status`, `From` conversions from the lower layers); 4xx = expected (not logged), 5xx = logged; MCP tools map `ApiError` to rmcp error codes; `client` keeps its own wire error.
- **Logging:** tracing, one span per HTTP request and per background job, fields `household_id`, `transaction_id`, `job_id`, `request-id`; info = lifecycle, warn = recoverable, error = needs attention; secrets never logged; rotating files via tracing-appender.
- **Desktop transport:** gpui calls the `client` crate over HTTP + SSE (reqwest + reqwest-eventsource), bearer token in the keychain.
- **Per-component libraries:** see the resolution of #17 and `.dev-skills/research/libraries-and-transport.md`. Flags to carry into implementation: laravel-currency still pins laravel-rust 0.3.0 (framework is 0.4.0); ollama-rs has a non-standard license (review before shipping); reqwest-eventsource pins reqwest 0.12 vs the current 0.13; anthropic and laravel-rust are both beta.
