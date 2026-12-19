"use strict";
// Where the program is, which version it must be, what is said when there is none; and that no program travels with the
// extension: no bin/ in the manifest or the package script, nothing in the sources that runs a bundled one.
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const P = require("../out/program.js");
const root = path.join(__dirname, "..");
const read = (p) => fs.readFileSync(path.join(root, p), "utf8");

const files = (...f) => (p) => f.includes(p);
const unix = (env = {}, home = "/home/ann") => ({ platform: "linux", env, home });
const win = (env = {}, home = "C:\\Users\\Ann") => ({ platform: "win32", env, home });

test("finding the program: the setting, then PATH, then the install folders, else nothing", () => {
  const table = [
    // [name, setting, env, files that exist, expected path and how]
    ["the setting wins even when PATH has one", " /opt/ca/code-arena ", unix({ PATH: "/usr/bin:/bin" }), ["/usr/bin/code-arena"], ["/opt/ca/code-arena", "setting"]],
    ["the setting is taken as it is when nothing is there", "/nowhere/ca", unix({}), [], ["/nowhere/ca", "setting"]],
    ["PATH, in order", "", unix({ PATH: "/a:/b:/c" }), ["/b/code-arena", "/c/code-arena"], ["/b/code-arena", "path"]],
    ["PATH before the install folders", "", unix({ PATH: "/a" }), ["/a/code-arena", "/home/ann/.code-arena/bin/code-arena"], ["/a/code-arena", "path"]],
    ["install.sh's folder", "", unix({ PATH: "/usr/bin" }), ["/home/ann/.code-arena/bin/code-arena"], ["/home/ann/.code-arena/bin/code-arena", "folder"]],
    ["CODE_ARENA_INSTALL_DIR first", "", unix({ CODE_ARENA_INSTALL_DIR: "/srv/ca" }), ["/srv/ca/code-arena", "/home/ann/.code-arena/bin/code-arena"], ["/srv/ca/code-arena", "folder"]],
    ["~/.local/bin", "", unix({}), ["/home/ann/.local/bin/code-arena"], ["/home/ann/.local/bin/code-arena", "folder"]],
    ["~/.cargo/bin", "", unix({}), ["/home/ann/.cargo/bin/code-arena"], ["/home/ann/.cargo/bin/code-arena", "folder"]],
    ["/usr/local/bin with no PATH at all (a launcher)", "", unix({}), ["/usr/local/bin/code-arena"], ["/usr/local/bin/code-arena", "folder"]],
    ["/opt/homebrew/bin", "", { platform: "darwin", env: {}, home: "/Users/ann" }, ["/opt/homebrew/bin/code-arena"], ["/opt/homebrew/bin/code-arena", "folder"]],
    ["a relative or empty PATH entry is never searched", "", unix({ PATH: ":bin:./x::/ok" }), ["bin/code-arena", "./x/code-arena", "/code-arena", "code-arena"], null],
    ["nothing", "", unix({ PATH: "/usr/bin" }), [], null],
    ["Windows: PATH is case-insensitive and code-arena.exe is the name", "", win({ Path: "C:\\tools;D:\\bin" }), ["D:\\bin\\code-arena.exe", "D:\\bin\\code-arena"], ["D:\\bin\\code-arena.exe", "path"]],
    ["Windows: install.ps1's folder under LOCALAPPDATA", "", win({ LOCALAPPDATA: "C:\\Users\\Ann\\AppData\\Local" }), ["C:\\Users\\Ann\\AppData\\Local\\Programs\\code-arena\\code-arena.exe"], ["C:\\Users\\Ann\\AppData\\Local\\Programs\\code-arena\\code-arena.exe", "folder"]],
    ["Windows: CODE_ARENA_INSTALL_DIR", "", win({ CODE_ARENA_INSTALL_DIR: "E:\\ca" }), ["E:\\ca\\code-arena.exe"], ["E:\\ca\\code-arena.exe", "folder"]],
    ["Windows: ~/.cargo/bin", "", win({}), ["C:\\Users\\Ann\\.cargo\\bin\\code-arena.exe"], ["C:\\Users\\Ann\\.cargo\\bin\\code-arena.exe", "folder"]],
    ["Windows: nothing, and no /usr/local/bin", "", win({}), ["/usr/local/bin/code-arena"], null],
  ];
  for (const [name, setting, env, have, want] of table) {
    const got = P.findProgram(setting, env, files(...have));
    assert.deepEqual(got && [got.path, got.how], want, name);
  }
});

test("finding the program: an unreadable folder is passed over; the extension's own folder is never a place", () => {
  const throwing = (p) => { if (p.startsWith("/a/")) throw new Error("EACCES"); return p === "/b/code-arena"; };
  assert.equal(P.findProgram("", unix({ PATH: "/a:/b" }), throwing).path, "/b/code-arena");
  const asked = [];
  P.findProgram("", unix({ PATH: "/usr/bin" }), (p) => { asked.push(p); return false; });
  assert.ok(asked.length > 3);
  assert.ok(asked.every((p) => !/extensions|\.vscode|\/ext\//.test(p)), asked.join(" "));
  assert.deepEqual(P.installFolders(unix({})), [
    "/home/ann/.code-arena/bin", "/home/ann/.local/bin", "/home/ann/.cargo/bin",
    "/usr/local/bin", "/opt/homebrew/bin", "/home/linuxbrew/.linuxbrew/bin", "/usr/bin",
    "/home/ann/.nix-profile/bin", "/nix/var/nix/profiles/default/bin", "/run/current-system/sw/bin",
  ]);
});

test("finding the program: where the package managers put it", () => {
  const table = [
    ["apt, dnf, pacman: /usr/bin with no PATH (a launcher)", unix({}), "/usr/bin/code-arena"],
    ["Homebrew on Apple silicon", { platform: "darwin", env: {}, home: "/Users/ann" }, "/opt/homebrew/bin/code-arena"],
    ["Homebrew on Linux", unix({}), "/home/linuxbrew/.linuxbrew/bin/code-arena"],
    ["Nix profile", unix({}), "/home/ann/.nix-profile/bin/code-arena"],
    ["Nix default profile", unix({}), "/nix/var/nix/profiles/default/bin/code-arena"],
    ["NixOS system profile", unix({}), "/run/current-system/sw/bin/code-arena"],
    ["winget's links folder", win({ LOCALAPPDATA: "C:\\Users\\Ann\\AppData\\Local" }), "C:\\Users\\Ann\\AppData\\Local\\Microsoft\\WinGet\\Links\\code-arena.exe"],
    ["Scoop's shims (home)", win({}), "C:\\Users\\Ann\\scoop\\shims\\code-arena.exe"],
    ["Scoop's shims (SCOOP)", win({ SCOOP: "D:\\scoop" }), "D:\\scoop\\shims\\code-arena.exe"],
    ["Scoop's global shims", win({ SCOOP_GLOBAL: "C:\\ProgramData\\scoop" }), "C:\\ProgramData\\scoop\\shims\\code-arena.exe"],
    ["Chocolatey's shims (ChocolateyInstall)", win({ ChocolateyInstall: "C:\\ProgramData\\chocolatey" }), "C:\\ProgramData\\chocolatey\\bin\\code-arena.exe"],
    ["Chocolatey's shims (ProgramData)", win({ ProgramData: "C:\\ProgramData" }), "C:\\ProgramData\\chocolatey\\bin\\code-arena.exe"],
    ["winget machine-scope links", win({ ProgramFiles: "C:\\Program Files" }), "C:\\Program Files\\WinGet\\Links\\code-arena.exe"],
    ["Program Files", win({ ProgramFiles: "C:\\Program Files" }), "C:\\Program Files\\code-arena\\code-arena.exe"],
  ];
  for (const [name, env, file] of table) {
    const got = P.findProgram("", env, files(file));
    assert.deepEqual(got && [got.path, got.how], [file, "folder"], name);
  }
  assert.equal(P.findProgram("", win({}), files("/usr/bin/code-arena")), null, "no unix folders on Windows");
});

test("the real file test: a folder called code-arena on PATH is not a program", () => {
  const os = require("node:os");
  const { nodeFindProgram, isFile } = require("../out/node-host.js");
  const d = fs.mkdtempSync(path.join(os.tmpdir(), "ca-find-"));
  // The finder is asked for this machine's own platform: on Windows it looks for code-arena.exe and splits PATH at
  // ";" (a ":" would cut "C:\..."), so the files, the name and the separator here follow the platform that runs.
  const exe = process.platform === "win32" ? "code-arena.exe" : "code-arena";
  fs.mkdirSync(path.join(d, "dir", exe), { recursive: true });
  fs.mkdirSync(path.join(d, "file"));
  fs.writeFileSync(path.join(d, "file", exe), "x");
  assert.equal(isFile(path.join(d, "dir", exe)), false);
  assert.equal(isFile(path.join(d, "file", exe)), true);
  const found = nodeFindProgram("", process.platform, { PATH: [path.join(d, "dir"), path.join(d, "file")].join(path.delimiter) });
  assert.equal(found && found.path, path.join(d, "file", exe));
});

test("version contract: the oldest driver is a declared constant, and older ones are told apart", () => {
  assert.equal(P.MIN_DRIVER_VERSION, "1.8.0");
  assert.equal(P.isTooOld("1.7.0"), true);
  assert.equal(P.isTooOld("1.7.99"), true);
  assert.equal(P.isTooOld("0.9.0"), true);
  assert.equal(P.isTooOld("1.8.0"), false);
  assert.equal(P.isTooOld("1.8.2"), false);
  assert.equal(P.isTooOld("1.10.0"), false, "numeric, not text, order");
  assert.equal(P.isTooOld("2.0.0"), false, "a newer program keeps working");
  assert.equal(P.isTooOld("9.9.9"), false);
  assert.equal(P.isTooOld("1.8.0-rc1"), true, "a pre-release of the minimum is older than it");
  assert.equal(P.isTooOld("1.9.0-rc1"), false);
  assert.equal(P.isTooOld("v1.8.0"), false);
  assert.equal(P.isTooOld("garbage"), false, "an unreadable version is not judged");
  assert.equal(P.compareVersions("1.8.0+build5", "1.8.0"), 0);
  // the extension's own version is no longer a condition: it is only the minimum that counts
  assert.ok(P.compareVersions(JSON.parse(read("package.json")).version, P.MIN_DRIVER_VERSION) >= 0);
});

test("version contract: the words name the version found, the version needed and the real update command", () => {
  const old = P.tooOldText("1.7.0", "linux", undefined);
  assert.equal(
    old,
    "Code Arena 1.7.0 is installed on this computer, but this extension needs 1.8.0 or newer. Update it: run the install command again (curl -fsSL https://github.com/Binchitects/code-arena/releases/latest/download/install.sh | sh). It replaces the installed version.",
  );
  assert.ok(!/code-arena update/.test(old), "1.7 has no update command");
  const newer = P.updateHint("linux", "1.8.0");
  assert.match(newer, /run `code-arena update`, or run the install command again/);
  assert.match(P.tooOldText("1.7.0", "win32", "wsl"), /installed in WSL.*install\.ps1 \| iex/);
  const proto = P.protocolText({ protocol: 3, version: "2.0.0" }, 2, "darwin", "dev-container");
  assert.match(proto, /^Code Arena 2\.0\.0 installed in the container speaks editor protocol 3, but this extension speaks 2\. This extension is the older side/);
  const older = P.protocolText({ protocol: 1, version: "1.9.0" }, 2, "linux", undefined);
  assert.match(older, /protocol 1, but this extension speaks 2\. Update it: run `code-arena update`/);
  assert.equal(P.protocolNeedsProgramUpdate({ protocol: 1 }, 2), true);
  assert.equal(P.protocolNeedsProgramUpdate({ protocol: 3 }, 2), false);
  assert.match(P.protocolText({ protocol: 3 }, 2, "linux", undefined), /^The Code Arena program installed on this computer/);
  assert.equal(P.isMismatchRefusal("version 1.0.0 does not match 1.8.0"), true);
  assert.equal(P.isMismatchRefusal("protocol 3 is not 2"), true);
  assert.equal(P.isMismatchRefusal("This session was taken over by another window."), false);
});

test("the nocli view data: the host kind, the command of the system, the sentence every place says", () => {
  const kinds = [
    [undefined, "local", "Code Arena is not installed on this computer."],
    ["ssh-remote", "ssh", "Code Arena is not installed on the SSH host."],
    ["wsl", "wsl", "Code Arena is not installed in WSL."],
    ["dev-container", "container", "Code Arena is not installed in the container."],
    ["attached-container", "container", "Code Arena is not installed in the container."],
    ["codespaces", "remote", "Code Arena is not installed on the remote machine."],
  ];
  for (const [remote, kind, headline] of kinds) {
    const v = P.noProgramView("linux", remote);
    assert.equal(v.kind, kind);
    assert.equal(v.headline, headline);
    assert.equal(v.text, `${headline} Install Code Arena on the machine where your folder is, then open this view.`);
  }
  assert.equal(P.noProgramView("linux", undefined).command, "curl -fsSL https://github.com/Binchitects/code-arena/releases/latest/download/install.sh | sh");
  assert.equal(P.noProgramView("darwin", undefined).os, "unix");
  assert.equal(P.noProgramView("win32", undefined).command, "irm https://github.com/Binchitects/code-arena/releases/latest/download/install.ps1 | iex");
  assert.equal(P.noProgramView("win32", undefined).os, "windows");
  // the commands are the README's, character for character
  const readme = fs.readFileSync(path.join(root, "..", "..", "README.md"), "utf8");
  assert.ok(readme.includes(P.INSTALL_COMMAND_UNIX) && readme.includes(P.INSTALL_COMMAND_WINDOWS));
  assert.ok(readme.includes("\n### Install\n") && P.INSTALL_PAGE_URL === "https://github.com/Binchitects/code-arena#install");
});

test("the welcome view of a missing program in the manifest says the same things as the data", () => {
  const pkg = JSON.parse(read("package.json"));
  const w = pkg.contributes.viewsWelcome.filter((x) => /state == nocli/.test(x.when));
  const text = w.map((x) => x.contents).join("\n");
  assert.ok(text.includes(P.INSTALL_SENTENCE));
  for (const k of ["local", "ssh", "wsl", "container", "remote"]) {
    const entry = w.find((x) => x.when.endsWith(`hostKind == ${k}`));
    assert.ok(entry, k);
    const view = P.noProgramView("linux", { local: undefined, ssh: "ssh-remote", wsl: "wsl", container: "dev-container", remote: "tunnel" }[k]);
    assert.equal(entry.contents, view.headline, k);
  }
  assert.ok(w.find((x) => x.when.endsWith("installOs == unix")).contents.includes(P.INSTALL_COMMAND_UNIX));
  assert.ok(w.find((x) => x.when.endsWith("installOs == windows")).contents.includes(P.INSTALL_COMMAND_WINDOWS));
  for (const b of ["Copy install command", "Open terminal (command typed, not run)", "Open install page", "Choose program…", "Check again"]) assert.ok(text.includes(`[${b}]`), b);
  assert.ok(w.filter((x) => x.when.includes("codeArena.notInstalled") && !x.when.includes("!codeArena.notInstalled")).length === w.length - 1, "the install guidance is only for no program at all");
  const cannot = w.find((x) => x.when.includes("!codeArena.notInstalled"));
  assert.ok(cannot && /cannot be run/.test(cannot.contents) && cannot.contents.includes("[Choose program…]") && cannot.contents.includes("[Check again]") && cannot.contents.includes("[Show Log]"));
  assert.ok(!text.includes("`"), "no backticks: welcome content shows them as they are");
  assert.ok(!/download program|Download Code Arena|downloadProgram/i.test(text), "the extension downloads nothing");
});

test("no program is bundled: not in the manifest, the package script, the sources or the checks", () => {
  assert.ok(!/bin\//.test(read("package.json")), "package.json names no bin/");
  for (const f of ["scripts/build-vsix.sh", "scripts/vsix-manifest.js"]) {
    const code = read(f).split("\n").filter((l) => !/^\s*(#|\/\/)/.test(l)).join("\n");
    assert.ok(!/(?<![.\w])bin\//.test(code), `${f} stages no bin/ folder`);
    assert.ok(!/TargetPlatform/.test(code), `${f} makes no platform package`);
  }
  const build = read("scripts/build-vsix.sh");
  assert.ok(!/--binary\)|--target\)/.test(build), "the script takes no --binary or --target");
  const pkg = JSON.parse(read("package.json"));
  assert.ok(!JSON.stringify(pkg).includes("TargetPlatform"));
  assert.deepEqual(pkg.extensionKind, ["workspace"], "the extension runs where the folder is, so it finds the program of that machine");
  for (const f of fs.readdirSync(path.join(root, "src")).filter((x) => x.endsWith(".ts") && !x.endsWith(".d.ts"))) {
    const s = read(`src/${f}`);
    assert.ok(!/extensionPath|join\([^)]*extensionUri[^)]*"bin"|bundled|chmod/i.test(s.replace(/\/\*[\s\S]*?\*\//g, "").replace(/\/\/.*$/gm, "")), `${f} runs no bundled program`);
  }
  assert.ok(!fs.existsSync(path.join(root, "bin")), "no bin/ folder");
});

test("no downloader: no command, no activation event, no settings key, no URL fetch of a program", () => {
  const pkg = JSON.parse(read("package.json"));
  assert.ok(!pkg.contributes.commands.some((c) => /download/i.test(c.command + c.title)));
  assert.ok(!pkg.activationEvents.some((e) => /download/i.test(e)));
  assert.ok(!Object.keys(pkg.contributes.configuration.properties).some((k) => /download/i.test(k)));
  for (const f of fs.readdirSync(path.join(root, "src")).filter((x) => x.endsWith(".ts"))) {
    assert.ok(!/download|\bfetch\(|https\.get|http\.get|createWriteStream/i.test(read(`src/${f}`).replace(/\/\*[\s\S]*?\*\//g, "").replace(/\/\/.*$/gm, "")), f);
  }
});
