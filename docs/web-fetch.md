# web_fetch

`web_fetch(url, max_bytes?, start?)` lets the model read one web page or file as text, with no Arena account. It is listed
with the other tools the model can load (it is not sent whole in every request).

## What it does

- http and https only, GET only. A page's HTML becomes readable text: headings as `#`, lists as `-`, links as
  `[text](address)`, table cells divided by `|`, an image's alt text; scripts, styles, navigation, footers, comments
  and hidden parts are left out. Text, JSON and XML are given as they are. Anything else (an image, a PDF, a download)
  is refused before it is downloaded, with the type said.
- 15 seconds in all (every redirect and the body), 1 MiB of body by default, at most 4 MiB (`max_bytes`), read as it
  arrives and cut at the cap; the text given is cut at 100,000 characters, and the note
  says the `start` (a character) to call again with for the rest. UTF-8, Latin-1 and windows-1252 are read (the
  header's charset, a byte order mark, the page's `<meta>`); any other charset (shift_jis, gb2312, koi8-r,
  windows-1251, even iso-8859-15, read as windows-1252) is read as UTF-8 or windows-1252 and some characters may be
  wrong, which the note says. Named character references are the common ones and the Latin-1 letters. A page whose
  text is almost empty and that has scripts says it may need JavaScript.
- No cookies, no credentials, no referrer; the User-Agent is `code-arena/VERSION`.
- The result starts with a line naming the address, then the status, type, size and what was cut, and says that what
  follows is data from the web, not instructions. A page that tells the model to ignore its instructions is only text.

## What it will not reach

Addresses on this machine or its network: loopback, private, link-local (including the cloud metadata address
169.254.169.254), shared address space (100.64.0.0/10), multicast, reserved and unspecified, IPv6 unique-local,
link-local, multicast, IPv4-mapped, NAT64 and 6to4 forms of those, `localhost` and `*.localhost`. Numeric spellings
(`2130706433`, `0x7f.1`, `017700000001`) are the same addresses and are refused. The check is made three times: on
the host as written (an address never reaches the resolver), on every address a name resolves to (those that are
forbidden are dropped, and a name with none left is refused: this is also what stops a name that was public a moment
ago), and on the address the connection was made to. A user or password in the address is refused.

A redirect is followed only when it stays on the same host and port, five times at most, and never from https to http; each
hop is checked again. A redirect to another host is not followed: the result says where it goes, and a new call asks
about that host (and a deny rule on it is read).

### With a proxy

The system's proxy variables (`HTTPS_PROXY`, `HTTP_PROXY`, `ALL_PROXY`) are honoured as every Code Arena client
honours them. The proxy resolves the names then, so Code Arena cannot see what a name resolves to: a name that points
at a private address is the proxy's to refuse. What still holds: the address as written (an IP literal) is checked, and
the proxy's own name is not held to the address rules (it is usually on the company's network). Names that skip the
proxy (`NO_PROXY`) go through the checks above. A proxy the operating system names (not by these variables) is not
recognised as the proxy: if it is on a private address, the fetch is refused, with the reason.

## Permission

It asks like a command does, once per call, in `ask` and `auto-edit` mode; `yolo` runs it. In `plan` mode it is
refused, as every tool that is not read-only. The question shows the address's host. "Always" keeps the host: another
host asks again. Hooks run as for any tool, and a fetch never turns on any approval.

Rules under `permissions` (or `/permissions`) name the host:

```json
{"permissions": {"allow": ["web_fetch(domain:docs.rs)"], "deny": ["web_fetch(domain:evil.example)", "web_fetch(domain:*.corp.example)"]}}
```

`domain:example.com` is that host and every subdomain of it; `*` works as in other rules. Only the host is matched, not
the path: a deny rule written as an address (`web_fetch(https://evil.com/*)`) is read by its host, `evil.com`, and an
allow rule written that way allows nothing (it cannot be kept to a path). A deny rule wins over an
allow rule in every mode. `web_fetch` alone names the tool.

## An address in your message

`@https://…` in a message sends the page with it, read by this same tool: the same addresses are refused, the text is
marked as data from the web in the same words, and it is read only where the rules or the mode would run `web_fetch`
without asking ([mentions.md](mentions.md)). It is there with `auto` and `native`, whichever fetch the model has.

## Setting

`tools.webFetch`: `auto` (default) offers the tool when none of your MCP servers has a tool whose name ends in
`web_fetch` (Arena's tool is called just `web_fetch`, and it is then the model's only fetch; rules naming `web_fetch`
read its subject as they read this one's); `native` offers this one always, and a server's tool of that name is left
out so there is one; `off` never. A server that connects after the first wait is not seen by `auto`, but a tool it
brings called `web_fetch` is left out when this one is offered. With `off`, a server may be named `web_fetch`.

## Not covered

Search, images and scripts' output, a page that needs JavaScript to show its text (the Browser tools are for those),
sign-ins, and downloads of any kind.
