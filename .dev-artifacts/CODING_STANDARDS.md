# Coding standards

Only verified rules are recorded here; nothing is invented during setup. The decisions below are binding through their ADRs.

- **Crate layout and dependency direction:** the seven ADR-0013 crates (`core`, `persistence`, `adapters`, `server`, `api`, `client`, `app`) with hexagonal dependency direction, plus the dev-only `test-support` crate (depending on `core` alone) that holds the end-to-end test doubles. See [ADR-0013](https://github.com/augustocdias/penny-pilot/wiki/ADR-0013-internal-crate-architecture-module-boundaries).
- **Money:** integer minor units. See [ADR-0012](https://github.com/augustocdias/penny-pilot/wiki/ADR-0012-money-integer-minor-units-laravel-currency).
- **Testing:** e2e every flow, unit-test only pure `core` logic, no coverage numbers. See [ADR-0014](https://github.com/augustocdias/penny-pilot/wiki/ADR-0014-testing-strategy-e2e-first-no-coverage-numbers).
- **Formatting and lints:** the Nix dev shell provides `rustfmt` and `clippy` (`flake.nix`). No custom `rustfmt.toml` or `[lints]` table exists yet.
