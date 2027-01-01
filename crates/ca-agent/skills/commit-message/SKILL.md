---
name: commit-message
title: Write a commit message
description: Write a clear commit message for the changes made — a short subject in the imperative and a body saying what and why — in the project's convention, never from the user's prompt. Use when asked for a commit message or before committing.
parameters:
  - { name: changes, description: "The changes: a diff, or what was done", required: false, default: "the changes in the working tree (git diff --staged, else git diff)" }
---
Write a commit message for {{changes}}.

- Describe the change itself, read from the diff. Never copy or paraphrase the user's prompt or the chat, and leave out tool and agent chatter ("as requested", "the user asked", "I ran…").
- Read the project's recent commits (git log) and follow its convention (Conventional Commits or not, language, length). Where it has none, use Conventional Commits: `type(scope): subject`.
- Subject: one line, at most 72 characters, imperative ("add", "fix", not "added" or "adds"), saying what the change does for the reader of the history.
- Body (when the change is not trivial): what changed and why it was needed, what it changes in behaviour, anything a later reader should know (a migration, a breaking change, a follow-up). Wrapped at about 72 columns.
- One commit, one unit: if the diff holds several, give one message for each.
- No trailer and no Claude or assistant footprint (`Co-Authored-By`, "Generated with") unless the user's settings ask for it.
- Mention issue references when the changes or the conversation give them.

Give only the message, ready to paste. Never include secrets from the diff.
