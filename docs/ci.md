# In continuous integration

Code Arena can review each pull request, or answer a prompt about the repository, in a pipeline. Both only read: the
review as [review-requests.md](review-requests.md) says, the prompt in plan mode with `read_file`, `list_dir`, `glob`
and `grep` and no other tool.

You need an Arena that the runner reaches and an API key for it, best one of its own with a budget, kept as a secret of
the pipeline. `code-arena review` is in release 2.6.0 and later.

## GitHub

`action.yml` at the top of this repository is a composite action. Name it by the full hash of a commit you looked at, and
give it the release to run: it has no "latest".

```yaml
name: Review
on: pull_request
permissions:
  contents: read
  pull-requests: write # only for post: "true"
jobs:
  review:
    # A request from a fork gets no secrets from GitHub: there is nothing to run it with.
    if: github.event.pull_request.head.repo.full_name == github.repository
    runs-on: ubuntu-24.04
    timeout-minutes: 30
    concurrency: review-${{ github.event.pull_request.number }}
    steps:
      - uses: actions/checkout@v7
        with:
          ref: ${{ github.event.pull_request.base.sha }}
          persist-credentials: false
      - uses: Binchitects/code-arena@FULL-HASH-OF-A-COMMIT
        with:
          version: 2.6.0
          pr: ${{ github.event.pull_request.number }}
          post: "true"
          arena-url: https://YOUR-ARENA
          arena-api-key: ${{ secrets.ARENA_API_KEY }}
```

The base is checked out, not the request: its instructions for the agent (`ARENA.md`) are then those your team merged. The
diff is read from GitHub. A second push changes the review that is there.

A prompt, each Monday:

```yaml
on:
  schedule: [{ cron: "0 6 * * 1" }]
permissions:
  contents: read
jobs:
  ask:
    runs-on: ubuntu-24.04
    timeout-minutes: 30
    steps:
      - uses: actions/checkout@v7
        with: { persist-credentials: false }
      - uses: Binchitects/code-arena@FULL-HASH-OF-A-COMMIT
        with:
          version: 2.6.0
          prompt: List the TODO comments that name a function which is no longer there.
          arena-url: https://YOUR-ARENA
          arena-api-key: ${{ secrets.ARENA_API_KEY }}
```

- **Forks.** The action passes over a request from a fork, whatever starts the workflow, and ends with 0. Do not use
  `pull_request_target` to get round this.
- **The checkout is this repository's own.** The request is looked for where the remote `origin` leads, so the step fails
  in a checkout of another repository. In a repository that is itself a fork, its own requests are reviewed.
- **The prompt is yours.** Put no title, description, branch name or comment into it: a stranger can write those. The
  action hands every value on through the environment, never as a part of a script.
- **What it prints** cannot be a command to the runner. The log of a public repository can be read by everybody, and an
  answer to a prompt, other than a review, is not looked through for secrets.
- The step's exit code is the program's: see [review-requests.md](review-requests.md#exit-codes) and
  [long-tasks.md](long-tasks.md). Without `post: "true"` the review is only in the log.
- The release is downloaded and checked against its `SHA256SUMS`, and against its signature where the action's
  `install.sh` carries a release key ([supply-chain.md](supply-chain.md)).

## GitLab

[ci-gitlab.yml](ci-gitlab.yml) is a job to copy into `.gitlab-ci.yml`. It needs an image with `git`, `curl` and `glab`,
and these variables, each masked:

| Variable | |
| --- | --- |
| `ARENA_URL`, `ARENA_API_KEY` | The Arena and its key |
| `GITLAB_TOKEN` | A project access token with the scope `api` and the role Reporter or above. The job's own token cannot write notes |

It runs for merge requests of the project's own branches only. Keep "Run pipelines in the parent project for merge
requests from forks" for people who read the request first: such a pipeline has the project's variables.

GitLab checks out the request's version, so the instructions in `ARENA.md` are the request's there. Somebody who can push
a branch can also change the job itself: the variables are safe only from those who cannot push.

## Tested how

`sh scripts/action-test.sh` runs the action's script with a stand-in installer, program and `gh`. Neither the action nor
the GitLab job has been run on a real forge.
