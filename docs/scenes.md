# Scenes

Where there is nothing to show, an editor with no file open and a chat with nothing said yet, a small picture may stand
beside the words: a snowman in winter, a table laid for Nowruz, kites, plum blossom. It belongs to the season and to the
place you are in. It changes no colour of the window and no words, makes no sound, and says no greeting; its name stands in
the tip under the pointer and in the picker.

It is there while the place is empty and has room for it: a strip of 420 by 160 over or under the editor's words, or under
the chat's box and the first messages it offers, never nearer to any words than 12 pixels. Where the room is narrow or low (a
small window, an editor over a terminal) it is drawn smaller, down to six tenths of that; there is nothing at all where less
than 300 across or 112 down is free. If an empty editor and an empty chat both have the room, the editor has it.

## Playing with it

A press on it is one step: a ball of snow, another, an arm, a scarf, and after the last the first again. While the pointer is
over it a little of it moves, for twelve seconds at most. It stops when you type, and when the window goes behind another. At
rest it is a still picture that costs nothing: no timer runs and nothing is drawn again.

Right-click it, or use the Command Palette:

| Command | What it does |
| --- | --- |
| Scene: Play a Step | what a press does |
| Scene: Choose a Scene... | every scene with the next day it comes by itself; the arrow keys show it, Enter keeps it, Escape puts the one before back. "By the Day" is the calendar again |
| Scene: Not Today | none until tomorrow |
| Scene: Not Until I Say | none until you choose one |
| Scene: Scenes Off | the setting, off |

The program knows the calendar and no news. It cannot know that a day is not one for a picture, in your country or in your
house. That is what "Not Today" and "Not Until I Say" are for; they hold in every window and page of yours, and what you
chose is said to nobody.

## The scenes

| Scene | `id` | Group | Comes by itself |
| --- | --- | --- | --- |
| Fire (Chaharshanbe Suri) | `fire` | `persian` | from noon of the last Tuesday before Nowruz until midnight |
| Nowruz | `nowruz` | `persian` | from three days before 1 Farvardin to the twelfth day; 20 to 23 March in Azerbaijan, Kazakhstan, Kyrgyzstan, Tajikistan, Turkmenistan and Uzbekistan |
| Kite (Sizdah Bedar) | `kite` | `persian` | the thirteenth day |
| Yalda | `yalda` | `persian` | the longest night, from noon to four in the morning; in Azerbaijan and Tajikistan too |
| Lunar New Year | `lunar` | `chinese`, `korean`, `vietnamese` | from the eve to the sixth day, by that country's own calendar |
| Lanterns and Moon | `lanterns` | `chinese`; at Mid-Autumn `korean`, `vietnamese`, `japanese` too | the last two days of the new year's fifteen, and three days around Mid-Autumn |
| New Year | `newyear` | `newyear` | from noon of 31 December to the end of 1 January, everywhere |
| Snowman | `winter` | `winter` | December to February where there is snow, June to August in the south; not where there is none |

If two fall on one day, the one nearer to you is shown: your country's before your languages', those before the new year, and
winter last. A day that is your country's own is kept for people who speak its language elsewhere (Persian and Kurdish,
Chinese, Korean, Vietnamese, Japanese), unless you set the country by hand.

**Days of mourning.** In Iran, Iraq, Bahrain and Lebanon nothing is shown on the great days of Muharram, Safar and Ramadan: 9 to
11 Muharram, 20 Safar, 28 Safar to the end of the month, 19 to 23 Ramadan. On three smaller ones in Iran (8 Rabi al-Awwal, 25
Shawwal, 3 Jumada al-Thani) the picture stands there and does not play. In China nothing is shown from 4 to 6 April and on
13 December.

**What the dates are from.** Tables in the program (`crates/ca-core/src/season/tables.rs`), for 2026 to 2050; before and after there
is no scene by itself. Nowruz is worked out from the sun and the clock in Tehran, and checked against the 33-year rule.
The Chinese, Korean and Vietnamese new years and Mid-Autumn are tables of their own, since the three can be a day apart. The
Islamic months are those of the Umm al-Qura calendar, which can differ by a day from what is announced: so in the four
countries two days more are kept quiet, but in Iran for the years 1405 and 1406, whose days are the printed ones.

## Settings

| Setting | |
| --- | --- |
| `codeArena.scenes.show` | `on`; `still`, the picture alone, which does not play; `off` |
| `codeArena.scenes.region` | the country whose days it goes by, as two letters (`IR`, `CN`, `DE`). Empty: this computer's time zone, else its region, else its languages |
| `codeArena.scenes.days` | groups or scenes added, or taken away with a `-`: `["persian", "-newyear"]` |
| `codeArena.scenes.pick` | one scene on every day, by its `id` |

**Less motion.** With `workbench.reduceMotion` "on", or the system's own switch for it (GNOME's Animations, macOS's Reduce
Motion, Windows' Animation effects), no scene comes by itself; one you chose stands still, and a press shows the next step at
once. On a system that cannot be asked (a Linux desktop other than GNOME), only a press moves anything. With a high contrast
theme, or `codeArena.accessibility.contrast` "more", no scene comes by itself either. A project's own settings file cannot
undo this: where a folder you opened sets one of these two itself, the scenes take it that you asked for less motion or more
contrast.

**What it knows of you.** The time zone, the region and the languages your computer is set to. In the window they are read
here, used here and sent nowhere, and no network is asked. A page in a browser has no calendar of its own: it tells its day,
its hour, its time zone's name and its languages to the Code Arena that serves it, which may run on another computer of
yours. That one works the scene out, keeps none of it, writes none of it to a log, and sends it on to nobody.

## In a page

A page in a browser shows the same scenes, by the day, the time zone and the languages of the browser it runs in (said to
the Code Arena that serves the page, as above), with the same settings and with a menu on a right click. In VS Code there
is none.

## Drawing one

A scene is a folder in `crates/ca-core/src/season/art/`: `scene.json` and the SVG pieces it names, 40 KB together at most. How it is
read is written in `crates/ca-core/src/season/art.rs`. The pieces are shapes only, no letters, no pictures and nothing that is
fetched; a tinted piece is drawn in the theme's own text colour. All of them are our own drawings. No figure of a faith and
nobody's mascot belongs in one.
