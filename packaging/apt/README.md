# apt repository

`scripts/build-apt-repo.sh DEB_DIR REPO_DIR` makes the repository tree from the .deb files:

    REPO_DIR/pool/main/c/code-arena/code-arena_VERSION_{amd64,arm64}.deb
    REPO_DIR/dists/stable/main/binary-{amd64,arm64}/Packages, Packages.gz
    REPO_DIR/dists/stable/Release, InRelease, Release.gpg        (signed only when the key is set)
    REPO_DIR/code-arena-archive-keyring.asc                      (the public key, exported)

    sh scripts/build-deb.sh 2.1.0
    CODE_ARENA_APT_KEY_ID=<the key id> sh scripts/build-apt-repo.sh dist apt      # gpg must hold the secret key

No key is ever made by the script. Without `CODE_ARENA_APT_KEY_ID` it makes an unsigned repository and says so: apt
refuses it. Serve `apt/` over https (GitHub Pages, say: `https://binchitects.github.io/code-arena/apt`).

## The user's commands (once the repository is published and signed)

It is not published: do not give these to anyone before its address answers. The first line stops the others if the key
cannot be fetched, so that no source is left behind with an empty key.

    curl -fsSL https://binchitects.github.io/code-arena/apt/code-arena-archive-keyring.asc -o code-arena.asc &&
    sudo install -D -m 0644 code-arena.asc /etc/apt/keyrings/code-arena.asc &&
    echo "deb [signed-by=/etc/apt/keyrings/code-arena.asc] https://binchitects.github.io/code-arena/apt stable main" | sudo tee /etc/apt/sources.list.d/code-arena.list
    sudo apt update
    sudo apt install code-arena

Or the deb822 form, `/etc/apt/sources.list.d/code-arena.sources`:

    Types: deb
    URIs: https://binchitects.github.io/code-arena/apt
    Suites: stable
    Components: main
    Signed-By: /etc/apt/keyrings/code-arena.asc

Update: `sudo apt update && sudo apt install --only-upgrade code-arena` (or the usual `apt upgrade`).
Remove: `sudo apt remove code-arena`, and delete the two files above.
