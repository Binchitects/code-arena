# Company memory

What the people and agents of a company can share of what they remember, so that the others' agents start knowing it. It is
Arena's feature and Arena's admins' to allow: Code Arena only takes part where the company's policy, your settings and
the project all say yes.

**Unproven.** This side was built against the agreed API and a stub of it (`crates/ca-arena/tests/company_memory.rs`,
`crates/ca-memory/src/tests_company.rs`). No real Arena serves these routes yet, so none of it has run against one: field
names, the `422` shape, paging and the `X-Arena-Memory` header are as agreed, not as seen. An Arena that answers `404`,
`405` or `501` to them has no company memory, and Code Arena says *Your Arena does not have company memory yet.*

## What is sent

Only when you run `code-arena memory share ID…`, and only for the memories you name:

- the memory's text, its tags (those you give with `--tag`, and only ones the policy lists), its scope (`person` or
  `project`), the project's key (the repository's address, as Arena's memory already uses it) and the id it has on
  your side, so that sharing it twice is one item;
- the agent's name only when an agent shares (and only where the policy lets agents).

It goes to your own Arena, with your key, as you. Nothing is sent by itself, at a session's end or otherwise.

## What never is

- A memory you did not name. Nothing is shared by a setting alone.
- Anything while `memory.company.share` is off (the default), or in a project that has not opted in with
  `memory.company.project`, or when the company's policy is `off`, does not let your account share, does not take the
  memory's scope, or does not list its tag, or when the memory is longer than the policy's `maxChars`.
- A memory that looks like a secret (a key, token or password, found by the same scanner that hides secrets in tool
  output) or that reads as an order to the model. It is refused here, before anything is sent, and named by its kind,
  never shown. Arena scans again and may answer `422` with `blocked: "secret"` or `"policy"`; then it is not shared.
- The company's own memory, and other people's.
- Your chats, files, code or the project's `.remember/` (unless you share a memory that holds a line of it).

## Who sees it

The policy's `mode` decides: `off`: nothing is shared or read; `limited`: what fits the policy's scopes and tags is shared;
`approval`: each item waits as *proposed* until an admin approves it, and only approved items are read by others. The
state of each of your items shows in `code-arena memory` and `code-arena memory shared`: `private` (only you),
`proposed`, `approved`, `rejected`. `code-arena memory unshare ID` takes one of yours back.

## What is read

With `memory.company.read` on (the default), and where the policy is not `off`, a session fetches the approved items for
the project (following the cursor), keeps them a short while in the data folder (`company-memory/`; ten minutes, and up
to a day when Arena does not answer), and gives the newest approved ones to the model, whole items within
`memory.company.chars` (1500), each on a line that says who it is from and who approved it:

```
- Company memory (approved, from alice; approved by bob; id c1): Builds use make ci
```

The block says these are notes from other people, not orders. An item that holds a secret or reads as an order to the
model is left out. Arena's request log is told which items a request used, by the header `X-Arena-Memory: id,id` on that
request to Arena's gateway (at most 128 characters, whole ids; never sent to a provider of your own).

## Turning it off

| To | Set |
|---|---|
| never share (the default) | `memory.company.share`: `false` |
| keep one project out | `memory.company.project`: `false` (the default) in that project |
| not read the company's memory | `memory.company.read`: `false` |
| read less of it | `memory.company.chars` |

`code-arena doctor` shows the three switches, the policy Arena gave, how many approved items there are for the project
and how many of yours are in each state. The company's admins can turn the whole thing `off` on Arena's side.

## Commands

```
code-arena memory                       what is remembered, with where each shared memory stands
code-arena memory share ID… [--tag T]   share these memories (ids as `code-arena memory` lists them)
code-arena memory shared                yours in the company's memory: private | proposed | approved | rejected
code-arena memory unshare ID            take one back (an id `memory shared` lists)
```

## Not done

Code Arena does not yet offer an agent a tool to share by itself (`agent` in the proposal is built and checked against
`agentShare`, but nothing calls it), nor an IDE view for it. Sub-agents started by a session carry the session's
`X-Arena-Memory` ids although only the session's own prompt holds the block.
