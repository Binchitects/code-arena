# The PET's quick chat

The PET's window has a box at its foot. Write a short question and press Return: the answer comes there, a few sentences as
they are written, and the chat of your session is left as it is. It is answered while the agent works, too.

It can only talk. It has no tools: it reads no file by itself, runs nothing, changes nothing. What acts is a button that you
press.

The first time you write in it, the chat has nothing. A talk goes on for twelve hours, also over a restart; New begins
another. It is kept on this machine among the sessions, apart from your projects' own, and is not sent to Arena's chats.

## Answered at once, with no model

A whole line that says one of these is answered by the program itself, in English or Persian. No server is asked.

| You write | You get |
|---|---|
| `what is running`, `status`, `چی در حال اجراست` | The agent's answer in the chat, the jobs, and the sessions of your other windows that work |
| `what waits`, `what needs me`, `چی منتظر منه` | What waits for your answer |
| `stop`, `stop npm run dev`, `npm run dev را متوقف کن` | The one thing it names, or the only one there is, is stopped. Where several are meant, or it changes files, or it is a schedule's run, or the agent's answer in the chat, they are listed, each with its Stop |
| `remind me in 20 minutes to look at the build`, `remind me tomorrow at 9 to send it`, `ساعت ۱۵:۳۰ یادم بنداز زنگ بزنم` | The time as it was understood, and Keep |
| `reminders`, `یادآوری‌ها` | Those that wait, each with Remove |

Anything else is a question for the model. So is "remind me how a rebase works", which asks to be told something now, and a
line about stopping that ends with a question mark.

## Making it a task

Make it a task, under an answer or beside your own words in the box, gives **your** words to the agent as a background task;
the model's answer never goes with them. You see the words, may tick May change files, and press Start with the pointer. The
keyboard cannot start work here: Return only asks.

Go on in the IDE puts the question and the answer into the chat's box, not sent. Tell the agent sends the words in the box to
the answer that is being written in the chat. Escape twice within a second stops the quick answer, or, when there is none, the
agent's.

## Files

Drop files on the PET, or press the paper clip, and ask. A file is read when you ask, not when it is dropped. Up to five go with
a question: text files, the first 24 KB of each, and pictures where the model can see them. Where it cannot, you are told, and
nothing is sent. A file whose name says that it may hold secrets (`.env`, a key) is never sent.

The PET of a window that works on another computer takes no files: the chat's box does. On Wayland nothing can be dropped on the
window, so the paper clip is the way there.

## With the IDE closed

The PET that [stays when the IDE closes](pet.md) has the same chat. It works in a session of the PET's own, which starts with
your question and ends half a minute after there is nothing more to do, so the first answer comes a little later. Go on in
the IDE, Tell the agent, and Save on a block of code are in the IDE's own PET alone. Copy is in both.

## What waits for you

Questions stand at the top: a call to allow, the agent's own questions, a virtual machine's sign-in, a fix to be pushed, a
job's question. Open shows each in the window. Allow once and Deny are there as well when all of these hold:

- the PET is the IDE's own window (`pet.background` off). The PET that stays has Open alone, and a question of its own task is
  answered in a window of its own;
- all of what would run is shown on the card, with nothing cut (a long call is scrolled through to its buttons);
- the desktop is not X11. There, and under XWayland, any program can press a button in another's window;
- you press with the pointer, and the questions have stood still for a little more than half a second.

There is never an "always" on the PET.

## Reminders

A reminder is told once, by the PET that stays or by a window that is open, whichever comes to it first: no IDE has to be
open. It is a notice on the desktop, and stands on that PET, or in that window's own, over the talk until you press Done. With nothing of Code Arena's
there (the PET off, quit, or hidden on a desktop with no tray) it is told at the next start, and says that it is late. After the
machine slept it may come up to a minute late. With no PET that stays, a window
learns of a reminder that another window kept when you go to its PET's box or when an answer of its agent ends: kept in one
window that you then close, it is told late by a second window that you did not touch meanwhile. They are
in `reminders.json` in the data folder; at most 100, of 300 characters each. No model makes one, and nothing is kept before you
press Keep.

## What is sent

Your question, the talk so far (6 KB at most, the older half goes first), the time, and a line that says what is at work in this
window and what waits, by its titles. It goes to the session's model, or to the one the `quick` kind of `agent.routes` names:

```json
"agent.routes": { "quick": { "model": "a-small-fast-model" } }
```

Thinking is off where the model can do without, unless the route says otherwise. Your `UserPromptSubmit` hooks see the words
first and may block them, and with `tools.hideSecrets` on, secrets are hidden. When you go to the box, the connection to the
model's server is made ready, at most once a minute; nothing is asked of a model by it.

A server that answers one request at a time makes a quick question wait for the agent's answer when both use the same model: the
PET says so. A `quick` route to another model, or another server, is what helps there.

A server that has not used the model for a while loads it first, which can take a minute or two. After five seconds with no
word the PET says that too; Stop is there all the while.

## Limits

- How quick it is depends on the server and the model. Tried on 2026-12-25 through Arena's gateway with a 35B model
  (22 short questions one after another, half of them Persian, nothing else running): half of the first words came within
  0.5 s, the first of a new talk after about 0.9 s, the very first of all after 2.7 s; half of the answers were whole within 4.5 s, the
  longest took 14 s. Not measured: while the agent works, with files, other models.
- A server that fails is asked again twice, some seconds apart, and then the PET says so: your words are back in the box.
- It asks the model for a few short sentences without headings. Not every answer keeps to that.
- It is as good as the model that answers. Of your work it knows that line of titles, and no more.
- In the browser's page there is no quick chat.
- Dates (`remind me on 3 January`) and repeats are not understood; `/loop` and the schedules do what repeats.
