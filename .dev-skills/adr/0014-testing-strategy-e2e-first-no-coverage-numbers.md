# Testing strategy: e2e every flow, unit-test only pure logic, no coverage numbers

**Status:** accepted

Penny Pilot tests every flow end-to-end against a real in-process application boot and a real temporary SQLite database, unit-tests only the pure, dependency-free domain logic, and never re-tests third-party library behavior or chases coverage percentages. This settles the test seams across the seven-crate workspace (ADR-0013) and the async categorization, MCP trust, backup/restore, and cross-currency transfer paths.

## Decision

1. **No coverage numbers.** "Tested enough" is not a percentage; it is "every flow we build is exercised end-to-end."
2. **Unit tests only for pure logic.** Dependency-free rules in `core` — money math, transfer invariants, category tree, budget/rollover/committed-spend, forecast/insight math, merchant-pattern matching, the unusual-spend threshold — get unit tests. Logic is written so it needs no mocking of our own dependencies.
3. **E2E test every flow.** Because the database is embedded SQLite, tests create and dump temporary test databases cheaply. Assume third-party dependencies work; never add tests that re-verify a library (encryption, serialization, etc.).
4. **Harness shape.** E2E boots the full application in-process — `bootstrap` + temp SQLite + HTTP/MCP services + the queue worker — and drives real requests, plus per-crate integration `tests/` directories where a crate owns behavior. No subprocess orchestration.
5. **Model stand-in.** The auto-categorization flow uses a controllable fake model adapter (injectable result + confidence); the queue → confidence gate → transition is exercised end-to-end deterministically, and no real provider is ever called from tests.
6. **Gating.** The spec names the test seams and must-test scenarios; the implementer delivers a green suite covering them, which gates the handoff.
7. **UI.** The desktop `app` is manual QA in v1 (automated desktop-UI testing deferred to a separate ticket). Because gpui targets web, the UI is additionally e2e-tested through web testing tooling — the exact tool and seam are chosen by a research ticket.

## Considered Options

- **Blanket line-coverage floor** — rejected: the owner wants no coverage numbers; risk is covered by e2e-everything, not a percentage.
- **Unit-test everything with mocks** — rejected: mocking our own logic's dependencies is noise; unit tests are reserved for genuinely dependency-free rules.
- **Real model provider in tests** — rejected: slow, flaky, and costly; "assume third-party dependencies work" applies.
- **Re-test library behavior** — rejected explicitly: encryption/serialization library correctness is the library's contract, not ours.

## Consequences

- The suite is e2e-heavy and runs against real SQLite; it stays fast and deterministic in-process via the fake model adapter.
- `persistence`, `adapters`, and `server` are covered primarily through e2e/integration tests; `core` carries unit tests for its pure rules; `api` (transport DTOs) and `client` get no dedicated serialization tests — they are covered by the e2e flows they serve.
- The `app` crate must build for web so the UI can be tested with web tooling; desktop automated testing is deferred.
