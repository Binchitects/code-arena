# Contributing

Thank you for helping. This page says how to build, what a good change looks like and how to send it. Please also
read the [code of conduct](CODE_OF_CONDUCT.md). For a security problem, do not open an issue: see
[SECURITY.md](SECURITY.md).

## Before you start

- For a bug, search the open issues, then open one with the bug form.
- For a larger change or a new feature, open an issue first with the feature form, so we can agree on the shape
  before you write it. A small fix needs no issue.
- The repository has one branch, `main`. Fork it, work on a branch of your fork, and send a pull request to `main`.

## Building and testing

The project builds in a container so that everyone gets the same compiler and tools. You need Docker.

```sh
docker build -t code-arena-builder docker/builder
scripts/in-builder.sh make ci          # cargo fmt --check, clippy -D warnings, cargo test
scripts/in-builder.sh make web         # the IDE's page: npm ci, tests, build
```

`make ci` is what the CI workflow runs for the Rust code, and it must pass. A few tests need bubblewrap's
sandbox (the safe mode of `run_code`); `BUILDER_SANDBOX=1 scripts/in-builder.sh ...` lifts the container's
restrictions for those and requires them to run. `scripts/in-builder.sh` explains the options at its top.

Without Docker you can use `cargo` directly with the toolchain in `rust-toolchain.toml`, but a result there is not the
one CI gets. The tests that are written for a system (Windows, macOS) run only on that system; say in the pull request
what you could not run.

The pieces besides the Rust workspace:

- `web/`: the IDE's page (TypeScript, Vite). `cd web && npm ci && npm test && npm run build`.
- `editors/vscode/`: the VS Code extension. `cd editors/vscode && npm test` (it has no packages of its own).
- `docs/`: the documents; see the [index](docs/README.md).

## What a good change looks like

- **One thing.** A pull request does one thing; a formatting sweep or a rename goes in its own.
- **Tests.** A fix has a test that fails without it. A feature has tests for what it promises. Tests do not reach the
  network or the person's home folder.
- **Documents.** A change that a person using Code Arena can see changes the page in `docs/` that describes it,
  and the `CHANGELOG.md` section of the next release when a maintainer asks for it.
- **Claims.** A number or a comparison in a document or a commit message comes from something you ran; say how.
- **Formats.** From 1.0 the settings, session and memory formats and the command line stay compatible from one
  version to the next (see the top of the [CHANGELOG](CHANGELOG.md)). A change that breaks one needs an
  issue first.
- **Dependencies.** A new crate or package needs a reason in the pull request: what it does, its licence, its size.
- **Style.** `cargo fmt` and `cargo clippy` with no warnings; `rustfmt.toml` holds the settings.

## Commits

Commit messages follow [Conventional Commits](https://www.conventionalcommits.org/): `type(scope): what changed`,
in plain English prose, in the present tense and describing the effect, for example
`fix(agent): a tool call whose arguments are cut off is repaired and not run`. Types used: `feat`, `fix`, `perf`,
`refactor`, `docs`, `test`, `ci`, `build`, `chore`. Put no trailers in them.

Keep the history of the pull request tidy: squash fixups into the commit they fix.

## Reviews

A maintainer reviews each pull request. CI must be green. We may ask for changes or say no to a change that does not
fit the project; a no is not a judgment of you. Maintainers merge; please do not merge your own pull request.

## Licence

Code Arena is under the [MIT licence](LICENSE). By sending a change you agree that it is licensed the same way.
