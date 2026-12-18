# Development skills workspace

Planning, discovery and review artifacts for **penny-pilot** (`augustocdias/penny-pilot`), a personal finance tool with agentic support.

- **Project / tracker:** GitHub issues — `augustocdias/penny-pilot`
- **Hermes board:** tracked (see `issue-tracker.md`)

## Versioning

This workspace is **versioned** (owner decision). `.gitignore` in this folder is an allowlist: only the paths it re-includes are committed. They are `.gitignore`, `README.md`, `issue-tracker.md`, `triage-labels.md`, `domain.md`, `CODING_STANDARDS.md`, `GLOSSARY.md`, `GLOSSARY-MAP.md`, `domains/`, `adr/` and `skills/`. ADRs live in the GitHub wiki, not in `adr/`; the `wiki/` clone is never versioned in the project. The harness links `.claude/skills` and `.agents/skills` at the repository root are versioned too.

Everything else stays local and is not backed up by Git. Specs, tickets and research live as GitHub issues. Ignore rules do not encrypt anything and do not stop `git add -f`.

## Documents

- `issue-tracker.md` — selected tracker, identifiers, operations, wayfinding conventions, Hermes board
- `triage-labels.md` — triage role to label mapping
- `domain.md` — domain layout, ADR location and consumer rules
- `GLOSSARY.md` — agreed terminology
- `wiki/` — local clone of the GitHub wiki, which holds the architecture decision records (see `domain.md`)
- `CODING_STANDARDS.md` — verified coding rules only
- `skills/` — project-specific skills (verification and others)

## Local artifact locations

Created only when a task needs them; none of these are versioned.

- `features/<slug>/` — local spec, map, progress
- `research/<slug>.md`, `prototypes/<slug>/`, `reports/architecture-<timestamp>.html`
- `debug/<slug>/`, `reviews/<slug>/`, `retros/<slug>.md`
- `handoffs/<slug>.md`, `questionnaires/<slug>.md`, `out-of-scope/<concept>.md`
- `teach/<topic>/`, `wizards/<slug>.sh`

## Invocation

- Claude Code: `/setup-dev-skills`, `/grill-me`
- omp: `/skill:setup-dev-skills`, `/skill:grill-me`
- Contextual loading: `read skill://code-review`

Rerunning setup fills gaps and keeps the choices recorded here.
