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

On the computer, in the window: Settings, **Phones**. Or in a terminal, on any computer:

    code-arena phone on          # paired phones can connect from now on
    code-arena phone add         # shows a code, and asks you about the phone that reads it
    code-arena phone list        # the phones, what each may do, when it was last here
    code-arena phone status      # whether it is on, on which addresses and port, how many are connected
    code-arena phone remove NAME # that phone cannot connect any more
    code-arena phone off         # none can, and nothing listens; the pairings are kept

1. The computer shows a code to photograph, with the same thing as text for a phone without a camera. It is good for one
   phone and two minutes.
2. Read it with the app, or paste the text there. The phone shows six digits.
3. The computer shows the phone's name and six digits too, and asks what the phone may do. **Compare the digits**: if they
   are not the same, somebody else read your code first; do not let that phone in. If they are, press Allow on the computer.

Closing the digits on the phone, or a line that breaks while the computer asks, uses the code up: make a new one. So do two
phones that come with one code; neither is let in. At the very moment you press Allow while the phone closes the digits,
the computer can end up with a phone in its list that is not paired on the phone's side. It can do nothing there: remove it.

A phone that was not here for 30 days is asked about again on the computer before it is let in, with no more than the rights
it had.

### What runs on the computer

One small process answers the phones, on a port of its own that stays the same. It is started by `phone on`, by the IDE, and
when you log in (`phone.atLogin`, on). It ends with `phone off`. `code-arena uninstall` ends it and takes it out of the login;
the next `code-arena install` puts that back.

| Setting | At first | |
|---|---|---|
| `phone.enabled` | `false` | whether paired phones can connect. An administrator can keep it off ([trust.md](trust.md)) |
| `phone.listen` | `[]` | the addresses or networks to answer on; empty: the private ones |
| `phone.atLogin` | `true` | started when you log in, while `phone.enabled` is on |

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

- **The network.** The phone has to be in the computer's network or VPN. The computer answers on its private addresses alone
  (10.x, 172.16 to 172.31, 192.168.x, 100.64 to 100.127, which Tailscale uses, and fc00::/7), each by itself. A public
  address is never answered on, also when `phone.listen` names it. Nothing is announced in the network. For the way from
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
| Work | also: write in a chat and see what waits there, a new chat or task in a folder you trust, pause or end a goal, stop a loop, run a schedule or an Arena agent that exists |

**A yes asks for your fingerprint or the screen lock, each time.** The sheet with the question is drawn by the app itself and
shows the whole command or change, not the model's words for it. The yes is signed for this very question: it is good for
no other. A question longer than 256 KB can only be denied on the phone. There is no Allow on a notice.

A new chat or task from the phone is always in the mode `ask`. A session in `yolo` can be read, followed and stopped from a
phone and not written in, since there every command would run with nobody asked. In `auto-edit` files are changed without a
question, as on the computer. A chat that is open in a terminal, a `-p` run, a task another agent gave and a window on
another computer can be read only.

**Never, whatever you allowed:**

- "always" to a question, the mode of a session, permissions and settings;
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

**The connection to Arena** is https only, and no redirect is followed. A private Arena's name is often known to its own
computer alone; then give the number of that computer as its network address. The certificate is still checked for Arena's
name, for `DOMAIN` and for `gateway.DOMAIN`, so another machine at that address is refused.

If nobody on the phone knows who made Arena's certificate, the app shows the SHA-256 of its CA and waits. Nothing was sent
until then, not your name either. Trust it only when the number is the same as that of your Arena's CA file, on the machine
where you have it:

    openssl x509 -in CA-FILE -outform DER | openssl dgst -sha256

A computer whose Code Arena uses this Arena already says it too: `code-arena phone status` prints the SHA-256 of the CA it
trusts for it, as the app shows it. It prints none where that is the system's own.

An Arena that does not send its CA along cannot be compared so, and is refused: pair a computer that uses this Arena first,
which brings the certificate.

The app takes the certificates that came with Android, from the system's own folder. **One you switched off in Android's
settings is still trusted by the app**, and one you added there by hand is not.

What is different from the computer: no tools, files or pictures; no notice when such a chat has an answer while the app is
closed. Words you send while an answer comes wait and go one after the other. After Stop, a broken line or a new start of the
app they are held until you press Continue.

**Signing out** on the phone takes the key back in Arena. When Arena cannot be reached, the app names the key: delete it
there under Your account, API keys.

## Notices

- With [`notify.push`](notices.md) and the ntfy app on the phone you are told when a run waits, ends or fails. A press on such
  a notice opens Code Arena on what waits. The link says `codearena://waiting` and no more: not which session, no words.
- **Keep watching** on a run keeps the app's own line to the computer open until the run ends, six hours at most, with a
  lasting notice that says none of your words. No server is needed for it.
- On a locked screen a notice of the app says only that something waits.
- When the computer is off nobody tells you anything, not that it went off either.

Phone makers stop apps in the background in ways of their own, and how yours does was not tried: a notice may come late.

## What is kept on the phone

- The last list, the last 10 turns of the 30 newest sessions and those of each session you opened, so that they can be read
  without a network. 100 MB at most; what was not looked at for longest goes first.
- What you wrote and did not send, and answers of Arena's that are not in Arena yet.
- Arena's key, encrypted, and the two keys of the pairing, which cannot be read out of the phone's keystore.

The app's settings have a switch for the copies. Off, they go at once and none is written any more. What you wrote and nobody
else has stays until it is sent. **Forget everything** there takes all of it off the phone, with the computers and Arena's key.

All of it is in the app's own folder, which other apps cannot read, and is left out of Android's backup and of a move to a
new phone: pair the new one, and sign in there. The app sends nothing to us, and no log leaves the phone by itself.

## A lost or stolen phone, and taking back

Do both, as soon as you can:

1. On the computer: `code-arena phone remove NAME`, or Settings, Phones. Its line ends at once, and it cannot connect again.
2. In Arena, if the phone was signed in there: Your account, API keys, delete `Code Arena on NAME xxxx (phone)`. **The first
   step does not do this**: Arena's keys are not the computer's to take back.

`code-arena phone remove --all` takes every phone away and gives the computer a new key, so that no old code or pairing holds.

A phone that was removed wipes what it kept of that computer as soon as it hears of it, and **not before**. It hears of it when
it next reaches the computer. A phone that is off, or in no network, still has its copies.

What somebody with the phone can do until then:

| The phone | |
|---|---|
| locked | nothing: the keys are in its keystore, and notices on the locked screen hold no words |
| unlocked, in their hand | read what is open. The app locks itself after 5 minutes away, and when it is started again, and wants the screen lock then. With Work: write into chats, in which commands still ask (in `auto-edit` files are changed without asking). Write through Arena, up to the key's limit. No yes, which wants the fingerprint or screen lock |
| unlocked, and they know the screen lock | everything you can: to the app they are you. Only the two steps above end it |
| taken over whole (rooted, or an app that may operate the screen) | the same. Nothing in our app can hold against that; what holds is the rights you gave the phone and the mode of each session |

Give a phone only Look, or Look and Answer, when that is all you use it for.
