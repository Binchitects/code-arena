# floem_tiny_skia_renderer 0.2.0, patched

Floem's software renderer (MIT licence, https://github.com/lapce/floem), the one a window draws with when it has no
GPU (and the UI tests' default, `FLOEM_FORCE_TINY_SKIA=1`), kept here with three changes, used through
`[patch.crates-io]` in the workspace's Cargo.toml. Each change is marked in the source with a comment starting
"Code Arena:".

- A filled rectangle is clipped as every other shape is (`fill`, `clipped`). The published crate filled a
  rectangle whole, whatever the clip: a scrolled view's children that were out of its sight still painted their
  backgrounds over what is beside it. With more editor tabs than fit, the tabs the strip scrolled to the left were
  painted over the side bar's title and its buttons. The rectangle is cut to the clip's box when the transform only
  moves and scales (no more work than filling it whole), and filled through the clip's mask otherwise.
- A clip set again as the mask already holds it is not made again (`clip`, `Masked`). Floem gives each view's
  parent's clip back once the view is painted, and the published crate cleared its mask (as large as the window)
  and filled the clip into it at each, for every view in a scroll view, those out of sight too. A long thread kept
  hundreds of items under the thread's clip, and this was half of each frame: with a 300-step turn on screen, a
  frame took 14 to 18 ms (median) before and 6 to 10 ms after. The mask is kept by the clip's box on the pixmap,
  its corners and its scale; a clip under a transform that turns it is made each time as before.
- A blurred fill is drawn soft (`fill`, `fill_soft`): the published crate ignores the blur, so a box shadow under a
  menu, a dialog or the quick pick was a hard slab offset below it. The GPU renderer draws it soft already.

Drop this folder and the `[patch.crates-io]` entry once Floem itself clips rectangles, keeps its clip's mask and draws a
blur.
- For CODE_ARENA_MEMDIAG, `finish` tells `floem_renderer::memdiag` how many glyphs and pictures it keeps and
  their bytes, when the counters are on.
