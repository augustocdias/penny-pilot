# Development skills workspace

Planning, discovery and review artifacts for **penny-pilot** (`augustocdias/penny-pilot`), a personal finance tool with agentic support.

- **Project / tracker:** GitHub issues — `augustocdias/penny-pilot`
- **Hermes board:** tracked (see `issue-tracker.md`)

## Documents

- `issue-tracker.md` — selected tracker, identifiers, operations, wayfinding conventions
- `domain.md` — domain layout and consumer rules
- `GLOSSARY.md` — agreed terminology (empty until domain work starts)
- `CODING_STANDARDS.md` — verified coding rules only (nothing invented during setup)
- `skills/` — project-specific skills (verification and others)

## Invocation

- Claude Code: `/setup-dev-skills`, `/grill-me`
- omp: `/skill:setup-dev-skills`, `/skill:grill-me`
- Contextual loading: `read skill://code-review`

## Tracking note

This `.dev-skills/` folder is **tracked in git** in this repository (owner decision). It is *not* added to `.git/info/exclude` or any ignore file, and the harness links under `.claude/` and `.agents/` are tracked too. Planning artifacts travel with the repo.
