//! `code-arena plugin …` and the chat's `/plugin …`, which take the same words. What came with catalogues is here; the
//! rest is `plugins::command`'s.

use std::path::{Path, PathBuf};

use ca_core::compat::Agents;
use ca_settings::Settings;
use ca_settings::schema;

use super::{Place, View, last_shown, named, origins, show};

pub const USAGE: &str = "plugin [list | install PATH|GIT_URL | enable NAME | disable NAME | remove NAME]\n\
plugin catalogue [list | add ADDRESS|FOLDER [--name NAME] [--ref BRANCH] | refresh [NAME] | remove NAME]\n\
plugin search [WORDS] | show NAME[@CATALOGUE] [FILE | --all] | install NAME@CATALOGUE [--yes | --sha256 HASH]\n\
plugin update [NAME [--yes | --sha256 HASH]]";

/// The most entries a search lists.
const MOST: usize = 50;

/// Where the command runs, with the person's plugins that are on.
#[derive(Debug, Clone)]
pub struct Here {
    pub place: Place,
    settings_file: PathBuf,
    yours: Vec<String>,
    in_force: Vec<String>,
}

impl Here {
    pub fn new(paths: &ca_core::Paths, settings: &Settings, home: Option<PathBuf>, cwd: &Path) -> Here {
        let list = |s| serde_json::from_value::<Vec<String>>(settings.persons(s)).unwrap_or_default();
        let settings_file = paths.settings_file();
        // Only your own list, read now and with the agents you name: a project's files turn no plugin on.
        let yours = Settings::load(&settings_file, None, Default::default()).strings(&schema::PLUGINS);
        let mut in_force = list(&schema::PLUGINS);
        in_force.extend(yours.iter().filter(|n| !in_force.contains(n)).cloned().collect::<Vec<_>>());
        let agents = Agents::new(&list(&schema::COMPAT_AGENTS));
        Here {
            place: Place { data: paths.data.clone(), home, cwd: cwd.to_path_buf(), agents },
            settings_file,
            yours,
            in_force,
        }
    }
}

impl Here {
    /// The names of the plugins the person has on.
    pub fn yours(&self) -> &[String] {
        &self.yours
    }
}

/// Whether `/plugin` is the chat's own: not when a command or a skill of the person's or the project's has that name,
/// which goes on being theirs.
pub fn is_ours(sources: &[ca_agent::library::Source]) -> bool {
    let lib = ca_agent::library::load(sources);
    !lib.commands.iter().any(|c| c.name == "plugin") && !lib.skills.iter().any(|s| s.name == "plugin")
}

/// A line's words, those in quotes as one.
pub fn words(line: &str) -> Vec<String> {
    let (mut out, mut word, mut quote, mut any) = (Vec::new(), String::new(), None, false);
    for c in line.chars() {
        match (quote, c) {
            (Some(q), c) if q == c => quote = None,
            (None, '"' | '\'') => (quote, any) = (Some(c), true),
            (None, c) if c.is_whitespace() => {
                if any || !word.is_empty() {
                    out.push(std::mem::take(&mut word));
                }
                any = false;
            }
            (_, c) => word.push(c),
        }
    }
    if any || !word.is_empty() {
        out.push(word);
    }
    out
}

/// `/plugin …` in the chat: what is said of it. It may take a while (a fetch), so it runs off the chat's own thread.
pub async fn slash(here: Here, line: String) -> String {
    let done = tokio::task::spawn_blocking(move || run(&here, &words(&line))).await;
    match done {
        Ok(Ok((said, _))) => said,
        Ok(Err(e)) => format!("{e:#}"),
        Err(e) => format!("It ended unexpectedly: {e}"),
    }
}

/// The value after an option, and the words without both.
fn option<'a>(words: &mut Vec<&'a str>, name: &str) -> anyhow::Result<Option<&'a str>> {
    let Some(at) = words.iter().position(|w| *w == name) else { return Ok(None) };
    if at + 1 >= words.len() {
        anyhow::bail!("{name} needs a value after it.");
    }
    words.remove(at);
    Ok(Some(words.remove(at)))
}

fn flag(words: &mut Vec<&str>, name: &str) -> bool {
    let had = words.len();
    words.retain(|w| *w != name);
    words.len() < had
}

/// Runs one command: what is said, and the exit code.
pub fn run(here: &Here, args: &[String]) -> anyhow::Result<(String, i32)> {
    let (place, data) = (&here.place, &here.place.data);
    let mut w: Vec<&str> = args.iter().map(String::as_str).collect();
    let said = |r: Result<String, String>| r.map(|t| (t, 0)).map_err(|e| anyhow::anyhow!(e));
    match w.first().copied() {
        Some("catalogue" | "catalog") => {
            let (name, reference) = (option(&mut w, "--name")?, option(&mut w, "--ref")?);
            match w[1..] {
                [] | ["list"] => said(catalogues(data)),
                ["add", address] => said(super::add(place, address, name, reference)),
                ["refresh"] => said(super::refresh(place, None).map(|l| l.join("\n"))),
                ["refresh", n] => said(super::refresh(place, Some(n)).map(|l| l.join("\n"))),
                ["remove", n] => said(super::remove(data, n)),
                _ => Ok((USAGE.into(), 2)),
            }
        }
        Some("search") => said(search(data, &w[1..].join(" "))),
        Some("show") => {
            let all = flag(&mut w, "--all");
            match w[1..] {
                [spec] => said(show(place, spec, all, None).map(|v| format!("{}\n\n{}", v.text, next(here, &v)))),
                [spec, file] => said(show(place, spec, false, Some(file)).map(|v| v.text)),
                _ => Ok((USAGE.into(), 2)),
            }
        }
        // A folder or an address is installed as it always was; NAME@CATALOGUE is neither.
        Some("install") if w.get(1).is_some_and(|s| from_catalogue(s, &place.cwd)) => {
            let (yes, hash) = (flag(&mut w, "--yes"), option(&mut w, "--sha256")?);
            match w[1..] {
                [spec] => said(take(here, spec, yes, hash)),
                _ => Ok((USAGE.into(), 2)),
            }
        }
        Some("update") => {
            let (yes, hash) = (flag(&mut w, "--yes"), option(&mut w, "--sha256")?);
            match w[1..] {
                [] if !yes && hash.is_none() => said(updates(place)),
                [name] => said(update(here, name, yes, hash)),
                _ => Ok((USAGE.into(), 2)),
            }
        }
        _ => crate::plugins::command(data, &here.settings_file, &here.yours, &here.in_force, args, &place.agents),
    }
}

/// Whether what is to be installed is named as an entry of a catalogue. A folder here of that very name goes first, as
/// it did before there were catalogues.
fn from_catalogue(spec: &str, cwd: &Path) -> bool {
    named(spec).is_some_and(|(_, of)| of.is_some()) && !cwd.join(spec).exists()
}

/// What to do once an entry was shown.
fn next(here: &Here, v: &View) -> String {
    let s = &v.shown;
    match v.changes {
        Some(false) => "Nothing was changed.".into(),
        Some(true) if here.yours.contains(&s.name) => format!(
            "Nothing was changed yet. plugin update {} --yes trusts exactly this, and puts it in the place of the one you have on.",
            s.name
        ),
        Some(true) => format!(
            "Nothing was changed yet. plugin update {} --yes puts exactly this in its place; it stays off.",
            s.name
        ),
        None => format!(
            "Nothing is installed yet. plugin install {}@{} --yes installs exactly this, turned off. --all shows the text of every file.",
            s.name, s.catalogue
        ),
    }
}

/// Installs what was shown, when the person says so (`yes`: what was last shown to them, `hash`: that one); else shows
/// it, and says how to install it.
fn take(here: &Here, spec: &str, yes: bool, hash: Option<&str>) -> Result<String, String> {
    let (place, data) = (&here.place, &here.place.data);
    let (c, e) = super::find(data, spec)?;
    let spec = format!("{}@{}", e.name, c.name);
    let last = last_shown(data, &e.name, &c.address);
    let given = |s: &super::Shown| hash.is_some_and(|h| h.trim().eq_ignore_ascii_case(&s.sha256));
    if let Some(s) = &last {
        if hash.is_none() && yes {
            return super::install(place, &spec, &s.sha256, &here.yours);
        }
        // When that does not go, it is put together again below, and the reason is the one it gives then.
        if given(s)
            && let Ok(done) = super::install(place, &spec, &s.sha256, &here.yours)
        {
            return Ok(done);
        }
    }
    let v = show(place, &spec, false, None)?;
    // A hash names what it is of: that content was looked at, here or elsewhere.
    if given(&v.shown) {
        return super::install(place, &spec, &v.shown.sha256, &here.yours);
    }
    let first = match (yes, hash) {
        (_, Some(_)) => "It was not installed: it is not what that hash is of. This is what it holds now.\n\n",
        (true, None) => "It was not installed: this is what it holds, look at it first.\n\n",
        _ => "",
    };
    Ok(format!("{first}{}\n\n{}", v.text, next(here, &v)))
}

/// `plugin update`: every catalogue that something is installed from read again, and what is another there now.
fn updates(place: &Place) -> Result<String, String> {
    let from = origins(&place.data);
    let mut all: Vec<&str> = from.values().map(|o| o.catalogue_address.as_str()).collect();
    all.sort_unstable();
    all.dedup();
    if all.is_empty() {
        return Ok("Nothing is installed from a catalogue.".into());
    }
    let (mut said, mut unread) = (Vec::new(), false);
    let here = super::all(&place.data)?;
    for c in here.iter().filter(|c| all.contains(&c.address.as_str())) {
        let line = super::again(place, c);
        unread |= !line.as_ref().is_ok_and(|r| r.whole);
        said.push(line.map_or_else(|e| e, |r| r.said));
    }
    for (name, o) in from.iter().filter(|(_, o)| !here.iter().any(|c| c.address == o.catalogue_address)) {
        said.push(format!("{name}: its catalogue ({}) was removed, so it gets no updates.", o.catalogue_address));
        unread = true;
    }
    let newer = origins(&place.data).values().filter(|o| o.newer.is_some()).count();
    said.push(match newer {
        // Not of one that could not be asked.
        0 if unread => "Of what could be read again, all is as its catalogues have it.".into(),
        0 => "What you installed is as its catalogues have it.".into(),
        _ => "Nothing was changed. plugin update NAME shows what changed.".into(),
    });
    Ok(said.join("\n"))
}

fn update(here: &Here, name: &str, yes: bool, hash: Option<&str>) -> Result<String, String> {
    let (place, data) = (&here.place, &here.place.data);
    let Some(o) = origins(data).remove(name) else {
        return Err(format!(
            "{} was not installed from a catalogue: plugin list says what was.",
            super::text::line(name, 64)
        ));
    };
    let Some(c) = super::all(data)?.into_iter().find(|c| c.address == o.catalogue_address) else {
        return Err(format!(
            "The catalogue {name} came from ({}) was removed: add it again to update it.",
            o.catalogue_address
        ));
    };
    // What the person says yes to is what they were shown, so the catalogue is not read again under it.
    let away = if !yes && hash.is_none() { super::again(place, &c).err() } else { None };
    let said = take(here, &format!("{name}@{}", c.name), yes, hash)?;
    Ok(away.map_or(said.clone(), |why| format!("{why} This is of what was read last.\n\n{said}")))
}

fn catalogues(data: &Path) -> Result<String, String> {
    let all = super::listed(data)?;
    if all.is_empty() {
        return Ok(
            "No catalogue yet, and nothing is fetched until you add one: plugin catalogue add ADDRESS|FOLDER.".into()
        );
    }
    let lines: Vec<String> = all
        .iter()
        .map(|(c, entries)| {
            let at = c.commit.as_deref().map(|c| format!(" at commit {}", super::short(c))).unwrap_or_default();
            match entries {
                Ok(e) => format!("{}  {}  {}{at}", c.name, super::count(e.len()), c.address),
                Err(e) => format!("{}  {e}", c.name),
            }
        })
        .collect();
    Ok(lines.join("\n"))
}

fn search(data: &Path, words: &str) -> Result<String, String> {
    let all = super::listed(data)?;
    if all.is_empty() {
        return catalogues(data);
    }
    let mut lines: Vec<String> = all.iter().filter_map(|(_, e)| e.as_ref().err().cloned()).collect();
    let (found, from) = (super::search(&all, words), origins(data));
    for (c, e) in found.iter().take(MOST) {
        let address = all.iter().find(|(k, _)| k.name == *c).map(|(k, _)| k.address.as_str());
        let mine = from.get(&e.name).filter(|o| Some(o.catalogue_address.as_str()) == address);
        let mine = mine
            .map_or("", |o| if o.newer.is_some() { " [installed, another version is there]" } else { " [installed]" });
        let version = if e.version.is_empty() { String::new() } else { format!(" {}", e.version) };
        let skill = if e.kind == super::Kind::Skill { " (skill)" } else { "" };
        lines.push(format!("{}@{c}{version}{skill}{mine}  {}", e.name, e.description));
    }
    if found.is_empty() {
        lines.push(format!("Nothing in your catalogues has the words {}.", super::text::line(words, 100)));
    } else if found.len() > MOST {
        lines.push(format!("and {} more: give more words", found.len() - MOST));
    } else {
        lines.push("plugin show NAME@CATALOGUE says what one holds.".into());
    }
    Ok(lines.join("\n"))
}
