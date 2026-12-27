#!/usr/bin/env python3
"""Writes the licences of all that is in the Android app into one text, which its About shows.

Usage: scripts/android-licences.py METADATA OUT
METADATA is what `cargo metadata --locked --format-version 1 --filter-platform aarch64-linux-android` prints. The
licences of the Rust packages lie beside their sources, and Solid's in web/node_modules (npm ci). What a package's own
folder does not hold is named here, by hand: a package that is new and brings no licence stops the build.
Tried out by `python3 scripts/android-licences.py --test`.
"""

import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
LIBRARY = "ca-phone-jni"
FILES = re.compile(r"(licen[cs]e|copying|notice|copyright|unlicense)", re.IGNORECASE)
NO_TEXT = {".rs", ".py", ".toml", ".json", ".html"}

# Not a Rust package: what else is in the app. Each: its name, its licence, whose it is.
ZXING = ("ZXing 3.5.4 (com.google.zxing:core)", "Apache-2.0", "Copyright the ZXing authors")
RUST = ("The Rust standard library", "MIT OR Apache-2.0", "Copyright the Rust project's contributors")
# The font alone is in the app; what is said of it stands beside it for the window too (crates/ca-native/assets/NOTICE).
CODICONS = (
    "Codicons\n\nThe signs of this app are drawn with the font codicon.ttf (https://github.com/microsoft/vscode-codicons), "
    "unchanged.\nCopyright (c) Microsoft Corporation. Licensed under the Creative Commons Attribution 4.0 International "
    "licence:\nhttps://creativecommons.org/licenses/by/4.0/"
)
SQLITE = "SQLite\n\nThe authors of SQLite gave it to everybody: it is in the public domain and has no licence."


def shipped(metadata: dict) -> list[dict]:
    """The packages whose code is in the library: no build script, no macro, no test needs count."""
    packages = {each["id"]: each for each in metadata["packages"]}
    nodes = {each["id"]: each for each in metadata["resolve"]["nodes"]}
    first = [each["id"] for each in metadata["packages"] if each["name"] == LIBRARY]
    if len(first) != 1:
        raise SystemExit(f"android-licences: {LIBRARY} is in the metadata {len(first)} times")
    seen: set[str] = set()
    waits = first
    while waits:
        at = waits.pop()
        if at in seen:
            continue
        seen.add(at)
        for dep in nodes[at]["deps"]:
            macro = any("proc-macro" in target["kind"] for target in packages[dep["pkg"]]["targets"])
            if not macro and any(kind["kind"] is None for kind in dep["dep_kinds"]):
                waits.append(dep["pkg"])
    # Ours have no source: their licence is the first of the list.
    return sorted((packages[each] for each in seen if packages[each]["source"]), key=lambda p: (p["name"], p["version"]))


def texts(folder: Path) -> list[str]:
    """The licence files of a package, those in a folder of their own too."""
    found = [each for each in sorted(folder.iterdir()) if FILES.search(each.name)]
    files = []
    for each in found:
        files += sorted(each.iterdir()) if each.is_dir() else [each]
    return [each.read_text("utf-8", "replace").strip() for each in files if each.is_file() and each.suffix not in NO_TEXT]


def words(text: str) -> str:
    """The same licence broken into other lines is the same."""
    return " ".join(text.split())


def standard(licence: str, all_texts: list[str]) -> str:
    """The licence's own text without anybody's name, from a package that has it."""
    if "Apache-2.0" in licence:
        whole = [t for t in all_texts if "Apache License" in t[:200] and "END OF TERMS AND CONDITIONS" in t]
        if whole:
            return min(whole, key=len)
    elif "MIT" in licence:
        whole = [t for t in all_texts if words(t).startswith("Permission is hereby granted, free of charge")]
        if whole:
            return min(whole, key=len)
    raise SystemExit(f"android-licences: no text for {licence}")


def lines(text: str) -> str:
    """Without the blanks at the ends of lines and the pages' ends some files have; one empty line between paragraphs."""
    tidy = "\n".join(line.rstrip() for line in text.replace("\r", "").replace("\f", "\n").splitlines())
    return re.sub(r"\n{3,}", "\n\n", tidy).strip()


def write(metadata: dict, ours: str, solid: str, solid_version: str) -> str:
    groups: dict[str, tuple[list[str], str]] = {}

    def add(name: str, text: str) -> None:
        names, _ = groups.setdefault(words(text), ([], text))
        if name not in names:
            names.append(name)

    packages = shipped(metadata)
    found = {each["id"]: texts(Path(each["manifest_path"]).parent) for each in packages}
    every = [text for each in found.values() for text in each]
    bare = [(f"{p['name']} {p['version']}", p["license"], ", ".join(p["authors"])) for p in packages if not found[p["id"]]]
    for each in packages:
        for text in found[each["id"]]:
            add(f"{each['name']} {each['version']}", text)
    add(f"solid-js {solid_version}", solid)
    for name, licence, whose in [*bare, ZXING, RUST]:
        if not licence:
            raise SystemExit(f"android-licences: {name} says no licence")
        add(f"{name}, {whose}" if whose else name, standard(licence, every))
    parts = [f"Code Arena\n\n{lines(ours)}"]
    for names, text in sorted(groups.values(), key=lambda group: group[0][0].lower()):
        parts.append(f"{', '.join(names)}\n\n{lines(text)}")
    parts += [CODICONS, SQLITE]
    return "\n\n* * *\n\n".join(parts) + "\n"


def tried() -> None:
    import tempfile

    with tempfile.TemporaryDirectory() as folder:
        def package(name: str, kind: str = "lib", licence: str = "MIT", **files: str) -> dict:
            at = Path(folder, name)
            at.mkdir()
            for file, text in files.items():
                (at / file).write_text(text, "utf-8")
            return {
                "id": name, "name": name, "version": "1.0.0", "license": licence, "authors": [f"{name}'s author"],
                "source": None if name == LIBRARY else "registry", "manifest_path": str(at / "Cargo.toml"),
                "targets": [{"kind": [kind]}],
            }

        def needs(name: str, *others: tuple[str, str | None]) -> dict:
            return {"id": name, "deps": [{"pkg": pkg, "dep_kinds": [{"kind": kind}]} for pkg, kind in others]}

        mit = "Permission is hereby granted, free of charge"
        apache = "Apache License\nVersion 2.0\nEND OF TERMS AND CONDITIONS"
        metadata = {
            "packages": [
                package(LIBRARY),
                package("a", LICENSE_MIT="Copyright a\n\n" + mit),
                package("b", LICENSE_MIT="Copyright a\n" + mit, LICENSE_APACHE=apache),
                package("bare", licence="MIT OR Apache-2.0"),
                package("macro", "proc-macro", LICENSE="the macro's"),
                package("built", LICENSE="the build script's"),
                package("other", LICENSE="nobody's need"),
            ],
            "resolve": {"nodes": [
                needs(LIBRARY, ("a", None), ("macro", None), ("built", "build")),
                needs("a", ("b", None), ("bare", None)), needs("b"), needs("bare"),
                needs("macro"), needs("built"), needs("other"),
            ]},
        }
        text = write(metadata, "ours", "Solid's words", "1.9.20")
        parts = text.split("\n\n* * *\n\n")
        assert parts[0] == "Code Arena\n\nours", parts[0]
        assert parts[1].startswith("a 1.0.0, b 1.0.0\n\nCopyright a"), "the same words are there once"
        assert "bare 1.0.0, bare's author" in text and ZXING[0] in text and "solid-js 1.9.20" in text and "SQLite" in text
        assert "codicon.ttf" in text and "creativecommons.org/licenses/by/4.0" in text
        for not_in_it in ("the macro's", "the build script's", "nobody's need"):
            assert not_in_it not in text, not_in_it
        metadata["packages"][3]["license"] = None
        try:
            write(metadata, "ours", "", "1")
        except SystemExit:
            pass
        else:
            raise AssertionError("a package without a licence must stop the build")
    print("android-licences: as it should be")


def main() -> None:
    if sys.argv[1:] == ["--test"]:
        tried()
        return
    metadata, out = map(Path, sys.argv[1:])
    solid = ROOT / "web/node_modules/solid-js"
    text = write(
        json.loads(metadata.read_text("utf-8")),
        (ROOT / "LICENSE").read_text("utf-8"),
        (solid / "LICENSE").read_text("utf-8"),
        json.loads((solid / "package.json").read_text("utf-8"))["version"],
    )
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(text, "utf-8")
    print(f"android-licences: {out}, {len(text)} signs")


if __name__ == "__main__":
    main()
