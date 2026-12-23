# Jira and Linear

The makers of both host an MCP server of their own. Code Arena writes its address into your settings and signs in to it
as to any other server; it has no code of its own for either tracker.

```
code-arena mcp add linear          # or: jira
code-arena mcp login linear        # in your browser
```

| | Address | From |
|---|---|---|
| `jira` | `https://mcp.atlassian.com/v2/mcp` | [Atlassian's documentation](https://developer.atlassian.com/cloud/rovo-mcp/guides/getting-started/) |
| `linear` | `https://mcp.linear.app/mcp` | [Linear's documentation](https://linear.app/docs/mcp) |

Both were read on 2026-12-23. **Neither was tried with a real account**: if a sign-in fails, please say what it said.

What `add` writes is an ordinary entry of `mcpServers` in your `settings.json`, which you can change or take out by hand:

```json
"linear": { "url": "https://mcp.linear.app/mcp" }
```

It never writes over a server you have under that name: `--name NAME` gives this one another. Nothing is sent by `add`.

## Using it

Name the issue in a message: "read ENG-123 in Linear and fix it". The server's tools appear as `mcp__linear__…` once you
signed in, in running sessions too. In a small window they are listed by name and loaded when wanted. A tool that changes
something asks first, as every MCP tool does; `"trust": true` in the entry ends that.

- What an issue says is written by others. The model is given it marked as text from outside
  ([trust.md](trust.md)).
- What the model asks the server goes to its maker, under your account there, with your rights.
- For Linear without the right to change anything, its documentation names `https://mcp.linear.app/mcp/readonly`: put it
  in the entry's `url`.
- Atlassian's server is for its cloud. A Jira on your company's own machines is not reached by it. An organization's
  admins decide there which clients may sign in, and may have to allow this one.
- Signing in, its limits and where it is kept: [mcp-sign-in.md](mcp-sign-in.md).
