# The phone's protocol

How the Android app and Code Arena on a computer speak, and how the parts of the app speak among themselves. This is
what both sides are built against. The lists at the end are written from the code (`crates/ca-phone/src/wire/names.rs`)
by a test, and each message has examples in `crates/ca-cli/tests/fixtures/phone/NAME.jsonl`, one a line, with the way it
goes: `{"way": "phone>computer", "m": {...}}`. The program's, the engine's and the page's tests read them.

**Where this stands.** With `phone.enabled` on, the computer serves everything below, and `can` holds all of its words. A
computer with an older Code Arena may serve less: what it does not serve is not in `can` and is answered `phone_refused`
with `not_there_yet`. With `phone.enabled` off, which is the default, nothing listens.

## Words

- **The computer**: the program's phone process there (`code-arena phone serve`). It runs only while `phone.enabled` is on.
- **The driver**: what runs a session: a window, the browser's page or an editor's extension that lends it, or a driver
  the phone process started for a session nobody has open.
- **The app** has three parts. **The engine** (`crates/ca-phone`, Rust) holds the line, the keys' use, Arena and the kept
  copy. **The page** (`web/src/phone/`) draws the screens. **The shell** (`android/`, Java) has what Android gives to its
  own classes alone: the Allow sheet with the fingerprint, the keystore, the camera, notices.

## The line

- TLS 1.3 and nothing older, no early data. The computer shows a certificate it made itself. The app checks two things:
  that the SHA-256 of the public key in it (its SPKI in DER) is the one from the pairing code, and, by the handshake,
  that the other end holds that key. No CA, no name and no date is asked. The computer asks for no certificate.
- Then lines: one JSON object a line, UTF-8, ended by `\n`. No line is empty. `type` names the message.
- A field that is null counts as not there. A field the reader does not know is passed over. A known field of another
  kind, or longer than its size, refuses the whole message (`phone_refused`, `why: wrong`); what the computer tells is
  cut to its size before it is sent, a cut text ends in `…`.
- Any message may carry `n`, a number of the sender's own; the answer holds the same.
- Bytes are base64 with `=`. Times are milliseconds since 1970 by the computer's clock, on the page's side by the phone's.

| Limit | |
|---|---|
| A line before the phone is known | 4 KB |
| A line from a known phone | 512 KB |
| A line of the app's own page, or of its shell, to its engine | 508 KB: one of the page's always fits the line to the computer once the engine put its own number and the session's name in. A longer one is not read, and the page is told so |
| A line from the computer | 1 MB |
| A message of the person's | 64 KB; a longer one of the app's own page is not sent, and the page is told so |
| A question's string | 256 KB; a longer one is sent cut, with `cut`, and can only be denied on the phone (so can [one the computer alone allows](#the-question)) |
| A page of a thread | 10 turns and 768 KB: fewer turns when they are longer; one turn alone that is longer has its longest texts cut |
| One answer of `phone_change` | 256 KB, the rest with `next` |
| Rows of a list, hits of a search | 100 |
| From the connection to the phone's first line, and from the random bytes to its proof | 5 s each |
| Lines not signed in yet | 8 at once, 2 from one address |
| `alive` | after 5 s in which nothing else was said; 15 s with nothing is a lost line |
| A pairing code, and the wait for Allow | 2 minutes |
| The answer to `phone_follow` and to `phone_new` | within 90 s of the start of a driver for it (`BEGINS`, which both sides read), with `error` when it did not begin by then. The phone waits 30 s longer, as another driver may have to end first; for any other answer it waits 30 s |
| Dialling again | after 1, 2, 4, 8, 16, 30, 30 ... s; at once when the app comes to the front or the network changes |

A line longer than its limit ends the line. So does, before the phone is known, any message that is not the one expected.

## Signing in

```
phone                                   computer
phone_hello{low, high, app}      ->
                                 <-     phone_challenge{phone, nonce}
phone_proof{id, sign}            ->                                      a paired phone
phone_pair{secret, name, ...}    ->                                      or a new one
                                 <-     phone_waits{why, ends}           only when the person is asked
                                 <-     phone_welcome{...}
```

- `phone_challenge.phone` is the highest number both know. When there is none, the answer is `phone_refused` with
  `app_old` (the app is to be updated) or `program_old` (the computer is), and the line ends.
- `nonce` is new for every line. It is also the line's number in each yes signed on it.
- An unknown id and a wrong signature get the same answer, `not_paired`, and so does a phone that was removed.
- **A phone that was removed while it was away** hears it so. `not_paired` as the answer to its `phone_proof`, on a
  line whose certificate was checked and is the paired computer's, is that computer's own word: the engine wipes what
  it kept of that computer, its pairing with it, as after `phone_bye` with `removed`. A lost phone is mostly not
  connected when it is removed. It wipes nothing after any other refusal (`denied`, `bad_proof` and the rest), with a
  wrong certificate, when a line breaks, or for anything said before the certificate was checked. Safety goes before
  ease here: a computer that lost its list of phones, and a phone whose key "who" was made anew, end the same way, and
  are paired anew. And the other way round, a computer that made itself a new key shows another certificate: a phone
  that was away then hears no word it can believe, and wipes nothing by itself.
- A phone not seen for 30 days gets `phone_waits{why: "long_away"}` while the person is asked on the computer.
- The phone's id is the first 16 bytes of the SHA-256 of its key "who", in hex digits. Both sides work it out.
- After `phone_welcome` the line is signed in, whether a proof or a pairing brought it there, and its `nonce` stays the
  line's number.
- **While the person is asked** (from `phone_waits` to the welcome or the refusal) each side says `alive` as on a line
  that is signed in, and 15 s with nothing is a lost line there too. The computer takes nothing else from the phone
  then: any other message ends the line. Such a line still counts among those not signed in. The computer waits 2
  minutes; with no answer it refuses, with `code_old` a phone that pairs and with `denied` one that was long away.
- A phone may have two lines for a moment, while the older one is not yet known to be lost. Each has its own `nonce`;
  what was asked on one (a question's string) is answered on that one alone.
- When a line ends, the computer forgets what it asked on it, and that phone follows no session any more. Nothing of
  the session changes: a turn goes on, a question stays open for every face.

### Pairing

1. The computer shows a code. Its text is `CODEARENA1:` and base64 (the kind for addresses, without `=`) of:

   | bytes | what |
   |---|---|
   | 1 | 1: a phone is paired; 2: the computer's present addresses, for a phone that is paired already |
   | 32 | the SHA-256 of the computer's public key |
   | 16 | the secret; zeros with kind 2 |
   | 2 | the port, the higher byte first |
   | 1 | how many addresses follow, 1 to 8 |
   | each 5 or 17 | `4` and an IPv4 address's 4 bytes, or `6` and an IPv6 address's 16 |
   | 1 | the length of the computer's name in bytes, 0 to 64 |
   | that many | the name, UTF-8 |
   | 4 | the first 4 bytes of the SHA-256 of all before them |

2. The shell asks the person whether to pair (`show_sheet`, kind `pair`), the engine dials, compares the key, and says
   `phone_pair` with the secret, the phone's name, both its public keys and a proof signed with "who".
3. Both sides show six digits, made from the phone's two keys, the secret and the computer's key. The phone shows
   its own from the moment it dials (`show_pairing`, `dialling`): it needs nothing of the computer's answer for them.
   So when somebody else read the code and dialled first, the computer shows other digits than the person's phone.
   The person compares them and presses Allow **on the computer**, with the rights. That button is not the one Enter
   presses.
4. `phone_welcome`, or `phone_refused` with `denied`, `code_old` (no such secret, used, or older than 2 minutes),
   `two_phones` (a second `phone_pair` with the same secret while one waits drops both and ends the code) or
   `bad_proof` (a key that is no P-256 key, or a `proof` that is not the key "who"'s over the text "pair": the person
   is not asked, and the code is not used up by it).

A code is worth nothing any more once a phone that came with it is gone, whichever way: after a yes, after a no, with the
six digits closed on the phone (`shell_pairing_end`), and when its line broke while the person was asked. The computer
cannot tell the last two apart, and a secret that was given up must not stand. The question goes away with it, and the
person makes a new code.

Nothing is kept on either side before the Allow. A code of kind 2 pairs nobody: a paired phone that reads it takes the
addresses and dials.

### Signed bytes

A public key is SPKI in DER, P-256, its point uncompressed: 91 bytes. A signature is ECDSA P-256 with SHA-256, in DER.
The phone has two keys, both made in and never leaving its keystore: **who** signs in by itself; **yes** signs once after
each fingerprint or screen lock.

A text is one line of ASCII with its line end, then each part with its length before it, four bytes, the highest first:

| Text | Its first line | Its parts |
|---|---|---|
| who | `code-arena phone 1 who` | the computer's key's SHA-256 (32 bytes); `nonce` (32 bytes); the phone's id (its 32 hex digits as text) |
| pair | `code-arena phone 1 pair` | the computer's key's SHA-256; `nonce`; the secret (16 bytes); the phone's name; the key "who" (SPKI); the key "yes" (SPKI) |
| yes | `code-arena phone 1 yes` | the computer's key's SHA-256; `nonce`; the session; the question's id; `yes`; the SHA-256 (32 bytes) of the question's string |
| digits | `code-arena phone 1 digits` | the computer's key's SHA-256; the secret; the key "who"; the key "yes" |

"who" and "pair" are signed with "who", "yes" with "yes". The digits are not signed: they are the first 8 bytes of that
text's SHA-256, the highest first, modulo 1 000 000, written with six digits (`493 201`). `signed.json` beside the examples holds each
of them whole, with keys for tests.

## Rights and abilities

Three rights, given on the computer; each holds those before it, and a list of them counts as its highest: **look**
(read and follow), **answer** (also allow once, deny, choose, stop), **work** (also write, queue, begin, run). The lists
below say the least right for each message, for what is told too: the queue goes to a phone with `work` only, and `state`
holds no `queued` and no `queue` for another.

`phone_welcome.can` lists what this computer serves. The app draws nothing for a word that is not there: `find`
(`phone_find`), `follow` (`phone_follow` and what a session tells), `send` (`phone_send`, `phone_stop`), `queue` (`when:
"after"` and the `queue_...`), `answer` (`phone_question`, `phone_ask`, `phone_answer`, `question_answer`), `changes` (`phone_changes`,
`phone_change`), `tasks` (jobs, agents, goals, loops), `new` (`phone_folders`, `phone_new`), `flows` (`phone_flows` and its
words, `phone_log`), `arena` (`phone_arena`). The list and a session's thread are always served. A computer without
`queue` takes `when: "now"` alone.

What a phone can say is the list below and nothing else. In it is no "always", no mode, no trust, no setting, no sign-in,
no key, no terminal and no file written. Words that begin with `/` or `!`, after spaces are taken off, are refused
(`words`), in a changed message of the queue too, and a session in the mode `yolo` is not written in (`read_only`). The
list is applied in the phone process and once more in the session's driver.

### Why something was not done

`phone_refused` carries `of`, `session`, `id`, `key` and `n` as the message it is about had them. About a
`phone_answer` it always has `session` and `n`: the app gives each of its answers an `n`, and finds the sheet by it.
Its `why`:

| why | said when | then |
|---|---|---|
| `app_old`, `program_old` | `phone_hello`: no number of the protocol that both know | the line ends |
| `not_paired` | `phone_proof`: an id nobody knows, a signature that is not that phone's, a phone that was removed | the line ends; the app wipes what it kept of that computer (Signing in) |
| `bad_proof`, `code_old`, `two_phones`, `denied` | `phone_pair` (Pairing); `denied` also for a phone long away | the line ends |
| `full` | a line that is one too many of those not signed in | the line ends |
| `off` | phones were switched off on the computer while this one signed in | the line ends |
| `unknown` | a message this number of the protocol does not have | nothing else |
| `wrong` | a field is missing, of another kind or too long; a message of signing in on a line that is in; for `phone_answer`: `sign` is missing with a yes, or is not the key "yes"'s over this line's text for that question | nothing else |
| `rights` | the phone's right is less than the message needs | nothing else |
| `not_followed` | a session's message for a session this line does not follow; `phone_leave` when it follows none | nothing else |
| `gone` | what it names is no more: the question is not asked any more, the session, the job, the run | nothing else |
| `changed` | `phone_answer`: another question is open under that id by now | the app asks for the question again |
| `too_long` | `phone_answer` with a yes to a question that was sent cut | it is allowed on the computer |
| `read_only` | words for a session that is not written in from a phone: its mode is `yolo`, or it is open where it can only be read | nothing else |
| `words` | words that are empty, or begin with `/` or `!` | nothing else |
| `not_there_yet` | the protocol has the message and this computer does not serve it: its word is not in `can` | nothing else |
| `failed` | it could not be done for a reason of the computer's own; `text` says it. So is a yes to a question with `computer_only` refused | nothing else |

`refused{of, key, reason}` and `deferred` are another thing: the session's own words for a `send`, as every face gets
them (its queue is full; it takes the words when the turn ends). So what was sent with `phone_send` ends in one of
`took`, `user`, `queued`, `deferred`, `refused` with its `key`, or in a `phone_refused`.

When lines for a phone pile up, the computer leaves out what a followed session says and tells `behind` in their
place; the app asks for `state`. What is not a session's own (the list's changes, an answer with an `n`) is never left
out: a line too slow even for that is ended with `phone_bye`, `full`.

## A session followed

One at a time. `phone_follow` is answered by a `phone_follow` with its `n`. After it comes `state` with the last page
of the thread; while a turn runs, what it has said so
far comes next, as if it were new; then what happens. Every message of it, in both ways, carries `session`: what still
comes of the one before is told apart by that. A message about a session that is not followed is refused with
`not_followed`, except `phone_thread`, `phone_question`, `agent_task` for a session a program has open, and the `phone_answer` to a question the computer has given on this
line.

- **Overtaken.** A `phone_follow` whose answer is still to come when another one or a `phone_leave` is said is
  answered all the same, before that newer one: `phone_follow{n, session, write: false, error}`. The app gives each an
  `n`, also where the engine follows again by itself after a new line, and an answer to an older `n` changes nothing
  about what is followed now, though it may name the same session. One that came without an `n` is not answered then:
  nobody could tell it from the answer that counts.
- **Left.** `phone_leave` is answered `phone_leave{session, n}` with the session it left, or `phone_refused` with
  `not_followed`. A `phone_leave` with no `n` that comes from the computer is no answer: the session was closed, or is
  open where it cannot be followed, and `why` says which.

The driver's own messages mean what they mean to every face ([editor-protocol.md](editor-protocol.md)); the lists name the
fields a phone gets. Two are made another way: a call that asks goes as `phone_ask` instead of `ask`, and its number is a
text that says whose it is:

| id | whose |
|---|---|
| `turn:N` | the running turn's |
| `job:JOB:N` | a background task's or a loop's run's; `JOB` is the job's id, which may hold `:` itself |
| `run:NAME:RUN:N` | of a schedule's run that ended waiting. The phone process answers it, not a driver |

A question goes by that text wherever a phone is told of it: in `answered`, in a row's `ask`, in `jobs.items[].ask`
and in `lend_session.ask`. (`tool_waiting.id` is the call's own id, not the question's.)

`phone_send.key` is the phone's own name for the words. They are the session's once `took{key}` or `user{key}` came;
until then they stay in the box. Sent again with the same key they are taken once. With the computer out of reach
nothing is kept to be sent later by itself.

The queue's messages and their names (`queue`, `queue_move`, `queue_now`, `queue_hold`, `queue_continue`, `when`, `after`) are
those of the program's own queue. In a row of it `phone` is the name of the phone whose words these are; a row without
it is the computer's own person's. `held` says why nothing of it begins, and `says` the same in words: `yolo` is a
queue whose next words are a phone's while the session is in that mode, in which nothing of a phone's begins. They go
on when another mode is chosen, or the person at the computer takes them over by changing them.

### The question

`phone_ask.body` is one string: a JSON object the computer writes once and nobody changes on the way. The app's sheet is
drawn from it and from nothing else, and its SHA-256 is in the bytes that are signed. Its fields:

<!-- question: written by a test -->

- **v** number (1)
- **id** text 128
- **session** text 128
- **computer** text 64 (its name)
- **folder** text 4 KB
- **chat**? text 512 (the session's title)
- **from** `turn` `job` `run`
- **task**? text 512 (the background task's, loop's or schedule's title)
- **tool** text 512
- **subject**? text 256 KB
- **title**? text 4 KB (the question in words, as the window has it)
- **arguments** JSON 256 KB (the call's, whole)
- **change**? JSON 256 KB (of an edit, what it would change: `{lines: [text]}`)
- **risk**? JSON 16 KB (the warning the window shows: `{destructive, outside, network, words}`)
- **timeless**? yes/no
- **background**? yes/no
- **asked** number
- **computer_only**? yes/no (a picture of the computer's screen: it is allowed on the computer alone)
- **cut**? yes/no (not whole)
<!-- /question -->

Two of them are JSON in that list, and each has one shape, the one the session's driver writes:

- `risk` is `{"destructive", "outside", "network", "words"}`: how likely the command destroys something, reaches
  outside the workspace and uses the network, each from 0 to 1, and the sentence the window shows, which the sheet
  shows as its warning as it is. All four are there, or there is no `risk`.
- `change` is `{"lines": [text, ...]}`: the edit a line each, as the window shows it, those taken away begin with `-`
  and those that come with `+`; the others say where it is (`line 12`) and how much was left out.

**One the computer alone allows.** The string of a call that takes a picture of the computer's screen (`screenshot`) holds
`computer_only`: a turn's, a job's and a run's alike. The app shows that it waits on the computer and has no Allow for it;
Deny is there. A yes to it is refused with `failed`, by the phone process and once more by the driver, however well it is
signed, and the question stays open. The message around the string holds `cut` as well, though the string is whole: an app
that does not know `computer_only` (2.13) has no Allow by that. One that knows it goes by the string, and says that a
question is too long only where the string itself holds `cut`.

A yes goes so:

1. The person presses Allow on the shell's open sheet. The engine has the bytes signed for that sheet (`sign`, below).
2. `phone_answer{n, session, id, answer: "yes", sign}`.
3. The phone process, which alone has the phone's key, checks the signature over the string it sent on this line, and
   says to the driver, in the place of that message:

<!-- checked: written by a test -->

- **id** text 128
- **yes** yes/no
- **of** text 64 (the SHA-256 of the question's string, in hex digits)
- **by** text 64 (the phone's name)
<!-- /checked -->

4. The driver compares `of` with the question that is open now under that id, and lets the call run once.
5. `answered{n, session, id, answer: "yes", by}`: only now the app says "Taken".

**Whose answer it was** is told by `n` alone. `answered` goes to every line that follows the session or was given the
question; on the one line whose `phone_answer` settled it, it holds that answer's `n`, and on no other any. The app
says "Taken" for an `n` it gave itself on that line, and never for `by`: two phones may have one name. An `answered`
without it, whatever its `by` says, was somebody else's.

A no goes the same way without a signature: `yes` is false, and `of` is the SHA-256 of the string the process sent on
that line. A question of a schedule's run (`run:…`) has no driver: the phone process makes its string and takes its
answer itself.

When the line breaks after `phone_answer` was said and before `answered` came, the app does not know which it was. It
says "Not sent. Try again" and learns the rest after it has signed in and followed again: the question comes anew
(`phone_ask`, and a new yes is signed with the new line's `nonce`), or it does not, and then it is settled.

`phone_refused` names what went wrong: `wrong` (the signature is not that), `changed` (another question by now), `gone` (it is
not asked any more), `rights`, `too_long` (it was cut). A no needs no signature, and neither does Stop.

## One list out of two

The computer has sessions, Arena has chats, and a session may be kept in step with a chat. The app joins them, in the
engine (`crates/ca-phone/src/list.rs`), by the chat's id (`phone_list.rows[].chat`):

- **A chat that is on both sides is one row, and the computer's while the computer is reachable.** With the computer away
  the row stays, under the same name, and goes through Arena when Arena answers; else it is the kept copy.
- A row's name (`row`) is `s:SESSION` for a session of the computer, `c:CHAT` for a chat in Arena alone, `j:ID` for other work. When a chat gets
  a session on the computer later, its row comes as `s:...` with `was: "c:..."`, and the old name is among `gone`: drafts
  and an open screen follow it.
- Title, state and time are the computer's while it is reachable; a chat Arena knows a newer message of (`upto` is not its
  last) shows the later time.
- Order: what waits for the person, what works, what failed and was not looked at; then all others by `updated`, newest
  first.
- Several computers: the rows of one at a time, chosen by the person (`page_computer`). Arena's chats join with that
  one's sessions.
- **Which way a message goes** is not asked: a session goes through the computer when it answers, else through Arena when the
  session has a chat there; a chat with no session always goes through Arena. The row's `way` says which. What was sent one way is not sent
  again the other way by itself.

## Inside the app

The engine is one Rust library. Java calls five functions of the class `codearena.shell.Engine`, and it calls four of
the object given at the start. Text goes as bytes of UTF-8, lines of JSON as above. A call from Java only puts what it brings into a queue and comes back.

| Java calls | |
|---|---|
| `start(byte[] setup, Calls shell)` | `setup`: `{"folder", "certs": [folders], "name", "app", "android"}`: the folder all files go under, the folders of the system's certificates in the order they are tried, the phone's name, the app's and Android's versions |
| `page(byte[] line)` | one line of the page's |
| `shell(byte[] line, byte[] secret)` | one line of the shell's; `secret`: a password, a code, a key, or the file with a certificate, null for none. Java overwrites it after |
| `give(long ask, byte[] bytes, String why)` | the answer to `sign` or `wrap`; no bytes: a no, and why: `person`, `gone` (the key is not there any more), `fault` |
| `stop()` | the engine ends; `start` may follow |

| The engine calls, all on its thread `phone-calls` | |
|---|---|
| `toPage(byte[] lines)` | one line or more, each with its `\n`; while an answer comes at most every 30 ms |
| `toShell(byte[] line)` | one line for the shell |
| `sign(long ask, String key, long sheet, byte[] text)` | `key` is `who` or `yes`; `sheet` 0 with `who` |
| `wrap(long ask, boolean open, byte[] bytes)` | bytes closed, or opened, by the keystore's own key |

- `sign` with `who` and `wrap` are answered within 10 s, `sign` with `yes` within 2 minutes; later, or with a number that
  is not asked, the answer is dropped.
- **A question's sheet** comes twice: with `allow` false first, which is drawn at once, and a moment later under the
  same number with `allow` true, so that a touch meant for what was there before allows nothing. Under one number
  `title`, `rows` and `warning` never change, only `allow`, `state` and `text` do: what the person has read is what
  they allow. Another question, or the same one with other words, is a sheet with a new number, and that starts with
  `allow` false again.
- **The page cannot say yes.** Its lines come in at `page`, whose list has no word for an answer, for pairing, for a password or for
  forgetting. `page_open` opens a screen of the shell's, where the person presses. A line that is not on the list is dropped and noted.
- **The shell holds a check of its own.** It asks for the fingerprint for the key `yes` only when the person pressed Allow on its open sheet N
  since the last such signature and `sign` names N; else it gives a no.
- **The keys.** The shell makes both keys in the keystore and says their public halves with `shell_keys`, as its first
  line after every `start`; the engine keeps them in memory alone. Its parts hold none when they began anew by
  themselves: after each `show_fault` without `down`, and after `shell_again`, the shell says `shell_keys` once more,
  and `shell_front` after it. They are this phone's, the same for every computer it is
  paired with. When `give` says `gone` for one, the shell makes it anew and says `shell_keys` again; a computer paired
  with the old one then refuses the phone: with `wrong` for a yes, or, when it was "who", with `not_paired`, after
  which what was kept of that computer is wiped (Signing in). It is paired anew.
- **Begun anew.** After `shell_again` the engine says `app_state` to the page by itself, once its parts have begun
  anew. The page need not guess: for one that was told the engine had stopped, that is the sign to say `page_ready`
  and to ask for what it shows.
- **A sign-in given up.** `shell_signin_end` says that the person left the screen of a sign-in to Arena. The engine
  keeps nothing of it, revokes there a key Arena made for it meanwhile, and says no `show_signin` and no `show_ca` of
  it any more. A sign-in that has gone through already stays.
- **An Arena in somebody's own network.** Beside its address stand an IP address and a certificate. The person's own
  go before what the paired computer says of the same Arena (`phone_arena`), and both before what the phone knows by
  itself; also that they emptied the address, or took the certificate away, is kept, so that the computer's does not
  come back by itself. `from` names the computer something is from, `offer` one whose certificate is not used.
- **A certificate.** Its bytes go beside the line, as they may hold a private key by mistake, and are overwritten. The
  engine alone decides: which one in the file it is, whether it is good today, and for which of Arena's two names. It
  counts for nothing before `shell_cert_use` said yes and `shell_signin` or `shell_connection` named its `sha256`, and
  is written down only once these went through. `shell_signin_end` drops what was read and not used. A CA is a root for
  this Arena's clients alone. A server's own certificate is no root: what answers has to be the same bytes, and its
  names, its dates and the handshake's signature are checked as always. The page is told nothing of either.
- **Forgetting.** `shell_forget` asks, `show_forgotten` with the same `what` says that it is done. Until then the
  shell shows that it is under way and deletes nothing itself: Arena's key is opened with a key of the keystore to be
  revoked there. After `show_forgotten` with `everything` it deletes its keys in the keystore, makes new ones and says
  `shell_keys`.
- **The line at the top** (`app_state.top`) is made in the engine alone, and the page draws it as it is. It says
  Arena's trouble as well as the computer's:

  | what is wrong | `top` |
  |---|---|
  | the computer is away, Arena answers | "SHOP-PC is away since 14:02. Chats go through Arena." |
  | the computer is away, Arena has not answered yet | "SHOP-PC is away since 14:02." |
  | both are away | "SHOP-PC is away since 14:02. Arena does not answer either." |
  | the computer is away, Arena refuses the key | "SHOP-PC is away since 14:02. Arena does not take this phone's key any more. Sign in again." |
  | Arena alone is away | "Arena is away since 14:02." |
  | Arena alone refuses the key | "Arena does not take this phone's key any more. Sign in again." |

  `arena.unheard` means "not known yet": the phone is signed in, and since the engine began Arena has neither answered
  nor been found away. It goes with the first answer, or with `away`. While it is there, nothing says that something
  goes through Arena.
- **The six digits closed.** `shell_pairing_end` ends the pairing under way: the engine closes that line and keeps
  nothing. A `show_pairing` that was on its way to the shell when it said so is passed over there, until the next code
  is read (`shell_code`): what the engine says of that one is shown, also where no sheet comes before it (a text that is
  no code, the present addresses of a paired computer).
- **Back** goes through the shell's own screens first, then through the page's own history, then puts the app behind.
  The page adds an entry for each screen it opens, with an address behind `#` or with `pushState` on its one address
  (`phone.html`), and draws the screen before when it is gone back to; the shell tells it nothing of a Back.
- `show_settings` is said before each `show_screen` with `settings` or `about`, and again whenever something in it
  changes.
- `app_draft` is said for a row when the page first asks for it after `page_ready` (`phone_thread` or `phone_follow`),
  before the answer, if words are kept for it. The box of New is the row `new`.
- `n` works on the bridge too. What the page asks of a row that goes through Arena is answered with the computer's
  messages: an answer that streams is `turn_start`, `text`, `turn_end`; its queue is `queue`.

## On the computer

`code-arena phone` and the window's dialog speak to the phone process on 127.0.0.1, with the key in `phone.instance` (a file
only the person can read), one JSON object a line. The first line of a connection is
`{"key", "verb": "words"}`, answered `{"ok": true, "version"}`; then the messages below, both ways, until one side ends it. No phone's line and no page can
say them. A program that lends its session says `lend_hello` instead, whose number is its own (1).

Two words are said on a connection of their own, one line and one answer: `{"key", "verb": "ping"}` makes the process
look at the settings and at the computer's addresses at once and answers `{"ok", "version", "pid", "addresses", "port",
"text", "phones", "here"}` (`text`: what is wrong with the addresses, `phones`: how many are paired, `here`: how many
lines are up), or `{"ok", "version", "over": true}` when it ends instead; `{"key", "verb": "stop"}` ends it, answered
`{"ok", "version"}`.

A lender tells the process the state of its session always (`lend_session`), and its messages only between `lend_follow` and `lend_leave`.
Two of a phone's messages reach it whether its session is followed or not: `phone_question`, which the process passes on
and the lender answers with the `phone_ask` for that one line (`to`), and the `phone_answer` to it.
**A second phone.** What a lender says without `to` is for every line that follows its session. The process holds it
back from a line until that line has had its own `state`, the one with `to`: before it, the phone would get the middle
of a sentence. What was held back is left out, not kept, as that `state`, and what comes after it with the same `to`,
have it in them.

**A phone that asks to be let in** is told to the dialog and also, over the lender's line, to a window that never
opened it: `phone_wants` and `phone_wants_end` go to every lender whose `face` is `window`, unasked, and at once after
its `lend_hello` for what waits then. The `number` is the same on both ways, so that a window that hears it twice
shows it once. The answer (`phone_allow`) is taken on a connection of `words` alone, never from a lender. For a paired
phone long away it carries its `id` and its `rights`, so that no window has to find it by its name; it is offered
those rights and never more.

Inside `lend`, `m` is a message of the lists "phone to computer" or "computer to phone" without `session`; the process has checked a phone's
right for it, and the lender's driver checks it again. When a program opens a session that a driver of the process has, it asks with `lend_want`:
between turns the driver lets it go; while a turn runs the answer says so. A driver of the process' own whose session
is taken so between turns ends by itself: it says `remote_refused{error}` on its pipe, which the process takes as the
session's having gone and passes on to no phone.

A driver the process started itself (`code-arena ide --stdio --client phone`) is a lender on its own pipes. After the
first lines every such driver begins with ([editor-protocol.md](editor-protocol.md)) it says `lend_session` and `lend`
and is told `lend_follow`, `lend_leave` and `lend`, one a line, as over the local line; `lend_hello`, `lend_want` and
`lend_have` are not said there. The process ends it by closing its input, and never while a turn runs.

## Versions

The number of this protocol is 1. Within one number messages and fields are only added; none goes, and none changes its
meaning. A new word of `can` says that something new is served. App and program need not have the same version.

## Every message

How to read the lists: **about** is empty for a message of the line itself; *session* and *driver* carry `session`,
the first answered by the phone process, the second by the session's driver. Between page and engine every field named
`session`, in lists too, is `row` and holds a row's name (`s:7f3a9c1e`). A field with `?` may be missing.
*text 512* is at most 512 bytes of UTF-8; `one` `of` `these` is one of the words; *number* is whole, 0 to 2^53; *amount* any number;
*id* a number or a text of at most 128 bytes.

<!-- messages: written by a test -->

### From phone to computer

| name | right | about | what | fields |
|---|---|---|---|---|
| `phone_hello` |  |  | The first line. The numbers of this protocol the app knows, lowest and highest, and the app's version. | **low** number<br>**high** number<br>**app** text 32 |
| `phone_proof` |  |  | A paired phone says who it is: `who(…)` signed with its key "who" (Signed bytes). | **id** text 32<br>**sign** 8 to 72 bytes |
| `phone_pair` |  |  | A phone that read a code: the code's secret, the phone's name, both its public keys, and `pair(…)` signed with "who". | **secret** 16 bytes<br>**name** text 64<br>**who** 91 bytes (SPKI, DER)<br>**yes** 91 bytes (SPKI, DER)<br>**proof** 8 to 72 bytes |
| `alive` | look |  | Said when nothing else was for 5 s. 15 s with nothing at all is a lost line. |  |
| `phone_list` | look |  | The list: what works, waits or went wrong, then the sessions, newest first. With `after` the next page. | **after**? text 128 (as the last answer gave it) |
| `phone_thread` | look | session | A page of a session's thread: its last 10 turns, or the 10 before turn `before`. | **before**? number |
| `phone_find` | look |  | The words looked for in titles, folders and the text of all sessions. | **words** text 512<br>**after**? text 128 |
| `phone_folders` | work |  | The folders the person trusts, for a new chat or task. |  |
| `phone_flows` | look |  | The schedules and Arena agents, each with its last runs. |  |
| `phone_flow_run` | work |  | One of them run now. | **id** text 128<br>**text**? text 64 KB |
| `phone_flow_stop` | answer |  | A schedule's run stopped. | **id** text 128<br>**run**? text 128 |
| `phone_log` | look |  | A schedule run's output, from byte `after` on. | **id** text 128<br>**run** text 128<br>**after**? number |
| `phone_follow` | look | session | The session's own messages from now on, its `state` first. One session at a time: another ends the one before. It has an `n` always, so that the answer to one that was overtaken is told from the answer that counts. |  |
| `phone_leave` | look |  | No session is followed any more. Answered by `phone_leave` with the session's name, or by `phone_refused`, `not_followed`, when none was. |  |
| `phone_new` | work |  | A new chat or background task in a folder of `phone_folders`, in mode `ask`, begun with these words. | **folder** text 4 KB<br>**kind** `chat` `task`<br>**text** text 64 KB<br>**edits**? yes/no (a task that may change files; else it only reads)<br>**key** text 128 (the phone's own name for these words: sent twice, they are taken once) |
| `phone_question` | look | session | The question a row waits with, whole, though its session is not followed. Answered by `phone_ask`. | **id** text 128 |
| `phone_arena` | look |  | How the Arena this computer uses is reached. Never its key. |  |
| `phone_answer` | answer | driver | Yes (once, to that one call) or no. A yes needs `sign`: `yes(…)` signed with the key "yes" (Signed bytes). It has an `n` always: what settles it, and what refuses it, holds the same. | **id** text 128<br>**answer** `yes` `no`<br>**sign**? 8 to 72 bytes |
| `phone_send` | work | driver | Words for the session. While it works, `now` is read at its next step and `after` runs as a turn of its own once the work is over; at rest both begin a turn. Words that begin with `/` or `!` are refused, and so is a session in `yolo`. | **text** text 64 KB<br>**key** text 128 (the phone's own name for these words: sent twice, they are taken once)<br>**when** `now` `after` |
| `phone_stop` | answer | driver | The running turn stopped, and no other: `turn` is its `turn_start.at`. | **turn** number |
| `question_answer` | answer | driver | The agent's own question answered: each `picked` holds labels of its options; or skipped. | **id** number<br>**answers**? list of up to 20: {**picked** list of up to 20: text 512; **text**? text 16 KB}<br>**skipped**? yes/no |
| `phone_changes` | look | driver | The files the session changed, by name with their counts. |  |
| `phone_change` | look | driver | One of them, its lines. | **path** text 4 KB<br>**from**? number (the `next` of the answer before) |
| `jobs` | look | driver | The session's work beside its turns. |  |
| `job_stop` | answer | driver | One of it stopped. | **id** text 128 |
| `agent_tasks` | look | driver | The session's sub-agents and background tasks. |  |
| `agent_task` | look | driver | One of them, with what it did. | **id** text 128 |
| `agent_task_stop` | answer | driver | One of them stopped. | **id** text 128 |
| `agent_task_new` | work | driver | A background task of the person's, beside the chat. | **prompt** text 64 KB<br>**title**? text 512<br>**edits**? yes/no<br>**key** text 128 (the phone's own name for these words: sent twice, they are taken once) |
| `goal_pause` | work | driver | The goal paused: its turns end with this one. |  |
| `goal_cancel` | work | driver | The goal given up. |  |
| `loops` | look | driver | The session's loops. |  |
| `loop_stop` | work | driver | One of them stopped. | **id** number |
| `queue_edit` | work | driver | Other words in the place of a waiting message's; checked as `phone_send` is. | **id** number<br>**text** text 64 KB |
| `queue_cancel` | work | driver | A waiting message taken back. | **id** number |
| `queue_clear` | work | driver | Everything that waits taken back; with `only`, the queue alone. | **only**? `after` |
| `queue_move` | work | driver | A message of the queue put before another; without `before`, last. | **id** number<br>**before**? number |
| `queue_now` | work | driver | A message of the queue read by the running turn at its next step; at rest, its turn begins. | **id** number |
| `queue_hold` | work | driver | Nothing of the queue begins by itself. |  |
| `queue_continue` | work | driver | The queue goes on. |  |
| `in_front` | look | driver | Whether the person looks at this session now: one who does is not told by a notice too. | **front** yes/no |
| `state` | look | driver | The session's `state` once more, after `behind`. |  |

### From computer to phone

| name | right | about | what | fields |
|---|---|---|---|---|
| `phone_challenge` |  |  | The answer to `phone_hello`: the protocol's number from here on, and 32 random bytes made for this line. They are in every text signed on it. | **phone** number<br>**nonce** 32 bytes |
| `phone_waits` |  |  | The person is asked on the computer: about a new phone (both sides show the six digits), or about one not seen for 30 days. | **why** `pair` `long_away`<br>**ends** number (how many milliseconds the computer waits) |
| `phone_welcome` | look |  | The phone is in. | **id** text 32 (the phone's id, as the computer keeps it)<br>**name** text 64 (the computer's)<br>**version** text 32 (Code Arena's there)<br>**can** list of up to 32: `find` `follow` `send` `queue` `answer` `changes` `tasks` `new` `flows` `arena` (what this computer serves (Abilities))<br>**rights** list of up to 3: `look` `answer` `work`<br>**addresses** list of up to 8: text 64 (its present ones, tried first the next time)<br>**port** number<br>**now** number (its clock) |
| `phone_refused` |  |  | Not done, and why. Before the welcome the line ends after it. About a `phone_answer` it always holds that one's `session` and `n`. | **of**? text 128 (the message it is about)<br>**session**? text 128 (as that message had it)<br>**id**? id (as that message had it)<br>**key**? text 128<br>**why** `program_old` `app_old` `not_paired` `bad_proof` `code_old` `two_phones` `denied` `full` `off` `rights` `unknown` `wrong` `not_followed` `gone` `changed` `too_long` `read_only` `words` `not_there_yet` `failed`<br>**text**? text 4 KB (the computer's words, for a `why` the app does not know) |
| `phone_bye` | look |  | The computer ends the line. `removed`: the phone is not paired any more. `off`: phones were switched off there. `newer`: a newer program takes over, dial again. `full`: the line was too slow for what must reach it. | **why** `removed` `off` `newer` `full` |
| `phone_rights` | look |  | The person changed what this phone may do. | **rights** list of up to 3: `look` `answer` `work` |
| `alive` | look |  | As the phone's. |  |
| `phone_list` | look |  | Rows of the list. `part`: `first` (the list anew), `next` (the page asked for with `after`), `change` (rows that changed, said by itself while the phone is connected). | **part** `first` `next` `change`<br>**rows** list of up to 100: {**id** text 128 (a session's own id, or a job's (`task:…`, `schedule:…`)); **kind** `chat` `task` `sub-agent` `loop` `schedule` `arena`; **state** `waiting` `working` `failed` `interrupted` `stopped` `done` `idle`; **session**? text 128 (the session it is, or runs in; none: nothing to open); **title** text 512; **folder**? text 4 KB; **now**? text 512 (what it does now, in a few words); **since**? number (when its state began); **updated** number; **first**? text 512 (the answer's first line, of one that ended); **files**? {**count** number; **added** number; **removed** number} (what it changed); **cost**? amount; **cost_approx**? yes/no; **chat**? text 128 (the Arena chat it is kept in step with: the two are one row); **upto**? text 128 (Arena's id of the last message of that chat the session has); **open**? `window` `page` `editor` `terminal` `run` `phone` `elsewhere` (where it is open now; none: nowhere); **follow** yes/no (it can be followed); **write** yes/no (words can be sent to it); **why**? text 512 (why it cannot be followed or written in); **ask**? text 128 (the id of the question it waits with (`phone_question`))}<br>**gone**? list of up to 1000: text 128 (rows that are no more, with `change`)<br>**after**? text 128 (there is more: asked for with it)<br>**at** number (the computer's clock) |
| `phone_thread` | look | session | The page asked for. | **title**? text 512<br>**folder**? text 4 KB<br>**mode**? text 128<br>**messages** list of up to 5000: {**role** `user` `assistant` `tool` `mark`; **text**? text 256 KB; **typed**? text 256 KB (the words as typed, where the model read others); **turn**? number; **q**? number (the question's number); **note**? yes/no (Code Arena's own words, not the person's); **within**? number; **tool_calls**? list of up to 1000: {**id**? text 128; **name** text 512; **subject**? text 4 KB; **arguments**? JSON 128 KB; **ok**? yes/no; **text**? text 16 KB (its result's start); **cut**? yes/no (the result is longer); **ms**? number; **status**? text 128; **by**? {**word** text 128; **words** text 512}; **diff**? {**path** text 4 KB; **added** number; **removed** number; **created**? yes/no; **from**? text 4 KB (its name before)}; **diffs**? list of up to 200: {**path** text 4 KB; **added** number; **removed** number; **created**? yes/no; **from**? text 4 KB (its name before)}}; **usage**? JSON 4 KB; **ended**? text 128 (how its turn ended, on the turn's last message); **error**? text 4 KB; **arena**? text 128 (Arena's id of it)} (at most 10 turns, no thinking)<br>**earlier** number (how many turns come before them)<br>**first_turn**? number (the `before` of the next page)<br>**chat**? text 128<br>**upto**? text 128<br>**error**? text 4 KB (why it could not be done, or read) |
| `phone_find` | look |  | The hits, best first. | **words** text 512<br>**hits** list of up to 100: {**session** text 128; **title** text 512; **folder**? text 4 KB; **turn**? number (`phone_thread` with `before` one more opens there); **text** text 512; **at**? number}<br>**after**? text 128<br>**error**? text 4 KB (why it could not be done, or read) |
| `phone_folders` | work |  | The folders, the last used first. | **folders** list of up to 200: {**path** text 4 KB; **name** text 512; **model**? text 512; **used**? number} |
| `phone_flows` | look |  | The schedules and Arena agents. | **flows** list of up to 500: {**id** text 128 (`schedule:NAME` or `arena:ID`); **kind** `schedule` `arena`; **name** text 512; **folder**? text 4 KB; **when**? text 512 (how often, in words); **next**? number; **on** yes/no (it runs by itself); **running** yes/no; **runs**? list of up to 20: {**run** text 128; **state** text 128; **started**? number; **ended**? number; **session**? text 128 (to read what it said); **ask**? text 128}}<br>**error**? text 4 KB (why it could not be done, or read) |
| `phone_flow_run` | work |  | It runs, or why not. | **id** text 128<br>**run**? text 128<br>**error**? text 4 KB (why it could not be done, or read) |
| `phone_flow_stop` | answer |  | It was stopped, or why not. | **id** text 128<br>**said**? text 4 KB<br>**error**? text 4 KB (why it could not be done, or read) |
| `phone_log` | look |  | The output from `after` on, its last 64 KB at most. | **id** text 128<br>**run** text 128<br>**text**? text 64 KB<br>**at**? number (the next `after`)<br>**cut**? yes/no (what came before the text was left out)<br>**ended**? yes/no<br>**error**? text 4 KB (why it could not be done, or read) |
| `phone_follow` | look | session | The session is followed: its `state` comes next, then what happens in it. With `error` it is not: it could not be opened, or another `phone_follow` or a `phone_leave` came before this answer. | **write** yes/no<br>**why**? text 512 (why it cannot be written in)<br>**error**? text 4 KB (why it could not be done, or read) |
| `phone_leave` | look | session | The session is not followed any more: the answer to the phone's own, with its `n`; or without one, and `why`: it was closed, or is open where it cannot be followed. | **why**? text 512 |
| `phone_new` | work |  | The new chat's or task's session, or why there is none. | **key** text 128 (the phone's own name for these words: sent twice, they are taken once)<br>**session**? text 128<br>**error**? text 4 KB (why it could not be done, or read) |
| `phone_arena` | look |  | The Arena this computer uses; empty: it uses none. | **url**? text 512 (`https://DOMAIN`)<br>**gateway**? text 512 (`https://gateway.DOMAIN`)<br>**address**? text 64 (the network address the names are at, when they are this computer's own)<br>**ca**? text 64 KB (the one CA it trusts beside the system's, PEM)<br>**name**? text 512<br>**error**? text 4 KB (why it could not be done, or read) |
| `phone_ask` | look | driver | A call waits for a yes. `body` is one string of JSON, whole (The question). `cut`: it was longer than 256 KB and is not whole: it can be denied here and allowed on the computer alone. So can one whose string says `computer_only`, which goes with `cut` for an app that does not know that word. | **id** text 128 (`turn:7`, `job:ID:3`, `run:NAME:ID:1`)<br>**body** text 256 KB<br>**cut**? yes/no |
| `answered` | look | driver | A question is settled, here or elsewhere. On the line whose `phone_answer` settled it, and on no other, it holds that answer's `n`: by it alone the app knows its own. | **id** text 128<br>**answer** text 128 (`yes`, `no`, `always`, `mode`)<br>**by**? text 512 (the name of the phone it was answered on: to be read, as two phones may have one name)<br>**why**? text 512 |
| `state` | look | driver | The session as it is, with the last page of its thread. | **title**? text 512<br>**folder**? text 4 KB<br>**model**? text 512<br>**mode** text 128<br>**branch**? text 512<br>**running** yes/no<br>**turn_started_at**? number (the running turn's `turn_start.at`)<br>**now**? number<br>**context**? {**used** number; **size** number; **compact_at**? number; **model**? text 512 (whose window it is: the model that answers, whichever is chosen meanwhile)}<br>**compact**? {**at** number (a share of the window, 0: only when a request would not fit); **tokens**? number (that in tokens: a large window is let grow to so many only)}<br>**messages** list of up to 5000: {**role** `user` `assistant` `tool` `mark`; **text**? text 256 KB; **typed**? text 256 KB (the words as typed, where the model read others); **turn**? number; **q**? number (the question's number); **note**? yes/no (Code Arena's own words, not the person's); **within**? number; **tool_calls**? list of up to 1000: {**id**? text 128; **name** text 512; **subject**? text 4 KB; **arguments**? JSON 128 KB; **ok**? yes/no; **text**? text 16 KB (its result's start); **cut**? yes/no (the result is longer); **ms**? number; **status**? text 128; **by**? {**word** text 128; **words** text 512}; **diff**? {**path** text 4 KB; **added** number; **removed** number; **created**? yes/no; **from**? text 4 KB (its name before)}; **diffs**? list of up to 200: {**path** text 4 KB; **added** number; **removed** number; **created**? yes/no; **from**? text 4 KB (its name before)}}; **usage**? JSON 4 KB; **ended**? text 128 (how its turn ended, on the turn's last message); **error**? text 4 KB; **arena**? text 128 (Arena's id of it)}<br>**earlier**? number<br>**first_turn**? number<br>**queued**? list of up to 100: {**id** number; **text** text 64 KB; **later**? yes/no (it waits for the turn's end; else the turn reads it at its next step); **after**? yes/no (it is in the queue: it runs once the work is over); **again**? yes/no (its turn had begun when the program ended); **files_gone**? yes/no (files it was sent with are not there any more); **phone**? text 64 (the name of the paired phone whose words these are; none: the computer's own)} (with the right `work` alone)<br>**queue**? {**held**? `person` `stopped` `failed` `left` `refused` `yolo` (nothing of it begins by itself, and why); **waits**? `goal` `plan` `models`; **says**? text 512 (how it stands, in words)} (with the right `work` alone)<br>**while_working**? `steer` `queue` (which way a plain Send goes while it works) |
| `status` | look | driver | The same without the thread: what changed since. | **model**? text 512<br>**mode**? text 128<br>**branch**? text 512<br>**running**? yes/no<br>**context**? {**used** number; **size** number; **compact_at**? number; **model**? text 512 (whose window it is: the model that answers, whichever is chosen meanwhile)}<br>**compact**? {**at** number (a share of the window, 0: only when a request would not fit); **tokens**? number (that in tokens: a large window is let grow to so many only)}<br>**while_working**? `steer` `queue` |
| `tasks` | look | driver | What it works through: its plan, its goal, the goals after it. | **plan**? {**title** text 512; **steps** list of up to 200: {**number** number; **title** text 512; **status** text 128}}<br>**goal**? {**text** text 16 KB; **status** text 128; **turns** number; **check**? {**kind** text 128; **text** text 4 KB; **by**? text 512}; **said**? text 4 KB; **outcome**? text 4 KB; **cost**? amount; **ms**? number}<br>**next**? list of up to 50: {**text** text 16 KB; **status** text 128; **turns** number; **check**? {**kind** text 128; **text** text 4 KB; **by**? text 512}; **said**? text 4 KB; **outcome**? text 4 KB; **cost**? amount; **ms**? number}<br>**waiting**? number<br>**interrupted**? yes/no (its last turn was cut off) |
| `user` | look | driver | The person's words (or a note of Code Arena's) begin a turn. | **text** text 64 KB<br>**q**? number<br>**key**? text 128 (as `phone_send` had it: the words are taken)<br>**late**? yes/no (they were sent while the turn before ran)<br>**queued**? list of up to 100: number (the waiting messages it is made of)<br>**note**? yes/no<br>**carried**? yes/no<br>**within**? number |
| `turn_start` | look | driver | A turn began; `at` is its name for `phone_stop`. | **at** number<br>**now**? number |
| `text` | look | driver | The answer's next words. | **delta** text 64 KB |
| `thought` | look | driver | How long it thought in this step. The thinking itself is not sent. | **ms** number<br>**cut_short**? yes/no |
| `notice` | look | driver | A word of Code Arena's in the thread. | **text** text 16 KB<br>**took_in**? number (the waiting message the turn has read) |
| `tool_waiting` | look | driver | A call waits for a yes. | **id**? text 128<br>**name** text 512<br>**subject**? text 4 KB<br>**arguments**? JSON 128 KB |
| `tool_start` | look | driver | A call runs. | **id**? text 128<br>**name** text 512<br>**subject**? text 4 KB<br>**arguments**? JSON 128 KB |
| `tool_progress` | look | driver | How far a call is. | **id** text 128<br>**progress**? amount<br>**total**? amount<br>**message**? text 512 |
| `tool_end` | look | driver | A call ended. | **id**? text 128<br>**name** text 512<br>**subject**? text 4 KB<br>**arguments**? JSON 128 KB<br>**ok**? yes/no<br>**text**? text 16 KB (its result's start)<br>**cut**? yes/no (the result is longer)<br>**ms**? number<br>**status**? text 128<br>**by**? {**word** text 128; **words** text 512}<br>**diff**? {**path** text 4 KB; **added** number; **removed** number; **created**? yes/no; **from**? text 4 KB (its name before)}<br>**diffs**? list of up to 200: {**path** text 4 KB; **added** number; **removed** number; **created**? yes/no; **from**? text 4 KB (its name before)} |
| `step_end` | look | driver | A step of the turn is over. | **context**? {**used** number; **size** number; **compact_at**? number; **model**? text 512 (whose window it is: the model that answers, whichever is chosen meanwhile)} |
| `turn_end` | look | driver | The turn is over. | **ok** yes/no<br>**stopped**? yes/no<br>**error**? text 4 KB<br>**ms**? number<br>**steps**? number<br>**tool_calls**? number<br>**model**? text 512<br>**usage**? JSON 4 KB |
| `took` | look | driver | The words sent with this key reached the session. | **key** text 128 |
| `queued` | work | driver | They wait. | **id**? number (their number, for `queue_…`)<br>**text** text 64 KB<br>**later**? yes/no<br>**after**? yes/no<br>**key**? text 128 |
| `took_in` | work | driver | The turn reads a waiting message at this step. | **id** number<br>**q**? number<br>**text**? text 64 KB |
| `queue` | work | driver | Everything that waits, in its order, and how the queue stands. The answer to each `queue_…`. | **items** list of up to 100: {**id** number; **text** text 64 KB; **later**? yes/no (it waits for the turn's end; else the turn reads it at its next step); **after**? yes/no (it is in the queue: it runs once the work is over); **again**? yes/no (its turn had begun when the program ended); **files_gone**? yes/no (files it was sent with are not there any more); **phone**? text 64 (the name of the paired phone whose words these are; none: the computer's own)}<br>**held**? `person` `stopped` `failed` `left` `refused` `yolo` (nothing of it begins by itself, and why)<br>**waits**? `goal` `plan` `models`<br>**says**? text 512 (how it stands, in words)<br>**id**? number (the message that was asked about) |
| `queue_error` | work | driver | A `queue_…` that was not done. | **id**? number<br>**reason**? text 4 KB |
| `refused` | look | driver | The session did not take a message. | **of** text 128<br>**key**? text 128<br>**reason** text 4 KB |
| `deferred` | look | driver | It takes it when the turn ends. | **of** text 128<br>**key**? text 128 |
| `behind` | look | driver | Messages were left out, as this line was too slow for them: ask for `state`. |  |
| `question` | look | driver | The agent asks the person to choose. | **id** number<br>**questions** list of up to 20: {**header**? text 512; **question** text 4 KB; **options** list of up to 20: {**label** text 512; **description**? text 4 KB}; **multi**? yes/no} |
| `question_closed` | look | driver | That is settled: answered, skipped, or not asked any more. | **id** number<br>**answers**? list of up to 20: {**picked** list of up to 20: text 512; **text**? text 16 KB}<br>**skipped**? yes/no<br>**why**? text 512 |
| `jobs` | look | driver | The session's work beside its turns, the newest first. | **items** list of up to 200: {**id** text 128; **kind** `shell` `task` `debug` `sub-agent` `schedule` `arena` `loop`; **title** text 512; **state** `running` `waiting` `completed` `failed` `interrupted` `stopped`; **scope**? {**mode**? text 128; **folder**? text 4 KB; **edits**? yes/no}; **started_ms**? number; **ended_ms**? number; **result**? text 4 KB; **ask**? text 128 (the id of the question it waits with); **elsewhere**? yes/no} |
| `job_stop` | answer | driver | The answer to it. | **id** text 128<br>**text**? text 4 KB<br>**error**? text 4 KB (why it could not be done, or read) |
| `agent` | look | driver | A sub-agent began, goes on, or ended. | **id** text 128<br>**title** text 512<br>**status** `working` `done` `failed` `stopped`<br>**assistant**? text 512<br>**now**? text 512<br>**began**? number<br>**ms**? number<br>**tokens**? number<br>**calls**? number<br>**model**? text 512<br>**edits**? yes/no<br>**yours**? yes/no (the person started it)<br>**mode**? text 128 |
| `agent_tasks` | look | driver | The answer to it. | **items** list of up to 200: {**id** text 128; **title** text 512; **status** `working` `done` `failed` `stopped`; **assistant**? text 512; **now**? text 512; **began**? number; **ms**? number; **tokens**? number; **calls**? number; **model**? text 512; **edits**? yes/no; **yours**? yes/no (the person started it); **mode**? text 128}<br>**running**? number<br>**most**? number |
| `agent_task` | look | driver | The answer to it. | **id** text 128<br>**title**? text 512<br>**status**? text 128<br>**prompt**? text 64 KB<br>**report**? text 64 KB<br>**work**? list of up to 1000: text 4 KB<br>**mode**? text 128<br>**error**? text 4 KB (why it could not be done, or read) |
| `agent_task_stop` | answer | driver | The answer to it. | **id** text 128<br>**text**? text 4 KB<br>**error**? text 4 KB (why it could not be done, or read) |
| `agent_task_new` | work | driver | The answer to it. | **id**? text 128<br>**text**? text 4 KB<br>**key**? text 128<br>**error**? text 4 KB (why it could not be done, or read) |
| `goal_pause` | work | driver | The answer to it. | **said**? text 4 KB<br>**error**? text 4 KB (why it could not be done, or read) |
| `goal_cancel` | work | driver | The answer to it. | **said**? text 4 KB<br>**error**? text 4 KB (why it could not be done, or read) |
| `loops` | look | driver | The answer to it. | **items** list of up to 100: {**id** number; **every_words**? text 512; **prompt** text 4 KB; **edits**? yes/no; **runs**? number; **skipped**? number; **last**? text 128} |
| `loop_stop` | work | driver | The answer to it. | **id** number<br>**said**? text 4 KB<br>**error**? text 4 KB (why it could not be done, or read) |
| `phone_changes` | look | driver | The answer to it. | **files** list of up to 2000: {**path** text 4 KB; **added** number; **removed** number; **created**? yes/no; **from**? text 4 KB (its name before)}<br>**error**? text 4 KB (why it could not be done, or read) |
| `phone_change` | look | driver | The file's lines, 256 KB at most. | **path** text 4 KB<br>**added**? number<br>**removed**? number<br>**created**? yes/no<br>**lines**? list of up to 20000: JSON 256 KB (each `[op, old number, new number, text]`; `op` is ` `, `+`, `-`, or `…` for lines left out)<br>**next**? number (there is more: asked for with it as `from`)<br>**error**? text 4 KB (why it could not be done, or read) |

### From page to engine

| name | right | about | what | fields |
|---|---|---|---|---|
| `page_ready` |  |  | The page can be told things: it gets `app_state` and the list. Said again after a reload. |  |
| `page_open` |  |  | A screen or sheet of the shell's own opened. `ask`: the question `id` of `row`. | **what** `ask` `pair` `arena` `settings` `about`<br>**row**? text 128<br>**id**? text 128 |
| `page_draft` |  |  | What stands in a row's box, kept for the next time. Empty: none. | **row** text 128 (a row of the one list)<br>**text** text 64 KB |
| `page_seen` |  |  | A row that failed was looked at: it is not under Needs you any more. | **row** text 128 (a row of the one list) |
| `page_watch` |  |  | "Keep watching" a row, or no more. | **row** text 128 (a row of the one list)<br>**on** yes/no |
| `page_computer` |  |  | Another of the paired computers shown. | **id** text 64 |
| `phone_list` | look |  | The one list. With `after` the next page. | **after**? text 128 |
| `phone_thread` | look |  | A page of a row's thread, from wherever it can be read. | **row** text 128 (a row of the one list)<br>**before**? text 128 |
| `phone_find` | look |  | Looked for on the computer; with the computer away, in the kept copy. | **words** text 512<br>**after**? text 128 |
| `arena_models` | look |  | The models Arena offers this phone. |  |
| `arena_new` | work |  | A new chat through Arena, begun with these words. | **text** text 64 KB<br>**model**? text 512<br>**key** text 128 (the phone's own name for these words: sent twice, they are taken once) |
| `arena_model` | work |  | The model an Arena chat goes on with. | **row** text 128 (a row of the one list)<br>**model** text 512 |
| `arena_again` | work |  | A question that was not sent is sent, or an answer that was cut off is asked for once more. | **row** text 128 (a row of the one list) |
| `arena_keep` | work |  | The part of an answer that came is kept as the answer. | **row** text 128 (a row of the one list) |

As from phone to computer, with `row` for `session`: `phone_folders`, `phone_flows`, `phone_flow_run`, `phone_flow_stop`, `phone_log`, `phone_follow`, `phone_leave`, `phone_new`, `phone_send`, `phone_stop`, `question_answer`, `phone_changes`, `phone_change`, `jobs`, `job_stop`, `agent_tasks`, `agent_task`, `agent_task_stop`, `agent_task_new`, `goal_pause`, `goal_cancel`, `loops`, `loop_stop`, `queue_edit`, `queue_cancel`, `queue_clear`, `queue_move`, `queue_now`, `queue_hold`, `queue_continue`, `state`.

### From engine to page

| name | right | about | what | fields |
|---|---|---|---|---|
| `app_state` |  |  | How things stand. Said at `page_ready`, at each change, and by itself once the engine's parts have begun anew after `shell_again`. | **top**? text 512 (the line at the top, with the computer's trouble and Arena's; none: nothing is wrong)<br>**computer** {**known** yes/no (it was set up); **away**? yes/no (it does not answer; none: not known yet); **since**? number (since when, by this phone's clock); **name**? text 512}<br>**arena** {**known** yes/no (the phone is signed in to it); **unheard**? yes/no (not known yet: since the engine began it neither answered nor was found away); **away**? yes/no (it does not answer); **since**? number (since when, by this phone's clock); **refused**? yes/no (it answers, but does not take this phone's key any more); **name**? text 512}<br>**computers**? list of up to 20: {**id** text 64; **name** text 512; **shown**? yes/no} (the paired ones)<br>**can** list of up to 32: `find` `follow` `send` `queue` `answer` `changes` `tasks` `new` `flows` `arena` (what the computer shown serves)<br>**rights** list of up to 3: `look` `answer` `work`<br>**while_working**? `steer` `queue`<br>**newer**? text 32 (a newer version of the app is out)<br>**version** text 32 |
| `app_note` |  |  | A sentence for the person: something they asked for was not done, or is done. | **text** text 4 KB<br>**of**? text 128 (the message it is about)<br>**row**? text 128<br>**key**? text 128 |
| `app_draft` |  |  | What stood in a row's box when the page was here last. | **row** text 128 (a row of the one list)<br>**text** text 64 KB |
| `app_words` |  |  | Words shared into the app from another one, for the box. | **text** text 64 KB |
| `app_go` |  |  | Go to a screen: a notice or a link was pressed. | **to** `work` `history` `new` `row`<br>**row**? text 128 |
| `phone_list` | look |  | Rows of the one list. The parts are as on the line to the computer. | **part** `first` `next` `change`<br>**rows** list of up to 200: {**row** text 128 (`s:SESSION` for a session of the computer, `c:CHAT` for a chat that is in Arena alone, `j:ID` for other work); **was**? text 128 (its name until now: an Arena chat the computer has a session of since); **kind** `chat` `task` `sub-agent` `loop` `schedule` `arena`; **state** `waiting` `working` `failed` `interrupted` `stopped` `done` `idle`; **title** text 512; **folder**? text 4 KB (none: "Arena"); **now**? text 512; **since**? number; **updated** number; **first**? text 512; **files**? {**count** number; **added** number; **removed** number}; **cost**? amount; **cost_approx**? yes/no; **open**? `window` `page` `editor` `terminal` `run` `phone` `elsewhere`; **way** `computer` `arena` `kept` (how it is reached now: the computer, Arena, or the copy kept on this phone); **follow** yes/no; **write** yes/no; **why**? text 512; **ask**? text 128; **seen**? yes/no (it failed, and was looked at or is older than 7 days: not under Needs you)}<br>**gone**? list of up to 1000: text 128<br>**after**? text 128<br>**at** number (when what is shown was read, by this phone's clock)<br>**old**? yes/no (it is the kept copy: grey, with its time) |
| `phone_thread` | look |  | A page of a row's thread, in one shape from wherever it came. | **row** text 128 (a row of the one list)<br>**way** `computer` `arena` `kept`<br>**title**? text 512<br>**folder**? text 4 KB<br>**mode**? text 128<br>**messages** list of up to 5000: {**role** `user` `assistant` `tool` `mark`; **text**? text 256 KB; **typed**? text 256 KB (the words as typed, where the model read others); **turn**? number; **q**? number (the question's number); **note**? yes/no (Code Arena's own words, not the person's); **within**? number; **tool_calls**? list of up to 1000: {**id**? text 128; **name** text 512; **subject**? text 4 KB; **arguments**? JSON 128 KB; **ok**? yes/no; **text**? text 16 KB (its result's start); **cut**? yes/no (the result is longer); **ms**? number; **status**? text 128; **by**? {**word** text 128; **words** text 512}; **diff**? {**path** text 4 KB; **added** number; **removed** number; **created**? yes/no; **from**? text 4 KB (its name before)}; **diffs**? list of up to 200: {**path** text 4 KB; **added** number; **removed** number; **created**? yes/no; **from**? text 4 KB (its name before)}}; **usage**? JSON 4 KB; **ended**? text 128 (how its turn ended, on the turn's last message); **error**? text 4 KB; **arena**? text 128 (Arena's id of it)}<br>**before**? text 128 (there is more: asked for with it)<br>**at** number (when it was read)<br>**error**? text 4 KB (why it could not be done, or read) |
| `phone_find` | look |  | The hits. | **words** text 512<br>**way** `computer` `arena` `kept`<br>**hits** list of up to 100: {**row** text 128 (a row of the one list); **title** text 512; **folder**? text 4 KB; **before**? text 128 (`phone_thread` with it opens at the hit); **text** text 512; **at**? number}<br>**after**? text 128<br>**error**? text 4 KB (why it could not be done, or read) |
| `phone_ask` | look |  | A call of this row waits for a yes. Its words are the shell's sheet's: `page_open` opens it. | **row** text 128 (a row of the one list)<br>**id** text 128<br>**tool** text 512<br>**subject**? text 512<br>**title**? text 512<br>**cut**? yes/no (it can only be denied here)<br>**computer_only**? yes/no (it waits at the computer: it can only be denied here) |
| `arena_models` | look |  | The models, the ones for chat first. | **models** list of up to 1000: {**id** text 512; **name**? text 512}<br>**error**? text 4 KB (why it could not be done, or read) |
| `arena_new` | work |  | The new chat's row, or why there is none. | **key** text 128 (the phone's own name for these words: sent twice, they are taken once)<br>**row**? text 128<br>**error**? text 4 KB (why it could not be done, or read) |
| `arena_state` | look |  | How an Arena chat stands: `idle`; `asked` (the question is on its way); `answering`; `cut` (a part of an answer is there); `not_sent`; `beside` (the answer is on this phone and not in Arena, as the chat moved on); `held` (the computer works in it). | **row** text 128 (a row of the one list)<br>**state** `idle` `asked` `answering` `cut` `not_sent` `beside` `held`<br>**model**? text 512<br>**by**? text 512 (who holds it)<br>**text**? text 512 (that, in words, for over the box)<br>**write** yes/no (words can be sent now)<br>**again**? yes/no<br>**keep**? yes/no |

As from computer to phone, with `row` for `session`: `phone_folders`, `phone_flows`, `phone_flow_run`, `phone_flow_stop`, `phone_log`, `phone_follow`, `phone_leave`, `phone_new`, `answered`, `state`, `status`, `tasks`, `user`, `turn_start`, `text`, `thought`, `notice`, `tool_waiting`, `tool_start`, `tool_progress`, `tool_end`, `step_end`, `turn_end`, `took`, `queued`, `took_in`, `queue`, `queue_error`, `refused`, `deferred`, `behind`, `question`, `question_closed`, `jobs`, `job_stop`, `agent`, `agent_tasks`, `agent_task`, `agent_task_stop`, `agent_task_new`, `goal_pause`, `goal_cancel`, `loops`, `loop_stop`, `phone_changes`, `phone_change`.

### From shell to engine

| name | right | about | what | fields |
|---|---|---|---|---|
| `shell_keys` |  |  | The phone's two public keys, made by the shell in the keystore. Said after every `start`, before any other line of the shell's, again when one was made anew, and after each `show_fault` without `down` and each `shell_again`, followed by `shell_front`: the engine is given no key and has no other way to them. | **who** 91 bytes (SPKI, DER)<br>**yes**? 91 bytes (SPKI, DER; none: no such key can be made, as the phone has no screen lock. It cannot be paired until it has) |
| `shell_code` |  |  | A code read by the camera, or pasted: of a new computer, or new addresses of a paired one. | **text** text 1 KB |
| `shell_sheet` |  |  | The person pressed on the open sheet `sheet`. `allow` on a question asks for the signature; on pairing's sheet it begins the pairing. | **sheet** number<br>**press** `allow` `deny` `close` |
| `shell_pairing_end` |  |  | "Close" on the six digits, or that screen left: the pairing under way ends, the line to that computer is closed, nothing of it is kept, and no `show_pairing` tells of it any more. One that was gone through with already stays. |  |
| `shell_signin` |  |  | Signing in to Arena. The password comes beside the line (`secret`), never in it. | **url** text 512<br>**address**? text 64 (the IP address its two names are at. Empty: the person emptied it, and the names are looked up. None: as it was, or as the paired computer knows it)<br>**cert**? text 64 (the certificate that counts beside the phone's own: its `sha256` as `show_cert` or this form had it, `none` when the person took it away, `theirs` for the paired computer's. None: as it was)<br>**user** text 512<br>**budget**? amount (dollars a month for the phone's key; 10 unless changed) |
| `shell_signin_code` |  |  | The second factor's code (`secret`). |  |
| `shell_signin_form` |  |  | The form of the sign-in was opened from the shell's own settings: `show_signin` with `ready` says what is known for it, as it does after `page_open` with `arena`. |  |
| `shell_signin_end` |  |  | The sign-in under way is given up: its screen was left. Nothing of it is kept, a key Arena made for it meanwhile is revoked there, and no `show_signin` or `show_ca` tells of it any more. One that was gone through with already stays. |  |
| `shell_key` |  |  | A key made in Arena and pasted (`secret`). | **url** text 512<br>**address**? text 64 (the IP address its two names are at. Empty: the person emptied it, and the names are looked up. None: as it was, or as the paired computer knows it)<br>**cert**? text 64 (the certificate that counts beside the phone's own: its `sha256` as `show_cert` or this form had it, `none` when the person took it away, `theirs` for the paired computer's. None: as it was) |
| `shell_ca` |  |  | The person's answer about a certificate nobody here knows (`show_ca`). | **sha256** text 64<br>**trust** yes/no |
| `shell_place` |  |  | Arena's address as it stands in the form, asked for its two names (`show_place`). | **url** text 512 |
| `shell_cert` |  |  | A certificate the person chose or pasted, for Arena alone. Its bytes come beside the line (`secret`), as they may hold a private key by mistake: PEM or DER, at most 64 KB. `show_cert` answers. | **url**? text 512 (the address in the form, to say whether it is for that Arena) |
| `shell_cert_use` |  |  | The person's answer about the certificate of the last `show_cert`. One that is not valid today is not taken. | **sha256** text 64<br>**use** `yes` `no` |
| `shell_cert_none` |  |  | What was read and chosen, and is not in use yet, is forgotten. |  |
| `shell_connection` |  |  | In the settings, signed in: another way to the same Arena. Its two names are connected to and nothing is sent; when both are right it is kept, else it stays as it was. `show_connection` answers. | **address**? text 64 (the IP address its two names are at. Empty: the person emptied it, and the names are looked up. None: as it was, or as the paired computer knows it)<br>**cert** text 64<br>**anyway**? yes/no (kept without trying it) |
| `shell_front` |  |  | The app is in front, or behind. | **front** yes/no |
| `shell_locked` |  |  | The app locked itself, or was opened again with the screen lock. | **locked** yes/no |
| `shell_network` |  |  | The phone's network changed. | **up** yes/no |
| `shell_link` |  |  | A link that opened the app, as it came. It only opens a screen. | **url** text 512 |
| `shell_shared` |  |  | Words shared into the app. | **text** text 64 KB |
| `shell_setting` |  |  | A switch of the app's settings. | **name** `newer` `keep`<br>**on** yes/no |
| `shell_watch_ended` |  |  | Android, or the person, ended the lasting notice. |  |
| `shell_forget` |  |  | Taken off this phone: a computer (`id`), Arena (its key is revoked there first), or everything. `show_forgotten` says that it is done. | **what** `computer` `arena` `everything`<br>**id**? text 64 |
| `shell_again` |  |  | "Start again" pressed, after `show_fault` with `down`. |  |

### From engine to shell

| name | right | about | what | fields |
|---|---|---|---|---|
| `show_sheet` |  |  | A sheet is drawn, in the place of one that is open: its words as they are, every sign of them. Under one number `title`, `rows` and `warning` never change: `allow`, `state` and `text` do. A question's sheet comes with `allow` false first. | **sheet** number (never used for another sheet)<br>**kind** `ask` `pair`<br>**title** text 512<br>**rows** list of up to 200: {**label**? text 512; **text** text 256 KB; **code**? yes/no (in signs of one width, as it is)} (from top to bottom)<br>**warning**? text 4 KB (what the window warns of too)<br>**allow** yes/no (Allow is there; else only Deny and Close)<br>**state**? `open` `signing` `sent` `taken` `not_sent` `elsewhere` (how far the answer is; none: `open`)<br>**text**? text 4 KB (a line under the buttons) |
| `show_sheet_end` |  |  | That sheet is over: the shell closes it. | **sheet** number |
| `show_pairing` |  |  | The six digits while the computer waits for its Allow; then how it ended. | **state** `dialling` `waits` `paired` `failed`<br>**digits**? text 8<br>**computer**? text 512<br>**text**? text 4 KB |
| `show_signin` |  |  | Where signing in to Arena stands. | **state** `ready` `working` `code` `done` `failed`<br>**url**? text 512 (of the sign-in there was, or known from the computer, for the form)<br>**address**? text 64<br>**gateway**? text 512 (the name the answers come from)<br>**cert**? {**sha256** text 64; **name**? text 512 (the one it gives itself, which anybody can choose); **until** number (the last moment it is good); **kind** `ca` `own` (a CA, or a server's own that counts as exactly itself); **der** 1 to 65536 bytes (the certificate, for Android's own reader); **from**? text 512 (the computer that brought it, by its name; none: the person gave it, or said yes to it)}<br>**from**? text 512 (the computer that brought what is there of address and certificate, by its name; none: the person gave some of it)<br>**offer**? text 512 (a computer whose certificate for this Arena is not used, by its name: `theirs` takes it)<br>**text**? text 4 KB |
| `show_ca` |  |  | An Arena shows a certificate of a CA nobody here knows, or one it signed itself. Nothing was sent to it. | **sha256** text 64<br>**name**? text 512<br>**text** text 4 KB<br>**kind**? `own` (the server's own certificate; none: its CA's) |
| `show_place` |  |  | The two names of the address asked for, or why it is none. | **url** text 512 (as it was asked)<br>**name**? text 512<br>**gateway**? text 512 (the name the answers come from)<br>**cert**? text 4 KB (why the chosen certificate is not right for them)<br>**text**? text 4 KB<br>**number**? text 64 (an IP address was written there) |
| `show_cert` |  |  | The certificate that was read, for the person to look at. It counts for nothing yet. | **state** `look` `not_valid` `refused`<br>**sha256**? text 64<br>**name**? text 512<br>**until**? number<br>**kind**? `ca` `own`<br>**der**? 1 to 65536 bytes<br>**names**? list of up to 2: text 512 (which of Arena's two names it is for, and neither for a CA that looks like a server's own made without names; none: no address yet. With fewer than two, `text` warns)<br>**text**? text 4 KB |
| `show_connection` |  |  | What came of `shell_connection`. | **state** `ok` `failed`<br>**text** text 4 KB |
| `show_screen` |  |  | One of the shell's screens opened. | **what** `pair` `arena` `settings` `about` `page` |
| `show_notice` |  |  | The lasting notice while something is watched, or an answer comes. No `text`: it ends. | **text**? text 512 |
| `show_settings` |  |  | What the shell's settings and About show. | **version** text 32<br>**newer** yes/no<br>**keep** yes/no<br>**computers**? list of up to 20: {**id** text 64; **name** text 512; **seen**? number}<br>**arena**? {**url** text 512; **user**? text 512; **key**? text 512 (the name the phone's key has in Arena, never the key); **address**? text 64; **gateway**? text 512 (the name the answers come from); **cert**? {**sha256** text 64; **name**? text 512 (the one it gives itself, which anybody can choose); **until** number (the last moment it is good); **kind** `ca` `own` (a CA, or a server's own that counts as exactly itself); **der** 1 to 65536 bytes (the certificate, for Android's own reader); **from**? text 512 (the computer that brought it, by its name; none: the person gave it, or said yes to it)}; **from**? text 512 (the computer that brought what is there of address and certificate, by its name; none: the person gave some of it); **offer**? text 512 (a computer whose certificate for this Arena is not used, by its name: `theirs` takes it)}<br>**fault**? text 512 (the last one: file, line, thread, version, time; none of anybody's words) |
| `show_forgotten` |  |  | What `shell_forget` asked for is done. At `everything` the shell deletes its keys in the keystore now, and not before: Arena's key is opened with one of them to be revoked. Then it makes new ones and says `shell_keys`. | **what** `computer` `arena` `everything` |
| `show_fault` |  |  | The engine had a fault and started once more; with `down` it did not, and waits for `shell_again`. | **text** text 4 KB<br>**down**? yes/no |
| `show_newer` |  |  | A newer version of the app is out. The shell opens its page when the person presses it. | **version** text 32<br>**url** text 512 |

### From local to computer

| name | right | about | what | fields |
|---|---|---|---|---|
| `phones` |  |  | How it stands, and from now on each change of it. |  |
| `phone_code` |  |  | A pairing code made: the one before ends. With `again` the present addresses for a phone that is paired, and no secret. | **again**? yes/no |
| `phone_code_end` |  |  | The code ends: the dialog was closed. |  |
| `phone_allow` |  |  | The person's answer to `phone_wants`. No rights: not allowed. | **number** number<br>**rights** list of up to 3: `look` `answer` `work` |
| `phone_rights` |  |  | What a paired phone may do from now on. | **id** text 32<br>**rights** list of up to 3: `look` `answer` `work` |
| `phone_remove` |  |  | A phone taken away, its line ended at once; `all`: every one, and a new key for the computer. | **id**? text 32<br>**all**? yes/no |

### From computer to local

| name | right | about | what | fields |
|---|---|---|---|---|
| `phones` |  |  | The paired phones, and where it listens. | **phones** list of up to 100: {**id** text 32; **name** text 64; **rights** list of up to 3: `look` `answer` `work`; **added** number; **seen**? number; **here** yes/no (its line is up)}<br>**addresses** list of up to 64: text 64<br>**public**? list of up to 8: text 64 (with no other address: this computer's that count as public, answered on once `phone.listen` names one)<br>**port** number<br>**text**? text 4 KB (what is wrong: nothing to listen on, a port taken) |
| `phone_code` |  |  | The code. | **text** text 1 KB<br>**ends**? number (how many milliseconds it lives; none: it has no secret) |
| `phone_code_end` |  |  | The code is over: used, too old, or two phones came with it. | **why** `used` `old` `two_phones` `closed` |
| `phone_wants` |  |  | A phone asks to be let in. The person compares the digits. | **number** number<br>**name** text 64<br>**address** text 64<br>**digits**? text 8 (none: a paired phone not seen for 30 days)<br>**seen**? number (when that was)<br>**id**? text 32 (of a paired phone: its id in `phones`)<br>**rights**? list of up to 3: `look` `answer` `work` (of a paired phone: what it may do, which is offered and never more) |
| `phone_wants_end` |  |  | It is not asked any more: settled, or the phone went. | **number** number |
| `phone_error` |  |  | Not done, and why. | **of** text 128<br>**text** text 4 KB |

### From lender to computer

| name | right | about | what | fields |
|---|---|---|---|---|
| `lend_hello` |  |  | The first line. | **lend** number (this line's own number: 1)<br>**key** text 128<br>**version** text 32<br>**pid** number<br>**face** `window` `page` `editor` `phone` |
| `lend_session` |  |  | The session it has open, at the start and at each change of it. None: it has none. | **session**? text 128<br>**folder**? text 4 KB<br>**title**? text 512<br>**mode**? text 128<br>**state**? `waiting` `working` `failed` `interrupted` `stopped` `done` `idle` (waiting, working or at rest)<br>**ask**? text 128<br>**now**? text 512<br>**since**? number |
| `lend` |  | session | A message of the followed session, for the phones that follow it: `phone_ask` and the driver's own. | **m** JSON 1024 KB (the message, made anew by both ends)<br>**to**? number (for this phone's line alone; none: for every line that follows the session and had its own `state` already) |
| `lend_want` |  | session | It wants to open a session the phone process has a driver for. |  |

### From computer to lender

| name | right | about | what | fields |
|---|---|---|---|---|
| `lend_hello` |  |  | Taken, or not: another number of this line. Then its sessions are only listed and read. | **ok** yes/no<br>**lend** number<br>**text**? text 4 KB |
| `lend_follow` |  | session | A phone follows the session from now on: its `state` is wanted for line `to`. | **to** number |
| `lend_leave` |  | session | No phone follows it any more: nothing of it is wanted. |  |
| `lend` |  | session | A message of a phone's, checked by its rights already; the driver checks it again. A yes or a no comes as `phone_answer{n, id, yes, of, by}`. | **m** JSON 1024 KB (the message, made anew by both ends)<br>**from** {**line** number; **name** text 64; **rights** list of up to 3: `look` `answer` `work`} (the phone's line, name and rights) |
| `lend_have` |  | session | The answer to `lend_want`: it is free now, or a turn of the phone's runs in it. | **free** yes/no<br>**text**? text 4 KB |
| `phone_wants` |  |  | As to the dialog, said unasked to a lender whose `face` is `window` and to no other: it tells the person. The answer, `phone_allow`, is said on the dialog's own connection alone. | **number** number<br>**name** text 64<br>**address** text 64<br>**digits**? text 8 (none: a paired phone not seen for 30 days)<br>**seen**? number (when that was)<br>**id**? text 32 (of a paired phone: its id in `phones`)<br>**rights**? list of up to 3: `look` `answer` `work` (of a paired phone: what it may do, which is offered and never more) |
| `phone_wants_end` |  |  | It is not asked any more: settled, or the phone went. | **number** number |
<!-- /messages -->
