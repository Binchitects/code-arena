# What stays on this machine

## The numbers about your use

The speed and usage numbers (time, tokens, tokens a second, the first token, thinking, which tools were slow, what a
session cost) are measured by the program on your machine and kept in the session store beside the chat, as optional
fields of each turn. They are shown to you in the answer's footer, in `/stats`, in `code-arena stats` and in the Metrics
view, and they are read from that store on demand.

They are not sent to Arena or to any server, and no part of the program uploads them. A model provider is told what any
request needs (the messages and the settings of the call), as before; the timings are worked out on your side from the
stream and are not part of the request. Syncing a chat to Arena, when you turn it on, sends the chat as it did, not
these numbers.

An export (`code-arena stats --json` or `--csv`) holds numbers, days, model names and a short mark of each project's
folder. It holds no prompt, no answer, no file name and no path (a model served from a file is named by its file name
only). What you do with the file is yours.

The optional usage log (`CODE_ARENA_USAGE_LOG`) is a file on your machine that you name; Code Arena writes its lines there
and sends it nowhere.
