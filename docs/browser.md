# The browser

Code Arena has a browser of its own that the agent opens, drives, reads and measures, and that you watch and use in
the IDE's **Browser** view. It is for the web app being built here: open the dev server, click through it, read its
console and requests, take pictures, measure a load.

It is never your own Chrome. It is a Chrome (or Chromium, Edge, Brave) started by Code Arena with a profile of its
own for each folder, under the data folder (`browser/<folder>-<hash>`), signed out of everything, with no first-run
screens, sync, extensions, background networking, translation or crash reports. It runs headless unless
`browser.headless` is off, and starts when a tool first needs it. It is spoken to over the DevTools protocol
(`crates/ca-tools/src/browser/`); nothing is downloaded and no Node is needed.

The tools are offered only when such a browser is installed (and `browser.enabled` is on). They are listed for the
model, not sent whole with every request (21 tools, some 11 KB): Code Arena's note names them, and so does
`load_tools`, with which the model loads those it wants (calling one by its name loads it too); once loaded, a tool
stays loaded for the session. The session's sub-agents share the session's browser, and load its tools the same way.
The browser runs as you, outside the commands' sandbox (as MCP servers do), so a page can reach the network.

On Linux and macOS Code Arena speaks to the browser over a pair of pipes only it holds (`--remote-debugging-pipe`):
the browser listens on no port, so neither a command in the sandbox nor another program on this machine can drive
it. On macOS the pipes are made close-on-exec only just after they are made (the system has no call that does both
at once), so a program Code Arena starts from another thread in that instant (a command, a hook, a language server)
would hold them too. On Windows it listens on a port of this machine that Chrome chooses (`--remote-debugging-port=0`), which another
program running there can reach (Windows has no sandbox for the commands). A flag in `browser.args` that would open
the DevTools another way (`--remote-debugging-*`) is left out. A page downloads nothing: downloads are refused.

## The tools

Those that look are reading tools: they run in every mode (plan mode too), never ask, and never start the browser.
Those that act ask as a command does, unless a kept rule or the mode lets them run. Every call's subject is the
page's address (the one it opens, else the current page's), so a rule such as `browser_*(http://localhost:*)` lets
the browser act on your own machine without asking, and nothing else. The page and its address are put in when the
call is asked about, never taken from the model: the call runs on that page (whichever is current by then), and is
refused if that page closed or went to another address before it ran. An address's user part (`http://localhost:1@evil.example/`) is not
its host: the subject is the host the browser goes to.

"Always" on a browser call's question spares that tool's questions on that site (its scheme, host and port) only, for
the session: `browser_click` allowed on `http://localhost:5173` still asks on another port or another site. It is not
offered for a file, an address that does not read, or a call with no page.

The page tools take a `page` (its number in `browser_pages`) and act on the current page without one. A reading call
in the same answer as `browser_select_page`, after it, was given its page already: give it the `page` instead.
`back` and `forward` go only within the site the call was asked about; another site is gone to by its url, which is
asked about by that.

A file (`file://`, a path, `view-source:` of one) is opened only inside the folders the workspace allows, as
`read_file` reads them. Once a page of the browser loaded a file outside them, in any way (a link or a script took
it there, or it loaded one as a frame, a script (a file of `KEY="value"` lines is one, its values the page's
globals), a picture or a style sheet), nothing of the browser is read until it is closed: what that file held may
have gone anywhere in it (the address or title of the document the page went to, its console and requests, its
`window.name`, a page it opened, the storage file pages share). Sessions in one folder share its browser and may
allow folders of their own: each looks at every file the browser's pages loaded by its own folders (again from the
first once one is added or taken out), and only one that does not allow such a file stops reading. Every call on a page but `browser_close` is
refused, as is `browser_open`; `browser_pages` and `browser_select_page` say the pages by number only, and closing
the last page closes the browser. The refusal names no file, as a page may name one after what it read. Each request a page
makes is looked at, as are its frames before and after each call that shows it, and what a refused call made is
not kept. A page not on the web that a page not on the web opened (`window.open`, a link's new tab) is not read
while it is open, wherever it goes, since what it loaded before Code Arena saw it is not known; nor, from then until
the browser is closed, is any other page not on the web, as they share their storage. A web page's popup is read.
Whether the page that opened it is on the web is decided by its address when it opened it, as soon as the browser
tells of the new page. The browser clears the storage file pages share each time it starts (by its origin, else by
its storage key): what a page wrote there in an earlier browser is not read by the next, and when neither is taken,
no page not on the web is read in that browser. An action that opens an alert, a confirm or a prompt says so at once, and
`browser_dialog` answers it.

The page's address is said without what an address names as a secret (a sign-in's `code`, an `#access_token=`, a
reset link's `token`), as `browser_network` shows its requests; the question and a kept rule read it whole.

| tool | kind | what it does |
|---|---|---|
| `browser_open {url?, new_page?}` | acts | Opens an address (and starts the browser). Without a url, the newest local address a command printed (a dev server started with `run_shell` in the background) is opened; a local address is waited for while a command still starts it. |
| `browser_navigate {url \| action, ignore_cache?}` | acts | Goes to an address, `back`, `forward` (within the site) or `reload`, and waits for the load. |
| `browser_snapshot` | looks | The page's accessibility tree, a line a node, each with a uid (`uid=e3 button "Sign up"`). uids end when the page goes elsewhere. |
| `browser_screenshot {full_page?, uid?}` | looks | A PNG of the viewport, the whole page or one element, shown to the model and saved in `.code-arena/media` (the IDE shows it). For your own screen: `screenshot` ([mentions.md](mentions.md#a-picture-of-your-screen)). |
| `browser_click {uid \| x, y, double?, button?}` | acts | Clicks as the mouse does; says where the page went if it went elsewhere. |
| `browser_fill {uid, value}`, `browser_fill_form {elements}` | acts | Sets fields as typing would (inputs, text areas, selects, checkboxes, editable elements), with their events. |
| `browser_type {text, uid?, submit?}` | acts | Types into the focused element (or the uid's), Enter after it with `submit`. |
| `browser_press {key}` | acts | A key or a combination: `Enter`, `Shift+Tab`, `Control+A`, `F5`. On macOS the shortcuts are Meta's (`Meta+A` selects all; copy, cut, paste, undo and redo too). |
| `browser_hover {uid}` | acts | Moves the mouse over an element. |
| `browser_wait_for {text, timeout_ms?}` | looks | Waits for a text on the page (10 s unless said, 60 s at most). |
| `browser_eval {function}` | acts | Runs JavaScript (a function called and awaited, or an expression) and gives its result as JSON. |
| `browser_console {level?, all?, last?}` | looks | What the page logged and threw, and what the browser said of it, since it last loaded. |
| `browser_network {filter?, kind?, failed?, all?}`, `browser_request {n}` | looks | The page's requests, then one whole: headers both ways, what was sent, the response's body. What is named as a sign-in is hidden (its name kept): the values of Cookie, Set-Cookie, Authorization and of headers with a part named as a key, a token or auth (`X-Api-Key`, `X-Auth`); the query parameters of an address named as a password, token or key, and an OAuth `code`; whatever the password, token and key fields of a form or a JSON body sent hold; and an answer's JSON fields named as a password, token or secret (a body with nothing hidden is as it came). It is hidden by its name: a secret under a name none of these says is shown to the model. |
| `browser_emulate {viewport?, color_scheme?, user_agent?, network?, cpu?, geolocation?}` | acts | Another device or conditions: a viewport or `reset`, light or dark, a user agent, `offline` to `fast-4g`, a CPU so many times slower, a place. |
| `browser_trace {action}` | looks | Starts or stops a performance trace. Stopped, it is saved in `.code-arena/media` (DevTools' Performance panel opens it) and said short: largest and first contentful paint, layout shift, long tasks, the largest requests. It is written as the browser gives it and said from its file, never held whole; past 256 MB it is cut there. |
| `browser_dialog {accept, text?}` | acts | Answers the alert, confirm, prompt or leave-the-page dialog the page waits on. |
| `browser_pages`, `browser_select_page {page}` | looks | The pages by number, and which one the other tools act on. |
| `browser_close {page?}` | acts | Closes a page; closing the last closes the browser. |

What a call gives back is bounded like the other tools' (40,000 characters at most); the console and the requests
kept for a page are bounded too: 1,000 of each, a line, an address or a body sent kept to 16 KB (its middle cut out,
its secrets hidden before).

A picture goes to you, in the chat and in `.code-arena/media`, and to the model, unless its server refused pictures
([what tools show it](mentions.md#pictures-that-tools-make)). It reads the page through `browser_snapshot`,
`browser_eval` and the console too.

### A dev server

Start it with `run_shell` in the background (`npm run dev`), then `browser_open` with no url: the newest local
address the command printed (`http://localhost:5173/`, its colours taken out) is opened once it listens. With
`tools.sandboxNetwork` off the commands have no network, so a server they start cannot be reached from the browser:
`browser_open` says so. The same holds on Linux while `tools.sandboxHosts` lists the hosts commands may reach (see
[trust](trust.md#the-hosts-commands-may-reach)).

## The Browser view

In the panel beside the Terminal (dockable and floating as the other views are). It shows the current page as the
browser sends pictures of it, so what the agent does there shows as it happens. A click, a scroll or a key there goes
to the page; an address typed in its bar opens it (starting the browser when none runs); back, forward and reload are
in the bar. With more than one page, a row under the bar picks the one shown, which is also the one the agent's tools
act on.

It costs the window nothing when hidden: pictures are sent only while the view is drawn, each one only after the one
before it was drawn (at most about 15 a second, at most 1024 pixels a side), and decoded off the window's thread; one
that comes while another waits takes its place.

To watch the browser in a window of its own instead, turn `browser.headless` off (from the next time it starts).

## Settings

All are your own: a project's settings file cannot set them, since they choose a program that runs and its flags.

| setting | default | what it does |
|---|---|---|
| `browser.enabled` | `true` | Whether the agent has the browser tools when a browser is installed. Turned off, a running browser closes at once and the tools refuse; a session begun while it was off has the tools from the next session. |
| `browser.executable` | empty | The browser to start (a path, or a name on `PATH`). Empty: the first of Google Chrome, Chromium, Edge and Brave found. Also the browser the IDE opens its own page in, and the one diagrams are drawn with. |
| `browser.headless` | `true` | No window of its own (the Browser view shows the page). Off: a window you can watch and use. |
| `browser.args` | `[]` | More flags, after Code Arena's own (`--no-sandbox` in a container without a sandbox, say). |

A change applies from the next time the browser starts; a running one goes on as it was started (unless the browser
is turned off).

## When Code Arena ends

The browser is in a process group of its own, so its helpers end with it. It ends when Code Arena does: on a normal
exit, Ctrl+C or a closed terminal; on Linux also when Code Arena is killed or crashes (it is asked to be killed when
its parent goes, and is started by a thread that lives as long as Code Arena, since the ask is tied to the thread). On
Windows a normal exit ends it with its helpers (`taskkill /T`); one left by a Code Arena that was killed is ended at
the next start, as below (its command line read with PowerShell). The profile's `code-arena-owner` file names the Code
Arena and the Chrome running on it: a Chrome left there by a Code Arena that is gone is ended before another starts, and one another running Code Arena has is
said and left alone.
