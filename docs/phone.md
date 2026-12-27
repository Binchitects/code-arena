# Code Arena on an Android phone

The Android app shows what Code Arena does on your computer and lets you go on with it from a phone: what runs, what
waits for you, your chats, a new chat or task. It is off until you switch it on, and with it off nothing on the computer
listens for a phone.

- [Two ways](#two-ways)
- [Getting the app](#getting-the-app)
- [Switching it on, and pairing](#switching-it-on-and-pairing)
- [When the phone does not find the computer](#when-the-phone-does-not-find-the-computer)
- [What a phone may do, and what it never may](#what-a-phone-may-do-and-what-it-never-may)
- [Arena on the phone](#arena-on-the-phone)
- [Notices](#notices)
- [What the app asks Android for](#what-the-app-asks-android-for)
- [What is kept on the phone](#what-is-kept-on-the-phone)
- [A lost or stolen phone, and taking back](#a-lost-or-stolen-phone-and-taking-back)

## Two ways

| | Through the computer | Through Arena |
|---|---|---|
| Needs | the computer on, and the phone in its network or its VPN | your Arena reachable from the phone |
| Has | the sessions of your folders, what runs and what waits, the agent with its tools | your chats kept in Arena, with a model of Arena's |
| Has not | | files, commands and tools; tasks and schedules; the agent's questions |

Which way a message goes is not a choice you make each time. A session of the computer goes through the computer when it
answers, and else through Arena if the chat is kept there ([arena-chats.md](arena-chats.md)). A chat that is in Arena
alone always goes through Arena. The box you write in says which. What was written through Arena is in the session on the
computer the next time it goes on there.

When neither answers, the phone shows what it kept, with its time. If your Arena runs on the computer that is off, both
are away together. No service of ours or anybody else's stands between the phone and the computer.

## Getting the app

The app is in each release from 2.13.0 on: `code-arena-android-VERSION.apk` on the
[releases page](https://github.com/Binchitects/code-arena/releases/latest). It is not in Google Play. Open that page on the
phone and press the file; Android asks once whether the browser may install apps.

- It needs Android 11 or later, a 64-bit phone (arm64) and a screen lock.
- Its name for Android is `io.github.binchitects.codearena`. An app under any other name is not a release of ours: the
  ones built to try things out end in `.debug`, and none of them can be updated into this one.
- Every version is signed with one key, and Android refuses an update signed with another. To look before the first
  installation, compare the file's SHA-256 with its line in the release's `SHA256SUMS`.
- Once a day, when you open it, the app asks github.com which version is the latest, and tells you when there is a newer
  one. It sends its own version and nothing of yours, and it never installs anything. In the app's settings it can be switched off.

## Switching it on, and pairing

On the computer, in the window: **Phones...** in the gear's menu, or the command `Code Arena: Phones…`. In the
Settings, `phone.enabled` has a link to it. Or in a terminal:

    code-arena phone on          # paired phones can connect from now on
    code-arena phone add         # shows a code, and asks you about the phone that reads it
    code-arena phone list        # the phones, what each may do, when it was last here
    code-arena phone status      # whether it is on, on which addresses and port, how many are connected
    code-arena phone remove NAME # that phone cannot connect any more
    code-arena phone off         # none can, and nothing listens; the pairings are kept

1. The computer shows a code to photograph, with the same thing as text for a phone without a camera. It is good for one
   phone and two minutes.
2. In the app, choose **Connect a computer**, and read the code with the camera or paste its text there. The phone shows six digits.
3. The computer shows the phone's name and six digits too, and asks what the phone may do. **Compare the digits**: if they
   are not the same, somebody else read your code first; do not let that phone in. If they are, say so in the dialog and press
   Allow on the computer.

Closing the digits on the phone, or a line that breaks while the computer asks, uses the code up: make a new one. So do two
phones that come with one code; neither is let in. At the very moment you press Allow while the phone closes the digits,
the computer can end up with a phone in its list that is not paired on the phone's side. It can do nothing there: remove it.

A phone that was not here for 30 days is asked about again on the computer before it is let in, in the Phones dialog or where
`code-arena phone add --again` runs. Each open window of Code Arena tells of it, also one in which you never opened the dialog, and
with no window open a notice on the desktop. It gets what it was allowed before and no more: more you can give it in the list
afterwards.

### What runs on the computer

One small process answers the phones, on a port of its own that stays the same. With phones on it is started when you open Code
Arena (its window, its page in a browser, or an editor with its extension), when you log in (`phone.atLogin`, on), and by
`code-arena phone on`. It ends when phones are switched off: at once by `phone off` and by the switch, and within seconds of a change in the settings file. `code-arena uninstall`
ends it and takes it out of the login; the next `code-arena install` puts that back.

A newer Code Arena takes its place once nothing a phone began is at work. On Windows, with Scoop or winget, that needs every
other Code Arena closed, the PET too; phones are away for as long as the update takes, and connect again by themselves
([install.md](install.md#updates-by-themselves)).

It needs Code Arena installed on the computer. The program inside the VS Code extension cannot be that process, as VS Code
deletes its folder at an update; its sessions are there on the phone all the same while an installed Code Arena answers phones.

| Setting | At first | |
|---|---|---|
| `phone.enabled` | `false` | whether paired phones can connect. An administrator can keep it off ([trust.md](trust.md)) |
| `phone.listen` | `[]` | the addresses or networks to answer on; empty: the private ones |
| `phone.atLogin` | `true` | phones are answered from your login on, while `phone.enabled` is on |

They are read from your own `settings.json` only: a project cannot set them.

**A server where nobody logs in** needs a service of your own. In place of `code-arena phone on`, set `phone.enabled` to `true`
and `phone.atLogin` to `false` in your `settings.json`, and write `~/.config/systemd/user/code-arena-phone.service` with the
program's full path (`command -v code-arena`). It is written from what the program does and was not run on a server yet:

    [Unit]
    Description=Code Arena answers paired phones

    [Service]
    ExecStart=/usr/bin/code-arena phone serve
    Restart=always
    RestartSec=30

    [Install]
    WantedBy=default.target

Then `loginctl enable-linger`, and `systemctl --user enable --now code-arena-phone.service`; `code-arena phone status` says
whether it runs. Take it away with `systemctl --user disable --now code-arena-phone.service` before `phone off`: else it is
started every half minute and ends at once.

## When the phone does not find the computer

- **The network.** The phone has to be in the computer's network or VPN. By itself the computer answers on its private addresses alone
  (10.x, 172.16 to 172.31, 192.168.x, 100.64 to 100.127, which Tailscale uses, and fc00::/7), each by itself. A public
  address is not answered on by itself. Some networks at home or at work use numbers that count as public (172.10.x, say):
  there the Phones dialog offers the computer's address, and `code-arena phone status` says it; or write it into
  `phone.listen`. Do that only for a network of your own, never on a server in the internet. Nothing is announced in the network. For the way from
  outside use a VPN; do not forward the port in your router.
- **The firewall** of the computer may hold the port back: `ufw` or `firewalld` on Linux, the firewall in System Settings
  on macOS, Windows' own. Code Arena changes none of them. `code-arena phone status` names the port (TCP).
- **A changed address.** The phone learns the computer's addresses each time it connects. When all it knows are old,
  `code-arena phone add --again` shows the present ones for a phone that is paired; it does not pair again.
- **Windows** does not say which network an address is in: there the way to the internet and Tailscale's are answered on.
  Another VPN's address goes into `phone.listen`, and `phone status` names what was left out.
- **Networks of containers and virtual machines** (docker, libvirt and the like) are left out unless `phone.listen` names them.
- **A Wi-Fi with others in it**, in a café or an office: everybody there can see that a port is open. Without a paired
  phone's key none of them gets an answer.

The phone checks the computer by the key from the code, and the computer checks the phone by a key that never leaves the
phone's keystore. What goes between them is encrypted (TLS 1.3). How they speak is in
[phone-protocol.md](phone-protocol.md).

## What a phone may do, and what it never may

You choose on the computer when you allow a phone. Each right holds the ones above it.

| Right | What it lets through |
|---|---|
| Look | the list of sessions and work, history, search, following a run, the changed files, schedules and what they printed |
| Answer | also: allow a question once, deny it, choose one of the agent's options, stop |
| Work | also: write in a chat, answer the agent in your own words, see and change what waits there, a new chat or task in a folder you trust, pause or end a goal, stop a loop, run a schedule or an Arena agent that exists |

**A yes asks for your fingerprint or the screen lock, each time.** The sheet with the question is drawn by the app itself and
shows the whole command or change, not the model's words for it. The yes is signed for this very question: it is good for
no other. Allow can be pressed a moment after the question came (0.6 seconds) and once its end was on the screen, so that no question
comes under your finger while you press. A question
longer than 256 KB can only be denied on the phone. There is no Allow on a notice.

**A picture of the computer's screen is allowed at the computer alone.** The screen can show anything, and only who sits
before it sees what would be taken. When the agent asks for one ([trust.md](trust.md#a-picture-of-your-screen)), the phone
says that the question waits on the computer. It has no Allow for it, whatever the phone may do; you can deny it there. This
holds for a sub-agent's and a schedule's question too. The computer takes no such yes from a phone, an older app's
neither: that app shows the question without Allow and says that it is too long.

A new chat from the phone is always in the mode `ask`, and a new task only reads unless you say that it may change files. A
session in `yolo` can be read, followed and stopped from a phone and not written in, since there every command would run with
nobody asked; a message of a phone's that waits when a session goes into `yolo` is held. In `auto-edit` files are changed
without a question, as on the computer. A chat that is open in a terminal, a `-p` run, a task another agent gave, a schedule's
run at work, a window on another computer and a session of a folder you do not trust can be read only, and the phone says why.

A session nobody has open on the computer is opened for the phone by the process that answers it, three at most at one time. When
you open it on the computer meanwhile it goes on there and the phone stays with it; while a turn of the phone's runs, it is not
cut off for that: Code Arena says so, and you wait or stop it on the phone.

When you switch phones off, what a phone left waiting in a session does not begin: it is held until you continue or remove it at
the computer.

**Never, whatever you allowed:**

- "always" to a question, the mode of a session, permissions and settings;
- allowing a picture of the computer's screen;
- trusting a folder or adding one, hooks, extensions;
- sign-ins, providers, keys, a password for root;
- a terminal, `!` commands, words that begin with `/`;
- saving, renaming or deleting a file by hand;
- making or changing a schedule;
- updating Code Arena, letting in another phone, changing a phone's rights, ending the IDE.

The computer holds this, not the app: a list says what a phone's word may be, and everything else is refused.

## Arena on the phone

For the time the computer is off. Sign in on the phone, once:

- **With your name and password**, and the code of your second factor. Arena then makes a key for this phone alone, named
  `Code Arena on NAME xxxx (phone)`; the four signs tell two phones of one name apart. The password is not kept. The key
  may ask 20 times a minute and spend 10 dollars a month, or what you say there.
- **With a key you made in Arena** (Your account, API keys), for those who sign in through their company. It has the limits
  you gave it there, and the app cannot see them: give it a monthly one.

**What that key can do:** all that the key of the program on your computer can. It reads and writes all your chats in Arena
and spends your credit, and it could also read and change your memories and skills there. The app uses the chats and the
models alone, but Arena has no key that can do less. That is why it has a limit of money. On the phone it is kept only
encrypted by the phone's keystore. The computer never gives the phone its own key.

**The connection to Arena** is https only, and no redirect is followed. Arena has two names: `DOMAIN`, which you type, and
`gateway.DOMAIN` beside it. Its certificate has to be good for both. An Arena in your own network often has names that no
phone can find, and a certificate that no phone knows. For both there is **Connection**: in the sign-in under Arena's address,
and in the app's settings, where it can be changed while you are signed in.

- **IP address**: of the computer Arena runs on, such as `192.168.1.20`. Both names are then looked for there. The
  certificate is still checked for the names, so another machine at that address is refused.
- **Certificate**: from a file, or its text pasted: that of the CA (certificate authority) that made Arena's, or the
  server's own when it is self-signed. PEM or DER, 64 KB at most. Of a whole chain the CA on
  top is taken; a file with several that do not belong together is refused. The app shows whom it is for, who made it,
  until when it is good and its SHA-256, and it counts only once you have pressed **Use it**. It counts for this Arena
  alone. One that is expired is refused, and one whose time ends later stops counting soon after. A certificate that
  is not marked as a CA counts as the server's own and vouches for no other. A file with a private key in it is refused,
  and nothing of it is kept: that key belongs on the server and nowhere else.

In the settings **Save and try it** connects to both names and sends nothing. What does not work stays as it was, unless you
press **Keep it all the same**, for an Arena that is off just now.

If the phone is paired with a computer that uses the same Arena, the app takes both from there by itself, and says so. What you
set yourself stays, and the computer's certificate can be had back with one press. Of a computer's file the one certificate
that is shown counts, as of your own. Once you are signed in, a certificate the computer names later is offered, and counts
when you take it.

If you gave no certificate and nobody on the phone knows who made Arena's, the app shows the SHA-256 of its CA, or of the
server's own when it is self-signed, and waits. Nothing was sent until then, not your name either. Trust it only when the number
is the same as that of the file on the machine where you have it:

    openssl x509 -in FILE -noout -fingerprint -sha256

A computer whose Code Arena uses this Arena already says it too: `code-arena phone status` prints the SHA-256 of the CA it
trusts for it, as the app shows it. It prints none where that is the system's own.

An Arena that does not send its CA along cannot be compared so, and is refused: give the CA's file under Connection, or pair a
computer that uses this Arena first, which brings it.

### Trying it in your own network

With an Arena on a computer beside you, say at `192.168.1.20`, that you call `arena.home`:

1. Make a certificate for its two names, and give it with its key to the server that answers for Arena:

       openssl req -x509 -newkey rsa:2048 -nodes -days 365 -keyout arena.key -out arena.crt \
         -subj "/CN=arena.home" -addext "subjectAltName=DNS:arena.home,DNS:gateway.arena.home"

2. Bring `arena.crt` to the phone, or its text. **Never `arena.key`.**
3. In the app: **Sign in to Arena**, `arena.home` as its address, and under **Connection** the IP address `192.168.1.20` and the
   certificate.
4. Compare the SHA-256 it shows with what this says of `arena.crt` on the computer, and press **Use it**:

       openssl x509 -in arena.crt -noout -fingerprint -sha256

The names after `subjectAltName` are what counts. A certificate made without that part, with the name after `CN` alone, is taken
by no program as a server's own, and the app says so when it sees one.

The phone has to be in the same network. No name has to be known to your router, and nothing is changed in Android's settings.

An Arena cannot be used by its number alone: `192.168.1.20` in the place of its name is not taken, as there is no `gateway.` of a
number. The app then offers to move the number to the IP address, and you give the name.

The app takes the certificates that came with Android, from the system's own folder. **One you switched off in Android's
settings is still trusted by the app**, and one you added there by hand is not.

What is different from the computer: no tools, files or pictures; no notice when such a chat has an answer while the app is
closed. Words you send while an answer comes wait and go one after the other. After Stop, a broken line or a new start of the
app they are held until you press Continue.

**Signing out** on the phone takes the key back in Arena. When Arena cannot be reached, the app names the key: delete it
there under Your account, API keys.

## Notices

- With [`notify.push`](notices.md) and the ntfy app on the phone you are told when a run waits, ends or fails. A press on such
  a notice opens Code Arena on what waits. The link says `codearena://waiting` and no more: not which session, no words. That the
  ntfy app opens it was not tried on a phone yet.
- **The app itself does not tell you when a run waits or ends.** Half a minute after you leave it, it lets its line to the computer
  go, and it comes back when you open it.
- While an answer of Arena's comes, the app goes on behind other apps with a lasting notice, six hours at most. It says "Something of
  yours is running" and never what, also on a locked screen. Wiped away (Android 13 and later), the app goes on no longer: what
  came of the answer is kept.
- When the computer is off nobody tells you anything, not that it went off either.

Phone makers stop apps in the background in ways of their own, and how yours does was not tried: a notice may come late.

## What the app asks Android for

| Permission | What for |
|---|---|
| Internet, and to see whether there is a network | the computer and your Arena, and to look for the computer again at once when the network changes |
| Camera | to read a pairing code; asked for when you first do that, and not needed if you paste the code |
| Fingerprint, face or screen lock | for each yes, and to open the app after it locked itself |
| Notices | the lasting one above |
| A foreground service (for data), and to keep the phone awake | to go on behind other apps while something of yours runs, with that notice; at no other time |
| To hide what other apps draw over it (Android 12 and later) | so that none lies over a question, the digits or a password. On Android 11 the app takes no touch there while another app is drawn over it |

In Android's own names: `INTERNET`, `ACCESS_NETWORK_STATE`, `CAMERA`, `USE_BIOMETRIC`, `POST_NOTIFICATIONS`,
`FOREGROUND_SERVICE`, `FOREGROUND_SERVICE_DATA_SYNC`, `WAKE_LOCK`, `HIDE_OVERLAY_WINDOWS`. It does not ask for your files, your
place, your contacts or the microphone.

## What is kept on the phone

- The last list, the last 10 turns of the 30 newest sessions and those of each session you opened, so that they can be read
  without a network. 100 MB at most; what was not looked at for longest goes first.
- What you wrote and did not send, and answers of Arena's that are not in Arena yet.
- Arena's address, and the IP address and the certificate you gave for it. A certificate is no secret.
- Arena's key, encrypted, and the two keys of the pairing, which cannot be read out of the phone's keystore.

The app's settings have a switch for the copies. Off, they go at once and none is written any more. What you wrote and nobody
else has stays until it is sent. **Forget everything** there takes all of it off the phone, with the computers and Arena's key.

All of it is in the app's own folder, which other apps cannot read, and is left out of Android's backup and of a move to a
new phone: pair the new one, and sign in there. The app sends nothing to us, and no log leaves the phone by itself.

## A lost or stolen phone, and taking back

Do both, as soon as you can:

1. On the computer: `code-arena phone remove NAME`, or the bin beside its name in the Phones dialog. Its line ends at once, and it
   cannot connect again.
2. In Arena, if the phone was signed in there: Your account, API keys, delete `Code Arena on NAME xxxx (phone)`. **The first
   step does not do this**: Arena's keys are not the computer's to take back.

A phone that was removed wipes what it kept of that computer as soon as it hears of it, and **not before**: at once when it is
connected, else when it next reaches the computer. Its chats in Arena stay. **One that never comes online again keeps its copies**,
behind the phone's screen lock and the app's own.

**Remove a lost phone by its name, and not with `--all`.** `code-arena phone remove --all` takes every phone away and gives the
computer a new key, so that no old code or pairing holds. A phone that is connected then hears it and wipes. One that is away meets
a computer with another key later, which is a stranger to it: it says nothing there, is told nothing it could believe, and wipes
nothing. So remove the lost one by its name first, and wait with `--all` until it is no longer needed.

The other way round, a phone also wipes, and has to be paired anew, when the computer it is paired with has lost its list of phones.

What somebody with the phone can do until then:

| The phone | |
|---|---|
| locked | nothing: the keys are in its keystore, and notices on the locked screen hold no words |
| unlocked, in their hand | read what is open. The app locks itself after 5 minutes away, and when it is started again, and wants the screen lock then. With Work: write into chats, in which commands still ask (in `auto-edit` files are changed without asking). Write through Arena, up to the key's limit. No yes, which wants the fingerprint or screen lock |
| unlocked, and they know the screen lock | everything you can: to the app they are you. Only the two steps above end it |
| taken over whole (rooted, or an app that may operate the screen) | the same. Nothing in our app can hold against that; what holds is the rights you gave the phone and the mode of each session |

Give a phone only Look, or Look and Answer, when that is all you use it for.
