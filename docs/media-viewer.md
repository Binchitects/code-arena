# The media viewer (native window)

What a tool makes is kept under `.code-arena/media/` and shown under the call's card in the thread. Every file of
that kind opens in **one viewer** over the whole window (`crates/ca-native/src/agent/media.rs`).

| Kind | By its ending | In the viewer |
| --- | --- | --- |
| Picture | png jpg jpeg gif webp bmp ico, svg | Drawn: fitted, zoomed with + − 0 or Ctrl+wheel. An SVG is rasterised by resvg, already a dependency. |
| Sound | mp3 wav ogg oga opus flac m4a aac weba | **Not played.** Name, kind, size and the buttons. |
| Video | mp4 webm ogv mov | **Not played.** Same. |
| PDF | pdf | **Not drawn.** Same. |
| 3D model | stl obj glb gltf | **Not drawn.** Same. |
| Other | anything else | **Not shown.** Same. |

## Not played inline, on purpose

The native window has no audio or video decoder, no PDF renderer and no 3D viewer, and Floem has no media widget
(`Cargo.lock` has no rodio, symphonia, cpal or gstreamer). Nothing was added for this. So a sound, a video, a PDF or
a 3D file is **not** played or drawn in the window: the viewer says so and hands the file to the system's program.
No duration is shown either: reading it would need a parser per format.

## Buttons and keys

- **Open in system player** (`media_open`), **Save as** (`media_save`, a path in the project) and **Copy path**
  (the project-relative path, to the clipboard). Pictures have the same three in the bar, beside the zoom.
- **Esc** closes; **← →** step through the call's files of every kind, round from the last to the first.
- A click on a picture's small copy or on a sound's, video's or other file's card opens the viewer at that file.

## Tests

Pure parts: `Kind::of` (kind detection) and the stepping, in the tests of `agent/media.rs`. The viewer's look is
checked by eye with `scripts/ui/shots.sh`.
