# Chat commands and rules worth knowing

`/help` in the terminal chat lists every command. This page says more about a few of them.

## `/compact [WORDS]`

Summarizes the older part of the conversation now, so the model's window has room again. Words after it say what the
summary should keep in mind: `/compact the port numbers and why we dropped the cache`. They are added to what every
summary is asked for (the goal, the decisions, what is done and what is left), and the plan, the files read and
changed and the skills in use are kept as always. It works in the terminal, the native window and the page.

A `PreCompact` hook is given `trigger` (`manual` or `auto`) and `custom_instructions` (those words, or empty).
