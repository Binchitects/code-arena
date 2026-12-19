# Debian and Ubuntu (.deb)

`scripts/build-deb.sh VERSION` makes `code-arena_VERSION_amd64.deb` and `code-arena_VERSION_arm64.deb` from the release's
`-static` Linux archives in `dist/`. Nothing is compiled and the package has no `Depends` (the program is static).

What is in it: `/usr/bin/code-arena` (and `code-arena-ide`), `/usr/share/man/man1/code-arena.1.gz`,
`/usr/share/doc/code-arena/{copyright,changelog.Debian.gz,README.txt}` and `/usr/share/code-arena/installed-by`
(`apt`: the program then says "update with apt" and does not replace itself). The control file has Section `devel`,
Priority `optional`, the Description and the Homepage; the Maintainer is a placeholder.

## How a maintainer builds and checks it

    CODE_ARENA_DEB_MAINTAINER='Your Name <you@example.org>' sh scripts/build-deb.sh 2.1.0
    dpkg-deb -I dist/code-arena_2.1.0_amd64.deb ; dpkg-deb -c dist/code-arena_2.1.0_amd64.deb
    lintian dist/code-arena_2.1.0_amd64.deb         # a binary-only package: expect a few warnings (no source)
    sudo apt install ./dist/code-arena_2.1.0_amd64.deb

Set the Maintainer to a real person before a deb is published: the placeholder is `packagers@example.invalid`.
`dpkg-deb` is used when it is installed; otherwise `ar` and GNU `tar` make the same layout (`CODE_ARENA_DEB_TOOL=ar`).

The release attaches both .deb files. For `apt install code-arena` from a repository, see `../apt/README.md`.
Getting into Debian itself is a separate process (an ITP bug and a source package built from source):
`docs/packaging-owner-steps.md`.
