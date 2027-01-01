# Memory

What Code Arena remembers between sessions, where it is kept, how it comes back, and how you and the model change it.

## Stores

| Store | Where | Who writes it | Shared |
|---|---|---|---|
| Arena's memory | Arena (the same as the web chat's) | the `remember` tool, `/remember`, the Memory view | per account; the company's are set by admins |
| Memory files on this machine | the config folder (`memory.md`), `~/.code-arena/memory.md`, and this project's file in the data folder | the same, when Arena does not answer | no; they go to Arena at the next start and are kept beside as `.imported` |
| The project's long memory | `.remember/` in the repository (`MEMORY.md` and topic files) | the `remember_project` tool, the automatic capture, you | with the team, when the folder is committed |

Signed in to Arena, its memory is the session's. Without Arena (out of reach, not signed in) the files on this machine are. An Arena that denies you `feature.memory` gives nothing remembered or recalled. The project's `.remember/` follows the setting `memory.project`.

The company's shared memory (what people and agents choose to share, approved by admins) is described in [company-memory.md](company-memory.md).

## Scopes

- **person**: for every project.
- **project**: this project only (by its repository's key).
- **company**: set by Arena's admins; pinned; read only here.
- **remember**: a bullet of the project's `.remember/` files (how the lists below name it).

## Formats

**Memory files on this machine**: Markdown, one memory a line `- text`. Edit them freely.

**`.remember/MEMORY.md`**: Markdown with `##` sections, kept short; details go in topic files.

**Topic files** (`.remember/<topic>.md`) may start with front matter between two `---` lines:

```
---
name: lessons
description: What was corrected, and why
type: feedback
updated: 2026-12-17
---
```

`type` is one of `user`, `feedback`, `project`, `reference`; `updated` is a day. Keys not listed here are kept as they are. A file without front matter works as it always did; the first write the model makes to it adds the front matter (never to `MEMORY.md`). A file made elsewhere with `name`, `description` and `type` is read as it is.

**The generated index.** `MEMORY.md` may hold a block between `<!-- ca-index -->` and `<!-- /ca-index -->`, one line for each topic file: its path, `(type, updated DAY)` and its description. It is rewritten only when a memory write changes what it says (and left byte for byte as it is otherwise); the text outside it is never touched. The prompt works out ages ("3d ago") from the day, so a file never changes just because time passed. The prompt shows the index as the topic files are now (a file added by hand or pulled is in it), first, and takes at most half of `memory.indexChars` for it (the rest is said in one line), so a cut drops prose and never the index; with an index in `MEMORY.md` the prompt does not list the topic files a second time.

## Recall

Each message of yours brings what bears on it, without being asked for:

1. Arena's recall (when it answered and has something to find), unchanged.
2. Lines of the memory files here.
3. Sections of `.remember/` (not `MEMORY.md` while the prompt holds it whole).

Ranking of files and sections: a stem few sections hold counts more than a common one (idf over the sections searched); both terms before one; a word in a heading counts more; a short section before a long one; a section whose file says it was kept lately gets up to +20% (it halves every 90 days); a `feedback` or `user` section gets +15% when the message asks how things are to be done (always, never, prefer, avoid, should...). Ties are broken by file and place, never by the order the files were listed in. A short message needs all its words, as before. The model's own `recall` search also gives the best section with one of the words when nothing holds more.

Each recalled section whose file has front matter carries `(type, age)`; a file with no front matter or no `updated` has no label (no age is made up from the file's time). The heading of the lines and of the sections says that memory is a hint from earlier work: what it names (a file, function or flag) is to be checked before it is relied on. Lines of the files here have no date, so no label. Arena's own recall is as Arena words it.

## Tools (the model's)

- `remember` keeps one or two sentences for later (scope person or project). A secret or an instruction to the model is refused. If a memory is wrong or outdated, fix it with `memory_edit`.
- `recall` searches all of memory.
- `remember_project` adds to or replaces a section of `.remember/` (MEMORY.md or a topic file). A secret or an instruction is refused; the model's write stamps `updated` and keeps the index current.
- `memory_edit` with `action`: `list` (up to 30 entries as `id | scope | kind | age | text`, narrowed by `query` or `scope`), `update` (`id`, `text`), `forget` (`id`). Ids: an Arena id; `L:<8 hex>` for a line of a file here; `R:<file>:<8 hex>` for a bullet of `.remember/<file>` (the hex is a hash of the entry's words).
  - The model may change what it kept itself in this session, the memories of this project in Arena that are the person's own and not pinned (a correction in a later session), the bullets of `.remember/` (when `memory.project` is on) and the lines of the files here. What is about the person, a pinned entry and the company's answer "pinned or older: ask the person".
  - An id whose entry changed since the list answers "changed, list again".
  - An Arena update keeps the new text first and forgets the old after; if the keep fails nothing is forgotten.
  - Updates refuse a secret or an instruction, and are limited to 500 characters.
  - The tool asks as an edit does (one kind for the whole tool).
- `search_history` and `open_chat` read past chats (Arena).

## Commands

- `/memory`: what is remembered, numbered. `/memory forget N`.
- `/memory search WORDS`: the memories (all stores) that bear on the words, best first.
- `/memory stats`: counts by scope, the lines here, the bullets and size of `.remember/` against its caps, and how long the last recall took.
- `/memory export [FILE.md]`: Markdown, one block for each memory (not the company's), with `name`, `type`, `scope` and `updated` (when known). Without a file it is printed; a file that exists is never overwritten.
- `/memory import FILE.md|FOLDER`: reads the same Markdown back, and a topic file made elsewhere as one memory. It is additive and never repeats a memory that is there; a secret, an instruction or a memory over 500 characters is left out; at most 200 are taken.
- `/remember TEXT` and `/remember --person TEXT` keep one.

`memory_update` changes any of the person's own memories by its id, in Arena (the new text first, then the old forgotten), in the files here or in `.remember/`; one that is pinned is refused (a new memory could not carry the pin), and the company's are Arena's admins'.

The editor's Memory view has the messages `memory`, `memory_remember` and `memory_forget`, and, additive, `memory_search{q}` (the `memory` reply with `q` and only the items that bear on it, each with its number in the whole list) and `memory_update{id, text}` (a notice, then `memory`). Items carry an optional `id` (and `updated`, when it is known).

## Compacting memory

`code-arena memory compact` makes the memory files on this machine smaller: the person's `memory.md` (and
`~/.code-arena/memory.md`) and this project's file in the data folder. It is a **preview unless you say `--apply`**:
without it the plan is printed and nothing is changed, not even a backup.

```
code-arena memory compact                    # the plan: numbered changes, their reasons and the tokens saved
code-arena memory compact --apply            # makes them, after a backup
code-arena memory compact --scope project --only 1,3 --apply
code-arena memory undo memory-1798761600     # puts every file back, byte for byte
```

| Change | What it is |
|---|---|
| `drop` | A line with the same words as another of the same scope (case, spacing and punctuation do not count). The first stays. |
| `merge` | Lines that say nearly the same (`--near`, default 0.75 of their words): the longest, with each sentence of the others it lacks. |
| `summarise` | A line over 400 characters. It has no text until `--summarise` asks a model to shorten it (the model you chose, asked only for these lines); a summary that is not shorter is left out. |

The person's lines and the project's are never merged with each other. Company and Arena's own memories are not in
the files and are left alone here (see `--server`).

**Provenance.** A merged or summarised line has its sources (their ids, their words, the day, the backup) in
`<data>/memory/provenance.json`, keyed by the new line's id. **Backups** are in `<data>/tidy-backups/ID/`: a copy of
every file the change may write (and a note of those that were not there), made before the first write. If the backup
cannot be made nothing is written. `--apply` after the files changed since the plan skips the change whose lines are
gone, and says so.

`--server` asks Arena to do it for its own memories: `POST /api/code-arena/memories/compact/preview|apply|undo`
(`--scope all|tag:NAME|project:NAME|ids:A,B`, `--mode merge|shrink|both`, `--max-items N`). Arena plans and keeps its
own backup (`code-arena memory undo ID --server`). An Arena that does not have these routes yet answers with a 404:
Code Arena then says so and exits 3, with nothing changed.

## Settings

| Setting | Default | Meaning |
|---|---|---|
| `memory.project` | true | Read and keep the project's `.remember/`. |
| `memory.indexChars` | 12000 | What of `MEMORY.md` the prompt carries (the index first). At most a tenth of the model's window (never under 2,000). |
| `memory.recallChars` | 1500 | The most characters of remembered text that come with one message. At most 1% of the window's characters (a 16,384-token window gets about 570; that share is never under 400). A raised value is held to the same share. |
| `memory.recallCount` | 5 | The most lines that come with one message; sections are at most this many, up to 3. |

The shares use 3.5 characters a token. Where the window is not known the settings stand as they are. `memory_edit list` is held to four times the recall share (a long list says how many more there are).

## Limits

- A memory changed with `memory_edit`, kept from the editor's Memory view or imported: 500 characters (the model's `remember` is for one or two sentences and is not cut). A section: 20,000. A `.remember/` file: 200,000.
- The automatic capture stops adding at 8,000 characters in one topic file and 60,000 in `.remember/`, and keeps at most 5 facts a turn.
- An index lists at most 60 topic files.
- A recalled section is at most 400 characters, label and tag included.

## Not yet

The automatic capture appends facts and does not merge or supersede earlier ones yet; `memory compact` is how they are merged afterwards. The bullets of `.remember/` are not compacted by it yet.
