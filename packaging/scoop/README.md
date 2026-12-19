# Scoop

`code-arena.json` is the manifest (both architectures, `checkver` on GitHub's releases, `autoupdate` with the hashes
read from the release's `SHA256SUMS`). `bin` shims `code-arena.exe`.

Users, from the owner's bucket (`Binchitects/scoop-bucket`, which the owner creates; this repository does not):

    scoop bucket add binchitects https://github.com/Binchitects/scoop-bucket
    scoop install code-arena
    scoop update code-arena

Or straight from a rendered manifest: `scoop install https://github.com/Binchitects/code-arena/releases/download/v2.1.0/code-arena.json`
(only when the owner uploads it; the release does not).

## How a maintainer updates it

1. `scripts/package-manifests.sh 2.1.0 dist/SHA256SUMS`, then `dist/packaging/scoop/code-arena.json`.
2. In a clone of the bucket: put it at `bucket/code-arena.json`, run `scoop install .\bucket\code-arena.json` on
   Windows to try it, commit and push.
3. After that the bucket's own Excavator workflow (the bucket template has it) bumps it by `checkver`/`autoupdate`
   with no help from here. Submitting to `ScoopInstaller/Main` or `Extras` is by pull request and needs the app to
   meet their criteria (Extras takes GUI apps and known tools).
