# The PET's characters

The PET is a small window that stays on top ([pet.md](pet.md)). With a character it says how the work stands at a glance: something
waits for your answer, something failed, all is done. Three characters are built in: Anar (a pomegranate), Pebble (a mossy
stone) and Fanoos (a brass lantern).

This page has two parts: choosing a character, and drawing one of your own. The format of a character's files is a **draft**
until its number is fixed for good: the number stays 1 while packs that were right stay right, and a pack says which it is
made for.

## Choosing one

View: Choose PET Character… shows them all as they stand, and the PET itself shows what you try, before you keep it: the
character or none, one of its looks, single colours, a name, the size and how much it moves. Save writes the settings
(`pet.character`, `pet.colors`, `pet.name`, `pet.size`, `pet.motion`); Escape and Cancel leave all as it was.

- What waits, failed, is done or is at work is also said in words with a mark of its own shape beside the character, whatever
  character is chosen. `pet.speaks` says which states stand out there.
- While something waits on your answer, or while you talk to it ([quick-chat.md](quick-chat.md)), the character is small, so
  that the words have the room.
- A press on it opens the IDE when something waits, failed or is done, and takes "failed" and "done" away as seen. Otherwise
  it waves.
- It moves in bouts and rests between them, and with nothing to do it stands still after some minutes. It is always still
  with `pet.motion` on `still`, with `workbench.reduceMotion`, or when the system asks for less motion (asked of GNOME's
  setting on a GNOME desktop, of macOS and of Windows; where the system does not say, as on other Linux desktops, it moves
  only when its state changes). The same holds in a folder whose own settings file sets `workbench.reduceMotion`: that file
  stands over yours, so what you asked for is not known there.

In a terminal:

```
code-arena pet list                 the characters, and which is chosen
code-arena pet use anar             chooses one by its id; none: no character
code-arena pet import owl.capet     shows what a pack holds, and asks before it brings it in
code-arena pet remove owl           takes one away that was brought in
code-arena pet new my-owl           makes a folder with the beginnings of one
code-arena pet check my-owl         says every fault, with the file and the line
```

## Bringing one in

View: Import PET Character… takes the path of a `.capet` file or of a folder. Its page comes first: who made it and under
which licence (as the pack says it), its states and files, their SHA-256, and its picture. Nothing is brought in before you
say so there, and only the very files that page showed are.

A pack is pictures and words. Nothing in it runs, none of its words go to a model, it makes no sound, and a project can bring
none along. It is read and drawn in a process of its own that has ten seconds and 512 MB of memory (macOS does not hold a
process to its memory, so there only the time does), and every picture shown is one drawn anew there. That process has no
code that opens another file or the network, but nothing in the system forbids it to.

The folders, in their order; the first pack with an id has it:

1. the characters built in,
2. `pets` beside Code Arena's settings file, one folder for each,
3. `~/.code-arena/pets`,
4. the ones brought in, in Code Arena's data folder.

A pack you put into one of your own folders is listed as new, and is drawn once you have seen its page.

A build without the window (the static ones, a host reached by SSH) lists and checks packs but draws nothing.

## Drawing one

`code-arena pet new my-owl` makes a small one that works. A pack is a folder with `pet.json` in it. To give it to someone,
zip what is **in** the folder (not the folder) into a file that ends in `.capet`.

Draw what is your own. A character that belongs to someone else is not yours to give away, and nothing here checks it.

```json
{
  "format": 1,
  "id": "my-owl",
  "publisher": "mina",
  "version": "1.0.0",
  "name": { "en": "Owl", "fa": "جغد" },
  "description": "An owl that reads while it works.",
  "author": { "name": "Mina", "url": "https://example.org" },
  "license": "CC-BY-4.0",
  "credits": "After a sketch by Sara.",
  "canvas": { "width": 192, "height": 192, "ground": 184 },
  "palette": [{ "id": "feathers", "name": "Feathers", "color": "#8a6f4d" }],
  "looks": [
    { "id": "barn", "name": "Barn", "colors": {} },
    { "id": "snow", "name": "Snow", "colors": { "feathers": "#e9eef2" } }
  ],
  "states": {
    "idle": { "frames": ["idle/1.svg", "idle/2.svg", "idle/1.svg"], "ms": [900, 140, 900], "play": "rest", "still": 0 },
    "asks": { "frames": ["asks/1.svg", "asks/2.svg"], "ms": 250, "play": "once", "still": 1 }
  }
}
```

### pet.json

| Key | What it is |
| --- | --- |
| `format` | `1`. A higher number is refused by a version that does not know it |
| `id` | Needed. One word of small letters, digits, `-` and `_`, 64 at most. Not `none`, not `codearena`; `anar`, `pebble` and `fanoos` are taken by the ones built in |
| `publisher` | Who gives it out, a word as the id is. Not `codearena` |
| `version` | Needed. One to three numbers with dots, and a word after a `-` or `+`: `1.0.0` |
| `name` | Needed. A text, or one for each language: `{"en": "…", "fa": "…"}`. 40 characters |
| `description` | A text, or one for each language. 300 characters |
| `author` | A name, or `{"name", "url"}` |
| `license`, `credits` | Shown on its page as you write them |
| `canvas` | Needed. `width` and `height`, 32 to 512 each: what every frame is drawn on. `ground` is the line it stands on |
| `palette` | Up to 8 colours a person may change: `id`, `name`, `color` (`#8a6f4d`). Each colour once |
| `looks` | Up to 16 sets of colours: `id`, `name`, `colors` (a palette's id and its colour). One with no colours is the art as drawn |
| `sheet` | One PNG or WebP that holds many frames: `file`, `columns`, `rows`, `cell` (`[width, height]`) |
| `states` | Needed, `idle` at least |

A key that nothing knows is not a fault: its name is said under "Not used". `picture`, `slots`, `accessories` and `sounds` are
kept for later versions; do not use them for something else.

### The states

| State | When | Left out, shows |
| --- | --- | --- |
| `asks` | Something waits for your answer | `idle` |
| `failed` | A turn or a job ended with a fault | `idle` |
| `done` | All is done, not seen yet | `idle` |
| `working` | A turn or a job is at work | `idle` |
| `thinking` | The model thinks before its first words | `working` |
| `idle` | Nothing to do | needed |
| `sleeping` | Nothing for a long time | `idle` |
| `greets` | It has just come, or was pressed | `done` |
| `held`, `listening`, `speaking` | Kept for what the PET will do later | `idle`, `thinking`, `done` |

Each has:

- `frames`: files, or numbers of the sheet's cells counted from 0, row by row. 64 at most, 160 in the pack. A frame may come
  more than once.
- `ms`: how long a frame stays, one number for all or a list with one for each. 100 to 60000, 200 when left out. The PET shows
  no more than five frames a second (ten with `pet.motion` on `lively`): faster ones are left out and their time is kept.
  A strip of frames is at most as many pixels as 64 frames of 256 by 256: of a state with more (many frames shown large, or
  a canvas much wider than high) every second frame is left out, again and again until it fits, and the others stay as much
  longer.
- `play`: `loop` (goes on, in bouts with rests), `once` (and then stands), `rest` (once, then a rest, then again). `loop` when
  left out.
- `still`: which frame of the list, from 0, it stands in while nothing moves. The first when left out. Choose one that says
  the state by itself: many people see only that.

Two frames that differ in light like a flash are kept apart by at least 340 ms, whatever `ms` says.

### SVG

Drawn as large as the screen needs, and the only art whose colours can be changed: every `fill`, `stroke` and `stop-color`
that is written exactly as a palette's colour (`#rgb` or `#rrggbb`) takes the person's.

- The elements: `svg`, `g`, `defs`, `path`, `rect`, `circle`, `ellipse`, `line`, `polyline`, `polygon`, `use`,
  `linearGradient`, `radialGradient`, `stop`, `clipPath`, `mask`.
- No text (turn it into paths), no picture inside, no filter, no `style` or `class` (write `fill="…"` on the element), no
  script, no entities, no DOCTYPE. `href` and `url(…)` may name only a part of the same drawing (`#id`).
- At most 256 KB, 2000 elements, 200 `use`, 64 deep, and 5000 elements once every `use` is put where it is used.

Many editors write metadata and styles of their own: save as a plain SVG with presentation attributes. `code-arena pet check`
says what to take out, and in which line.

### PNG and WebP

A picture with transparency, not animated, 2048 by 2304 at most and 8 MB. Its colours stay as they are. Draw it at least twice
as large as it is shown (384 pixels for the largest size on a screen of twice the pixels). A sheet's width and height are its
columns and rows times its cell.

### Files

Every file is named by `pet.json`, but for these, which may lie beside it: `README*`, `LICENSE*`, `preview.png`, `signature`,
`signature.*`, `*.sig`, and all in the folder `extra/`. They are counted and part of the SHA-256, and otherwise not read. What
a desktop leaves behind (`.DS_Store`, `Thumbs.db`, `desktop.ini`, `__MACOSX/`) is passed over.

A pack holds 256 files, 24 MB and, zipped, 12 MB at most; `pet.json` 64 KB; a folder 1024 files and folders in all. Of a
pack's faults the first 40 are said. Its files have names that every system takes, no
two that differ only in large and small letters, and none is a link.

The SHA-256 on its page is of what the pack holds, so a folder and the zip made of it have the same: for each file, in the
order of the bytes of its path, the path's length and the path, then the content's length and the content, each length eight
bytes with the largest first.
