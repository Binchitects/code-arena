# What stays on this machine

## The numbers about your use

The speed and usage numbers (time, tokens, tokens a second, the first token, thinking, which tools were slow, what a
session cost) are measured by the program on your machine and kept in the session store beside the chat, as optional
fields of each turn. They are shown to you in the answer's footer, in `/stats`, in `code-arena stats` and in the Metrics
view, and the Metrics view reads them from that store when it is shown.

The program sends them to no server: they are not uploaded to Arena or to anyone, and a model provider is told only
what a request needs (the messages and the settings of the call); the timings are worked out on your side from the
stream and are not part of it. Syncing a chat to Arena, when you turn it on, sends the chat as it did, not these numbers.

One thing to know: when you use the program through a page on another machine, the numbers travel to that page as the
rest of the chat does. That is Code Studio (the page Arena hosts, connected with `code-arena ide --connect`, over
Arena's relay) and a window on an SSH host (over that connection). Without those, the window, the page and the editor
extension are all on this machine.

An export (`code-arena stats --json` or `--csv`) holds numbers, days, model names and a short mark of each project's
folder. It holds no prompt, no answer, no file name and no path (a model served from a file is named by its file name
only). What you do with the file is yours.

The optional usage log (`CODE_ARENA_USAGE_LOG`) is a file on your machine that you name; Code Arena writes its lines there
and sends it nowhere.
