# apt repository

`.github/workflows/packages.yml` publishes it after every release: `scripts/publish-repos.sh` makes a signed flat
repository whose files are on the release tagged `apt`, and whose packages are the ones of each version's own release.
The owner's key is made once with `scripts/make-package-key.sh`. What users type is in `docs/install.md`.

`scripts/build-apt-repo.sh DEB_DIR REPO_DIR` still makes a `pool/` and `dists/` tree, to host a mirror of your own.
