# floem_tiny_skia_renderer 0.2.0, patched

Floem's software renderer (MIT licence, https://github.com/lapce/floem), the one a window draws with when it has no
GPU (and the UI tests' default, `FLOEM_FORCE_TINY_SKIA=1`), kept here with one change, used through
`[patch.crates-io]` in the workspace's Cargo.toml. Each change is marked in the source with a comment starting
"Code Arena:".

- A filled rectangle is clipped as every other shape is (`fill`, `clipped`). The published crate filled a
  rectangle whole, whatever the clip: a scrolled view's children that were out of its sight still painted their
  backgrounds over what is beside it. With more editor tabs than fit, the tabs the strip scrolled to the left were
  painted over the side bar's title and its buttons. The rectangle is cut to the clip's box when the transform only
  moves and scales (no more work than filling it whole), and filled through the clip's mask otherwise.

Drop this folder and the `[patch.crates-io]` entry once Floem itself clips rectangles.
