# Docs that name what changed, and the changelog

Two things that are easy to forget with a change: the pages that still speak of what it took away, and its line in the
changelog. Both are found by reading the project, and neither changes a file by itself.

## Docs that mention what changed

```
code-arena docs --changed [--base REF] [--json]
```

In a chat: `/docs check`, or `/docs check BASE`.

The changes that are not committed yet (or, with `--base`, everything since this branch left REF, uncommitted changes
among it) are compared with what was there before. Looked at are:

- functions, types and other declarations that were removed, renamed, or whose signature is another now;
- a command's flags and dotted settings keys that are in no changed file any more.

Then the lines of Markdown pages and doc comments that name one of them are listed: at most 10, with how many there are.

```
2 lines of the docs mention something this change removed, renamed or changed:
  docs/drawing.md:14 mentions draw_page (renamed to paint_page): Call `draw_page` once a page is laid out.
  src/page.rs:3 mentions draw_page (renamed to paint_page): /// See [`draw_page`].
```

It says **mentions**, never that a page is wrong: a page may speak of what is gone on purpose, and what is found is for
you to read. What it does not tell:

- Names are compared as they are written. A page that describes the behaviour in other words is not found, and one that
  names something else of the same name is.
- Changelogs are not read. Names of under four letters and very common ones (`name`, `value`, `open`…) are passed over,
  and one that is a plain word (`total`) counts only where it is written as code; where only its signature changed, only
  where it is written as a call or after a dot or `::`.
- A name that another file still declares is not taken as gone. A test's own names are left out.
- "Renamed" is said when a declaration went and one that is the same but for its name came in the same file.
- The languages are those of the code index. A file that git ignores, is over 1 MB or may hold secrets is not read.

In a chat, where nothing is uncommitted or the folder is in no git repository, the files the agent wrote in the session
are compared with the copies kept of them before.

| Exit code | |
| --- | --- |
| 0 | Nothing found |
| 1 | Something found |
| 2 | The changes could not be read: no git repository, or no such REF |

`--json` prints `{"total": N, "mentions": [{"file", "line", "name", "what", "text"}]}`, all of them.

The reviewer of `/review` and `code-arena review` is told of such mentions too: see
[review-requests.md](review-requests.md#what-the-reviewer-is-told-beside-the-changes).

`/docs check` is in the terminal's chat and in the window's. An editor that speaks the Agent Client Protocol is told to
use the command. A command or a skill of yours called `docs` is used in its place.

## An entry for the changelog

Where the project has a changelog (`CHANGELOG.md`, `CHANGES.md`, `HISTORY.md` or `NEWS.md`) and the change is of code and
not only of tests or pages, `/commit` and `/pr` show **one entry** for it with what they ask you about. It is written in
the same request that writes the commits' messages or the pull request's text, after the last entries of the file, whose
style it is asked to keep. No other request is made and nothing is added to the turn of the agent.

None is offered where the changelog is among the changes already, or has changes that are not committed.

- **`/commit`** shows the entry under the commits. `/commit yes` makes the commits and puts the entry in with the last of
  them. `/commit no changelog` leaves the entry out and keeps the commits; `/commit no` drops both.
- **`/pr`** shows it with the pull request. Answer `changelog` (in the window's chat `/pr changelog`) and it is written
  into the file; nothing is committed or sent, so `/commit` it and ask for `/pr` again. `no changelog` leaves it out.

After a no, none is offered in that session; `/commit changelog` asks for one again. Commits that are made after a turn
without being shown (`git.autoCommit.review` off) get none.

The changelog must have a heading for each version, as [Keep a Changelog](https://keepachangelog.com) has. Where the
newest version is tagged in git, or has a date and no "Unreleased" part is there, an "Unreleased" part is made for the
entry. A changelog written otherwise is left alone.

## Which commits have no entry

```
code-arena changelog --since TAG [--write] [--json]
```

Lists the commits since TAG that change code and that no entry seems to be about, with a draft for each. **No model is
asked**: a draft is the commit's own subject as a sentence, under the section its type says (`feat` in the new things,
`fix` in the fixes). It is a start for you to edit.

Whether a commit has an entry is a guess: it changed the changelog itself, an entry names its hash or its request's
number, or an entry added since TAG has most of the words of its subject. Merge commits are left out, and at most 1,000
commits are read.

Nothing is changed unless you add `--write`, which puts the drafts in the file. The exit code is 1 only when it could not
be done (no changelog, no such TAG).
