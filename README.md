# Penny Pilot

Self-hosted personal budget app: one Rust server that serves a REST JSON API, records typed
transactions across multi-currency accounts, auto-categorizes them through a model behind a
confidence gate, and lets external agents drive it. The spec is issue #25.

## Layout

Seven crates with a strict dependency direction (ADR-0013). Packages carry the
`penny-pilot-` prefix so no crate shadows the sysroot `core`.

| Crate | Depends on | Holds |
| --- | --- | --- |
| `penny-pilot-core` | none | domain entities, rules, `ports` traits |
| `penny-pilot-persistence` | `core` | SQLite connection settings, then repositories |
| `penny-pilot-adapters` | `core` | OS keychain, model providers, backups, webhooks |
| `penny-pilot-api` | none | transport DTOs |
| `penny-pilot-client` | `api` | typed HTTP and SSE client |
| `penny-pilot-app` | `client` | gpui desktop client |
| `penny-pilot-server` | `core`, `persistence`, `adapters`, `api` | HTTP, MCP, CLI, bootstrap |

`api` holds the discovery answer; `client` and `app` are stubs until their tickets, so they
carry no dependency edge yet.

## Run

```shell
nix develop
cargo run -p penny-pilot-server -- serve
curl -i http://127.0.0.1:8787/health
curl -i http://127.0.0.1:8787/api/discovery
```

One binary, three subcommands:

| Command | Does |
| --- | --- |
| `penny-pilot serve` | serves the API; `/health` answers `200` once booted |
| `penny-pilot queue:work` | drains the database queue |
| `penny-pilot schedule:run` | runs the scheduled tasks that are due |

`penny-pilot migrate` creates the framework's queue tables (`jobs`, `failed_jobs`, batches).
In production it asks for confirmation; pass `--force` from a script. `queue.concurrency`
from `config.toml` is passed to the packaged worker; a manual `queue:work` takes
`--concurrency`.

## Configuration

`config.toml` is read once at startup (ADR-0010). It lives at
`$XDG_CONFIG_HOME/penny-pilot/config.toml`, or where `PENNY_PILOT_CONFIG` points. Every key is
optional and unknown keys stop the process, so a typo never runs silently.
`config.example.toml` lists them all.

`PENNY_PILOT_BASE_PATH` sets the framework's base path: logs land in
`$PENNY_PILOT_BASE_PATH/storage/logs`, one rotating file per day.

Secrets never enter `config.toml` or the database. They live in the OS keychain (macOS
Keychain, Linux Secret Service) behind `core::ports::SecretStore`, and `Secret`'s `Debug`
prints a placeholder. The entry names follow the provider: `openai_api_key`,
`anthropic_api_key`. A configured provider without its key in the keychain stops the server
at startup.

## Checks

```shell
cargo test --workspace
nix build
```
