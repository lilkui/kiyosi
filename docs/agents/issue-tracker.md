# Issue tracker: Local Markdown

Issues and specs for this repo live as Markdown files in `.scratch/`.

## Conventions

- One feature per directory: `.scratch/<feature-slug>/`.
- The spec is `.scratch/<feature-slug>/spec.md`.
- Implementation issues are individual files at
  `.scratch/<feature-slug>/issues/<NN>-<slug>.md`, numbered from `01`.
- Record triage state in a `Status:` line near the top of each issue file.
  See `triage-labels.md` for the role strings.
- Append comments and conversation history under a `## Comments` heading.

## Publishing and fetching

When a skill says to publish to the issue tracker, create a file under
`.scratch/<feature-slug>/`, creating the directory if needed.

When a skill says to fetch a ticket, read the referenced file. The user
normally supplies its path or issue number.

## Wayfinding operations

- Map: `.scratch/<effort>/map.md`, containing notes, decisions, and fog.
- Child ticket: `.scratch/<effort>/issues/NN-<slug>.md`, numbered from `01`.
  Record its question in the body, its type in a `Type:` line
  (`research`, `prototype`, `grilling`, or `task`), and its state in a
  `Status:` line (`claimed` or `resolved`).
- Blocking: list dependencies in a `Blocked by: NN, NN` line near the top.
  A ticket is unblocked when every listed ticket is resolved.
- Frontier: scan for open, unblocked, unclaimed tickets; choose the first
  by number.
- Claim: set `Status: claimed` and save before starting work.
- Resolve: append the answer under `## Answer`, set `Status: resolved`,
  and add a summary and link to the map's decisions.
