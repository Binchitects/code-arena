# Security policy

## Reporting a vulnerability

Please report a vulnerability privately. Do not open a public issue or pull request for it.

Use GitHub's private vulnerability reporting: open the **Security** tab of
<https://github.com/Binchitects/code-arena>, choose **Report a vulnerability** and describe the problem. If that
button is not shown, the repository has not turned the feature on yet; open an issue that says only "I have a security
report, please open a private channel" and put no details in it.

A useful report has:

- the Code Arena version (`code-arena version`) and the system it ran on;
- what you did, what you expected and what happened, with the smallest steps that show it;
- what an attacker gains (read a file, run a command, reach a network address, take a key);
- whether it needs a particular setting, a permission mode or a hostile project, page or MCP server.

Please keep the details to yourself until a fixed release is out, or until we agree on a date with you.

## What to expect

Code Arena is maintained by a small team, so these are aims and not guarantees.

- We aim to answer a report within 7 days to say that it was read and whether we can reproduce it.
- We aim to say within 30 days what we will do about a confirmed problem and when.
- We fix confirmed problems in a new release of the supported version (below) and name the fix in the
  [CHANGELOG](CHANGELOG.md). We credit the reporter there if they wish.
- There is no bug bounty.

## Supported versions

Only the latest release (the newest tag of [the releases page](https://github.com/Binchitects/code-arena/releases))
gets security fixes. Older versions do not; update with `code-arena update`.

## What is in scope

Problems in the code in this repository, in a release built from it, or in how a release is built and delivered:

- **Escapes from the rules Code Arena enforces:** a command, an edit or a fetch that runs without the permission
  the person's mode and rules require; a way past `plan` mode; a project's settings raising what the person's own
  settings set lower.
- **`run_code` safe mode:** anything that lets a safe run reach the network, write outside its scratch folder, read
  the secrets it hides (see [docs/run-code-safe-mode.md](docs/run-code-safe-mode.md)) or pass its limits. The document
  says on which systems it holds and what it does not cover.
- **`web_fetch`:** a way to make it reach an address on the person's machine or network, follow a redirect it should
  not, or send cookies or credentials (see [docs/web-fetch.md](docs/web-fetch.md)).
- **The IDE server, the editor protocol and the VS Code extension:** access by a page or process that should not
  have it, and the like.
- **Secrets:** a key or token that is logged, saved in a session or sent where it should not go.
- **Install and update:** a download that is not checked against the release's signed `SHA256SUMS`, or an update
  that can be replaced by someone else's build.
- **Releases:** a flaw in `.github/workflows` or the scripts that lets someone else's code into a release.

## What is out of scope

- The model's own answers: a wrong answer, or a model that writes harmful code when you ask it to, is not a
  vulnerability in Code Arena. A model that is led by a web page or a file to do something its permissions do not
  allow is: report that.
- Anything that needs you to run a command you were not asked about, in `yolo` mode, which runs tools without asking.
- A hostile process that already runs as you on your own machine.
- Servers and providers Code Arena talks to (Arena servers, model providers, the provider apps whose sign-in it can
  use). Report those to their owners.
- Third-party code in `third_party/` and in our dependencies, unless Code Arena uses it in a way that makes the
  problem reachable. Report the rest to the project that owns it.
- Denial of service by a very large input on your own machine, unless it needs no action of yours.

## Limits you should know about

- The `run_code` safe mode is a boundary on Linux only. On macOS it uses Apple's deprecated `sandbox-exec`, which
  is not yet a boundary, and on Windows it only holds a run to its limits, with no file or network isolation. On both,
  a safe run asks as a full run does. The details are in [docs/run-code-safe-mode.md](docs/run-code-safe-mode.md).
- Releases list their files in `SHA256SUMS`, which is signed (`SHA256SUMS.sig`); the installers and
  `code-arena update` check it when the program carries the release key. The key file in this repository,
  `keys/release-keys.pem`, is empty at the time of writing, so a build made from a checkout carries no key and
  checks no signature. The Windows files are not Authenticode-signed (see [docs/releasing.md](docs/releasing.md)).

If a report is not covered here, send it anyway: we would rather read it than miss it.
