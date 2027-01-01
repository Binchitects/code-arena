---
name: when-to-commit
title: Decide when to commit
description: Decide whether the changes are ready to commit now, and how to split them into logical commits. Use before committing, and when git.autoCommit asks for commits at the end of a turn.
parameters:
  - { name: changes, description: "What changed, or what was done", required: false, default: "the changes in the working tree" }
---
Decide whether {{changes}} should be committed now, and in how many commits.

Commit at a logical, working, self-contained point:

- A finished step of the plan or checklist, a fix that is done, a feature slice that works, a refactoring that keeps behaviour.
- The tests for the change pass. If a check for it is known to fail, do not commit: fix it, or say what still fails.
- The tree builds for each commit on its own, in the order you give them.

Do not commit:

- Half-done edits, a step that is still open, code that does not build.
- Unrelated changes mixed in one commit: a fix and a reformat of other files, two features, one crate's change and another's. Split them, each with the files that belong to it. A test goes with the code it tests, a doc with the change it describes.
- Secrets (keys, tokens, `.env`, private keys, credentials files) or build output (`target/`, `dist/`, `node_modules/`, caches, logs, coverage). Leave them out and say so.
- Changes that were already in the tree before you began and that you did not make: they are the person's.

Stage only the files (or hunks) that belong to the unit. A big change is several commits: name each unit, its files, and the order; then write each message with the `commit-message` skill.

Answer with the units and their files, or with why it is not time to commit yet.
