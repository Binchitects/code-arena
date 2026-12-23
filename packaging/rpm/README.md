# rpm (dnf, yum, zypper)

`code-arena.spec` packages the release's prebuilt static binary (no `%build`): `/usr/bin/code-arena`, the licence,
the README and `/usr/share/code-arena/installed-by` (which makes the program say "update with dnf" and not replace
itself). `scripts/build-rpm.sh VERSION` builds it for x86_64 and aarch64 from `code-arena-VERSION-linux-*-static.tar.gz`
in `dist/` with `rpmbuild`; where `rpmbuild` is not installed it only checks the spec text and says so.

## The repository

`.github/workflows/packages.yml` publishes it after every release: `createrepo_c` indexes every version's rpm files,
the signed index goes on the release tagged `repodata`, and the packages stay on each version's release. What users
type is in `docs/install.md`; `code-arena.repo` here is the same source as a file.

The maintainer's name in `%changelog` is a placeholder (`packagers@example.invalid`): the owner sets the repository variable
`CODE_ARENA_RPM_PACKAGER` ("Name <mail>") before the first release that is published.
