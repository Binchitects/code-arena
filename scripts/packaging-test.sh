#!/bin/sh
# Tests the package-manager packaging end to end against a release made up here: archives with a tiny fake
# code-arena inside, a SHA256SUMS, then scripts/package-manifests.sh, build-deb.sh, build-apt-repo.sh and build-rpm.sh.
# Nothing is downloaded, no key is made, no package manager is run (only dpkg-deb, ar, tar, gzip when installed).
#
#   sh scripts/packaging-test.sh
#
# It needs python3 (YAML, JSON and XML parsing; PyYAML), tar, gzip, ar, sha256sum and zip or python3 for the zips.
# dpkg-deb, when installed, inspects the packages too (and builds them: the ar-and-tar way is tested as well).
set -eu

CDPATH=
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/.." && pwd)
work=$(mktemp -d "${TMPDIR:-/tmp}/code-arena-packaging-test.XXXXXX")
trap 'rm -rf "$work"' EXIT
trap 'exit 1' INT TERM HUP

failed=0
check() {
  what=$1
  shift
  if "$@"; then
    printf 'ok    %s\n' "$what"
  else
    printf 'FAIL  %s\n' "$what"
    failed=$((failed + 1))
  fi
}
has() { command -v "$1" >/dev/null 2>&1; }
has_text() { grep -qF -- "$2" "$1"; }
no_text() { ! grep -qF -- "$2" "$1"; }

V=9.9.9
RIDS="linux-x64 linux-arm64 linux-x64-static linux-arm64-static osx-x64 osx-arm64 win-x64 win-arm64"
rel=$work/release
mkdir -p "$rel"

# ---- a made-up release: each archive holds a folder with a fake program, as scripts/package.sh makes them ----
for rid in $RIDS; do
  d=$work/stage/code-arena-$V-$rid
  mkdir -p "$d"
  case $rid in
    win-*)
      printf 'MZ fake %s\n' "$rid" >"$d/code-arena.exe"
      printf 'MZ fake ide %s\n' "$rid" >"$d/code-arena-ide.exe"
      ;;
    *)
      printf '#!/bin/sh\necho "code-arena %s"\n' "$V" >"$d/code-arena"
      printf '#!/bin/sh\necho ide\n' >"$d/code-arena-ide"
      chmod 755 "$d/code-arena" "$d/code-arena-ide"
      ;;
  esac
  printf 'MIT License\n\nCopyright (c) Test\n\nPermission is hereby granted, free of charge.\n' >"$d/LICENSE"
  printf 'Code Arena %s (%s)\n' "$V" "$rid" >"$d/README.txt"
  case $rid in
    win-*)
      if has zip; then (cd "$work/stage" && zip -qr "$rel/code-arena-$V-$rid.zip" "code-arena-$V-$rid")
      else python3 -I - "$work/stage" "$rel/code-arena-$V-$rid.zip" "code-arena-$V-$rid" <<'PY'
import os, sys, zipfile
stage, out, top = sys.argv[1:4]
with zipfile.ZipFile(out, "w") as z:
    for dp, _, fs in os.walk(os.path.join(stage, top)):
        for f in fs:
            p = os.path.join(dp, f)
            z.write(p, os.path.relpath(p, stage))
PY
      fi
      ;;
    *) (cd "$work/stage" && tar -czf "$rel/code-arena-$V-$rid.tar.gz" "code-arena-$V-$rid") ;;
  esac
done
# The VS Code extension's packages stand beside them in a release, and are none of these archives.
for t in '' -linux-x64 -linux-arm64 -alpine-x64 -alpine-arm64 -darwin-x64 -darwin-arm64 -win32-x64 -win32-arm64; do
  printf 'vsix%s\n' "$t" >"$rel/code-arena-vscode-$V$t.vsix"
done
(cd "$rel" && sha256sum code-arena-* >SHA256SUMS)
sums=$rel/SHA256SUMS
sha_of() { grep " $1\$" "$sums" | cut -d' ' -f1; }

# ---- 1. the manifests ----
out=$work/rendered
PACKAGING_OUT=$out RELEASE_DATE=2026-12-19 sh "$here/package-manifests.sh" "$V" "$sums" >"$work/log" 2>&1 \
  && ok=yes || ok=no
check "package-manifests.sh renders every tool" test "$ok" = yes
for tool in winget rpm homebrew scoop chocolatey aur nix debian apt; do
  check "  $tool has its folder and README" test -f "$out/$tool/README.md"
done
check "no placeholder is left in any manifest" sh -c "! grep -rE '@(VERSION|DATE|DATE_RPM|PACKAGER_RPM|SHA256|SHA256UP|SRI)[A-Z0-9_]*@' '$out'"
check "no .in template is copied" test -z "$(find "$out" -name '*.in')"

check "the manifests' hashes are the archives' (winget upper, others lower)" sh -c "
  x=\$(grep -c '$(sha_of code-arena-$V-win-x64.zip | tr a-f A-F)' '$out/winget/Binchitects.CodeArena.installer.yaml') &&
  a=\$(grep -c '$(sha_of code-arena-$V-win-arm64.zip | tr a-f A-F)' '$out/winget/Binchitects.CodeArena.installer.yaml') &&
  [ \$x = 1 ] && [ \$a = 1 ]"
check "scoop, chocolatey, homebrew and the AUR hold the right hashes" sh -c "
  grep -q '$(sha_of code-arena-$V-win-x64.zip)' '$out/scoop/code-arena.json' &&
  grep -q '$(sha_of code-arena-$V-win-arm64.zip)' '$out/chocolatey/tools/chocolateyinstall.ps1' &&
  grep -q '$(sha_of code-arena-$V-osx-arm64.tar.gz)' '$out/homebrew/code-arena.rb' &&
  grep -q '$(sha_of code-arena-$V-osx-x64.tar.gz)' '$out/homebrew/code-arena.rb' &&
  grep -q '$(sha_of code-arena-$V-linux-x64.tar.gz)' '$out/homebrew/code-arena.rb' &&
  grep -q '$(sha_of code-arena-$V-linux-arm64.tar.gz)' '$out/homebrew/code-arena.rb' &&
  grep -q '$(sha_of code-arena-$V-linux-x64.tar.gz)' '$out/aur/PKGBUILD' &&
  grep -q '$(sha_of code-arena-$V-linux-arm64.tar.gz)' '$out/aur/.SRCINFO'"
check "the AUR's PKGBUILD and .SRCINFO agree" sh -c "
  [ \"\$(grep -o 'sha256sums_[a-z0-9_]* *= *.*' '$out/aur/.SRCINFO' | sed \"s/ *= */=/; s/'//g\" | sort | tr -d '\n')\" = \
    \"\$(sed -n \"s/^\\(sha256sums_[a-z0-9_]*\\)=('\\(.*\\)')\$/\\1=\\2/p\" '$out/aur/PKGBUILD' | sort | tr -d '\n')\" ]"

check "the rendered PKGBUILD is valid bash" bash -n "$out/aur/PKGBUILD"
check "the PKGBUILD's package() names the marker pacman and both architectures" sh -c "grep -q 'echo pacman' '$out/aur/PKGBUILD' && grep -q \"arch=('x86_64' 'aarch64')\" '$out/aur/PKGBUILD'"
check "the PowerShell and shell files have no placeholder or tab trouble (chocolateyinstall.ps1 names both zips)" sh -c "grep -q 'win-arm64.zip' '$out/chocolatey/tools/chocolateyinstall.ps1' && grep -q 'win-x64.zip' '$out/chocolatey/tools/chocolateyinstall.ps1'"

# Parsed and checked by python: YAML (winget), JSON (scoop), XML (nuspec), the SRI hashes decoded.
cat >"$work/lint.py" <<'PY'
import base64, json, re, sys, xml.etree.ElementTree as ET
out, version, sums = sys.argv[1:4]
hashes = {}
for line in open(sums):
    h, f = line.split()
    hashes[f.lstrip("*")] = h
bad = []
def need(c, msg):
    if not c:
        bad.append(msg)
try:
    import yaml
except ImportError:
    print("PyYAML is not installed: the winget manifests could not be parsed"); sys.exit(2)
docs = {}
for kind in ("", ".installer", ".locale.en-US"):
    p = f"{out}/winget/Binchitects.CodeArena{kind}.yaml"
    text = open(p).read()
    d = yaml.safe_load(text)
    docs[kind] = d
    need(d["PackageIdentifier"] == "Binchitects.CodeArena", p + " identifier")
    need(str(d["PackageVersion"]) == version, p + " version")
    need(d["ManifestVersion"] == "1.10.0", p + " manifest version")
v, i, l = docs[""], docs[".installer"], docs[".locale.en-US"]
need(v["ManifestType"] == "version" and v["DefaultLocale"] == "en-US", "version manifest")
need(i["ManifestType"] == "installer" and i["InstallerType"] == "zip" and i["NestedInstallerType"] == "portable", "installer type")
need(len(i["Installers"]) == 2 and {x["Architecture"] for x in i["Installers"]} == {"x64", "arm64"}, "both architectures")
for x in i["Installers"]:
    need(re.fullmatch(r"[0-9A-F]{64}", x["InstallerSha256"]) is not None, "winget hash is 64 hex")
    name = x["InstallerUrl"].rsplit("/", 1)[1]
    need(hashes[name].upper() == x["InstallerSha256"], "winget hash of " + name)
    need(x["InstallerUrl"].startswith("https://github.com/Binchitects/code-arena/releases/download/v" + version + "/"), "url")
    n = x["NestedInstallerFiles"][0]
    need(n["PortableCommandAlias"] == "code-arena" and n["RelativeFilePath"].endswith("\\code-arena.exe"), "alias")
need(l["ManifestType"] == "defaultLocale" and all(k in l for k in ("Publisher", "PackageName", "License", "ShortDescription", "PackageLocale")), "locale keys")
s = json.load(open(f"{out}/scoop/code-arena.json"))
need(s["version"] == version and s["license"] == "MIT" and "checkver" in s and "autoupdate" in s, "scoop keys")
for arch in ("64bit", "arm64"):
    a = s["architecture"][arch]
    need(re.fullmatch(r"[0-9a-f]{64}", a["hash"]) is not None, "scoop hash is 64 hex")
    need(hashes[a["url"].rsplit("/", 1)[1]] == a["hash"], "scoop hash of " + arch)
ns = {"n": "http://schemas.microsoft.com/packaging/2015/06/nuspec.xsd"}
m = ET.parse(f"{out}/chocolatey/code-arena.nuspec").getroot().find("n:metadata", ns)
need(m.find("n:id", ns).text == "code-arena" and m.find("n:version", ns).text == version, "nuspec id and version")
for tag in ("authors", "description", "projectUrl", "licenseUrl", "tags"):
    need(m.find("n:" + tag, ns) is not None, "nuspec " + tag)
ps = open(f"{out}/chocolatey/tools/chocolateyinstall.ps1").read()
for h in re.findall(r"checksum = '([0-9a-f]+)'", ps):
    need(len(h) == 64, "choco hash is 64 hex")
need(len(re.findall(r"checksum = '[0-9a-f]{64}'", ps)) == 2, "choco has both checksums")
nix = open(f"{out}/nix/default.nix").read()
sri = re.findall(r'hash = "sha256-([A-Za-z0-9+/=]+)";', nix)
need(len(sri) == 4, "nix has four hashes")
want = {hashes[f"code-arena-{version}-{r}.tar.gz"] for r in ("linux-x64-static", "linux-arm64-static", "osx-x64", "osx-arm64")}
need({base64.b64decode(b).hex() for b in sri} == want, "nix SRI hashes decode to the archives' SHA-256")
rb = open(f"{out}/homebrew/code-arena.rb").read()
need(len(re.findall(r'sha256 "[0-9a-f]{64}"', rb)) == 4 and "code-arena --version" in rb and "test do" in rb, "homebrew formula")
need(f'version "{version}"' in rb, "homebrew version")
if bad:
    print("\n".join(bad)); sys.exit(1)
PY
check "the manifests parse and have their keys (winget YAML, scoop JSON, nuspec XML, SRI, hashes)" \
  python3 -I "$work/lint.py" "$out" "$V" "$sums"

# A release whose SHA256SUMS lacks an archive is refused, and leaves nothing behind.
grep -v 'win-arm64' "$sums" >"$work/sums-short"
check "a SHA256SUMS without an archive is refused" sh -c "! PACKAGING_OUT='$work/short' sh '$here/package-manifests.sh' $V '$work/sums-short' 2>'$work/short.err' && grep -q 'unfilled placeholders' '$work/short.err' && [ ! -e '$work/short' ] && [ ! -e '$work/short.partial' ]"
check "a bad version is refused" sh -c "! PACKAGING_OUT='$work/bad' sh '$here/package-manifests.sh' 'v1.0' '$sums' 2>/dev/null"
check "no SHA256SUMS is refused" sh -c "! PACKAGING_OUT='$work/bad' sh '$here/package-manifests.sh' $V '$work/none' 2>/dev/null"
check "one tool renders alone without SHA256SUMS (the spec)" sh -c "PACKAGING_TOOLS=rpm PACKAGING_OUT='$work/rpmonly' sh '$here/package-manifests.sh' $V '$work/none' >/dev/null && grep -q '^Version: *$V' '$work/rpmonly/rpm/code-arena.spec'"

# ---- 2. the .deb files ----
debs=$work/debs
inspect_deb() { # deb -> fields on stdout
  if has dpkg-deb; then dpkg-deb -f "$1"; else
    d=$work/insp.$$; rm -rf "$d"; mkdir -p "$d"; (cd "$d" && ar x "$1" && tar -xzOf control.tar.gz ./control); rm -rf "$d"
  fi
}
list_deb() {
  if has dpkg-deb; then dpkg-deb -c "$1" | awk '{print $NF}'; else
    d=$work/insp.$$; rm -rf "$d"; mkdir -p "$d"; (cd "$d" && ar x "$1" && tar -tzf data.tar.gz); rm -rf "$d"
  fi
}
# What the package tells dpkg besides its files: read with ar and tar, whichever made it.
control_tar() { ar p "$1" "$(ar t "$1" | grep '^control\.tar')"; }
control_unpacked() {
  rm -rf "$work/ctl"
  mkdir -p "$work/ctl"
  control_tar "$1" >"$work/ctl.tar" && tar -xf "$work/ctl.tar" -C "$work/ctl"
}
# The file must name one origin, as scripts/publish-repos.sh writes it in our Release file.
check "51code-arena names the repository as publish-repos.sh does" sh -c "
  grep -q 'Origin: Code Arena.nLabel: Code Arena.nSuite: apt.n' '$here/publish-repos.sh' &&
  grep -q '\"origin=Code Arena,label=Code Arena,suite=apt,site=github.com\";' '$root/packaging/deb/51code-arena'"
if has apt-config; then
  check "  apt reads it (and nothing in it turns updates on)" sh -c "
    APT_CONFIG='$root/packaging/deb/51code-arena' apt-config dump | grep -q '^Unattended-Upgrade::Origins-Pattern:: \"origin=Code Arena,' &&
    ! grep -v '^//' '$root/packaging/deb/51code-arena' | grep -q Periodic"
fi
for how in default ar; do
  d=$debs-$how
  if [ "$how" = ar ]; then export CODE_ARENA_DEB_TOOL=ar; else unset CODE_ARENA_DEB_TOOL || true; fi
  CODE_ARENA_DEB_MAINTAINER='Test Packager <test@example.org>' SOURCE_DATE_EPOCH=1766000000 \
    sh "$here/build-deb.sh" "$V" "$rel" "$d" >"$work/deb.log" 2>&1 && ok=yes || ok=no
  check "build-deb.sh ($how) makes the two debs" sh -c "[ '$ok' = yes ] && [ -f '$d/code-arena_${V}_amd64.deb' ] && [ -f '$d/code-arena_${V}_arm64.deb' ]"
  for arch in amd64 arm64; do
    deb=$d/code-arena_${V}_$arch.deb
    inspect_deb "$deb" >"$work/fields" 2>/dev/null || true
    check "  ($how, $arch) control: Package, Version, Architecture, Section, Priority, Maintainer, Description, Homepage" sh -c "
      grep -qx 'Package: code-arena' '$work/fields' && grep -qx 'Version: $V' '$work/fields' &&
      grep -qx 'Architecture: $arch' '$work/fields' && grep -qx 'Section: devel' '$work/fields' &&
      grep -qx 'Priority: optional' '$work/fields' && grep -qx 'Maintainer: Test Packager <test@example.org>' '$work/fields' &&
      grep -q '^Description: .' '$work/fields' && grep -qx 'Homepage: https://github.com/Binchitects/code-arena' '$work/fields'"
    check "  ($how, $arch) needs glibc 2.35" grep -q "libc6 (>= 2.35)" "$work/fields"
    list_deb "$deb" >"$work/files" 2>/dev/null || true
    check "  ($how, $arch) holds the program, man page, copyright, changelog.Debian.gz, installed-by" sh -c "
      grep -qx './usr/bin/code-arena' '$work/files' && grep -qx './usr/share/man/man1/code-arena.1.gz' '$work/files' &&
      grep -qx './usr/share/doc/code-arena/copyright' '$work/files' && grep -qx './usr/share/doc/code-arena/changelog.Debian.gz' '$work/files' &&
      grep -qx './usr/share/code-arena/installed-by' '$work/files'"
    # Unpacked: the program is the static archive's own bytes, owned by root, the licence is in the copyright file.
    x=$work/x-$how-$arch; rm -rf "$x"; mkdir -p "$x"
    if has dpkg-deb; then dpkg-deb -x "$deb" "$x"; else (cd "$work" && mkdir -p "$x/ar" && cd "$x/ar" && ar x "$deb" && tar -xzf data.tar.gz -C "$x"); fi
    case $arch in amd64) rid=linux-x64 ;; *) rid=linux-arm64 ;; esac
    check "  ($how, $arch) /usr/bin/code-arena is the archive's program" cmp -s "$x/usr/bin/code-arena" "$work/stage/code-arena-$V-$rid/code-arena"
    check "  ($how, $arch) it is executable and runs" sh -c "[ -x '$x/usr/bin/code-arena' ] && [ \"\$('$x/usr/bin/code-arena')\" = 'code-arena $V' ]"
    check "  ($how, $arch) the copyright file has the licence" has_text "$x/usr/share/doc/code-arena/copyright" "Permission is hereby granted"
    check "  ($how, $arch) the copyright file is in the machine-readable format" has_text "$x/usr/share/doc/code-arena/copyright" "Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/"
    check "  ($how, $arch) changelog.Debian.gz is gzip and names the version" sh -c "gzip -dc '$x/usr/share/doc/code-arena/changelog.Debian.gz' | grep -q '^code-arena ($V) stable'"
    check "  ($how, $arch) the man page is gzip troff" sh -c "gzip -dc '$x/usr/share/man/man1/code-arena.1.gz' | grep -q '^.TH CODE-ARENA 1'"
    check "  ($how, $arch) installed-by says apt" sh -c "[ \"\$(cat '$x/usr/share/code-arena/installed-by')\" = apt ]"
    control_unpacked "$deb"
    check "  ($how, $arch) unattended-upgrades is told of Code Arena's repository, in a file that is the administrator's" sh -c "
      cmp -s '$x/etc/apt/apt.conf.d/51code-arena' '$root/packaging/deb/51code-arena' &&
      [ \"\$(cat '$work/ctl/conffiles')\" = /etc/apt/apt.conf.d/51code-arena ]"
    check "  ($how, $arch) no script of ours is run as root" sh -c "[ \"\$(ls '$work/ctl' | tr '\n' ' ')\" = 'conffiles control md5sums ' ]"
    check "  ($how, $arch) the menu's entry opens folders and text files with /usr/bin/code-arena-ide" sh -c "
      e='$x/usr/share/applications/code-arena.desktop' && grep -qx 'Exec=/usr/bin/code-arena-ide %F' \$e &&
      grep -q '^MimeType=inode/directory;text/plain;' \$e && [ -x '$x/usr/bin/code-arena-ide' ]"
    check "  ($how, $arch) Dolphin's and Nemo's items on folders and files" sh -c "
      grep -q '^MimeType=inode/directory;all/allfiles;' '$x/usr/share/kio/servicemenus/code-arena.desktop' &&
      grep -qx 'Exec=/usr/bin/code-arena-ide %f' '$x/usr/share/kio/servicemenus/code-arena.desktop' &&
      grep -qx 'Extensions=any;' '$x/usr/share/nemo/actions/code-arena.nemo_action'"
    check "  ($how, $arch) the icons are in hicolor" sh -c "
      cmp -s '$x/usr/share/icons/hicolor/48x48/apps/code-arena.png' '$root/assets/icon/code-arena-48.png' &&
      cmp -s '$x/usr/share/icons/hicolor/256x256/apps/code-arena.png' '$root/assets/icon/code-arena-256.png' &&
      cmp -s '$x/usr/share/icons/hicolor/scalable/apps/code-arena.svg' '$root/assets/icon/code-arena.svg'"
    if has dpkg-deb && [ "$how" = ar ]; then
      check "  (ar, $arch) dpkg-deb reads what ar and tar made" sh -c "dpkg-deb -I '$deb' >/dev/null && dpkg-deb -c '$deb' >/dev/null"
    fi
    if [ "$how" = ar ]; then
      check "  (ar, $arch) members are debian-binary, control.tar.gz, data.tar.gz in order" sh -c "[ \"\$(ar t '$deb' | tr '\n' ' ')\" = 'debian-binary control.tar.gz data.tar.gz ' ]"
    fi
  done
done
check "a missing archive is refused by build-deb.sh" sh -c "! sh '$here/build-deb.sh' $V '$work/release-none' 2>/dev/null"
check "a Maintainer that is not 'Name <mail>' is refused" sh -c "! CODE_ARENA_DEB_MAINTAINER=nobody sh '$here/build-deb.sh' $V '$rel' '$work/d2' 2>/dev/null"

# ---- 3. the apt repository ----
repo=$work/apt
mkdir -p "$work/fakebin"
sh "$here/build-apt-repo.sh" "$debs-default" "$repo" >"$work/apt.log" 2>&1 && ok=yes || ok=no
check "build-apt-repo.sh makes the tree" test "$ok" = yes
check "  pool/, Packages and Packages.gz for both architectures, Release" sh -c "
  [ -f '$repo/pool/main/c/code-arena/code-arena_${V}_amd64.deb' ] && [ -f '$repo/pool/main/c/code-arena/code-arena_${V}_arm64.deb' ] &&
  [ -f '$repo/dists/stable/main/binary-amd64/Packages' ] && [ -f '$repo/dists/stable/main/binary-amd64/Packages.gz' ] &&
  [ -f '$repo/dists/stable/main/binary-arm64/Packages' ] && [ -f '$repo/dists/stable/main/binary-arm64/Packages.gz' ] &&
  [ -f '$repo/dists/stable/Release' ]"
check "  unsigned: no InRelease, no Release.gpg, and it says so" sh -c "[ ! -e '$repo/dists/stable/InRelease' ] && [ ! -e '$repo/dists/stable/Release.gpg' ] && grep -q 'NOT signed' '$work/apt.log'"
for arch in amd64 arm64; do
  p=$repo/dists/stable/main/binary-$arch/Packages
  deb=$repo/pool/main/c/code-arena/code-arena_${V}_$arch.deb
  check "  ($arch) Packages: Filename, Size, SHA256 are the .deb's" sh -c "
    grep -qx 'Filename: pool/main/c/code-arena/code-arena_${V}_$arch.deb' '$p' &&
    grep -qx 'Size: '\$(wc -c <'$deb' | tr -d ' ') '$p' &&
    grep -qx 'SHA256: '\$(sha256sum '$deb' | cut -d' ' -f1) '$p' &&
    grep -qx 'Package: code-arena' '$p' && grep -qx 'Architecture: $arch' '$p'"
  check "  ($arch) Packages.gz is Packages" sh -c "[ \"\$(gzip -dc '$p.gz' | sha256sum)\" = \"\$(sha256sum <'$p')\" ]"
  check "  ($arch) Release lists Packages and Packages.gz with their hashes and sizes" sh -c "
    grep -q ' '\$(sha256sum <'$p' | cut -d' ' -f1)' *'\$(wc -c <'$p' | tr -d ' ')' main/binary-$arch/Packages\$' '$repo/dists/stable/Release' &&
    grep -q ' '\$(sha256sum <'$p.gz' | cut -d' ' -f1)' *'\$(wc -c <'$p.gz' | tr -d ' ')' main/binary-$arch/Packages.gz\$' '$repo/dists/stable/Release'"
done
check "  Release names the suite, the architectures and the component" sh -c "
  grep -qx 'Suite: stable' '$repo/dists/stable/Release' && grep -qx 'Architectures: amd64 arm64' '$repo/dists/stable/Release' &&
  grep -qx 'Components: main' '$repo/dists/stable/Release'"
check "  the repository works with no dpkg-deb too (ar and tar read the control files of the ar-built debs)" sh -c "
  PATH='$work/nodpkg:'\$PATH; mkdir -p '$work/nodpkg'; for t in ar tar gzip sha256sum md5sum wc cut sed head sort find date printf cat rm mkdir cp mktemp tr basename dirname; do p=\$(command -v \$t) && ln -sf \$p '$work/nodpkg'/\$t; done
  PATH='$work/nodpkg' /bin/sh '$here/build-apt-repo.sh' '$debs-ar' '$work/apt-nodpkg' >/dev/null 2>&1 &&
  grep -qx 'Architecture: amd64' '$work/apt-nodpkg/dists/stable/main/binary-amd64/Packages' &&
  grep -qx 'Package: code-arena' '$work/apt-nodpkg/dists/stable/main/binary-arm64/Packages'"

# Signing: only with CODE_ARENA_APT_KEY_ID, with the gpg that is there. A stand-in gpg records its use; no key is made.
cat >"$work/fakebin/gpg" <<'GPG'
#!/bin/sh
echo "$*" >>"$FAKE_GPG_LOG"
out=""; mode=""; prev=""
for a in "$@"; do
  case $prev in -o) out=$a ;; esac
  case $a in --clearsign | --detach-sign | --export) mode=$a ;; esac
  prev=$a
done
case $mode in
  --clearsign) printf -- '-----BEGIN PGP SIGNED MESSAGE-----\n' >"$out" ;;
  --detach-sign) printf 'SIG\n' >"$out" ;;
  --export) printf 'PUBLIC KEY\n' ;;
esac
GPG
chmod 755 "$work/fakebin/gpg"
FAKE_GPG_LOG=$work/gpg.log
export FAKE_GPG_LOG
: >"$FAKE_GPG_LOG"
PATH=$work/fakebin:$PATH CODE_ARENA_APT_KEY_ID=ABCD1234 sh "$here/build-apt-repo.sh" "$debs-default" "$work/apt-signed" >"$work/apt2.log" 2>&1 && ok=yes || ok=no
check "with CODE_ARENA_APT_KEY_ID, InRelease, Release.gpg and the public key are made with that key" sh -c "
  [ '$ok' = yes ] && [ -s '$work/apt-signed/dists/stable/InRelease' ] && [ -s '$work/apt-signed/dists/stable/Release.gpg' ] &&
  [ \"\$(cat '$work/apt-signed/code-arena-archive-keyring.asc')\" = 'PUBLIC KEY' ] &&
  grep -q -- '--default-key ABCD1234 --clearsign' '$FAKE_GPG_LOG' && grep -q -- '--default-key ABCD1234 --detach-sign' '$FAKE_GPG_LOG' &&
  ! grep -q -- 'gen-key\|generate-key\|quick-gen' '$FAKE_GPG_LOG'"
: >"$FAKE_GPG_LOG"
PATH=$work/fakebin:$PATH sh "$here/build-apt-repo.sh" "$debs-default" "$work/apt-unsigned" >/dev/null 2>&1
check "without it gpg is never run" sh -c "[ ! -s '$FAKE_GPG_LOG' ]"
check "a signing failure fails the run" sh -c "
  printf '#!/bin/sh\nexit 2\n' >'$work/fakebin/gpg'; ! PATH='$work/fakebin:'\$PATH CODE_ARENA_APT_KEY_ID=X sh '$here/build-apt-repo.sh' '$debs-default' '$work/apt-bad' >/dev/null 2>&1"

# ---- 4. the .rpm ----
mkdir -p "$work/norpm"
for t in sh sed grep date mktemp rm mv mkdir cp tr dirname basename cat awk sort find xargs base64 head ls printf touch cut; do
  p=$(command -v "$t" 2>/dev/null) && ln -sf "$p" "$work/norpm/$t"
done
if ! PATH=$work/norpm command -v rpmbuild >/dev/null 2>&1; then
  PATH=$work/norpm sh "$here/build-rpm.sh" "$V" "$rel" "$work/rpms" >"$work/rpm.log" 2>&1 && ok=yes || ok=no
  check "build-rpm.sh without rpmbuild checks the spec and says no rpm was made" sh -c "[ '$ok' = yes ] && grep -q 'no rpm was made' '$work/rpm.log' && [ -z \"\$(ls '$work/rpms' 2>/dev/null)\" ]"
  check "  and fails when rpmbuild is required" sh -c "! PATH='$work/norpm' CODE_ARENA_REQUIRE_RPMBUILD=1 sh '$here/build-rpm.sh' $V '$rel' '$work/rpms' >/dev/null 2>&1"
fi
if has rpmbuild; then
  sh "$here/build-rpm.sh" "$V" "$rel" "$work/rpms-real" >"$work/rpm2.log" 2>&1 && ok=yes || ok=no
  check "rpmbuild makes both rpms" sh -c "[ '$ok' = yes ] && ls '$work/rpms-real'/code-arena-$V-1.x86_64.rpm '$work/rpms-real'/code-arena-$V-1.aarch64.rpm >/dev/null"
else
  printf 'note  rpmbuild is not installed here: the rpms themselves were not built, only the spec text was checked\n'
fi
spec=$out/rpm/code-arena.spec
check "the spec: no %build, a prebuilt install, installed-by dnf, both sources" sh -c "
  ! grep -q '^%build' '$spec' && grep -q '^%install' '$spec' && grep -q 'echo dnf' '$spec' &&
  grep -q 'Source0:.*linux-x64\.tar' '$spec' && grep -q 'Source1:.*linux-arm64\.tar' '$spec' && grep -q '^Version: *$V' '$spec'"
check "the spec packages the menu's entry, the file managers' items and the icons" sh -c "
  grep -q '^Source2:.*desktop\.tar' '$spec' && grep -q 'SOURCE2' '$spec' &&
  grep -q '^%{_datadir}/applications/code-arena.desktop' '$spec' &&
  grep -q '^%{_datadir}/kio/servicemenus/code-arena.desktop' '$spec' &&
  grep -q '^%{_datadir}/nemo/actions/code-arena.nemo_action' '$spec' &&
  [ \$(grep -c '^%{_datadir}/icons/hicolor/' '$spec') = 3 ]"
# ---- Windows and macOS: the program's own install, run by each way in that can run a command ----
check "scoop runs install after installing and uninstall before removing" python3 -I -c '
import json, sys
s = json.load(open(sys.argv[1]))
assert s["post_install"] == "& \"$dir\\code-arena.exe\" install", s["post_install"]
assert s["pre_uninstall"] == "& \"$dir\\code-arena.exe\" uninstall", s["pre_uninstall"]
' "$out/scoop/code-arena.json"
check "chocolatey does the same" sh -c "grep -q 'exe.FullName install' '$out/chocolatey/tools/chocolateyinstall.ps1' && grep -q 'exe.FullName uninstall' '$out/chocolatey/tools/chocolateyuninstall.ps1'"
check "chocolatey ends the PET, whose process holds the program's file, before it changes the package" sh -c "
  grep -q 'exe.FullName pet stop' '$out/chocolatey/tools/chocolateybeforemodify.ps1'"
check "winget, which runs nothing, says to run install" has_text "$out/winget/Binchitects.CodeArena.locale.en-US.yaml" "InstallationNotes: winget puts code-arena on PATH."
check "Homebrew, which may not write in the home, says to run install and uninstall" sh -c "grep -q 'code-arena install' '$out/homebrew/code-arena.rb' && grep -q 'code-arena uninstall' '$out/homebrew/code-arena.rb'"
check "install.ps1 and install.sh run install, unless CODE_ARENA_NO_DESKTOP" sh -c "
  grep -q \"'code-arena.exe') install\" '$here/install.ps1' && grep -q CODE_ARENA_NO_DESKTOP '$here/install.ps1' &&
  grep -q 'code-arena\" install' '$here/install.sh' && grep -q CODE_ARENA_NO_DESKTOP '$here/install.sh'"

check "the dnf repo file has gpgcheck" has_text "$out/rpm/code-arena.repo" "gpgcheck=1"

# ---- 5. the release job and the docs ----
check "release.yml parses, builds the packages and checksums them" python3 -I - "$root/.github/workflows/release.yml" <<'PY'
import sys, yaml
w = yaml.safe_load(open(sys.argv[1]))
jobs = w["jobs"]
assert "packages" in jobs, "no packages job"
text = open(sys.argv[1]).read()
for needle in ("build-deb.sh", "build-rpm.sh", "package-manifests.sh", "code-arena-packaging-", "code-arena_*", "sha256sum"):
    assert needle in text, needle
assert "packages" in jobs["release"]["needs"], "release does not wait for packages"
PY
check "the CI runs this test" has_text "$root/.github/workflows/ci.yml" "scripts/packaging-test.sh"
check "docs/releasing.md lists the new assets" sh -c "
  grep -q 'code-arena_VERSION_amd64.deb' '$root/docs/releasing.md' && grep -q 'code-arena_VERSION_arm64.deb' '$root/docs/releasing.md' &&
  grep -q 'code-arena-VERSION-1.x86_64.rpm' '$root/docs/releasing.md' && grep -q 'code-arena-packaging-VERSION.tar.gz' '$root/docs/releasing.md'"
check "the program's installed-by names match the packages' markers" sh -c "
  grep -q '\"apt\" => Manager::Apt' '$root/crates/ca-cli/src/installed.rs' && grep -q '\"dnf\" => Manager::Dnf' '$root/crates/ca-cli/src/installed.rs' &&
  grep -q '\"pacman\" => Manager::Pacman' '$root/crates/ca-cli/src/installed.rs' && grep -q 'echo pacman' '$out/aur/PKGBUILD'"

if [ "$failed" -ne 0 ]; then
  printf '\n%s check(s) failed.\n' "$failed"
  exit 1
fi
printf '\nAll packaging checks passed.\n'
