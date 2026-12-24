# Edit in place

In the window, Ctrl+I (Cmd+I on macOS) changes lines of a file where they stand: you say what is to become of them, the
model answers with the new lines, and you take them or not. It is a side request, not a message to the agent: nothing
of it is in the conversation, no tool is run and it works while the agent works.

1. Choose the lines, or put the cursor on one. A part of a line counts as the whole line. Press Ctrl+I, or right-click
   and pick **Code Arena: Edit in Place**.
2. Write what to do and press Enter. Escape closes the box.
3. The lines it would take away are red, the new ones green under them. **Accept** (Ctrl+Enter, Cmd+Enter on macOS) puts
   them in, **Reject** (Escape) leaves everything as it was, **Try again** opens the box with your words.

Accept is one edit, which one Undo takes back. The file is not saved: that stays yours. Until you accept, the text of
the file is not touched, so a save, the language server and the dot of an unsaved file know nothing of the proposal.

Where the editor wraps its lines, or the proposal is longer than 40 lines, the lines are in a card that scrolls. Where
lines wrap there is no empty room made for the card: it lies over the text under your lines.

## When the file changes meanwhile

An edit of the file, by you or read again from the disk, ends the edit in place with a word about it. Closing the tab ends
it too; going to another tab does not. Accept compares the text once more: where it is not what the model was asked about, nothing is changed.

## What is sent

The lines you chose, your words, the file's path and language, and the nearest 6,000 characters before and 2,000 after
the lines. It goes to the session's model, or to the one the `inline` kind of `agent.routes` names; thinking is off where
the model can do without, unless the route says otherwise. Your `UserPromptSubmit` hooks see your words first and can
block them.

With `tools.hideSecrets` on, secrets in the text around the lines are hidden, and lines that hold one are not sent at
all. A file whose name says that it may hold secrets (`.env`) is never sent.

## Limits

- 400 lines or 24,000 characters at once, one edit in place at a time in a window, and one selection: not several
  cursors.
- Files open in the window's editor only: not a notebook's cells, a compare or the merge editor.
- The page in the browser and the VS Code extension do not have it.
- The new lines are plain text, without the colours of the language, until they are accepted.
- It has been tested with a stand-in for the model. How good and how quick a real model's edits are was not measured.
