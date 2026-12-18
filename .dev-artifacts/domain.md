# Domain documents

Single domain context. The glossary lives in this workspace and is versioned with the repository. ADRs live in the GitHub wiki.

## Before exploration

Read `GLOSSARY.md`, then the ADRs relevant to the task. Missing optional ADRs are not a reason to invent them. The `domain-modeling` skill creates entries when terms or decisions are actually resolved.

## Layout (relative to this workspace)

```text
GLOSSARY.md
wiki/            local clone of the GitHub wiki, never versioned in the project
  Home.md        ADR index
  ADR-0001-multi-currency-accounts.md
  ...
```

## ADR location

ADRs live in the GitHub wiki: https://github.com/augustocdias/penny-pilot/wiki

- Clone: `wiki/` in this workspace, from `https://github.com/augustocdias/penny-pilot.wiki.git`. Authenticate with `git -c credential.helper= -c 'credential.helper=!gh auth git-credential' <command>`.
- Page name: `ADR-NNNN-slug`, file `wiki/ADR-NNNN-slug.md`, numbered after the highest existing one. Add each new ADR to the index on `Home.md`.
- To write: `git pull` in `wiki/`, add the page, commit (signed), push to the wiki's default branch.
- Refer to an ADR as `ADR-NNNN`, linked to `https://github.com/augustocdias/penny-pilot/wiki/ADR-NNNN-slug`.

## Consumer rules

- Use terms as defined in `GLOSSARY.md` when naming concepts in tickets, refactor proposals, hypotheses, and tests. Do not drift to synonyms the glossary rejects.
- Record a decision as an ADR once it is actually resolved, not before.
- Surface conflicts with existing ADRs explicitly; never override them silently.
- New supporting entries never silently modify authoritative tracked sources.

## Authoritative sources

- `GLOSSARY.md` in this workspace and the ADRs in the GitHub wiki.
- Repository `README.md` for setup and usage.
