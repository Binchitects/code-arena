# Speed and usage numbers

Code Arena measures each model call and keeps the numbers with the turn they belong to.

What is measured, per call: the wait for the first token, the generation time (from the first token to the end of the
answer, not the wall time), the tokens written in it, and the time and tokens spent thinking where the provider streams
or reports its reasoning. Tokens a second is the tokens written divided by the generation time; where there is no first
token, no time or no tokens, there is no speed, and nothing is shown in its place.

Where they are kept: in the stored usage of the turn (the same place as its time and tokens), as optional fields
`first_ms`, `gen_ms`, `gen_tokens`, `tok_s`, `think_ms`, `think_tokens` and `retries`. Sessions from before have none of
them and read as they always did.

Where they are shown: under each answer (`qwen · 12 s · 41 tok/s · first token 0.8 s · thinking 3.2 s (1.1K) · 8.6K in ·
1.2K out`), in `/stats` in the chat for the session, and in `code-arena stats [--project DIR] [--since 7d] [--json |
--csv]` for the sessions kept on this machine.

Privacy: the numbers stay on this machine, in the session store. Nothing here is sent to Arena or any server. An export
(`--json`, `--csv`) holds numbers, days, model names and a short mark of each project's folder; it holds no prompt, no
message and no path.

Not yet: a live line while a turn runs, and a metrics view in the IDE and the editor extension.
