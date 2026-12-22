# The agent's questions

When a decision is the person's (which database, which of two designs, what to leave out), the agent can ask instead
of guessing: the tool `ask_person` puts one to four questions, each with two to four options, and waits. It is not a
permission question: nothing is allowed or refused by it, and it changes nothing, so it works in plan mode too.

## Answering

You pick an option, or several where the question says so, or write your own words, or both. You can also skip: the
agent then chooses what fits best and says what it assumed.

| Where | How |
| --- | --- |
| The chat in the terminal | The questions come one after another, the options numbered. Type a number (`1,3` for several), or your own words, and Enter. An empty line leaves that question to the agent. Ctrl+C stops the turn. What you had typed for the agent is kept and comes back after the answer |
| The Code Arena window | A card in the thread. Click, or go with Tab and press with Enter or Space; the line takes your own words, and Enter in it sends once every question has an answer. Send, or Skip |
| Another face of the same session | Every face shows the question. The first answer counts, and the card goes everywhere |

The question waits as long as you need, and the time is counted as yours, not as the turn's work. Once it is over the
thread keeps one row, "Asked Which database? · SQLite", also in a session opened again later.

## When it is not asked

- In a run nobody sits at (`-p`, a schedule, a loop, the benchmarks) and for sub-agents, the tool is not offered.
- While a goal is being worked on, the agent is told at once to choose by itself. A question that waits when a
  goal is set, or a paused one is resumed, is taken back in the same way.
- In an editor connected through [`code-arena acp`](acp.md), whose protocol has no such question, the tool is not
  offered.
- With `agent.questions` off (it is on by default; read when a session starts), the tool is not offered at all.

In a small context window the tool is only listed by name, and loaded when the agent wants it.

## Limits

A question has 600 characters at most, an option's label 100, its description 300, your own words 4,000. A call that
has more questions or options than allowed is answered with what is wrong, and nobody is asked.

A window or page older than this feature does not know the question: it shows that `ask_person` runs, and Stop is all
that it can do there. Answer it on a newer face.
