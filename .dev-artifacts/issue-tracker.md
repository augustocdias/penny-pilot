# Issue tracker: GitHub

Issues and specs for this repo live as GitHub issues in **`augustocdias/penny-pilot`**. Use the `gh` CLI for all operations.

## Verified identifiers

- Owner/repo: `augustocdias/penny-pilot`
- Default branch: `main`
- Remote (SSH): `git@github.com:augustocdias/penny-pilot.git`

## Conventions

- **Create an issue**: `gh issue create --title "..." --body "..."` (heredoc for multi-line bodies).
- **Read an issue**: `gh issue view <n> --json number,title,body,labels,comments`.
- **List issues**: `gh issue list --state open --json number,title,body,labels,comments --jq '[.[] | {number, title, body, labels: [.labels[].name], comments: [.comments[].body]}]'` with `--label`/`--state` filters.
- **Comment**: `gh issue comment <n> --body "..."`.
- **Label**: `gh issue edit <n> --add-label "..."` / `--remove-label "..."`.
- **Close**: `gh issue comment <n> --body "..."` then `gh issue close <n>`.
- **Close** pitfall: on an already-closed issue, `gh issue close --comment` drops the comment and still exits 0.
- **Sub-issue**: `gh issue create --parent <parent> ...`, or `gh issue edit <parent> --add-sub-issue <child>` afterwards (`gh` 2.94+; installed: 2.107.0).
- **Blocking**: `gh issue create --blocked-by <n>,<n> ...` or `gh issue edit <child> --add-blocked-by <blocker>`.
- **Count open blockers**: `gh api repos/augustocdias/penny-pilot/issues/<n> --jq .issue_dependencies_summary.blocked_by`. `gh issue view <n> --json blockedBy` also lists closed blockers; filter with `--jq '[.blockedBy.nodes[] | select(.state == "OPEN")] | length'`.

Target the repo explicitly with `--repo augustocdias/penny-pilot`; never the skills source repository.

## Pull requests as a triage surface

**PRs as a request surface: no.**

## When a skill says "publish to the issue tracker"

Create a GitHub issue.

## When a skill says "fetch the relevant ticket"

Read it as in **Read an issue** above.

## Wayfinding operations

The **map** is a single issue labelled `wayfinder:map`, holding Notes / Decisions-so-far / Fog. **Child tickets** are issues linked to the map as sub-issues (or listed in the map body with `Part of #<map>`), labelled `wayfinder:<type>` (`research`/`prototype`/`grilling`/`task`).

- **Frontier query**: list the map's open children; drop tickets with open blockers or an assignee; first in map order wins.
- **Claim**: `gh issue edit <n> --add-assignee @me` (the session's first write).
- **Resolve**: `gh issue comment <n> --body "<answer>"`, then `gh issue close <n>`, then append a context pointer to the map's Decisions-so-far.

## Hermes board

Tracked on the Hermes kanban board: **yes**. Cards on the board point at this repo's tickets; Hermes roles launch agents from them.

- Repository checkout: `/home/hermes/dev/penny-pilot` (local clone). Builds and tests run through Takt: `takt run --name "penny-pilot: <what>" -- nix develop --command <command>`.
- Owner checkout: `/home/augusto/dev/penny-pilot`.
- **Card completion closes the ticket.** Before pushing a card's branch, rebase it onto the latest `origin/main` and re-run the checks green on the rebased head. Then push to `main` and close the card's ticket: `gh issue comment <n> --repo augustocdias/penny-pilot --body "<one line: what landed, branch, base..head>"`, then `gh issue close <n> --repo augustocdias/penny-pilot`. The spec issue (#25) stays open.
