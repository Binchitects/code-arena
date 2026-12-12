# floem_reactive 0.2.0, patched

Floem's reactive runtime (MIT licence, https://github.com/lapce/floem), used through `[patch.crates-io]` in the
workspace's Cargo.toml, with one addition for CODE_ARENA_MEMDIAG (crates/ca-native/src/memdiag.rs): `memdiag_stats()`
reads what the runtime of the calling thread holds (signals, scopes and their children, contexts, effects waiting)
and how many ids were ever made. Nothing in the runtime changes; marked "Code Arena:" in the source.
