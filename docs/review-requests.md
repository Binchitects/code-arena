# Reviewing a pull request

`code-arena review --pr N` reads a pull request (on GitLab a merge request) through your own `gh` or `glab`, has it
reviewed by the two passes of [`/review`](chat-commands.md), and prints what they found. Nothing is written anywhere
unless you add `--post`.

```
code-arena review --pr N [--post] [--json] [--remote NAME] [--max-cost N] [-m MODEL] [--thinking LEVEL] [-C FOLDER]
```

| | |
| --- | --- |
| `--pr N` | The request's number |
| `--post` | Put the review up, or change the one you put up before |
| `--json` | Print one JSON object on the standard output (the steps stay on the standard error) |
| `--remote NAME` | The remote whose repository has the request. Left out: `origin`, or the only remote there is; where that is a fork, the repository it was forked from |
| `--max-cost N` | End it once its requests have cost this much by your prices ([costs.md](costs.md)). It does not start where a model it would use has no price |

Run it in a clone of the repository: its remote says where the request is, and the reviewer reads the files around the
changes there. The program, the host and the setting `git.forges` are those of [`/pr`](pull-requests.md#which-program).
The model is the session's, or the one the `review` kind of `agent.routes` names.

## What it does and does not do

- **Nothing of the request is checked out or run.** The reviewer is given the diff, with each line's number in the
  request's version. The files it can read beside it are those of your folder as they are: check out the request's
  branch yourself when you want it to see all of the request's version. It is told which of the two it has.
- **The request's words are a stranger's.** Its title, description and changes are given to the reviewer as data, marked as
  [text from outside](trust.md#text-from-outside). It has
  four tools, which read this folder only: `read_file`, `list_dir`, `glob` and `grep`. No web, no command, no server, no
  memory, and none of your own instructions for every project. It does not open git's own folder, `.env` files, keys and
  the like, even where a rule of yours lets your own agent. Whether something is put up is your `--post` alone.
- **A secret the request brings is not given to the reviewer.** Where a token or a private key stands in the changes, it
  reads `[secret hidden: GitHub token]` and the like ([trust.md](trust.md#secrets-in-what-tools-give)), and can say that
  one is committed without repeating it. `tools.hideSecrets` turns this off.
- **What it says is looked through for secrets**: the shapes of known tokens and keys, and the keys and tokens this
  very run was given (the address your notices go to and the headers of your collector are among them), also when they are spread out, turned round or encoded. A finding that holds one is shown without
  its words, and then nothing is put up. This is a last look and cannot know every secret.
- **What goes up is plain words.** A name after `@` tells nobody, a line that begins with `/` is no command, there are no
  pictures, links or hidden HTML, and code that could be read as an order is left out. A change is shown as code to
  read, not as one to take with a click.
- It makes no session, no `.code-arena/` folder and no chat in Arena, and starts none of your MCP servers. Your hooks
  before a call still run.
- It ends after 20 minutes at most.

A language model's review misses things and is wrong at times, and a request can be written so as to mislead it. It is
no approval, and it never approves or refuses a request on the forge: what goes up is a comment.

## What the reviewer is told beside the changes

Before it reads, the reviewer is given at most 600 characters of facts, found by reading the changes, the folder and the
code index. **No command is run for them.** This holds for `/review` and the review after a turn too.

- Tests that the changes take away or skip.
- Public names that were removed, renamed or given another signature, and the lines of the docs that
  [mention them](docs-and-changelog.md).
- Files that use such a name and were not touched, where the [code index](code-questions.md) is on.
- Changed lines that no test ran, only where a coverage run left word of it that is newer than the files.

What is not known is not said, and a review with no facts has none. For a request, the last two are given only when your
folder is at the request's own commit. The facts are a hint for where to look, and the reviewer is told that missing
tests and docs may be findings.

### `REVIEW.md`: the project's own rules

A file `REVIEW.md` in the project's root says what a review here should look at ("a new setting needs a line in
docs/settings.md", "say nothing of the order of imports"). Its first 4,000 characters are given to the reviewer.

For a pull request, and for `code-arena review` without `--pr`, it is read from the **base**, never from the changes: a
request cannot bring rules for its own review. Where the base is not in your clone there are no rules. It is given as
[text from outside](trust.md#text-from-outside), which can say what to look at and orders nothing else.

## Security faults alone

```
code-arena review --security [--base BRANCH] [--json] [--max-cost N] [-m MODEL] [--thinking LEVEL] [-C FOLDER]
code-arena review --pr N --security [--json] …
```

`--security` has the two passes look for security faults alone, as [`/review
security`](chat-commands.md#review-security) does: each finding says how it could be used and how sure the reviewer is.
It is a language model's review of the changes and **not a scan**: it can miss a fault, and be wrong about one.

Without `--pr` it reads what is not committed yet in this folder (files git does not track among it), or with `--base`
what this branch adds since it left that one. No forge is asked. What is said above of the reviewer holds here too: the
changes are taken as a stranger's, as they may be in a pipeline, it has the same four tools, and what it says is looked
through for secrets before it is printed. Instructions of the folder (`ARENA.md`) that are themselves among the changes
are read as changes and not followed.

At most 100 files that git does not track yet are read, and the first 20,000 characters of each; `unread` says when
there were more files.

It cannot be put up: `--security` and `--post` do not go together. How a fault could be used is for you to read first,
and it would stand in the place of the review that is there already. The exit codes are those below, without 6.

## What `--post` puts up

On GitHub one review with its comments on the lines. On GitLab, which has no such thing in one piece, one note that sums
up and a thread for each line. At most 40 comments stand on lines, the worst first; the rest, and what is on no line that
the diff shows, is in the review's own words.

A second run changes the review you put up before, and does not add another: its words are written anew, a comment
whose finding is on the same line is changed or left as it is, new findings are added, and a comment whose finding was
not found again says so. One whose line has changed since is left as it is: the forge shows it as outdated, and a
finding that is still there gets a new comment where it is now. No comment is taken away, as somebody may have
answered it. A review is known again by a mark that is not shown and by its author: another person's is never touched.
On GitHub a finding that is new in a second run is a comment of its own beside the review.

Before anything goes up the request is read once more. When it has other commits by then, or is no longer open, nothing is
put up: run it again.

## Exit codes

| Code | |
| --- | --- |
| 0 | Reviewed, and put up when that was asked, whatever was found |
| 1 | An error: the request could not be read, no model answered, or the forge did not take the review |
| 2 | The command was given wrongly |
| 4 | It took longer than 20 minutes, or reached `--max-cost` before there was a review |
| 6 | Reviewed and printed, but held back with `--post`: it holds what looks like a secret, or the request is another than the one that was read |
| 128 + N | It was stopped by the signal N (130 for Ctrl+C); nothing is printed. A review that was being put up may be there in part: run it again and it is changed |

To fail a build on what was found, look at `verdict` in the JSON: `changes` when something must be fixed.

## The JSON

```json
{
  "request": {"number": 7, "url": "https://…", "title": "…", "author": "…", "base": "main", "commit": "…", "files": 3},
  "verdict": "good | comments | changes",
  "summary": "…",
  "findings": [
    {"path": "src/a.rs", "line": 12, "end_line": 14, "severity": "error | warning | info", "title": "…", "why": "…",
     "fix": "…", "replacement": {"old": "…", "new": "…"}, "in_diff": true}
  ],
  "unread": null,
  "posted": {"url": "https://…", "updated": false, "comments": 2, "not_found_again": 0},
  "not_posted": null,
  "model": "…",
  "duration_ms": 41200,
  "exit_reason": "completed | held_back"
}
```

- `end_line` and `replacement` are left out where there are none. `in_diff` says whether the line is one the diff shows.
- `unread` says in words what of the request was not read: files the forge gives no lines of, and the end of a very large
  request (over 3,000 files or 4 MB of changes). The reviewer itself is given at most 120,000 characters of a diff, and
  less in a small window; past that the diff is cut, and `unread` and the review that goes up say so.
  It also says when the findings were not checked a second time, because the model gave no answer or `--max-cost` was
  reached after the first pass.
- `cost`, `currency` and `cost_approx` are there where your prices know the models it asked, after an error too. The
  review has no session, so `code-arena stats` does not count it.
- `posted` is null without `--post` or when nothing went up; `not_posted` then says why it was held back.
- After an error the object is `{"error": "…", "exit_reason": "error", "duration_ms": …}`, with `max_seconds` for the
  20 minutes and `max_cost` for the limit in money. When only putting it up failed, `error` stands beside all of the above.

With `--security` the object has `"focus": "security"`, and a finding also has `attack` (how it could be used) and
`confidence` (`high`, `medium` or `low`); one that the reviewer left out, or that was held back for a secret, is not
there. Without `--pr` there is no `request`, `posted` and `not_posted`, and `base` is the branch, or null.

## Tested how

With stand-in `gh` and `glab` programs and a stand-in model on the same machine, not against a real forge. The runs of
the program itself are tested on Linux and macOS.
