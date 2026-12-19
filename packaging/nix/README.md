# Nix

`default.nix` is a `callPackage` derivation that fetches the release's prebuilt archives (`fetchurl`, hashes in SRI
form, filled by `scripts/package-manifests.sh` from `SHA256SUMS`): the `-static` Linux builds (nothing to patch, so no
`autoPatchelfHook`) and the macOS builds. `flake.nix` makes the same a flake (`packages.<system>.default` and an overlay).

Users (the files are in the release's packaging archive, or in a repository the owner puts them in):

    nix profile install github:Binchitects/code-arena-nix          # a flake repository holding these two files
    nix-env -iA nixpkgs.code-arena                                  # after a nixpkgs pull request is merged

Update with `nix profile upgrade code-arena` (the program then says to do so itself: it does not replace Nix's files).

## How a maintainer updates it

1. `scripts/package-manifests.sh 2.1.0 dist/SHA256SUMS`, then `dist/packaging/nix/`.
2. With Nix: `nix-build -E 'with import <nixpkgs> {}; callPackage ./default.nix {}'` then `./result/bin/code-arena --version`;
   for the flake, `nix flake check` and `nix build`. (A wrong hash makes `fetchurl` say which one it got.)
3. nixpkgs: a pull request adds `pkgs/by-name/co/code-arena/package.nix` (nixpkgs prefers building from source, so a
   binary package needs a reason; the flake repository is the way meanwhile).
