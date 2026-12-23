# Reliability: the session store and backups

## A message that cannot be saved

A message is tried again briefly when the cause may pass (a full disk, another program's lock). If it still cannot be
written, the turn stops: no further tool runs and the model is not asked again. The error says so in the terminal, the
IDE and the other faces. A call of the same answer that had not run is answered "Not run".

What was not saved is held in memory, in order, and written first once the store takes writes again. It is lost if
Code Arena is closed before that. While messages are held, a compaction is not written.

`-p` ends with exit code 6 and `exit_reason` `unsaved`. With `--keep-going`, a cause that may pass is waited for (looked
at every 10 seconds, within `--max-seconds`), and the task then goes on in the same session.

## A newer store

A `sessions.db` of a newer version is refused with a message saying to update. Its files are left as they are. Versions
released before this change still move such a store aside.

## Snapshots and salvage

Once a day, when a program opens the store, it is checked in the background (`PRAGMA quick_check`) and, if it passes,
copied to `backups/` in the data folder. The three newest copies are kept. A copy is also made before an upgrade of the
store. A program that ends before the copy is done leaves it to the next one. A session you delete stays in the copies
until they age out.

A store that cannot be opened, or that the check or a write found damaged, is salvaged the next time it is opened while
no other program has it open. The rows that can be read go into a new store. If some cannot be read, the newest copy
fills them in, which can bring back sessions deleted since. The damaged files (with `-wal` and `-shm`) are moved into a
`damaged-DATE-TIME` folder, and the next session opened says what happened.

## Backup and restore

`code-arena backup [FILE]` writes a zip of the settings folder and of your part of the data folder: a consistent copy of
the session store, stored results, undo copies, memory, history, unsaved editor text, trust decisions and plugins. Logs,
caches, downloads and browser profiles are not in it.

Without `--with-secrets`, `credentials.json` is left out, and keys and tokens written in the settings folder's JSON
files (`env`, `headers`, the push address, values named token, key, secret or password) are replaced by a note that
they were left out. A settings file that is not valid JSON is left out. Such rewritten files lose their comments.
Conversations are in the backup and may hold secrets. Sign-ins kept in the system's keyring are never in it.

`code-arena restore FILE` reads the whole archive first and refuses a damaged one, a store of a newer version, or a
store another Code Arena has open (versions released before this one are not noticed: close them). Files it replaces are
moved to `before-restore-DATE-TIME` in the same folder. Files the backup does not have stay. Where a key was left out,
the one in the file being replaced is kept.
