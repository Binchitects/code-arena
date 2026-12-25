# floem_renderer 0.2.0, patched

Floem's renderer traits and text layout (MIT licence, https://github.com/lapce/floem), used through
`[patch.crates-io]` in the workspace's Cargo.toml, with counters for CODE_ARENA_MEMDIAG
(crates/ca-native/src/memdiag.rs), in `src/memdiag.rs`: the text layouts alive and made, the text shaped and the
wraps, what the renderers keep by what they drew, and glibc's `mallinfo2` and `malloc_trim`. A layout holds a
guard that counts it (only if the counters were on when it was made); `set_text` and `set_size` add to a count.
The `unsafe` calls to glibc are here and not in ca-native, whose lints forbid `unsafe`. Off, each is one relaxed
load. What is drawn does not change.

`src/gpu_resources.rs`: one `wgpu::Instance` for the whole program, never dropped. Floem made one for each window and
dropped it as the window closed. With NVIDIA's driver (595.112.07) on Wayland that ended the whole program at the next
frame of another window (a segmentation fault at address 0, called from `libnvidia-eglcore` or `libnvidia-glcore`):
closing the PET, or an editor in a window of its own, closed the IDE.
