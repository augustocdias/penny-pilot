# Penny Pilot

Self-hosted personal budget app: one Rust server that serves a REST JSON API, records typed
transactions across multi-currency accounts, auto-categorizes them through a model behind a
confidence gate, and lets external agents drive it. The spec is issue #25.

## Layout

Eight crates with a strict dependency direction (ADR-0013). Packages carry the
`penny-pilot-` prefix so no crate shadows the sysroot `core`.

| Crate | Depends on | Holds |
| --- | --- | --- |
| `penny-pilot-core` | none | domain entities, rules, `ports` traits |
| `penny-pilot-persistence` | `core` | SQLite connection settings, then repositories |
| `penny-pilot-adapters` | `core` | OS keychain, model providers, backups, webhooks |
| `penny-pilot-api` | none | transport DTOs |
| `penny-pilot-client` | `api` | typed HTTP and SSE client |
| `penny-pilot-app` | `client`, `adapters`, `core` | gpui desktop client |
| `penny-pilot-server` | `core`, `persistence`, `adapters`, `api` | HTTP, MCP, CLI, bootstrap |
| `penny-pilot-test-support` | `core` | test doubles for the end-to-end suite |

The desktop is a thin consumer of the API (ADR-0004): it takes the keychain store from
`adapters` and the connection types from `core`, and the window renders the shell in `app`.
`test-support` is a `dev-dependencies` entry of `server` and `app`, so nothing links it into
the shipped binary.

## Run

```shell
nix develop
cargo run -p penny-pilot-server -- serve
curl -i http://127.0.0.1:8787/health
curl -i http://127.0.0.1:8787/api/discovery
```

One binary, four subcommands:

| Command | Does |
| --- | --- |
| `penny-pilot serve` | serves the API; `/health` answers `200` once booted |
| `penny-pilot queue:work` | drains the database queue |
| `penny-pilot schedule:run` | runs the scheduled tasks that are due |
| `penny-pilot backup` | snapshots the database into the backup directory |

`serve` applies pending migrations before it answers, so a new or upgraded database needs no
separate step. The other commands do not migrate: start `serve` first. `penny-pilot migrate`
runs the same migrations by hand; in production it asks for confirmation, so pass `--force`
from a script. `queue.concurrency` from `config.toml` is passed to the packaged worker; a
manual `queue:work` takes `--concurrency`.

## Desktop

```shell
nix develop
cargo run -p penny-pilot-app --bin penny-pilot-desktop
```

The desktop reads the server URL from `PENNY_PILOT_SERVER_URL` (default
`http://127.0.0.1:8787`), sends the keychain entry `api_token` as a bearer token when it
exists, and asks the server for its auth mode on startup. The sidebar reaches every screen;
each screen shows what lands there until its ticket builds it.

## Configuration

`config.toml` is read once at startup (ADR-0010). It lives at
`$XDG_CONFIG_HOME/penny-pilot/config.toml`, or where `PENNY_PILOT_CONFIG` points. Every key is
optional and unknown keys stop the process, so a typo never runs silently.
`config.example.toml` lists them all.

`PENNY_PILOT_BASE_PATH` sets the framework's base path: logs land in
`$PENNY_PILOT_BASE_PATH/storage/logs`, one rotating file per day.

The settings a user changes while the app runs live in the SQLite file instead (ADR-0010):
`GET`/`PUT /api/config` reads and replaces the budget rollover toggle and the unusual-spend
multiplier and absolute threshold, and `GET /api/webhooks` lists the per-user webhook URLs that
`POST /api/webhooks` and `DELETE /api/webhooks/{id}` manage. Every read goes to the file, so a
change applies without a restart. A webhook stores its URL alone; its retry policy stays in
`config.toml`.

Secrets never enter `config.toml` or the database. They live behind
`core::ports::SecretStore`, and `Secret`'s `Debug` prints a placeholder. When the process has
`$CREDENTIALS_DIRECTORY` (systemd's `LoadCredential=`), each secret is the file of that name
in it, and the store is read-only: onboarding reuses the deployed key and refuses a new one
with 409. Otherwise secrets live in the OS keychain (macOS Keychain, Linux Secret Service).
The names follow the provider: `openai_api_key`, `anthropic_api_key`. A configured provider
without its key stops the server at startup.

## First run

The guided first run walks four steps in a fixed order: accounts → model provider → backup
location → optional budgets and scheduled transactions. `GET /api/onboarding` answers the four
steps with a status each — `done`, `current`, `pending`, or `optional` for the last one — plus
`complete` once every required step is set.

| Step | Endpoint | What persists |
| --- | --- | --- |
| Accounts | `POST /api/accounts` | the account row in SQLite |
| Provider | `POST /api/onboarding/provider` | provider, endpoint and both model names in `[model]`; the API key in the OS keychain |
| Backup | `POST /api/onboarding/backup` | `app.backup_dir`, and the directory itself |
| Optional | — | budgets and scheduled transactions arrive with their own tickets |

The two config steps rewrite `config.toml` through a staged file that is validated as the next
start reads it, so a refused write leaves the previous file in place. `restart_required` says the
file holds values this process did not boot with, and a start with no file needs the restart once
the first save creates it. A provider submitted without an endpoint keeps the saved one unless it
names a different provider, which drops the old address. A symlinked `config.toml` is written
through so the link survives. When home-manager owns the file it is read-only, and the step
answers 409 with the path: set the same keys in the module instead.

## Backup and restore

`penny-pilot backup` runs SQLite `VACUUM INTO` once, straight into the backup directory, so
the snapshot is a consistent whole database even while the server keeps writing (ADR-0005).
v1 has one backend, the directory `app.backup_dir` (default
`$XDG_DATA_HOME/penny-pilot/backups`); cloud backends arrive with their own ticket.
Snapshots are named `penny-pilot-YYYYMMDDTHHMMSSZ.sqlite`, are written under a `.part` name
and published with a rename, and are not encrypted; the storage you copy them to keeps
whatever security it already has.

`schedule:run` fires the backup daily at 00:00 UTC. `app.backup_retention_days` (default 30)
is the age at which pruning removes an old snapshot; a longer retention needs more disk. A
backup missed while the Mac was asleep does not run later: the scheduler does not make up
missed minutes, so the next daily run is the one that fires.

### Daily run with launchd

One launchd agent runs `schedule:run` every 60 seconds, and the scheduler starts the tasks
due in that minute. Install
[`packaging/launchd/com.pennypilot.schedule.plist`](packaging/launchd/com.pennypilot.schedule.plist)
as `~/Library/LaunchAgents/com.pennypilot.schedule.plist`, set the binary path and the
environment there, then load it:

```shell
launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/com.pennypilot.schedule.plist
launchctl print gui/$(id -u)/com.pennypilot.schedule
```

The agent appends its output to `~/Library/Logs/penny-pilot-schedule.log`, so a backup that
fails shows up there. On NixOS the flake's module ships a systemd timer that runs the same
command every minute.

## Nix

The flake builds `packages.server` (the `penny-pilot` binary), `packages.app` (the
`penny-pilot-desktop` client) and `packages.default`, which holds both. Its NixOS module has one
switch per half:

```nix
imports = [ penny-pilot.nixosModules.default ];
services.penny-pilot = {
  enable = true; # server, queue worker and the minutely scheduler
  settings.model.provider = "ollama";
  # API keys for openai/anthropic, as files outside the store (systemd `LoadCredential=`).
  credentials = { };
  memoryMax = "512M"; # systemd MemoryMax= per unit; null (the default) leaves them unlimited
};
programs.penny-pilot.enable = true; # the desktop client
```

The module writes `settings` to a read-only `/etc/penny-pilot/config.toml`, keeps state in
`/var/lib/penny-pilot`, and sets `MALLOC_ARENA_MAX=2`: glibc otherwise keeps one heap per busy
thread and never returns it after a burst of requests.

### Restore

1. Stop the server and the agent:
   `launchctl bootout gui/$(id -u)/com.pennypilot.schedule`, then stop `penny-pilot serve`.
2. Move the database aside, with its write-ahead log:
   `mv "$DB" "$DB.broken"; rm -f "$DB-wal" "$DB-shm"`.
3. Copy a snapshot into place: `cp "$BACKUP_DIR/penny-pilot-20261219T000000Z.sqlite" "$DB"`,
   taking the newest `penny-pilot-<stamp>.sqlite` file; a `.part` file is an unfinished run.
4. Start `penny-pilot serve` and check `curl http://127.0.0.1:8787/health`.

The snapshot is a whole database, so the server opens it as it opened the original file.

## Checks

```shell
cargo test --workspace
nix build
```
