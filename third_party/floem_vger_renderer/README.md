# floem_vger_renderer 0.2.0, patched

Floem's GPU renderer (MIT licence, https://github.com/lapce/floem), kept here with two changes, used through
`[patch.crates-io]` in the workspace's Cargo.toml:

- Cubic curves are stroked and filled as the quadratic pieces they are near. The published crate stops the
  program on a cubic stroke (`todo!()`) and leaves cubic pieces out of a fill.
- A GPU in software (Mesa's lavapipe) is taken when `FLOEM_ALLOW_CPU_ADAPTER=1`, so the UI tests draw with the
  renderer people's windows use (`scripts/ui-test.sh` with `UI_GPU=1`).
