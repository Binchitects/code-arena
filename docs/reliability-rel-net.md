# Reliability: network outages

What Code Arena does when the network or a server is away.

## After a restart

The servers that have answered a model request (scheme, host and port) are written to `reached-servers` in the data
folder. A name that does not resolve, or a certificate that is not trusted, at one of those servers is waited for as an
outage (`agent.outageWait`). At a server that never answered it still ends the request after a few tries.

## Offline start

When the models cannot be listed, the list kept from the last answered listing is used, and said.

## A silent model server

`agent.stallTimeout` (seconds, default 900, at least 30) is how long a server may send nothing. When part of an answer
was already shown, the part is kept and the model is asked to carry on, as for a dropped stream.

## Unsent chat messages

A session kept with a chat in Arena is noted in `chat-backlog/` of the data folder. A later start with chat sync on
sends what such sessions of the same Arena still lack, in the background. It leaves alone sessions that are open, and
tries again while Arena is out of reach. Sessions from before these notes are sent when they are opened again.

## Push notices

A push that did not get through (no network, no answer, 408, 429, a server error) is kept in `notices-unsent/` of the
settings folder, without the address or token. It is tried again while the process lives, at the next start that has
notices set, and at `schedule due`, marked "(sent late)". After a day it is dropped. Desktop notices are not kept.

## Remote window (SSH)

While a turn runs, a silent link is waited for 60 s before it is taken as dropped (15 s otherwise). A link that does
drop still ends the session on the host and stops the turn; the session then offers Continue. Keeping the turn running
on the host and attaching to it again is not done.
