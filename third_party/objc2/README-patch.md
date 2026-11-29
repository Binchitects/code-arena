# objc2 0.4.1, patched

objc2 (MIT licence, https://github.com/madsmtm/objc2), the version Floem's window library (floem-winit 0.29) uses
on macOS, kept here and used through `[patch.crates-io]` in the workspace's Cargo.toml.

One change, marked "Code Arena:" in `src/declare/ivar_forwarding_impls.rs`: `Ivar`'s forwarding `nth` and
`nth_back` are removed, leaving the iterator defaults. Their signatures no longer compile with current Rust
(E0277), which stopped every macOS build.

Drop this folder and its `[patch.crates-io]` entry once floem-winit moves to a newer objc2.
