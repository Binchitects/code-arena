# rpm (dnf, yum, zypper)

`code-arena.spec` packages the release's prebuilt static binary (no `%build`): `/usr/bin/code-arena`, the licence,
the README and `/usr/share/code-arena/installed-by` (which makes the program say "update with dnf" and not replace
itself). `scripts/build-rpm.sh VERSION` builds it for x86_64 and aarch64 from `code-arena-VERSION-linux-*-static.tar.gz`
in `dist/` with `rpmbuild`; where `rpmbuild` is not installed it only checks the spec text and says so.

## A maintainer builds and publishes a repository

    sh scripts/build-rpm.sh 2.1.0                 # dist/code-arena-2.1.0-1.x86_64.rpm and .aarch64.rpm
    rpm --addsign dist/*.rpm                  # with the owner's key (%_gpg_name set in ~/.rpmmacros)
    mkdir -p repo/x86_64 repo/aarch64
    cp dist/*.x86_64.rpm repo/x86_64/ && cp dist/*.aarch64.rpm repo/aarch64/
    createrepo_c repo/x86_64 && createrepo_c repo/aarch64
    gpg --detach-sign --armor repo/x86_64/repodata/repomd.xml    # likewise aarch64 (repo_gpgcheck=1)
    gpg --export --armor KEYID > repo/code-arena.asc

Serve `repo/` over https (GitHub Pages, for one). It is not published yet. Once it is, users run:

    sudo curl -fsSL -o /etc/yum.repos.d/code-arena.repo https://binchitects.github.io/code-arena/rpm/code-arena.repo &&
    sudo dnf install code-arena

`code-arena.repo` here is that file (the rendered one is in the release's packaging archive). Without a signing key,
leave `gpgcheck=0` out of the file's advice: publish the repository only once it is signed. A single package can also
be installed straight from the release: `sudo dnf install ./code-arena-2.1.0-1.x86_64.rpm`.

The maintainer's name in `%changelog` is a placeholder (`packagers@example.invalid`): the owner sets the repository variable
`CODE_ARENA_RPM_PACKAGER` ("Name <mail>") before the first release that is published.
