# What survives a power cut, a kill or a full disk

This says what Code Arena does so that work is not lost, and where it stops. It can only be as good as the disk: a
drive or file system that reports a write as done before it is can still lose it.

## Your files

`write_file` and `edit_file`, the IDE's Save, replace in files and the undoing of a shown change, work brought back
from a worktree, and memory files are written beside the target, flushed to the disk and then moved into its place.
After a power cut or a kill the file holds the old content or the new. On a full disk the write fails and the old
content stays. A symbolic link is followed to its file (a memory file rewritten by `/memory` is the exception: the link
is replaced, not followed), and permissions and owner are kept. A file that you may not write is not replaced.

Some files cannot be replaced and are written in place: one with a second name (a hard link), a read-only one that you
are still allowed to write, one whose folder takes no new file, one whose owner or group a new file would not have, and
on Windows a hidden or system file.
There a full disk still leaves the old content (on file systems that write over a file's own blocks), but a power cut
in the middle of the write can leave a mix of old and new. Extended attributes and access lists are not carried over to
the new file. On Windows a second name of a file is not seen: after a write it keeps the old content. A kill can leave a `.NAME.*.code-arena-tmp` file beside the target; it can be deleted.

Files written by shell commands, formatters run by your own tools, and `git` are theirs to keep safe.

## Sessions and /rewind

Every message, tool result and undo record is flushed to the disk when it is saved, so a power cut does not take back
work whose edits and commands already happened. The copy `/rewind` puts back, and a large result kept in a file of its
own, are flushed before anything refers to them, and the copy before the file is changed. The answer being streamed is
saved every few seconds; what came after the last save is lost. A message that cannot be saved at all (a full disk) is
reported on standard error, and the run goes on: that message is not in the session.

## Unsaved editor text

The IDE keeps unsaved changes aside about a second after you stop typing, replacing the backup whole. A backup that
cannot be read is named when the window opens, and left where it is.

## Settings

A change made through Code Arena replaces the settings file whole. A file that does not parse, or cannot be read, is
never written over. A copy of the last content of your own file that read well is kept beside it as `settings.json.bak`
(also when you edited it by hand, the next time Code Arena starts in a terminal or for the IDE); a project's files get
no copy. When your file is broken, the copy is used instead, deny rules and hooks included, and you are told. With no copy, nothing the broken
file set is in force, and you are told that too. An empty file beside a copy counts as broken: to start over, delete
the `.bak` as well, or write `{}`.

## Runs with --keep-going

See [long-tasks.md](long-tasks.md). The record of a run is flushed to the disk at each step. A run is taken up again
after its program died, after a power cut, and after its window closed or its connection dropped, once something starts
it: its parent, or the system's timer (`code-arena schedule install`). Ctrl+C, Ctrl+\ and `code-arena schedule stop ID`
end it for good. A TERM does too on Linux, unless the service manager says that the system or your session is stopping;
on macOS and Windows a TERM or a shutdown cannot be told apart, so the run is kept.

## Not covered

A damaged session database is not repaired, and there is no backup of the data folder. A scheduled run that was
interrupted is not run again. Messages typed while a turn runs are held in memory only. `/loop`, `/pr watch` and
background shell jobs do not come back after a restart.
