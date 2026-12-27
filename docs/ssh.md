# Working on another computer, over SSH

You sit at your own computer and see the window there. The folder, the files, the terminal, git, the language servers
and everything the agent runs are on the other computer. Close the lid, or lose the network: the commands there go on,
and the window takes the work up again where it is.

The other computer is called the **host** here. `sara@devbox` stands for "the user sara on the computer devbox": put
your own in its place.

- [What runs where](#what-runs-where)
- [Before the first time](#before-the-first-time)
- [The first time, step by step](#the-first-time-step-by-step)
- [What you may be asked](#what-you-may-be-asked)
- [A key, so that nothing is asked](#a-key-so-that-nothing-is-asked)
- [Hosts that need more: a port, a key of their own, a jump host](#hosts-that-need-more-a-port-a-key-of-their-own-a-jump-host)
- [Without internet](#without-internet)
- [Who asks the model](#who-asks-the-model)
- [What goes over the line, and what never does](#what-goes-over-the-line-and-what-never-does)
- [What a host can do to you, and what it cannot](#what-a-host-can-do-to-you-and-what-it-cannot)
- [The programs your terminal finds there](#the-programs-your-terminal-finds-there)
- [Ports](#ports)
- [When the connection drops](#when-the-connection-drops)
- [What is put on the host, and how to remove it](#what-is-put-on-the-host-and-how-to-remove-it)
- [When something stops](#when-something-stops)
- [Which systems, and what was tried](#which-systems-and-what-was-tried)
- [What it does not do](#what-it-does-not-do)

## What runs where

| On your computer | On the host |
|---|---|
| The window, its colours and fonts, your keys | The folder and its files; saving writes there |
| ssh, and what you type into its questions | The terminal, tasks, tests, the debugger, git |
| Your Arena sign-in, and the asking of the models, unless you choose otherwise | The agent and each command it runs, language servers, the session with its history |
| Updates of Code Arena, phones, the PET | Settings of the folder and of the program there: tab size, format on save, the agent's |

## Before the first time

You need three things.

1. **The host's name or address, and your user name there.** Whoever looks after the host has given you these, often as
   `sara@devbox` or `sara@192.0.2.10`.
2. **A way to sign in there**: a password, or a key. The same as for `ssh` in a terminal.
3. **ssh on your computer.** Linux and macOS have it. On Windows it is a part of the system that can be switched off:
   *Settings › System › Optional features › OpenSSH Client*. To look, type `ssh -V` in a terminal: it says its version.
   8.4 or later is best ([why](#when-something-stops)).

The host needs an SSH server, as each computer has that you can sign in to with `ssh`. It does **not** need Code Arena,
an administrator, the internet, or a sign-in to Arena.

If you want to know first whether the way there works, type this in a terminal of your own computer:

    ssh sara@devbox

If that signs you in, Code Arena can too. `exit` leaves again.

## The first time, step by step

1. **File › Connect to SSH Host...** (also in the status bar at the bottom left, in an editor with nothing open, and in
   the command palette, Ctrl+Shift+P). Type `sara@devbox` and press Enter. With another port than 22:
   `sara@devbox:2222`. Hosts and folders you used before are in the list, and so are the hosts of your `~/.ssh/config`.

   A new window opens, with `[SSH: sara@devbox]` in its title. It shows how far it is: *Connecting · Signing in · Code
   Arena there · Folder*. From a terminal, `code-arena ide --ssh sara@devbox` opens the same window.
2. **"Is this really devbox?"** Your computer has not met this host. The question shows the host's key, a line that
   begins with `SHA256:`. Whoever looks after the host can tell you what it should be. If it is the same, press
   **Connect**. If you cannot find out and the network is not one you trust, press **Cancel**.
3. **Your password on devbox.** Not the one of your own computer, and not Arena's. Nothing you type is shown but dots.
   It goes to ssh and is not saved.
4. **"devbox has no Code Arena".** Press **Send It**. The build for that host is downloaded from GitHub to *your*
   computer (about 18 MB for Linux, 30 MB for macOS), checked, and sent over the connection to `~/.code-arena/bin` on
   devbox. The tick under it, off, lets the agent there use Arena's tools as well
   ([what that means](#who-asks-the-model)).
5. **Choose the folder** to work in. Type a path, or walk with Enter; `..` goes up. **New Folder...** makes one.
6. **Do you trust the folder?** The same question as on your own computer: a folder's own settings, tasks and hooks can
   start programs.
7. **Work.** The status bar says `SSH: sara@devbox`. A terminal you open (Ctrl+`) is a terminal of devbox.

The next day only 1, 3 and 7 are left; with a key, only 1 and 7. After an update of Code Arena the window sends the new
build there by itself: you said yes to that host once.

To leave, close the window. To work on your own computer beside it, open another: windows on hosts and here do not mind
each other.

## What you may be asked

Each question is ssh's own, shown in the window. The title says which host or which key it is about.

| You see | What it is | What to do |
|---|---|---|
| "Is this really devbox?" | The host's key, not seen before | Compare it, then **Connect** |
| "Password for sara@devbox" | Your password there | Type it. The tick **Use it again if the connection drops, until this window closes** keeps it in memory, not on the disk |
| "Passphrase for the key ..." | The words that lock a key file on your own computer | Type them. The same tick |
| "sara@devbox asks: ..." in a box that looks different | The host's own words: a code from your phone, a second password, a notice | Type what **that host** is to have, and nothing else. A host can write here whatever it likes. It is never kept |
| "Touch your security key" | A key of the kind you touch | Touch it. The words go away by themselves |

- **A wrong password** is asked again. After three, ssh gives up and the window says so.
- **Cancel** ends the connecting at once. Nothing was changed on the host.
- Many hosts give up when a question stays open for about two minutes. Press **Reconnect** and answer again.
- Some hosts ask for the password in their own words. Then the box is the host's, and the password cannot be kept for a
  dropped connection. A key helps there.

## A key, so that nothing is asked

A key is a pair of files on your computer. The host gets the public half; the private one stays. You do this once, in a
terminal of your own computer:

    ssh-keygen -t ed25519                # Enter for the place; then a passphrase, twice
    ssh-copy-id sara@devbox              # asks for your password on devbox, one last time
    ssh-add                              # asks for the passphrase, and remembers it until you log out

On Windows there is no `ssh-copy-id`. In PowerShell this does the same:

    type $env:USERPROFILE\.ssh\id_ed25519.pub | ssh sara@devbox "mkdir -p ~/.ssh && cat >> ~/.ssh/authorized_keys"

and `ssh-add` needs the service *OpenSSH Authentication Agent* to run.

With the key held by `ssh-add` nothing is asked any more, and a dropped connection comes back by itself.

## Hosts that need more: a port, a key of their own, a jump host

Write them into `~/.ssh/config` on your computer (`C:\Users\YOU\.ssh\config` on Windows). It is a plain text file, and
what it says holds for `ssh` in a terminal and for Code Arena alike:

    Host devbox
        HostName 192.0.2.10
        User sara
        Port 2222
        IdentityFile ~/.ssh/id_ed25519

    Host inner
        User sara
        ProxyJump sara@gate.example.com

Now `devbox` is enough to type, and it is in the list. `inner` is reached through `gate.example.com`, for a host that
only that one can see; each question says which of the two it is about.

Code Arena never writes to that file, to your keys or to `known_hosts`. (ssh itself writes a host's key to `known_hosts`
when you press **Connect**.)

## Without internet

**On the host**: nothing changes. The build and the models come over your connection. What programs there fetch by
themselves, packages say, or a language server's download, does not work, as it would not in a terminal there.

**On your computer**: the window cannot download the build and names the file it needs and the folder to put it in.
Get `code-arena-VERSION-linux-x64-static.tar.gz` (or the one it names) from the
[releases page](https://github.com/Binchitects/code-arena/releases) on a computer that has internet, with `SHA256SUMS`
beside it, put both in that folder and press **Try Again**.

**With an Arena of your own that forbids GitHub** (`update.github` off, or a program pinned to your Arena's
certificate): nothing is asked of GitHub, and the window says what to put where, as above.

## Who asks the model

The agent works on the host, but somebody has to ask the model. As it comes, that is **your computer**: the host hands
the request over the line, your computer adds your key, asks, and hands the answer back. So the host needs no sign-in
and no way to Arena, and your key never gets there.

**Model for This Host...** (a click on `SSH: sara@devbox` in the status bar) has five choices, kept for each host:

| Choice | Good when | What it means |
|---|---|---|
| **Through this computer: models** (as it comes) | nearly always | The agent there waits while your computer sleeps or the line is down. Its commands go on |
| **Through this computer: models and Arena's tools** | the agent there needs web search, Core Intel, your memory or old chats | A bad host could read those too, while the window is open |
| **Lend this computer's key to the host** | a long task is to work on while your computer sleeps, and the host has no sign-in | Whoever rules that host can read the key and use it after the window has closed. The host must reach Arena itself |
| **The host's own login** (as it comes where the host has one) | the host is yours, and has a way to Arena | It works on alone, with its own sign-in |
| **None** | you want the editor alone | No agent there |

The status bar's tip says which is used, and how many requests this host has made since the window opened. What an open
window asks by itself every few minutes (the list of models, your settings in Arena, its announcements) is not counted.
If the number grows while you do nothing and no task runs there, close the window and ask yourself why.

What is not there in a window on a host: the list of your old chats in Arena and the search in them, and changing what
outlives the window (agents, schedules, projects, skills in Arena). Do these in a window on your own computer. Chats
begun on the host are kept in Arena as always, and are not where `arena.syncChats` is off on your computer or on the host.

## What goes over the line, and what never does

There is one connection for each window, made by the `ssh` of your computer, and one sign-in. All of it is encrypted
by ssh.

**It carries:** the build, once for each version; what you type in the editor, the chat and the terminal, and what they
show; files you open, save or attach; the questions to the models with what the agent put into them, and the answers;
the ports you open.

**It never carries**, unless you chose to lend the key: your Arena key. And never at all: your password on other
computers, your private keys, your `~/.ssh/config`, your settings, other folders or chats of your computer.

**What you type into a question** goes from the box to ssh. It is in no file, no log, no command line and no message to
the agent. With the tick it stays in the memory of this window's process, for that one host, until the window closes.

## What a host can do to you, and what it cannot

This matters when other people rule the host: its administrators, or somebody who has broken in.

It **cannot** take your Arena key along, reach files on your computer, start a program here, open a page or a port here
without your click, or read your password for another host.

A file of the host's that you open "with the system" is copied here and opened only when it is a picture, sound, video,
PDF, office document without macros or plain text. Any other kind could run on your computer, so it is not opened.

What it says has an end: a message of more than 256 MB ends the connection, and the window says why.

It **can**, while the window is open:

- see all that happens in the folder there, as whoever rules a computer can;
- ask models through your computer, at your cost, and read the chats of this host. With Arena's tools ticked: use these
  as the agent could, old chats and memories included. It ends when the window closes;
- read what a session reads of your Arena account as it begins: your name there, your settings and skills, and your
  projects with their people, their tasks and the titles of their chats. Not what the chats say;
- have what you type into **Sign In on devbox**. That box signs the host in to Arena by itself, so your Arena password
  goes to the host. Use it only on a host that is yours; **Sign In on This Computer** keeps the password here;
- write what it likes into its own questions. They are in the box that says "sara@devbox asks": a passphrase of
  yours never belongs there.

Two limits of any computer:

- A program that runs as you on **your** computer, outside the agent's sandbox, could read other programs' memory and so
  what you type, as it could watch your keyboard. On Windows the place where ssh hands its question over cannot be
  hidden from other programs of yours; a word made for that one question guards it.
- A page of the host that you open through a port is, for your browser, a page at `127.0.0.1`. Browsers do not keep
  cookies of different ports apart, so it can see those of other pages at `127.0.0.1`. That is so with every port opened
  over SSH.

## The programs your terminal finds there

`ssh` starts programs on a host with a short PATH, without what `~/.bashrc`, `~/.zshrc` or `~/.profile` add: cargo, nvm,
pyenv and their like. So Code Arena asks your login shell there for its variables as a session begins, and the agent,
tasks and language servers find what your terminal finds. After a change to those files, close the window and open the
folder again.

The shell gets 5 seconds. If it takes longer or says nothing, the session begins without, and the window says "... the
agent, tasks and language servers have the short PATH that ssh gives". The usual reason is a line that needs a person
before it: one that starts `tmux`, `fish` or `zsh`, or asks something. Put it behind a look at a variable that is there
only then:

    [ "$CODE_ARENA_LOGIN_ENV" = asking ] || exec tmux

What the shell prints is thrown away, and its variables are written down nowhere. Not taken over: those that begin with
`SSH_`, and `TERM`, `PWD`, `OLDPWD` and `SHLVL`. If your `~/.bashrc` starts an ssh-agent there, the agent's commands do
not know of it; an agent brought along by `ForwardAgent yes` in your `~/.ssh/config` they do know.

## Ports

Start a web server there, in the terminal, by a task or by asking the agent, and the window says "devbox listens on port
5173", with **Open in Browser**, **Forward** and **Not for This Folder**. Forwarded, the page is at an address of your
own computer. A click on a `http://localhost:5173` in the terminal or the chat does the same. The Ports view has them
all, with **Forward a Port...** for one that was not noticed. Nothing opens by itself, and only your own computer can
reach a forwarded port.

- Listed are the ports of programs that this window started, however deep, at the host's `localhost` or at all its
  addresses. Other people's programs there are not looked at.
- Offered is a port only when it was there for a moment, was started in a terminal, a task or a command, and is not a
  number the system picked (above 32767 on most Linux hosts), as a test's server has.
- On a macOS host the ports are asked of `lsof`, and a server that left the program that started it is not found. A
  Windows host says nothing of its ports. **Forward a Port...** works in both cases.
- A forward ends with its window.

It works on hosts whose ssh forbids forwarding, too: the ports go inside the session's own connection.

## When the connection drops

The network went, the lid was closed: the window says so and connects again by itself where nothing must be asked, that
is with a key that `ssh-add` holds or a password kept by the tick. Else it says "devbox asks for your password again",
and waits for **Reconnect**. No box opens by itself.

What happens on the host meanwhile:

- commands, terminals and servers go on, for up to 60 minutes (`remote.keepAfterDrop`, on the host);
- the agent's commands go on, but **the model waits for your computer**. With the host's own login, or a lent key, the
  whole task works on;
- nothing is approved by itself, and nothing runs twice.

What you type in the editor stays. The details are in [reliability.md](reliability.md#remote-window-ssh).

## What is put on the host, and how to remove it

| Where | What |
|---|---|
| `~/.code-arena/bin/code-arena-VERSION` | The program. Older versions that nobody runs are cleared away after 30 days |
| `~/.local/share/code-arena` | Sessions, history, copies for undoing, logs of the folders you worked on there |
| `~/.config/code-arena` | Settings you changed for that host, and its own sign-in if you made one |
| `.code-arena` in the folder you opened | The project's settings, made the first time any folder is opened, there as on your own computer. `git` sees it: leave it out of a commit if your project does not want it |

Nothing is put anywhere else, nothing needs an administrator, and nothing starts by itself when the host does. To take
it all away, close your windows there first, then on the host:

    rm ~/.code-arena/bin/code-arena-[0-9]*
    rm -r ~/.local/share/code-arena ~/.config/code-arena     # sessions and settings, for good

If Code Arena was also installed there by itself, for use in a terminal, the second line takes its sessions and
settings too.

On your own computer, what is remembered of a host is its system, the folders you opened and which chats are its own:
no password and no key.

## When something stops

The window always says why. **Show Log** has ssh's whole answer. What you may see, and what helps:

| It says | It means | Do this |
|---|---|---|
| ... is not a host this computer can find | The name is wrong, or known only inside a VPN | Look at the spelling; switch the VPN on |
| ... could not be reached | No answer at that address and port | Is the host on? Is it another port (`sara@devbox:2222`)? A firewall? |
| The key of devbox is not the one this computer knows | The host was installed anew, **or somebody is between you and it** | Ask whoever looks after it. Only if it was installed anew: the command shown removes the old key, then **Reconnect** |
| ... did not let you in | The user name, the password or the key is not one the host takes | Try `ssh sara@devbox` in a terminal. If that fails too, it is between you and the host |
| This computer's ssh ... cannot ask through a window | ssh is older than 8.4 | Update it, or use [a key held by ssh-add](#a-key-so-that-nothing-is-asked) |
| devbox stopped waiting for the answer | A question was open too long | **Reconnect** |
| Permission denied, with `mkdir` or a path | Your home folder there cannot be written, or is full | Ask the host's administrator |
| The program was put there but may not run in that folder | The home folder forbids programs (`noexec`) | Ask for a folder where programs may run |
| ... It ended so 3 times | Code Arena there starts and ends at once; its last words are shown | Mend what they name, then **Reconnect** |
| Another window took this session up | The session is open in another window | **Reconnect** takes it back here |
| Not signed in to an Arena, on your computer or on this host | Nobody can ask a model | The button at the top signs in on your computer; the host needs nothing |
| Your computer, which asks the models for this host, could not ask the gateway | *Your* computer has no way to Arena | Your network or VPN; then send the message again |
| This host could not ask the gateway for its models | The host asks by itself and has no way to Arena | **Model for This Host... › Through this computer** |
| ... have the short PATH that ssh gives | [The login shell there did not answer](#the-programs-your-terminal-finds-there) | The line to put before what holds it up |
| Operation not permitted, on a Mac's Documents, Desktop or Downloads | macOS keeps these from what ssh starts | On that Mac: *System Settings › General › Sharing › Remote Login › Allow full disk access for remote users* |

## Which systems, and what was tried

Your own computer may run Linux, macOS or Windows. The host:

| Host | |
|---|---|
| Linux, x64 or arm64, any distribution | Yes. Sessions go on when the connection drops |
| macOS | Yes |
| Windows | Not yet, unless the window offers it: a host it cannot use is said to be one |

**Tried by a person** so far: nothing of 2.14's way of connecting.

**Tried by a machine only**, on Linux with OpenSSH 10.2, against real sshds on the same computer: signing in with a
password (wrong, then right), a key, a passphrase and a second factor; a new host's key and a changed one; Cancel; sending
the build to a host with no internet that forbids port forwarding; the way through the window from the first question to an
edited file, a command of the agent's and an open port; the program there finding what bash's and Alpine's shell files
add; a shell that hangs; ports listed, offered and refused; a host with no sign-in; a connection cut (in an answer too),
silent for 90 seconds, or ended by the host. The checks are `scripts/quality/ssh_drop.sh` and `scripts/quality/ssh_ask.sh`;
once a week they are to run at GitHub too, on Linux and in part on a Mac.

**Not tried**: two computers with a real network between them; zsh, fish and tcsh as login shells there; an ssh before
8.4; a Mac as the host.

## What it does not do

- The page in the browser and the chat in a terminal have no `--ssh`. For these sign in with `ssh` and run `code-arena`
  there.
- Extensions are fetched by the host itself: with no internet there, they are not.
- Each window signs in for itself, two on the same host as well.
- Files cannot be dropped from your desktop into the Explorer. Attach one to a message, or use `scp`.
- Containers and WSL are not hosts of this kind. Run Code Arena inside them, or an SSH server.

The VS Code extension has its own way to other computers: VS Code's Remote SSH starts it there
([vscode-publishing.md](vscode-publishing.md)).
