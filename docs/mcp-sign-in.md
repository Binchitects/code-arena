# Signing in to an MCP server

Your own MCP servers are declared under `mcpServers` in your `settings.json`. One at a `url` may want you to sign in
(OAuth 2.1) instead of a key. Code Arena follows the MCP authorization specification of 2026-07-28 for it.

```json
{
  "mcpServers": {
    "tickets": { "url": "https://tickets.example.com/mcp" }
  }
}
```

```
code-arena mcp login tickets     # in your browser
code-arena mcp logout tickets    # forgets it, and tells the authorization server
```

A server that wants a sign-in stands as **needs sign-in** in `/mcp` and in the MCP Servers view, with the command to
run. The session goes on without it; no browser ever opens by itself. Once you signed in, in any terminal, the sessions
that are running take the server in within a few seconds. In a conversation in the terminal, `/mcp login NAME` and
`/mcp logout NAME` do the same (Esc stops the sign-in). The window, the page, VS Code and an editor
connected through [`code-arena acp`](acp.md) name the command instead: a sign-in is made in a terminal.

**Without a browser** (over SSH, with no display, or with `--no-browser`) the address is printed. Open it anywhere; its
last page (`http://127.0.0.1:…/callback?…`) does not load on another computer: copy that page's whole address and paste
it where Code Arena waits.

**More access**: when a call needs a scope the sign-in does not have, its error names the command with `--scope`. What
you had is asked for again with it.

## Which servers

- Over https, or on this machine (`localhost`, a loopback address).
- With no `Authorization` header in its settings and no user in its address. A server with one is used with that key,
  as before, and never asks for a sign-in, not even when the variable the header names is not set.
- `"oauth": false` in the server's settings turns the sign-in off.
- `mcpServers` is read from your own settings and from plugins you enabled and trusted, never from a project's
  settings file. Servers left out by `mcp.allowedServers` (see [trust.md](trust.md)) cannot be signed in to.

## The client

Code Arena uses the client of the settings when there is one, else it registers one with the authorization server for
each sign-in (dynamic client registration). A provider that does neither for you wants an application registered with
it: a native or public one, whose redirect address is `http://127.0.0.1/callback` on any port.

```json
"tickets": {
  "url": "https://tickets.example.com/mcp",
  "oauth": { "clientId": "my-client", "clientSecret": "${TICKETS_SECRET}", "scopes": ["tickets:read"],
             "issuer": "https://auth.example.com" }
}
```

`issuer` is the authorization server your client is registered with, and goes with `clientId`: the client and its
secret are never sent to another one the server may name. Left out, the sign-in stops and says which one the server
names. A variable (`${NAME}`) that is not set stops it too. `clientId` may be the https address of a client ID
metadata document of yours, for an authorization server that takes them (no `issuer` needed). `scopes` stands in place
of those the server asks for.

The port is a free one each time. A provider that takes a redirect address only with one fixed port cannot be used.

## Where it is kept

In the system's keyring (Secret Service through `secret-tool`, the macOS Keychain, Windows Credential Manager), under
the service `code-arena-mcp` and a digest of the server's whole address: a server whose address changes is signed in to
again. Nothing of it is written in a file, a log, the conversation or the arguments of a program. The data folder's
`mcp-sign-in` holds a mark and a lock for each server, with no secret in them.

With no keyring, `code-arena mcp login` says so and does nothing. `/mcp login NAME` in a conversation then signs in for
as long as that conversation lasts.

A token is renewed shortly before it ends, and once when the server refuses it; several calls, and several Code Arenas,
renew it one at a time. When the authorization server refuses to renew it, the server needs a sign-in again.

## What is checked

- PKCE with S256, always: an authorization server that does not say it takes it is refused.
- The `state` of what the browser brings back, and its issuer (`iss`) when it is given or was promised. The metadata of
  an issuer has to say that it is that issuer's, letter for letter.
- Every address the server's metadata names: https only, and none that is private, loopback or link-local, as written
  or as its name resolves (what [web-fetch.md](web-fetch.md) refuses). A server that is itself on this machine may name
  this machine and its network, and one on a private network may name that network. Redirects stay in the same place
  (three at most, none for what is sent), an answer is 256 KiB and 15 seconds at most.
- The page the browser comes back to listens on 127.0.0.1 only, while the sign-in lasts.

What it does not cover: behind a proxy, the proxy resolves the names, so a name that points at a private address is the
proxy's to refuse. The page to sign in at is opened by your browser, which looks the name up again itself.

When the keyring shows nothing at `mcp logout` (it is locked, for one), that is said: the entry may still be there.

The keyrings of macOS and Windows are reached as they document it, but have not been tried on real ones.
