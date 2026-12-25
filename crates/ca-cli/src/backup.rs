//! `code-arena backup` and `restore`: the settings and data folders in one zip file, the session store as a
//! consistent copy of it. Keys and tokens are left out unless `--with-secrets` asks for them. A restore moves what it
//! replaces into a `before-restore-*` folder, and removes nothing. [`timed`] makes one by itself every few days.

use std::fs::File;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

use anyhow::{Context as _, bail};
use serde_json::{Value, json};
use zip::write::SimpleFileOptions;

use crate::app::App;

pub mod timed;

/// The archive's layout, as its manifest says it.
const FORMAT: u64 = 1;
const MANIFEST: &str = "manifest.json";
const STORE: &str = "data/sessions.db";

/// What of the data folder is the person's: the rest (logs, caches, downloads, browser profiles) is made again.
const DATA: &[&str] = &[
    "results",
    "undo",
    "memory",
    "history",
    "sessions",
    "jobs",
    "ide",
    "ide-backups",
    "ide.json",
    "workspaces",
    "recent-folders.json",
    "plugins",
    // The PET's characters that were brought in, and which were.
    "pets",
    // That no scene is to come until the person says.
    "scenes.json",
    "reminders.json",
    // Which plugins are from a catalogue: those are held back whole until they are trusted.
    "catalogues/catalogues.json",
    "trust.json",
    "trusted-hooks",
    "trusted-plugins",
    "arena-projects.json",
    "skills-usage.json",
    "chat-backlog",
    "reached-servers",
];

/// What of the settings folder is Code Arena's own, not the person's. Notices that wait to be sent are of this
/// computer's runs: put back later they would be sent a second time.
const NOT_CONFIG: &[&str] = &["builtin-skills", "plugin-skills", crate::push::kept::FOLDER];

/// A lock or a half-written file, which is nobody's: a half-written settings file may hold keys.
fn of_a_moment(name: &str) -> bool {
    [".lock", ".tmp", ".part", ".code-arena-tmp"].iter().any(|end| name.ends_with(end))
}

/// The name of the file a copy is of: the last good content of a settings file is kept as `NAME.bak`, a broken list of
/// schedules as `NAME.bad`.
fn copied(name: &str) -> &str {
    name.strip_suffix(".bak").or_else(|| name.strip_suffix(".bad")).unwrap_or(name)
}

/// Whether the file of this name in the archive is looked through for keys and tokens: a JSON file at the top of the
/// settings folder, or a copy of one.
fn holds_settings(name: &str) -> bool {
    name.strip_prefix("config/").is_some_and(|n| !n.contains('/') && copied(n).ends_with(".json"))
}

/// A run record put back says nothing of a run that goes on or is still to be taken up: what ran when the backup was
/// made has ended since, here or on the computer it was made on, and would be done a second time.
fn ended_run(name: &str, bytes: Vec<u8>) -> Vec<u8> {
    if !(name.starts_with("config/schedules/") && name.ends_with(".json")) {
        return bytes;
    }
    let Ok(mut run) = serde_json::from_slice::<Value>(&bytes) else { return bytes };
    let running = run["outcome"]["state"] == "running";
    if !running && run.get("cut").is_none() {
        return bytes;
    }
    if running {
        run["outcome"] = json!({"state": "interrupted"});
    }
    if let Some(map) = run.as_object_mut() {
        map.remove("cut");
    }
    serde_json::to_vec_pretty(&run).unwrap_or(bytes)
}

/// The file that holds keys, in the settings folder.
const KEYS: &str = "credentials.json";

/// What stands where a key or token was left out.
const LEFT_OUT: &str = "(left out of the backup)";

/// Whether a value of this name is a key or a token.
fn names_a_secret(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    ["token", "apikey", "api_key", "api-key", "secret", "password", "authorization"].iter().any(|w| name.contains(w))
}

/// Takes the keys and tokens written out in a settings file (`env` and `headers` of a server, the push address, any
/// value named as one). A `${NAME}` and the word `keyring` name where one is kept, and stay. Whether any was taken.
fn take_secrets(value: &mut Value, all: bool) -> bool {
    let mut taken = false;
    match value {
        Value::Object(map) => {
            for (name, v) in map {
                let all_below = all || name == "env" || name == "headers";
                if name == "notify.push"
                    && let Some(url) = v.get_mut("url")
                {
                    taken |= take_secrets(url, true);
                }
                if names_a_secret(name) && v.is_string() {
                    taken |= take_secrets(v, true);
                } else {
                    taken |= take_secrets(v, all_below);
                }
            }
        }
        Value::Array(list) => {
            for v in list {
                taken |= take_secrets(v, all);
            }
        }
        Value::String(s) if all && !s.is_empty() && !s.starts_with("${") && s != "keyring" && s != LEFT_OUT => {
            *s = LEFT_OUT.into();
            taken = true;
        }
        _ => {}
    }
    taken
}

/// Puts into a restored settings file the keys and tokens the file in its place has where they were left out.
fn keep_secrets(restored: &mut Value, now: Option<&Value>) {
    match restored {
        Value::Object(map) => {
            for (name, v) in map {
                keep_secrets(v, now.and_then(|n| n.get(name)));
            }
        }
        Value::Array(list) => {
            for (i, v) in list.iter_mut().enumerate() {
                keep_secrets(v, now.and_then(|n| n.get(i)));
            }
        }
        Value::String(s) if s == LEFT_OUT => {
            if let Some(Value::String(mine)) = now {
                s.clone_from(mine);
            }
        }
        _ => {}
    }
}

/// The files under `at` (a file or a folder), with their names in the archive. Links are not followed.
fn files(at: &Path, name: String, into: &mut Vec<(String, PathBuf)>) -> std::io::Result<()> {
    let Ok(meta) = std::fs::symlink_metadata(at) else { return Ok(()) };
    if meta.is_file() {
        into.push((name, at.to_path_buf()));
    } else if meta.is_dir() {
        for entry in std::fs::read_dir(at)? {
            let entry = entry?;
            let Some(part) = entry.file_name().to_str().map(str::to_string) else { continue };
            files(&entry.path(), format!("{name}/{part}"), into)?;
        }
    }
    Ok(())
}

fn private(options: &mut std::fs::OpenOptions) -> &mut std::fs::OpenOptions {
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(options, 0o600);
    options
}

fn stamp() -> String {
    chrono::Local::now().format("%Y%m%d-%H%M%S").to_string()
}

/// What a backup or a restore did.
pub struct Done {
    pub files: usize,
    /// Settings files with keys or tokens left out of them.
    pub without: Vec<String>,
}

/// Where backups are put together, in the data folder: an unpacked copy of the whole store is part of it, which has no
/// place beside the backup (a folder that is synced, a drive others read).
const WORK: &str = "backup-work";

/// A folder of a backup's own while it is put together: `backup-work/N`, held by `N.lock` beside it, which the system
/// lets go however the process ends. What one that was cut off left is removed as the next begins.
struct Work {
    dir: PathBuf,
    _held: crate::schedules::Claim,
}

impl Work {
    fn begin(data: &Path) -> anyhow::Result<Work> {
        let all = data.join(WORK);
        private_dir(&all)?;
        let mut mine = None;
        for n in 0..9 {
            let dir = all.join(n.to_string());
            if mine.is_some() && !dir.exists() {
                continue;
            }
            let Some(held) = crate::schedules::claim_file(&all.join(format!("{n}.lock")))? else { continue };
            match std::fs::remove_dir_all(&dir) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    return Err(e).with_context(|| dir.display().to_string());
                }
                _ => {}
            }
            // The first that is free; those after it are only cleared.
            if mine.is_none() {
                private_dir(&dir)?;
                mine = Some(Work { dir, _held: held });
            }
        }
        mine.context("too many backups are being made at once")
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A folder only its owner reads.
fn private_dir(dir: &Path) -> std::io::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(dir)
}

/// Where a backup is copied to before it has its name.
fn part_of(to: &Path) -> PathBuf {
    let mut name = to.file_name().unwrap_or_default().to_os_string();
    name.push(".part");
    to.with_file_name(name)
}

/// How a finished archive is copied, flushed, from one file to another: told apart so that a test can stop it midway.
type Copies<'a> = &'a dyn Fn(&Path, &Path) -> std::io::Result<()>;

fn copied_whole(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut o = std::fs::OpenOptions::new();
    let mut out = private(o.write(true).create(true).truncate(true)).open(to)?;
    std::io::copy(&mut File::open(from)?, &mut out)?;
    out.sync_all()
}

/// The manifest of a backup, read.
fn manifest_of(zip: &mut zip::ZipArchive<File>) -> anyhow::Result<Value> {
    let mut text = String::new();
    zip.by_name(MANIFEST).context("this is no backup of Code Arena")?.read_to_string(&mut text)?;
    Ok(serde_json::from_str(&text)?)
}

/// Writes the backup of `config` and `data` to `to`, which must not be there yet.
pub fn backup(config: &Path, data: &Path, to: &Path, with_secrets: bool) -> anyhow::Result<Done> {
    backup_by(config, data, to, with_secrets, &copied_whole)
}

/// It is put together in the data folder and copied under another name; only a copy that reads as a backup gets `to`.
fn backup_by(config: &Path, data: &Path, to: &Path, with_secrets: bool, copies: Copies<'_>) -> anyhow::Result<Done> {
    let to = std::path::absolute(to)?;
    if to.exists() {
        bail!("{} is there already: name another file", to.display());
    }
    if to.starts_with(config) || to.starts_with(data) {
        bail!("a backup is not written inside the folders it backs up");
    }
    let mut list = Vec::new();
    for name in DATA {
        files(&data.join(name), format!("data/{name}"), &mut list)?;
    }
    for entry in std::fs::read_dir(config).into_iter().flatten() {
        let entry = entry?;
        let Some(name) = entry.file_name().to_str().map(str::to_string) else { continue };
        if NOT_CONFIG.contains(&name.as_str())
            || name.starts_with("before-restore-")
            || (copied(&name) == KEYS && !with_secrets)
        {
            continue;
        }
        files(&entry.path(), format!("config/{name}"), &mut list)?;
    }

    list.retain(|(name, _)| !of_a_moment(name));
    let work = Work::begin(data)?;
    let (zipped, snapshot) = (work.dir.join("backup.zip"), work.dir.join("sessions.db"));
    let part = part_of(&to);
    let done = (|| -> anyhow::Result<Done> {
        let store = data.join("sessions.db");
        if store.is_file() {
            ca_session::snapshot_to(&store, &snapshot).context("the session store could not be copied")?;
            list.insert(0, (STORE.to_string(), snapshot.clone()));
        }
        let mut o = std::fs::OpenOptions::new();
        let out = private(o.write(true).create(true).truncate(true)).open(&zipped)?;
        let mut zip = zip::ZipWriter::new(out);
        let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        let mut done = Done { files: 0, without: Vec::new() };
        for (name, path) in &list {
            // One that went away since it was listed (swept by a program that runs) is not an error.
            let mut from = match File::open(path) {
                Ok(f) => f,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e).with_context(|| path.display().to_string()),
            };
            let settings = !with_secrets && holds_settings(name);
            let large = from.metadata()?.len() >= u64::from(u32::MAX) / 2;
            if settings {
                let mut text = String::new();
                from.read_to_string(&mut text).with_context(|| path.display().to_string())?;
                // One that is no JSON cannot be looked through, so it is not taken.
                let Ok(mut value) = ca_settings::jsonc::parse(&text) else {
                    done.without.push(name.clone());
                    continue;
                };
                if take_secrets(&mut value, false) {
                    done.without.push(name.clone());
                    text = serde_json::to_string_pretty(&value)?;
                }
                zip.start_file(name.as_str(), options)?;
                zip.write_all(text.as_bytes())?;
            } else {
                zip.start_file(name.as_str(), options.large_file(large))?;
                std::io::copy(&mut from, &mut zip)?;
            }
            done.files += 1;
        }
        let manifest = json!({
            "format": FORMAT,
            "version": env!("CARGO_PKG_VERSION"),
            "created": chrono::Local::now().to_rfc3339(),
            "secrets": with_secrets,
        });
        zip.start_file(MANIFEST, options)?;
        zip.write_all(manifest.to_string().as_bytes())?;
        zip.finish()?;
        let place = || format!("the copy to {}", to.display());
        copies(&zipped, &part).with_context(place)?;
        let same = std::fs::metadata(&part)?.len() == std::fs::metadata(&zipped)?.len();
        let read = zip::ZipArchive::new(File::open(&part)?).ok().is_some_and(|mut z| manifest_of(&mut z).is_ok());
        if !same || !read {
            bail!("the copy to {} does not read as it was written", to.display());
        }
        std::fs::rename(&part, &to).with_context(place)?;
        if let Some(dir) = to.parent() {
            ca_core::durable::sync_dir(dir);
        }
        Ok(done)
    })();
    // Renamed, unless it failed.
    let _ = std::fs::remove_file(&part);
    done
}

/// Where an archive's name goes: under one of the two folders, and nowhere else.
fn place(name: &str, config: &Path, data: &Path) -> Option<(PathBuf, PathBuf)> {
    let (root, rest) = match name.split_once('/')? {
        ("config", rest) => (config, rest),
        ("data", rest) => (data, rest),
        _ => return None,
    };
    let rest = Path::new(rest);
    (rest.components().all(|c| matches!(c, Component::Normal(_)))).then(|| (root.to_path_buf(), rest.to_path_buf()))
}

/// Puts the backup `from` in place of what `config` and `data` hold. What is replaced is moved into
/// `before-restore-TIME` in the same folder. Files the backup does not have are left.
pub fn restore(config: &Path, data: &Path, from: &Path) -> anyhow::Result<Done> {
    let mut zip = zip::ZipArchive::new(File::open(from).with_context(|| from.display().to_string())?)
        .context("this is no backup file")?;
    let manifest = manifest_of(&mut zip)?;
    if manifest["format"] != FORMAT {
        bail!("this backup is of a newer Code Arena: update this one ({})", ca_core::inside::update_words());
    }
    // Every file is read through before anything is replaced: a damaged archive changes nothing.
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        let name = entry.name()?.into_owned();
        if name != MANIFEST && !entry.is_dir() && place(&name, config, data).is_none() {
            bail!("the backup names a file outside the folders: {name}");
        }
        std::io::copy(&mut entry, &mut std::io::sink()).with_context(|| format!("{name} in the backup"))?;
    }
    std::fs::create_dir_all(data)?;
    std::fs::create_dir_all(config)?;
    let store = data.join("sessions.db");
    let Some(_alone) = ca_session::alone(&store) else {
        bail!("Code Arena is running and has the session store open: close it, then restore");
    };
    let before = format!("before-restore-{}", stamp());
    let keep = |root: &Path, rest: &Path| -> std::io::Result<()> {
        let to = root.join(&before).join(rest);
        if let Some(dir) = to.parent() {
            std::fs::create_dir_all(dir)?;
        }
        match std::fs::rename(root.join(rest), to) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    };
    // The store is opened where it was unpacked first: one of a newer version is refused before anything is replaced.
    let staged = data.join("restore-part");
    let _ = std::fs::remove_dir_all(&staged);
    let has_store = zip.index_for_name(STORE).is_some();
    if has_store {
        std::fs::create_dir_all(&staged)?;
        let mut o = std::fs::OpenOptions::new();
        let mut out = private(o.write(true).create_new(true)).open(staged.join("sessions.db"))?;
        std::io::copy(&mut zip.by_name(STORE)?, &mut out)?;
        out.sync_all()?;
        drop(ca_session::Store::open(&staged.join("sessions.db")).context("the backup's session store")?);
    }
    let mut done = Done { files: 0, without: Vec::new() };
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        let name = entry.name()?.into_owned();
        let Some((root, rest)) = place(&name, config, data) else { continue };
        if entry.is_dir() || name == STORE {
            continue;
        }
        let to = root.join(&rest);
        let now = std::fs::read_to_string(&to).ok();
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes)?;
        if holds_settings(&name)
            && let Ok(mut value) = serde_json::from_slice::<Value>(&bytes)
            && String::from_utf8_lossy(&bytes).contains(LEFT_OUT)
        {
            let mine = now.as_deref().and_then(|t| ca_settings::jsonc::parse(t).ok());
            keep_secrets(&mut value, mine.as_ref());
            bytes = serde_json::to_vec_pretty(&value)?;
            if String::from_utf8_lossy(&bytes).contains(LEFT_OUT) {
                done.without.push(name.clone());
            }
        }
        let mut bytes = ended_run(&name, bytes);
        if name.starts_with("config/schedules/") && name.ends_with("/issues") {
            bytes = crate::schedules::issues::put_back(bytes, now.as_deref().map(str::as_bytes));
        }
        keep(&root, &rest)?;
        ca_core::durable::write_private(&to, &bytes)?;
        done.files += 1;
    }
    if has_store {
        // Set where the store finishes a move that was cut off (`Store::open`): a power cut here leaves the old store or
        // the new one, never none.
        let ready = data.join("sessions.db.salvage");
        std::fs::rename(staged.join("sessions.db"), &ready)?;
        ca_core::durable::sync_dir(data);
        // Its log with it: an old one beside the new store would be taken for its own.
        for name in ["sessions.db-wal", "sessions.db-shm", "sessions.db"] {
            keep(data, Path::new(name))?;
        }
        std::fs::rename(&ready, &store)?;
        ca_core::durable::sync_dir(data);
        done.files += 1;
    }
    let _ = std::fs::remove_dir_all(&staged);
    Ok(done)
}

pub fn backup_command(
    app: &App,
    to: Option<PathBuf>,
    with_secrets: bool,
    by_itself: &timed::Args,
) -> anyhow::Result<()> {
    if let Some(done) = timed::command(app, by_itself) {
        return done;
    }
    let to = to.unwrap_or_else(|| PathBuf::from(format!("code-arena-backup-{}.zip", stamp())));
    let done = backup(&app.paths.config, &app.paths.data, &to, with_secrets)?;
    println!("{} files backed up to {}", done.files, to.display());
    if with_secrets {
        println!("It holds your keys and tokens: keep it as you keep them.");
    } else {
        println!("Keys and tokens written in the settings were left out (--with-secrets takes them).");
        for name in &done.without {
            println!("  left out of or with: {name}");
        }
    }
    println!(
        "It holds your conversations, which may hold secrets. Sign-ins kept in the system's keyring are not in it."
    );
    Ok(())
}

pub fn restore_command(app: &App, from: &Path) -> anyhow::Result<()> {
    let done = restore(&app.paths.config, &app.paths.data, from)?;
    println!(
        "{} files restored. What they replaced is in before-restore-* in the settings and data folders.",
        done.files
    );
    for name in &done.without {
        println!("  a key or token to fill in: {name}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(at: PathBuf, text: &str) {
        std::fs::create_dir_all(at.parent().expect("parent")).expect("dirs");
        std::fs::write(at, text).expect("write");
    }

    fn read(at: PathBuf) -> String {
        std::fs::read_to_string(at).expect("read")
    }

    fn all_of(zip: &Path) -> String {
        let mut z = zip::ZipArchive::new(File::open(zip).expect("open")).expect("zip");
        let mut out = String::new();
        for i in 0..z.len() {
            let mut e = z.by_index(i).expect("entry");
            let mut bytes = Vec::new();
            e.read_to_end(&mut bytes).expect("read");
            out.push_str(&e.name().expect("name"));
            out.push_str(&String::from_utf8_lossy(&bytes));
        }
        out
    }

    #[test]
    fn the_computers_key_for_phones_and_the_paired_phones_are_in_no_backup() {
        let home = tempfile::tempdir().expect("dir");
        let (config, data) = (home.path().join("config"), home.path().join("data"));
        put(config.join("settings.json"), "{}");
        put(data.join("memory/notes.md"), "remember");
        put(data.join(crate::phone::FOLDER).join("key.der"), "the computer's key");
        put(data.join(crate::phone::FOLDER).join("phones.json"), "the paired phones");
        put(data.join(crate::resident::guard::PHONE.file), "how it is spoken to");
        // Not with the keys and secrets the person asks for either.
        for (name, secrets) in [("a.zip", false), ("b.zip", true)] {
            let zip = home.path().join(name);
            backup(&config, &data, &zip, secrets).expect("backup");
            let held = all_of(&zip);
            assert!(
                held.contains("remember") && !held.contains("phone") && !held.contains("the computer's key"),
                "{held}"
            );
        }
    }

    #[test]
    fn a_backup_leaves_secrets_out_and_restores_onto_what_is_there() {
        let home = tempfile::tempdir().expect("dir");
        let (config, data) = (home.path().join("config"), home.path().join("data"));
        let settings = r#"{"agent.compactAt": 70, // mine
            "mcpServers": {"x": {"url": "https://x", "headers": {"Authorization": "Bearer hunter2"}, "env": {"K": "${K}"}}}}"#;
        put(config.join("settings.json"), settings);
        put(config.join(KEYS), r#"{"key": "sk-topsecret"}"#);
        put(data.join("memory/notes.md"), "remember");
        put(data.join("logs/a.log"), "noise");
        let store = data.join("sessions.db");
        let id = {
            let s = ca_session::Store::open(&store).expect("open");
            s.create("/p", "m", "ask").expect("session")
        };
        let zip = home.path().join("b.zip");
        let done = backup(&config, &data, &zip, false).expect("backup");
        assert_eq!(done.without, ["config/settings.json"]);
        let held = all_of(&zip);
        assert!(!held.contains("hunter2") && !held.contains("sk-topsecret") && !held.contains("noise"), "{held}");
        assert!(held.contains("${K}"));
        assert!(backup(&config, &data, &zip, false).is_err(), "never written over");
        let names = || {
            let mut all: Vec<String> = std::fs::read_dir(home.path())
                .expect("dir")
                .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
                .collect();
            all.sort();
            all
        };
        assert_eq!(names(), ["b.zip", "config", "data"], "nothing else is left beside it");

        // Changed since: the settings, the memory, the store.
        put(config.join("settings.json"), &settings.replace("70", "50"));
        put(data.join("memory/notes.md"), "forgot");
        std::fs::remove_file(&store).expect("lose the store");
        let open = ca_session::Store::open(&store).expect("open");
        assert!(restore(&config, &data, &zip).is_err(), "not under a program that has it open");
        drop(open);
        let done = restore(&config, &data, &zip).expect("restore");
        assert!(done.without.is_empty(), "{:?}", done.without);
        let now = read(config.join("settings.json"));
        assert!(now.contains("70") && now.contains("Bearer hunter2"), "{now}");
        assert_eq!(read(config.join(KEYS)), r#"{"key": "sk-topsecret"}"#);
        assert_eq!(read(data.join("memory/notes.md")), "remember");
        assert!(ca_session::Store::open(&store).expect("open").summary(&id).is_ok());
        let before = std::fs::read_dir(&data)
            .expect("dir")
            .filter_map(|e| e.ok())
            .find(|e| e.file_name().to_string_lossy().starts_with("before-restore-"))
            .expect("kept aside");
        assert_eq!(read(before.path().join("memory/notes.md")), "forgot");
        assert!(before.path().join("sessions.db").exists());

        let with = home.path().join("c.zip");
        backup(&config, &data, &with, true).expect("backup");
        let held = all_of(&with);
        assert!(held.contains("hunter2") && held.contains("sk-topsecret"));
    }

    #[test]
    fn copies_of_settings_keep_no_secret_and_a_run_put_back_is_not_done_again() {
        let home = tempfile::tempdir().expect("dir");
        let (config, data) = (home.path().join("config"), home.path().join("data"));
        let secret = r#"{"mcpServers": {"x": {"env": {"K": "hunter2"}}}}"#;
        put(config.join("settings.json.bak"), secret);
        put(config.join("schedules.json.bad"), secret);
        put(config.join(".settings.json.1-0.code-arena-tmp"), secret);
        put(config.join("credentials.json.bak"), "sk-topsecret");
        put(config.join("notices-unsent/1.json"), "old notice");
        put(config.join("schedules/n.lock"), "");
        put(config.join("schedules/n/a.json"), r#"{"id": "a", "outcome": {"state": "running"}}"#);
        put(config.join("schedules/n/b.json"), r#"{"id": "b", "outcome": {"state": "interrupted"}, "cut": true}"#);
        put(data.join("chat-backlog/s1"), "https://arena");
        put(data.join("reached-servers"), "https://arena:443\n");
        let zip = home.path().join("b.zip");
        backup(&config, &data, &zip, false).expect("backup");
        let held = all_of(&zip);
        for not in ["hunter2", "sk-topsecret", "old notice", "n.lock", "code-arena-tmp"] {
            assert!(!held.contains(not), "{not}: {held}");
        }
        assert!(held.contains("data/chat-backlog/s1") && held.contains("data/reached-servers"), "{held}");
        std::fs::remove_dir_all(&config).expect("lost");
        restore(&config, &data, &zip).expect("restore");
        for run in ["a", "b"] {
            let v: Value = serde_json::from_str(&read(config.join(format!("schedules/n/{run}.json")))).expect("json");
            assert_eq!((&v["outcome"]["state"], v.get("cut")), (&json!("interrupted"), None), "{v}");
        }
    }

    #[test]
    fn a_restore_keeps_where_plugins_are_from_and_which_issues_started_a_run_since() {
        let home = tempfile::tempdir().expect("dir");
        let (config, data) = (home.path().join("config"), home.path().join("data"));
        let (issues, from) = (config.join("schedules/n/issues"), data.join("catalogues/catalogues.json"));
        put(issues.clone(), r#"{"issues": {"h/o/r#1": 10}, "started": [10]}"#);
        put(from.clone(), r#"{"catalogues": []}"#);
        put(data.join("catalogues/read/c/repo.git/HEAD"), "fetched again");
        let zip = home.path().join("b.zip");
        backup(&config, &data, &zip, false).expect("backup");
        assert!(!all_of(&zip).contains("fetched again"));
        put(issues.clone(), r#"{"issues": {"h/o/r#1": 10, "h/o/r#2": 20}, "started": [10, 20]}"#);
        std::fs::remove_file(&from).expect("lost");
        restore(&config, &data, &zip).expect("restore");
        let v: Value = serde_json::from_str(&read(issues)).expect("json");
        assert_eq!(v["issues"], json!({"h/o/r#1": 10, "h/o/r#2": 20}), "the second is not started again");
        assert_eq!(read(from), r#"{"catalogues": []}"#);
    }

    /// What 2.12 keeps of the person in the data folder: each of those is in a backup, and the pictures made from
    /// the characters are not.
    #[test]
    fn the_scenes_put_away_and_the_characters_brought_in_are_put_back_and_their_made_pictures_are_not_kept() {
        let home = tempfile::tempdir().expect("dir");
        let (config, data) = (home.path().join("config"), home.path().join("data"));
        put(config.join("settings.json"), "{}");
        put(data.join("scenes.json"), r#"{"until": "told"}"#);
        put(data.join("reminders.json"), "[]");
        put(data.join("pets/mina/pet.json"), r#"{"id": "mina"}"#);
        put(data.join("pets-made/mina/idle.png"), "drawn again");
        let zip = home.path().join("b.zip");
        backup(&config, &data, &zip, false).expect("backup");
        assert!(!all_of(&zip).contains("drawn again"));
        put(data.join("scenes.json"), "{}");
        std::fs::remove_file(data.join("reminders.json")).expect("lost");
        std::fs::remove_dir_all(data.join("pets")).expect("lost");
        restore(&config, &data, &zip).expect("restore");
        assert_eq!(read(data.join("scenes.json")), r#"{"until": "told"}"#);
        assert_eq!(read(data.join("reminders.json")), "[]");
        assert_eq!(read(data.join("pets/mina/pet.json")), r#"{"id": "mina"}"#);
    }

    #[test]
    fn a_name_that_leaves_the_folders_is_refused() {
        let (c, d) = (Path::new("/c"), Path::new("/d"));
        for name in ["data/../x", "config//etc/passwd", "other/x", "data/a/../../x"] {
            assert!(place(name, c, d).is_none(), "{name}");
        }
        assert_eq!(place("data/undo/a", c, d), Some((PathBuf::from("/d"), PathBuf::from("undo/a"))));
    }

    /// While it is copied and after it was cut off, the unpacked store is in the data folder alone.
    #[test]
    fn the_unpacked_store_is_never_beside_the_backup_and_what_a_cut_off_one_left_goes_with_the_next() {
        let home = tempfile::tempdir().expect("dir");
        let (config, data, out) = (home.path().join("config"), home.path().join("data"), home.path().join("out"));
        put(config.join("settings.json"), "{}");
        std::fs::create_dir_all(&out).expect("out");
        ca_session::Store::open(&data.join("sessions.db")).expect("open").create("/p", "m", "ask").expect("session");
        let there = |dir: &Path| -> Vec<String> {
            let all = std::fs::read_dir(dir).into_iter().flatten();
            all.map(|e| e.expect("entry").file_name().to_string_lossy().into_owned()).collect()
        };
        let midway = |from: &Path, to: &Path| {
            let bytes = std::fs::read(from)?;
            std::fs::write(to, &bytes[..bytes.len() / 2])?;
            assert_eq!(there(&out), ["b.zip.part"]);
            assert!(there(&data.join(WORK).join("0")).contains(&"sessions.db".to_string()));
            Err(std::io::Error::other("no space left"))
        };
        let e = backup_by(&config, &data, &out.join("b.zip"), false, &midway).err().expect("full");
        assert!(format!("{e:#}").contains("no space left"), "{e:#}");
        assert!(there(&out).is_empty() && there(&data.join(WORK)) == ["0.lock"], "{:?}", there(&data.join(WORK)));
        // Half a copy whose writing said all was well is no backup either.
        let short = |from: &Path, to: &Path| std::fs::write(to, &std::fs::read(from)?[..40]);
        assert!(backup_by(&config, &data, &out.join("b.zip"), false, &short).is_err());
        assert!(there(&out).is_empty());
        // Killed: its folder is there and its lock is free.
        put(data.join(WORK).join("0/sessions.db"), "a conversation");
        put(data.join(WORK).join("3/sessions.db"), "a conversation");
        backup(&config, &data, &out.join("b.zip"), false).expect("backup");
        assert_eq!(there(&out), ["b.zip"]);
        assert!(!data.join(WORK).join("0").exists() && !data.join(WORK).join("3").exists());
        // One that runs keeps its own.
        let other = Work::begin(&data).expect("free");
        put(other.dir.join("sessions.db"), "its own");
        backup(&config, &data, &out.join("c.zip"), false).expect("backup");
        assert_eq!(read(other.dir.join("sessions.db")), "its own");
    }
}
