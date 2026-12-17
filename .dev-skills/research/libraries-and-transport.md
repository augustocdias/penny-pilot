# Penny Pilot — Rust library facts (transport, DB, auth, providers)

Access date: 2026-12-17 (UTC). All facts below cite the primary source (official docs, README, or crates.io) and the version observed on that date. Laravel Rust is in **beta** (first beta 2026-12-01) and is moving fast — treat every Laravel-specific claim as version-sensitive.

---

## 1. Laravel Rust `database-sqlite`

**Underlying SQLite driver: `rusqlite`** (bundled), *not* sqlx/diesel/sea-orm.

- `laravel-rust` 0.4.0 → `laravel-rust-database` 0.4.0 declares `rusqlite ^0.43.0` (optional, pulled in by the `database-sqlite` feature), alongside `tokio-postgres ^0.7.18` and `mysql_async ^0.37.1` for the other engines.
  - Source: <https://crates.io/crates/laravel-rust-database> (Dependencies + Features tables).
- The framework **previously used sqlx**; version 0.4.0 replaced it with an internal driver layer. The upgrade guide states verbatim: *"Laravel replaced `sqlx` with its own internal driver layer over `tokio-postgres`, `mysql_async`, and `rusqlite`"*, and `laravel::db::sqlx` / `Backend` were removed.
  - Source: <https://github.com/laravel/rust-framework/blob/0.x/docs/upgrade.md>.
- Cargo feature is `database-sqlite` (SQLite), plus `database-postgres` and `database-mysql`; the `rusqlite` dependency is enabled with `default-features = false, features = ["bundled", "cache"]`.
  - Source: <https://github.com/laravel/rust-framework/blob/0.x/Cargo.toml>.
- ⚠️ Note the older docs path `laravel.com/rust/docs/main/database` still says "Laravel builds its connections on SQLx" and re-exports `laravel::db::sqlx` — that text describes ≤0.3.0 and is stale relative to 0.4.0.

**Query builder / ORM / raw SQL — all three layers exist:**

- **Raw SQL** via the `db::query!` macro (parameterized) and `db::query()` in migrations: `.select()`, `.select_one()`, `.scalar::<T>()`, row mapping via `try_get`.
  - Source: <https://laravel.com/rust/docs/database>.
- **Fluent query builder** via `db::table("users")` with `filter`, `order_by`, `limit`, `get::<T>()`, `first`, `find`, `pluck`, etc., decoding rows with `#[derive(db::FromRow)]`. Values are always bound as parameters.
  - Source: <https://laravel.com/rust/docs/queries>.
- **ORM** — described in the docs as a "built-in object-relational mapper (ORM)". Models are structs with `#[model]`, one typed column constant per field (`Post::votes.gt(100)`), relationships (`#[belongs_to]`, `#[has_many]`), `create!`/`update!` macros, eager loading (`with`), scopes. Column names/types are checked at compile time.
  - Source: <https://laravel.com/rust/docs/models>.

**Migrations — forward-only, versioned, async:**

- Each migration is one Rust file `database/migrations/<timestamp>_<name>.rs` defining a single `pub async fn migrate(tx: &mut Transaction<'_>)`.
- **Forward-only**: *"there is no `down` function or rollback command"*; changes to a deployed schema are expressed as new forward migrations. Tracked by filename (without `.rs`) in a `migrations` table; `make:migration`, `migrate`, `migrate:fresh`, `migrate:status`, squashing.
  - Source: <https://laravel.com/rust/docs/migrations>.

**Async: yes.** Built on Tokio/Axum; every handler, query, and migration is async (`.await`, `Transaction<'_>`), per <https://laravel.com/rust> and the migration signature above.

---

## 2. reqwest SSE client (for gpui desktop)

| Crate | Latest | Published | Maintainer | Role |
| --- | --- | --- | --- | --- |
| `reqwest-eventsource` | 0.6.0 | 2024-03-29 | jpopesculian | `reqwest` `EventSource` wrapper with retry/reconnect |
| `eventsource-stream` | 0.2.3 | 2022-02-17 | jpopesculian | low-level SSE parser over a byte `Stream` |

- `reqwest-eventsource` builds on `eventsource-stream` (declares `eventsource-stream ^0.2.3`) and adds automatic retry/reconnect plus a `ReadyState`. It is the higher-level, idiomatic client. It depends on `reqwest ^0.12`.
  - Sources: <https://crates.io/crates/reqwest-eventsource>, <https://docs.rs/reqwest-eventsource/latest/reqwest_eventsource/>.
- `eventsource-stream` is the raw parser (`impl Eventsource` on a `Stream<Item = Result<B, E>>`), 100% documented, but last released in 2022.
  - Source: <https://crates.io/crates/eventsource-stream>.

**Recommendation:** use `reqwest-eventsource` (0.6.0) for a gpui client — it gives reconnect + retry semantics you otherwise build by hand, and you already depend on reqwest. **Caveat:** it pins `reqwest ^0.12` while reqwest has since moved to 0.13 (observed as `reqwest ^0.13` in laravel-rust dev-deps), so confirm reqwest version alignment before adding it. The lower-level alternative is reqwest `.bytes_stream()` + `eventsource-stream`'s `.eventsource()` adapter, which keeps you on whatever reqwest version you already use.

---

## 3. gpui HTTP / SSE

- gpui (Zed's UI framework) does **not ship a reqwest client in the core crate**. It defines a transport-agnostic `HttpClient` trait in the companion `gpui_http_client` crate (`send(Request<AsyncBody>) -> Response<AsyncBody>`, plus `get`/`post_json` helpers). The `App` exposes it via `App::http_client()`, `set_http_client()`, `with_http_client()`.
  - Sources: <https://docs.rs/gpui/latest/src/gpui/app.rs.html> (lines ~286–287, 2346–2353), <https://docs.rs/gpui_http_client/latest/gpui_http_client/trait.HttpClient.html>.
- Zed's own implementation is the `reqwest_client` crate (type `ReqwestClient`, wraps a `reqwest::Client` with rustls on a Tokio runtime). A third-party re-publish of it is `reqwest-client-gpui-unofficial` 1.30.2, which shows the pattern: a `reqwest::Client` built with rustls, TCP keepalive, idle/read timeouts, and per-read idle timeout guidance for LLM streaming.
  - Source: <https://docs.rs/crate/reqwest-client-gpui-unofficial/latest/source/src/reqwest_client.rs>.
- **Idiomatic pattern:** run async work (HTTP, SSE) in async tasks spawned from the UI thread with `cx.spawn(|cx| async move { ... })` (the closure receives `&mut AsyncApp`/`AsyncApp`, which is the async-side context held across `await` points), then push results back onto the UI thread via `cx.update`. Inside that task you may either call reqwest directly, or go through the app's registered `HttpClient`. `Context::http_client()` returns the app client.
  - Source: <https://docs.rs/gpui/latest/gpui/struct.Context.html> (methods `spawn`, `http_client`, `set_http_client`).
- **Bottom line:** gpui apps typically call reqwest (or the app's `HttpClient`) directly from `cx.spawn`'d async tasks; SSE is then a reqwest `.bytes_stream()` fed into `eventsource-stream`/`reqwest-eventsource`. There is no gpui-native SSE helper.

---

## 4. Auth candidates (designed-toward, not shipped in v1)

### JWT signing/verification (self-hosted server)

- **`jsonwebtoken` 12.0.0** (updated 2026-11-13, Keats) is the de-facto standard. Strongly-typed `encode`/`decode`, `Header`/`Validation`, supports HS256/384/512, RS256/384/512, PS256/384/512, ES256/384, EdDSA. Requires choosing one of two crypto backends via features — `aws_lc_rs` (default-recommended) or `rust_crypto` — or supplying your own `CryptoProvider`. Validates `exp` by default (plus optional `nbf`/`sub`/`iss`/`aud`, leeway). MIT, MSRV 1.88.
  - Source: <https://crates.io/crates/jsonwebtoken>, <https://github.com/Keats/jsonwebtoken>.
- Recommendation: `jsonwebtoken` with the `aws_lc_rs` backend. (Alternatives such as `jwt-simple` exist but were not verified in this pass.)

### Google / Apple delegated OAuth (no local passwords)

- **`openidconnect` (4.x, ramosbugs)** — the standard OIDC Relying-Party client, built on the `oauth2` crate. Discovery (`discover_async`), PKCE authorization-code flow, and ID-token verification (signature/issuer/audience/expiry/nonce). Ships a reqwest/rustls async client by default. Recommended for Google sign-in.
  - Sources: <https://docs.rs/oauth2/latest/oauth2>, <https://github.com/ramosbugs/openidconnect-rs>.
- **`oauth-providers`** — framework-agnostic OAuth2/OIDC clients for 60+ providers (a Rust port of Arctic), with first-class `Google` and `Apple` providers. Ships an `apple` feature (default) that adds **ES256 client-secret signing via `p256`** — which is exactly what Apple Sign In requires. Also exposes `decode_id_token` and PKCE helpers. Useful if you want one dependency covering both providers.
  - Source: <https://docs.rs/oauth-providers/latest/oauth_providers>.
- **`oauth2` (5.x, ramosbugs)** — the low-level strongly-typed OAuth2 (RFC 6749) primitive; use directly only if you want manual control, otherwise prefer `openidconnect` on top of it.
- Recommendation: `openidconnect` for Google (standard OIDC), and `oauth-providers` (with its Apple provider / `p256` ES256) for Apple — or `openidconnect` for both if you handle Apple's ES256 client secret yourself.

---

## 5. Current status of the pinned ecosystem crates

| Crate | Version | Updated | License | Notes / caveats |
| --- | --- | --- | --- | --- |
| `rmcp` | 3.15.0 | 2026-12-15 | Apache-2.0 | Official MCP Rust SDK; implements MCP `2026-07-28` spec, compatible with `2025-11-25`. `chrono` feature on by default (pulled for RUSTSEC-2026-0543 workaround); planned to leave defaults next major. <https://crates.io/crates/rmcp> |
| `async-openai` | 0.43.0 | 2026-11-01 | MIT | Unofficial but the most-used OpenAI client; built from the OpenAI OpenAPI spec; retries with backoff. <https://crates.io/crates/async-openai> |
| `anthropic` | 0.2.0 | 2026-12-16 | Apache-2.0 | Now **official, Anthropic-maintained**, public beta (≥0.1.0 is Anthropic's; ≤0.0.9 was community by AbdelStark, now archived). Breaking changes expected before 1.0. Sends API version `2026-10-21`. MSRV 1.94.1. <https://crates.io/crates/anthropic> |
| `ollama-rs` | 0.3.7 | 2026-11-28 | non-standard | Community (pepperoni21); active. **Caveat: non-standard license — review before shipping.** <https://crates.io/crates/ollama-rs> |
| `laravel-currency` | 0.1.0 | 2026-12-10 | MIT | by riseno (Ryan Chan); exact `Money` (i64 minor units), exchange rates (ECB/OER/Fixer), formatting via ICU4X, Stripe feature. Requires `laravel-rust 0.3.0` — note it has **not** yet bumped to `laravel-rust 0.4.0`. <https://crates.io/crates/laravel-currency> |
| `keyring` | 4.2.0 | 2026-08-29 | MIT OR Apache-2.0 | All-in-one wrapper over native secure stores (Keychain / Credential Manager / Secret Service). MSRV 1.88. <https://crates.io/crates/keyring> |
| `directories` | 6.0.0 | 2025-01-12 | MIT OR Apache-2.0 | Mature/stable (`ProjectDirs::from` for config/cache/data). Last release ~2 years ago; very high adoption (90M+ downloads) so effectively frozen-stable. <https://crates.io/crates/directories> |
| `tracing-appender` | 0.2.5 | 2026-09-22 | MIT | tokio-rs; non-blocking writer + `RollingFileAppender`. <https://crates.io/crates/tracing-appender> |

---

## Source ledger

- Laravel Rust: <https://laravel.com/rust> · docs <https://laravel.com/rust/docs/…> (database, queries, models, migrations) · <https://crates.io/crates/laravel-rust> · <https://crates.io/crates/laravel-rust-database> · <https://github.com/laravel/rust-framework>
- SSE: <https://crates.io/crates/reqwest-eventsource> · <https://crates.io/crates/eventsource-stream>
- gpui: <https://docs.rs/gpui> · <https://docs.rs/gpui_http_client> · <https://docs.rs/crate/reqwest-client-gpui-unofficial>
- Auth: <https://crates.io/crates/jsonwebtoken> · <https://docs.rs/oauth2> · <https://github.com/ramosbugs/openidconnect-rs> · <https://docs.rs/oauth-providers>
- Ecosystem: crates.io pages for rmcp, async-openai, anthropic, ollama-rs, laravel-currency, keyring, directories, tracing-appender (URLs in table above).

## Limitations / gaps

- Laravel Rust is beta and version-sensitive; the `/docs/main/` path still reflects the pre-0.4 (SQLx) state and contradicts the 0.4.0 crates and upgrade guide. The rusqlite claim rests on the 0.4.0 `laravel-rust-database` dependency list + the upgrade guide, not on re-reading the 0.4.0 docs page in full.
- `reqwest`'s current 0.13 status was inferred from a `reqwest ^0.13` dev-dependency in `laravel-rust` 0.4.0; it was not confirmed against the reqwest crates.io page.
- JWT alternatives beyond `jsonwebtoken` were not verified in this pass.
