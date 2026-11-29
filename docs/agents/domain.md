# Domain docs

## Before exploring

Read `GLOSSARY.md` at the repository root and ADRs in `docs/adr/` that
touch the area being explored. If either is absent, proceed silently;
domain-modeling creates documentation as terms and decisions are resolved.

## Layout

This repository uses a single context:

- `GLOSSARY.md`: shared domain vocabulary.
- `docs/adr/`: architecture decision records.

## Use the glossary's vocabulary

Use glossary terms when naming domain concepts in issues, proposals,
hypotheses, and tests. If a concept is absent, reconsider the terminology
or note the gap for domain-modeling.

## Flag ADR conflicts

Explicitly surface any conflict between your output and an existing ADR,
including the reason to reconsider the decision.
