#!/bin/sh
# Tests what of the Windows installer can be tested on Linux: the WiX source is well-formed and holds what docs/msi.md
# promises, the MSI's version comes from Cargo.toml, the UpgradeCode has not changed, release.yml's job "msi" exists and
# is optional, and release-complete.sh still asks for the same files and not for the MSI. Nothing here builds an MSI or
# runs one: that needs Windows (docs/msi.md has the checklist).
#   sh scripts/msi-test.sh
# It needs python3.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/.." && pwd)
failed=0
check() {
  what=$1
  shift
  if "$@"; then printf 'ok    %s\n' "$what"; else printf 'FAIL  %s\n' "$what"; failed=$((failed + 1)); fi
}
is() { [ "$1" = "$2" ] || { printf '      got  %s\n      want %s\n' "$1" "$2"; return 1; }; }
wxs=$repo/packaging/msi/Package.wxs
flow=$repo/.github/workflows/release.yml
bm=$here/build-msi.sh

# The UpgradeCode is never changed: a new one makes every release a second program beside the old one. Changing this
# line is the decision, not an accident.
UPGRADE_CODE=229c3a96-615b-4f81-be0f-a9c6ee057e17

# ---- the source
check "Package.wxs is well-formed XML" python3 -c 'import sys, xml.dom.minidom as m; m.parse(sys.argv[1])' "$wxs"
# Queries on the parsed source: prints what the expression counts or reads.
q() {
  python3 - "$wxs" "$1" <<'PY'
import sys, xml.etree.ElementTree as ET
ns = '{http://wixtoolset.org/schemas/v4/wxs}'
root = ET.parse(sys.argv[1]).getroot()
def tags(name): return list(root.iter(ns + name))
expr = sys.argv[2]
pkg = tags('Package')[0]
if expr == 'upgradecode': print(pkg.get('UpgradeCode'))
elif expr == 'scope': print(pkg.get('Scope'))
elif expr == 'version': print(pkg.get('Version'))
elif expr == 'majorupgrade': print(len(tags('MajorUpgrade')))
elif expr == 'assoc-level': print([f.get('Level') for f in tags('Feature') if f.get('Id') == 'Associations'][0])
elif expr == 'path-scopes': print(','.join(sorted(e.get('System') for e in tags('Environment'))))
elif expr == 'shortcut': print(len(tags('Shortcut')))
elif expr == 'refs-resolve':
    have = {c.get('Id') for c in tags('Component')} | {g.get('Id') for g in tags('ComponentGroup')}
    refs = [r.get('Id') for r in tags('ComponentRef')] + [r.get('Id') for r in tags('ComponentGroupRef')]
    print('ok' if refs and all(r in have for r in refs) else 'dangling: %s' % [r for r in refs if r not in have])
elif expr == 'every-component-in-a-feature':
    refs = {r.get('Id') for r in tags('ComponentRef')}
    groups = {r.get('Id') for r in tags('ComponentGroupRef')}
    comps = {c.get('Id') for c in tags('Component')}
    inside = set()
    for g in tags('ComponentGroup'):
        if g.get('Id') in groups: inside |= {c.get('Id') for c in g.iter(ns + 'Component')}
    loose = comps - refs - inside
    print('ok' if not loose else 'in no feature: %s' % sorted(loose))
PY
}
check "the UpgradeCode is the one of every release so far" is "$(q upgradecode)" "$UPGRADE_CODE"
check "the UpgradeCode is a GUID" sh -c "printf '%s' '$UPGRADE_CODE' | grep -Eq '^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\$'"
check "a new version replaces the old in place (MajorUpgrade)" is "$(q majorupgrade)" 1
check "per-machine or per-user, the user's choice" is "$(q scope)" perUserOrMachine
check "  PATH gets an entry for each scope" is "$(q path-scopes)" no,yes
check "the version comes from the command line, not the file" is "$(q version)" '$(Version)'
check "the file associations are a feature that is off (Level above INSTALLLEVEL 1)" is "$(q assoc-level)" 2
check "a Start menu shortcut" is "$(q shortcut)" 1
check "every component reference resolves" is "$(q refs-resolve)" ok
check "every component is in a feature" is "$(q every-component-in-a-feature)" ok
check "no restart is asked for" grep -q 'Id="REBOOT" Value="ReallySuppress"' "$wxs"

# ---- the version
cargo=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$repo/Cargo.toml" | head -n 1)
want=$(printf '%s' "${cargo%%[-+]*}").0
check "the MSI's version is Cargo.toml's with .0 ($want)" is "$(sh "$bm" --cargo-version)" "$want"
check "  2.15.0 is 2.15.0.0" is "$(sh "$bm" --version 2.15.0)" 2.15.0.0
check "  a pre-release's suffix is left off" is "$(sh "$bm" --version 2.15.0-rc1)" 2.15.0.0
check "  a version that is not x.y.z is refused" sh -c "! sh '$bm' --version 2.15 2>/dev/null && ! sh '$bm' --version latest 2>/dev/null"
check "  the workflow builds from the tag's version, with this script" grep -q 'sh scripts/build-msi.sh "$version"' "$flow"
check "  and the release job checks that Cargo.toml is the tag" grep -q 'grep -q "^version = \\"\$version\\"" Cargo.toml' "$flow"

# ---- the workflow
job() { awk -v j="  $1:" '/^  [a-z]/ { inside = ($0 == j) } inside && !/^ *#/' "$flow"; }
check "release.yml has the job msi" test -n "$(job msi)"
check "  it may fail without failing the run (continue-on-error)" sh -c "job_text=\$(cat <<'X'
$(job msi)
X
); printf '%s\n' \"\$job_text\" | grep -q '^    continue-on-error: true\$'"
check "  it runs on Windows" sh -c "job_text=\$(cat <<'X'
$(job msi)
X
); printf '%s\n' \"\$job_text\" | grep -q '^    runs-on: windows-'"
check "  it signs only where the secret exists, else says it is unsigned" sh -c "job_text=\$(cat <<'X'
$(job msi)
X
); printf '%s\n' \"\$job_text\" | grep -q 'signtool' && printf '%s\n' \"\$job_text\" | grep -q 'is not signed'"
check "  it uploads the file for the release job" grep -q 'name: msi-win-x64' "$flow"
check "  the release job downloads it but does not fail without it" sh -c "grep -B3 'pattern: msi-\\*' '$flow' | grep -q '^        continue-on-error: true\$'"
check "  the release job waits for it, and runs whatever it came to" sh -c "job_text=\$(cat <<'X'
$(job release)
X
); printf '%s\n' \"\$job_text\" | grep -q '^    needs: .*msi' && printf '%s\n' \"\$job_text\" | grep -q 'if: \${{ !cancelled() }}'"

# ---- the release's files
# What release-complete.sh asks of a release without a key, for 2.15.0, as it was before the MSI. A file added to the
# list on purpose changes this hash on purpose, in the same commit; the MSI is never on it.
list=$(sh "$here/release-complete.sh" 2.15.0 --list /dev/null)
check "release-complete.sh asks for the same files as before the MSI" is "$(printf '%s\n' "$list" | md5sum | cut -d' ' -f1)" 777ca104b625fbfc4b990b42f90dcd6b
check "  none of them is an .msi" sh -c "! printf '%s\n' '$list' | grep -q '\\.msi\$'"
names=$(printf '%s\n' "$list"; echo code-arena-2.15.0-win-x64.msi)
check "  a release with the MSI is whole all the same" sh -c "printf '%s\n' '$names' | sh '$here/release-complete.sh' 2.15.0 - /dev/null >/dev/null 2>&1"
check "  a release without it is whole" sh -c "printf '%s\n' '$list' | sh '$here/release-complete.sh' 2.15.0 - /dev/null >/dev/null 2>&1"

[ "$failed" -eq 0 ] && echo "all of it held" || { echo "$failed failed"; exit 1; }
