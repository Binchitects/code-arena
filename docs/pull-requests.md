# Opening a pull request from the chat

`/pr` sends the branch you are on and opens a pull request for it, on GitLab a merge request. It goes through your own
`gh` or `glab`, already installed and signed in by you: Code Arena keeps no token for a forge. The model writes the
title and the description, you are asked once, and nothing leaves the computer before your yes.

```
/pr [BASE] [draft|ready] [--remote NAME]
```

`BASE` is the branch it asks to be merged into (left out: the repository's default branch). It is opened as a draft
unless you say `ready`. In the window, Open Pull Request... in the "..." menu of Source Control does the same for the
repository shown there. A command or skill of your own named `pr` keeps that name; the menu entry still works, and only
while its question waits are `/pr yes` and the other answers taken for it.

## What you are asked

The question shows:

- the remote and its address, without a user or password that is in it;
- the branch, and whether it is new there;
- the branch and repository it asks to be merged into;
- how many commits go, and up to which one;
- what is worth knowing: changes that are not committed (they are not sent), a fork, a base here that is older than
  the forge's;
- the title and the description, which you may change.

| Where | How to answer |
| --- | --- |
| The chat in the terminal | `yes` (the whole word) or `no`. `title NEW WORDS` and `body NEW WORDS` change the text, `title` or `body` alone put it on the line to be changed, `draft` and `ready` change how it is opened. Ctrl+C is no |
| The Code Arena window, the page and the editor extension | A card with the title and the description to change, and Open or Don't Open. Typed: `/pr yes`, `/pr no`, `/pr title WORDS`, `/pr body WORDS`, `/pr stop` |

It is asked in every mode, also when the agent may do everything unasked. The model has no tool for it, so it cannot
start or answer it. Where nobody can answer (`-p`, a schedule), `/pr` says what it would do, does nothing, and the run
ends with exit code 1. In an editor connected through [`code-arena acp`](acp.md) it does nothing and says where to do it.

## What happens on a yes

1. The remote's address is compared with the one you were shown. Another one: nothing is sent.
2. Exactly the commit you were shown is pushed to the branch of the same name. A commit made while the question waited
   is not in it, and that is said. It is never pushed by force, never to the default branch, and no tag goes with it.
3. The pull request is opened and its link printed. A branch that followed no remote branch follows this one from then on.

If the push went through and the opening did not, you are told so: the branch is on the remote, and `/pr` can be asked
again.

Ctrl+C, or Stop, ends it at any point, and it says how far it came. Each answer of a forge has a time limit of a
minute, a push ten minutes.

## What the model reads

The commits' messages, the list of changed files and the diff against the base, cut to a share of the model's window,
and the repository's own pull request template (`.github/`, the root, `docs/`, or `.gitlab/merge_request_templates/`),
which it follows. They are given to it as data; whatever a diff says, the result is only a title and a description that
you read before they go. When no model answers, the text is made of the commits' own messages, and the question says so.

The session's model writes it, or the one that the `commits` kind of `agent.routes` names: the route of the commit
messages, with its thinking and its fallback.

## Watching its checks

```
/pr watch [N]
```

follows the checks of the open pull request of the branch you are on (on GitHub check runs and commit statuses, on GitLab
the jobs of its pipeline) and has the agent fix what fails, `N` times at most: 1 to 10, 3 when you do not say. It works in
an open chat: the terminal, the window, the page and the editor extension.

1. The forge is asked at once, then after half a minute and less and less often while nothing changes, down to once in
   five minutes. No model is asked anything meanwhile. When the forge asks for a pause (a rate limit), the watch waits
   as long as it says. An outage is said once and waited out, up to six hours. The checks of one commit are followed for
   a day.
2. When a check has failed, the agent gets the end of its log and the lines round its errors as the session's next
   message, up to three logs in about an eighth of the model's window. A log is written by others: it is marked as
   [text from outside](trust.md#text-from-outside), with [what looks like a secret](trust.md#secrets-in-what-tools-give)
   in it hidden, so an older "always" may ask once more after it, and the memory keeps
   nothing of that turn by itself. What you write goes first, and so does a goal that is worked on.
   A failed test that `code-arena flaky` found to be flaky in this project is named first, to you and to the agent, so
   that a fix is not spent on it unknowingly ([checks.md](checks.md#flaky-tests)). It still counts as a failure.
3. The agent fixes it and runs what shows it is fixed, in the session's mode, so it asks for what it always asks for. Its
   changes are committed on this computer, without those in files that held uncommitted changes of yours. As with
   `/commit`, what you had staged is not staged any more afterwards; nothing of it is lost from the files.
4. You are asked before the push, in every mode: the remote, the branch, the pull request, the commits and the files.
   Answer with the card, or type `/pr yes` or `/pr no`. The question holds nothing up: the chat goes on, and it waits as
   long as you like. With notices set you are told that it waits when you are away ([notices.md](notices.md)).
5. On a yes exactly the commit you were shown is pushed, never by force, and only when the pull request is still open and
   its branch has not moved. When the push cannot be made for now, you are asked again. Then its checks are followed.

It ends, and says why, when all checks have passed (seen twice, as one more may join), after `N` fixes, when the pull
request is merged or closed, when no check begins within ten minutes, when a check waits for somebody on the forge,
when the agent changes nothing (commits of yours that were here already are not offered as its fix), when the same
failure gets the same fix again, when the fix cannot begin as no project is picked for the session, on `/pr no`, and on
`/pr stop`. Ctrl+C or Stop during the fix ends it too, and so does a goal's limit in money ([costs.md](costs.md)) that
cuts the fix short: it is not committed or offered then. What was
changed or committed stays on this computer. It is not kept: closing the chat or opening another session ends it.

It never answers a comment. While the fix is made, the agent's own `git push`, and commenting on, changing or merging
a pull request through `gh` or `glab` (their `api` command too) or `code-arena review --post`, are refused where they
would run unasked, whatever would let them: the mode (also one chosen in the middle of the fix), a rule, an "always" or
a hook. That reads the commands as the other rules do; it is no wall against a script or a server's tool that pushes.
A fix that was cut off because Code Arena closed is held to the same when you go on with it (`/continue`), though the watch
has ended then and pushes nothing: `/pr watch` begins it again.

Where nobody can answer (`-p`, a schedule) nothing is waited for: it says that it needs an open chat and ends with exit
code 1. In an editor connected through `code-arena acp` it does nothing, as `/pr` itself.

## Which program

The host of the remote's address chooses it, not what is installed: `gh` for github.com, `glab` for gitlab.com. A host of
your own is named once in the settings, `git.forges`, with what runs there:

```json
{ "git.forges": { "git.example.com": "gitlab", "code.example.com": "github", "work": "github.com" } }
```

The last one is an alias of your ssh configuration, with the host it stands for. The setting is yours alone: a project
cannot name a host. Other forges are not supported.

With several remotes it is the one the branch follows, else `origin`; when neither says, you are asked to name one with
`--remote`. When the remote is a fork, the branch goes to the fork and the pull request to the repository it came from.

## A folder that is not trusted

Git runs programs that a repository's own settings name, such as a credential helper or a hook. In the window a folder
must be trusted before anything of this is done. In the terminal a folder that is not trusted is refused when its own
settings name such a program, or a file to keep a server's cookies in, or send the remote to a repository inside the
folder; and its `pre-push` hook does not run, which the question says.

## When it does nothing

It says why, in words, when there is no remote; no branch is checked out; you are on the default branch; there is nothing
to send; the branch on the remote has commits that are not here (pull first); one is open already (its link is shown);
the program is missing or not signed in; or the remote pushes to several addresses at once.

To have a request that is open already reviewed, see [review-requests.md](review-requests.md).

## Tested how

With stand-in `gh` and `glab` programs and bare repositories on the same disk, not against a real forge. That goes for the
watch too: the answers it reads are shaped as the forges' documentation has them.
