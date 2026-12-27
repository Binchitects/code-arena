//! A picture, a sound, a video or a diagram for the window: a file of the project's, read as bytes, and the
//! system's own player opened on one.
//!
//! One of the IDE's areas: `ide_ext` says how an area joins the driver (its messages and their turn rules, its
//! fields in `state` and `tasks`, its part around a turn).
//!
//! - `media{path, data?}` → `media{path, mime, size, modified, data}`: the file's bytes in base64 (`data: false`
//!   asks for the rest only: a sound or a video is shown by its name and size), or `media{path, error}`. Only a
//!   plain file of the project's, and only up to 50 MB when its bytes are asked for.
//! - `media_open{path}` → `media_open{path}` once the system's player was started on it (xdg-open, open,
//!   start), or `media_open{path, error}`.
//! - `media_save{path, to}` → `media_save{path, to}` once the file was copied to `to` (a path of the project's,
//!   its folders made), or `media_save{path, to, error}`: a picture a tool made, saved where the person said.
//! - `diagram{id, kind, source, dark, theme?}` → `diagram{id, svg}`: a Mermaid diagram (`kind` "mermaid") drawn as
//!   SVG in the window's theme, by mermaid-cli (`mmdc`, the project's own or on `PATH`), else by a headless Chrome or
//!   Chromium with a local copy of mermaid.js (the project's `node_modules`, or the global one) put into the page,
//!   which may read no other file and reach no network, else by this program itself ([`native`], in the colours of
//!   `theme{kind, bg, fg, border, accent}`). The project's own copies run only in a trusted folder (`ide_trust`): a
//!   cloned repository could carry an `mmdc` or a mermaid.js of its own, and a diagram in an answer or a README would
//!   run it as the person. It is drawn on a thread of its own and answered when done; `diagram{id, error}` says what
//!   failed (Mermaid's own words for a diagram that does not parse), `diagram{id, error, missing: true}` that nothing
//!   here draws diagrams (or only the folder's own, not trusted).
//! - `diagram_open{id, kind, source, dark}` → `diagram_open{id}` once the system's browser was started on a page
//!   that draws it (with the local mermaid.js, the project's only in a trusted folder, else Mermaid from its CDN),
//!   or `diagram_open{id, error}`.
//!
//! What a tool made is kept under `.code-arena/media/` at the project's top (see `servers.rs`), and the call's end
//! says where: [`made`] finds those files in its whole result, as `.code-arena/media/NAME`, before the result is
//! cut for the window.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine;
use serde_json::{Value, json};

use crate::ide_ext::{Area, Rule, send};
use crate::ide_files::{Side, modified};

pub(crate) mod native;

/// The most bytes a file's `media` reply carries.
const MOST_BYTES: u64 = 50 * 1024 * 1024;

/// This area in the driver.
pub struct Here;

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] = &[
        ("media", Rule::Side),
        ("media_open", Rule::Side),
        ("media_save", Rule::Side),
        ("diagram", Rule::Side),
        ("diagram_open", Rule::Side),
    ];

    fn side(side: &Side, m: &Value) -> bool {
        let path = m["path"].as_str().unwrap_or("");
        let reply = match m["type"].as_str().unwrap_or("") {
            "media" => media(side, path, m["data"] != false),
            "media_save" => {
                let to = m["to"].as_str().unwrap_or("");
                match save(side, path, to) {
                    Ok(()) => json!({"type": "media_save", "path": path, "to": to}),
                    Err(e) => json!({"type": "media_save", "path": path, "to": to, "error": e}),
                }
            }
            "diagram" => {
                let (out, root, data) = (side.out().clone(), side.workspace().root().to_path_buf(), side.data.clone());
                let asked = Asked::of(m);
                let path = std::env::var_os("PATH");
                std::thread::spawn(move || {
                    let trusted = crate::ide_trust::trusted(&data, &root);
                    let chosen = chosen_browser(&data, &root);
                    let own = native::Native::of(&data);
                    let drawn =
                        asked.drawn(&root, path.as_deref(), trusted, chosen.as_deref(), own.as_ref(), DRAW_TIMEOUT);
                    send(&out, drawn)
                });
                return true;
            }
            "diagram_open" => {
                let asked = Asked::of(m);
                let path = std::env::var_os("PATH");
                let root = side.workspace().root();
                let trusted = crate::ide_trust::trusted(&side.data, root);
                match asked.page(root, path.as_deref(), trusted).and_then(|page| system_open(&page)) {
                    Ok(()) => json!({"type": "diagram_open", "id": asked.id}),
                    Err(e) => json!({"type": "diagram_open", "id": asked.id, "error": e}),
                }
            }
            _ => match side.real(path).and_then(|real| system_open(&real)) {
                Ok(()) => json!({"type": "media_open", "path": path}),
                Err(e) => json!({"type": "media_open", "path": path, "error": e}),
            },
        };
        send(side.out(), reply);
        true
    }
}

/// Where a tool's results are kept, from the project's top.
pub const MADE: &str = ".code-arena/media/";

/// The files a tool made that its result names (`…/.code-arena/media/NAME`, whole or from the top, either slash),
/// as `.code-arena/media/NAME`, each once, in the order said.
pub fn made(text: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for sep in ['/', '\\'] {
        let mark = MADE.replace('/', &sep.to_string());
        for (at, _) in text.match_indices(&mark) {
            let rest = &text[at + mark.len()..];
            let name: String =
                rest.chars().take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.')).collect();
            let name = name.trim_end_matches('.');
            if name.contains('.') && !name.starts_with('.') {
                let key = format!("{MADE}{name}");
                if !found.contains(&key) {
                    found.push(key);
                }
            }
        }
    }
    found.sort_by_key(|k| text.find(&k[MADE.len()..]).unwrap_or(usize::MAX));
    found
}

/// A file of the project's copied to another place of it, the folders on the way made.
fn save(side: &Side, path: &str, to: &str) -> Result<(), String> {
    let from = side.real(path)?;
    if !std::fs::metadata(&from).is_ok_and(|m| m.is_file()) {
        return Err("not there".into());
    }
    let dest = side.entry(to)?;
    if dest.is_dir() {
        return Err("a folder of that name is there".into());
    }
    if let Some(dir) = dest.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::copy(&from, &dest).map(|_| ()).map_err(|e| e.to_string())
}

/// A file's media type, by its name's ending (what the window shows it as).
pub fn mime(path: &str) -> &'static str {
    let ext = path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "svg" => "image/svg+xml",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" | "oga" => "audio/ogg",
        "opus" => "audio/opus",
        "flac" => "audio/flac",
        "m4a" => "audio/mp4",
        "aac" => "audio/aac",
        "weba" => "audio/webm",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "ogv" => "video/ogg",
        "mov" => "video/quicktime",
        _ => "application/octet-stream",
    }
}

fn media(side: &Side, path: &str, with_data: bool) -> Value {
    let fail = |e: &str| json!({"type": "media", "path": path, "error": e});
    let real = match side.real(path) {
        Ok(r) => r,
        Err(e) => return fail(&e),
    };
    let Ok(meta) = std::fs::metadata(&real) else { return fail("not there") };
    if !meta.is_file() {
        return fail("not a plain file (a folder, a pipe or a device is not opened)");
    }
    let shown = side.shown(&real);
    let mut reply = json!({
        "type": "media",
        "path": shown,
        "mime": mime(&shown),
        "size": meta.len(),
        "modified": modified(&meta),
    });
    if with_data {
        if meta.len() > MOST_BYTES {
            return fail("bigger than 50 MB: open it with another program");
        }
        let Ok(bytes) = std::fs::read(&real) else { return fail("it could not be read") };
        reply["data"] = json!(base64::engine::general_purpose::STANDARD.encode(bytes));
    }
    reply
}

/// The system's own program for a file started on it, as the page's "open with the system" is.
pub(crate) fn system_open(real: &Path) -> Result<(), String> {
    let at = real.to_string_lossy();
    let web = at.starts_with("http://") || at.starts_with("https://");
    let (program, before) = opens_with(std::env::consts::OS, web);
    std::process::Command::new(program)
        .args(before)
        .arg(real)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("{program} could not be started: {e}"))
}

/// The program of a system (`std::env::consts::OS`) that opens a file or an address, and what it is given before it.
/// Never a shell: what is opened may be a file of a host's or a link in its terminal, and `cmd /C start` would run what
/// stands after an `&` in its name. On Windows a web address goes to the handler of addresses, as Explorer splits its
/// command line at commas and a host chooses what a link holds.
fn opens_with(system: &str, web: bool) -> (&'static str, &'static [&'static str]) {
    match system {
        "macos" => ("open", &[]),
        "windows" if web => ("rundll32", &["url.dll,FileProtocolHandler"]),
        "windows" => ("explorer", &[]),
        _ => ("xdg-open", &[]),
    }
}

/// The longest diagram source drawn.
const MOST_SOURCE: usize = 64 * 1024;
/// How long a diagram is given to be drawn before its drawer is stopped.
const DRAW_TIMEOUT: Duration = Duration::from_secs(30);
/// Mermaid from its CDN, for a page the browser opens when there is no local copy.
const MERMAID_CDN: &str = "https://cdn.jsdelivr.net/npm/mermaid@10.9.1/dist/mermaid.min.js";

/// A diagram asked for: the key its reply carries, its kind, its source, whether the window is dark, and its
/// theme's colours (for [`native`]).
struct Asked {
    id: Value,
    kind: String,
    source: String,
    dark: bool,
    theme: Value,
}

/// What draws a diagram here.
#[derive(Debug, PartialEq)]
enum Drawer {
    /// mermaid-cli.
    Mmdc(PathBuf),
    /// A headless Chrome or Chromium, with a local mermaid.js.
    Chrome { chrome: PathBuf, mermaid: PathBuf },
}

/// A program by its name in one of `PATH`'s folders (with Windows' endings there), the first that `ok` takes.
fn on_path(name: &str, path: Option<&OsStr>, ok: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let endings: &[&str] = if cfg!(windows) { &[".cmd", ".exe", ""] } else { &[""] };
    std::env::split_paths(path?)
        .flat_map(|d| endings.iter().map(move |e| d.join(format!("{name}{e}"))))
        .find(|c| c.is_file() && ok(c))
}

/// Whether a file found to draw with may be used: any in a trusted folder, else only one from outside the project.
/// The project's own is refused however it was found: in its `node_modules`, in a folder of it on `PATH`, by a
/// `PATH` folder named from wherever this program was started (`node_modules/.bin`, `.`), or by a link into it.
fn usable(found: &Path, root: &Path, trusted: bool) -> bool {
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    trusted || !(found.is_relative() || found.starts_with(root) || real(found).starts_with(real(root)))
}

/// The local mermaid.js: the project's own, else the one npm keeps globally (beside a program on `PATH`), or the
/// one mermaid-cli carries. The project's only in a trusted folder.
fn mermaid_js(root: &Path, path: Option<&OsStr>, trusted: bool) -> Option<PathBuf> {
    let dist = |modules: &Path| {
        [
            modules.join("mermaid/dist/mermaid.min.js"),
            modules.join("@mermaid-js/mermaid-cli/node_modules/mermaid/dist/mermaid.min.js"),
        ]
    };
    let mut places = dist(&root.join("node_modules")).to_vec();
    for dir in path.map(|p| std::env::split_paths(p).collect::<Vec<_>>()).unwrap_or_default() {
        if let Some(prefix) = dir.parent() {
            places.extend(dist(&prefix.join("lib/node_modules")));
            places.extend(dist(&prefix.join("node_modules")));
        }
    }
    places.into_iter().find(|p| p.is_file() && usable(p, root, trusted))
}

/// The browser the person chose (`browser.executable`), as the session in this folder was told it (none: no session
/// has the folder's browser, or none was chosen).
fn chosen_browser(data: &Path, root: &Path) -> Option<String> {
    let b = ca_tools::browser::Browsers::of_profile(&ca_tools::browser::Config::of(data, root).profile)?;
    b.config().executable.map(|p| p.to_string_lossy().into_owned())
}

/// What draws diagrams here: mermaid-cli (the project's, else on `PATH`), else a Chrome (`browser.executable`, as the
/// folder's session has it, when set) with a local mermaid.js. What is the project's own only in a trusted folder.
fn drawer(root: &Path, path: Option<&OsStr>, trusted: bool, executable: Option<&str>) -> Option<Drawer> {
    let ok = |p: &Path| usable(p, root, trusted);
    let own = root.join("node_modules/.bin/mmdc");
    if own.is_file() && ok(&own) {
        return Some(Drawer::Mmdc(own));
    }
    if let Some(mmdc) = on_path("mmdc", path, ok) {
        return Some(Drawer::Mmdc(mmdc));
    }
    // The agent's browser's: `browser.executable` when set, else the first of those it is found among.
    let chrome = match executable {
        Some(e) => ca_tools::browser::find(Some(e)).filter(|c| ok(c))?,
        None => ca_tools::browser::candidates(path).into_iter().find(|c| ok(c))?,
    };
    Some(Drawer::Chrome { chrome, mermaid: mermaid_js(root, path, trusted)? })
}

/// A folder of its own for one drawing, gone when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Result<Scratch, String> {
        Scratch::new_in(&std::env::temp_dir())
    }

    /// One in this folder (made when it is not there).
    fn new_in(base: &Path) -> Result<Scratch, String> {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = base.join(format!("code-arena-diagram-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).map_err(|e| format!("a folder for it could not be made: {e}"))?;
        Ok(Scratch(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Why a program run gave no output: it could not be started, or it failed (what it said).
#[derive(Debug)]
enum Ran {
    Unstarted(String),
    Failed(String),
}

impl From<Ran> for String {
    fn from(r: Ran) -> String {
        match r {
            Ran::Unstarted(e) | Ran::Failed(e) => e,
        }
    }
}

/// A program run to its end in the folder, its output and errors into files there; stopped when it takes too long.
/// Its output, or what it said of its failure.
fn run(mut cmd: std::process::Command, dir: &Path, timeout: Duration) -> Result<String, Ran> {
    let file = |name: &str| std::fs::File::create(dir.join(name)).map_err(|e| Ran::Unstarted(e.to_string()));
    cmd.stdin(std::process::Stdio::null()).stdout(file("stdout")?).stderr(file("stderr")?).current_dir(dir);
    let program = cmd.get_program().to_string_lossy().into_owned();
    let mut child = cmd.spawn().map_err(|e| Ran::Unstarted(format!("{program} could not be started: {e}")))?;
    let start = std::time::Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if start.elapsed() > timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Ran::Failed(format!("it took longer than {} seconds", timeout.as_secs())));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => return Err(Ran::Failed(e.to_string())),
        }
    };
    let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap_or_default();
    if status.success() { Ok(read("stdout")) } else { Err(Ran::Failed(said(&read("stderr"), &status.to_string()))) }
}

/// What a failing program said, shortly: its last lines that are not a stack's frames.
fn said(stderr: &str, otherwise: &str) -> String {
    let lines: Vec<&str> =
        stderr.lines().map(str::trim_end).filter(|l| !l.is_empty() && !l.trim_start().starts_with("at ")).collect();
    let kept = lines[lines.len().saturating_sub(8)..].join("\n");
    if kept.is_empty() { otherwise.to_string() } else { kept.chars().take(1500).collect() }
}

impl Asked {
    fn of(m: &Value) -> Asked {
        Asked {
            id: m["id"].clone(),
            kind: m["kind"].as_str().unwrap_or("mermaid").to_string(),
            source: m["source"].as_str().unwrap_or("").to_string(),
            dark: m["dark"].as_bool().unwrap_or(true),
            theme: m["theme"].clone(),
        }
    }

    fn theme(&self) -> &'static str {
        if self.dark { "dark" } else { "default" }
    }

    /// Mermaid's settings: the theme, and labels as SVG text (the window does not draw an HTML label).
    fn config(&self) -> Value {
        json!({
            "startOnLoad": false,
            "theme": self.theme(),
            "securityLevel": "strict",
            "htmlLabels": false,
            "flowchart": {"htmlLabels": false},
        })
    }

    /// The reply: the diagram drawn, or why not.
    fn drawn(
        &self,
        root: &Path,
        path: Option<&OsStr>,
        trusted: bool,
        chosen: Option<&str>,
        own: Option<&native::Native>,
        timeout: Duration,
    ) -> Value {
        let reply = |field: &str, v: Value| json!({"type": "diagram", "id": self.id, field: v});
        if self.kind != "mermaid" {
            return reply("error", json!(format!("A {} diagram is not drawn here.", self.kind)));
        }
        if self.source.trim().is_empty() || self.source.len() > MOST_SOURCE {
            return reply("error", json!("The diagram is empty, or longer than 64 KB."));
        }
        // One at a time: a session opened again asks for all its diagrams at once, each a browser of its own.
        static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let Some(drawer) = drawer(root, path, trusted, chosen) else {
            // This program's own drawing (in its own queue); where it cannot draw, the reply is as if it were not here.
            let mut absent = None;
            if let Some(own) = own {
                match own.draw(&self.source, &native::theme(&self.theme, self.dark), timeout.min(native::TIMEOUT)) {
                    native::Drawn::Svg(svg) => return reply("svg", json!(svg)),
                    native::Drawn::Failed(e) => return reply("error", json!(e)),
                    native::Drawn::Absent(why) => absent = why,
                }
            }
            let install = "install mermaid-cli (npm install -g @mermaid-js/mermaid-cli)";
            let why = if !trusted && drawer(root, path, true, chosen).is_some() {
                format!(
                    "This folder's own mermaid-cli or mermaid.js draws diagrams only once it is trusted; or {install}."
                )
            } else if let Some(absent) = absent {
                format!("{absent}: install one, or {install}.")
            } else {
                format!("Nothing here draws diagrams: {install}.")
            };
            let mut r = reply("error", json!(why));
            r["missing"] = json!(true);
            return r;
        };
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        match self.draw(&drawer, timeout) {
            Ok(svg) => reply("svg", json!(svg)),
            Err(e) => reply("error", json!(e)),
        }
    }

    fn draw(&self, drawer: &Drawer, timeout: Duration) -> Result<String, String> {
        let dir = Scratch::new()?;
        let write = |name: &str, text: &str| std::fs::write(dir.0.join(name), text).map_err(|e| e.to_string());
        match drawer {
            Drawer::Mmdc(mmdc) => {
                write("in.mmd", &self.source)?;
                write("config.json", &self.config().to_string())?;
                let mut cmd = std::process::Command::new(mmdc);
                cmd.args(["-i", "in.mmd", "-o", "out.svg", "-t", self.theme(), "-b", "transparent"]);
                cmd.args(["-c", "config.json", "-q"]);
                run(cmd, &dir.0, timeout)?;
                std::fs::read_to_string(dir.0.join("out.svg")).map_err(|_| "mmdc drew nothing".to_string())
            }
            Drawer::Chrome { chrome, mermaid } => {
                let js = std::fs::read_to_string(mermaid).map_err(|e| format!("mermaid.js could not be read: {e}"))?;
                write("page.html", &self.page_html(&Mermaid::Inline(&js), true))?;
                let mut cmd = std::process::Command::new(chrome);
                cmd.args(["--headless=new", "--disable-gpu", "--no-first-run", "--no-default-browser-check"]);
                // No network: every request, a local address's too, goes to a proxy that is not there, so a page
                // that sends itself elsewhere reaches nothing (its policy stops its own requests already).
                cmd.args(["--proxy-server=http://127.0.0.1:9", "--proxy-bypass-list=<-loopback>"]);
                cmd.args(["--virtual-time-budget=15000", "--dump-dom"]);
                cmd.arg(format!("--user-data-dir={}", dir.0.join("profile").display()));
                cmd.arg(file_url(&dir.0.join("page.html")));
                dumped(&run(cmd, &dir.0, timeout)?)
            }
        }
    }

    /// A page that draws the diagram with this mermaid.js. For a headless Chrome to print, into its body's text as
    /// `SVG:` and the SVG's base64 (`ERR:` and the error's); else on the page, for a person. A page with mermaid.js
    /// in it loads nothing: its policy lets it run only its own scripts, and fetch, show or send nothing elsewhere.
    fn page_html(&self, mermaid: &Mermaid, dump: bool) -> String {
        let source = in_script(&serde_json::to_string(&self.source).unwrap_or_default());
        let config = self.config().to_string();
        let b64 = "(s => btoa(unescape(encodeURIComponent(s))))";
        let error = "String(e && e.message || e)";
        let (ok, fail) = if dump {
            (
                format!("document.body.textContent = 'SVG:' + {b64}(svg)"),
                format!("document.body.textContent = 'ERR:' + {b64}({error})"),
            )
        } else {
            ("document.body.innerHTML = svg".to_string(), format!("document.body.textContent = {error}"))
        };
        let (background, color) = if self.dark { ("#1e1e1e", "#cccccc") } else { ("#ffffff", "#3b3b3b") };
        let (policy, mermaid) = match mermaid {
            Mermaid::At(url) => (String::new(), format!("<script src=\"{url}\"></script>")),
            Mermaid::Inline(js) => (
                "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; \
                 script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; font-src data:\">"
                    .to_string(),
                format!("<script>{}</script>", in_script(js)),
            ),
        };
        format!(
            "<!doctype html><meta charset=\"utf-8\">{policy}<title>Diagram</title>\
             <style>body{{margin:24px;background:{background};color:{color};font-family:sans-serif}}</style>\
             <body>{mermaid}<script>(async () => {{ try {{ mermaid.initialize({config}); \
             const {{ svg }} = await mermaid.render('diagram', {source}); {ok} }} catch (e) {{ {fail} }} }})()\
             </script>"
        )
    }

    /// A page of its own the browser opens, drawing the diagram.
    fn page(&self, root: &Path, path: Option<&OsStr>, trusted: bool) -> Result<PathBuf, String> {
        if self.source.len() > MOST_SOURCE {
            return Err("The diagram is longer than 64 KB.".into());
        }
        let mermaid = mermaid_js(root, path, trusted).map(|p| file_url(&p)).unwrap_or_else(|| MERMAID_CDN.to_string());
        let dir = std::env::temp_dir().join("code-arena-diagrams");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let mut h = std::collections::hash_map::DefaultHasher::new();
        std::hash::Hash::hash(&(&self.source, self.dark), &mut h);
        let page = dir.join(format!("{:016x}.html", std::hash::Hasher::finish(&h)));
        std::fs::write(&page, self.page_html(&Mermaid::At(&mermaid), false)).map_err(|e| e.to_string())?;
        Ok(page)
    }
}

/// The mermaid.js a page draws with: at an address, or put into the page whole.
enum Mermaid<'a> {
    At(&'a str),
    Inline(&'a str),
}

/// Script text made safe inside a page's `<script>`: nothing in it ends the element (`</script`, in any case) or
/// makes the page read on past its end (`<!--`). Each is written as the same text in a string, a regular expression
/// or a comment, which is where a library or a diagram's source has them.
fn in_script(js: &str) -> String {
    let lower = js.to_ascii_lowercase();
    let mut out = String::with_capacity(js.len() + 16);
    let mut at = 0;
    while let Some(c) = js[at..].chars().next() {
        let rest = &lower[at..];
        if rest.starts_with("</script") {
            out.push_str("<\\/");
            at += 2;
        } else if rest.starts_with("<!--") {
            out.push_str("<\\x21");
            at += 2;
        } else {
            out.push(c);
            at += c.len_utf8();
        }
    }
    out
}

/// A file's address for a browser.
fn file_url(p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    let s = s.replace('%', "%25").replace(' ', "%20").replace('#', "%23").replace('?', "%3F");
    if s.starts_with('/') { format!("file://{s}") } else { format!("file:///{s}") }
}

/// The diagram a headless Chrome printed of the page: its SVG, or Mermaid's error.
fn dumped(dom: &str) -> Result<String, String> {
    let text = |at: usize| {
        let b64: String =
            dom[at + 10..].chars().take_while(|c| c.is_ascii_alphanumeric() || "+/=".contains(*c)).collect();
        base64::engine::general_purpose::STANDARD
            .decode(b64)
            .ok()
            .and_then(|b| String::from_utf8(b).ok())
            .ok_or_else(|| "Chrome's page could not be read".to_string())
    };
    if let Some(at) = dom.find("<body>SVG:") {
        return text(at);
    }
    match dom.find("<body>ERR:") {
        Some(at) => Err(text(at)?),
        None => Err("Chrome drew nothing (mermaid.js did not run)".into()),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    #[test]
    fn a_file_is_read_as_bytes_with_its_type_and_size() {
        let d = tempfile::tempdir().expect("temp");
        std::fs::create_dir_all(d.path().join("img")).expect("dir");
        std::fs::write(d.path().join("img/a.PNG"), [137, 80, 78, 71, 0, 1]).expect("w");
        std::fs::write(d.path().join("song.mp3"), [1, 2, 3]).expect("w");
        let ws = Arc::new(ca_workspace::Workspace::open(d.path(), &[]).expect("ws"));
        let (out, mut rx) = tokio::sync::broadcast::channel(16);
        let side = Side::new(ws, Arc::default(), out, None, &std::env::temp_dir());
        let mut ask = |m: Value| -> Value {
            assert!(side.handle(&m));
            serde_json::from_str(&rx.try_recv().expect("a reply")).expect("json")
        };
        let got = ask(json!({"type": "media", "path": "img/a.PNG"}));
        assert_eq!(
            (got["path"].as_str(), got["mime"].as_str(), got["size"].as_u64()),
            (Some("img/a.PNG"), Some("image/png"), Some(6))
        );
        assert_eq!(got["data"], "iVBORwAB");
        assert!(got["modified"].as_u64().is_some_and(|m| m > 0));
        // A sound by its size only, when its bytes are not asked for.
        let got = ask(json!({"type": "media", "path": "song.mp3", "data": false}));
        assert_eq!((got["mime"].as_str(), got["size"].as_u64(), got.get("data")), (Some("audio/mpeg"), Some(3), None));
        // What is not a plain file of the project's is refused, with the path it was asked by.
        let got = ask(json!({"type": "media", "path": "img"}));
        assert!(got["error"].as_str().is_some_and(|e| e.contains("plain file")), "{got}");
        let got = ask(json!({"type": "media", "path": "/etc/passwd"}));
        assert_eq!((got["path"].as_str(), got["error"].is_string()), (Some("/etc/passwd"), true));
        let got = ask(json!({"type": "media_open", "path": "../out.mp3"}));
        assert_eq!((got["path"].as_str(), got["error"].is_string()), (Some("../out.mp3"), true));
        // What a tool made is read from the project's own media folder, and saved where the person says.
        std::fs::create_dir_all(d.path().join(".code-arena/media")).expect("dir");
        std::fs::write(d.path().join(".code-arena/media/draw-1.png"), [137, 80]).expect("w");
        let got = ask(json!({"type": "media", "path": ".code-arena/media/draw-1.png"}));
        assert_eq!((got["path"].as_str(), got["size"].as_u64()), (Some(".code-arena/media/draw-1.png"), Some(2)));
        let got = ask(json!({"type": "media", "path": ".code-arena/media/../../../x.png"}));
        assert!(got["error"].is_string(), "{got}");
        let got = ask(json!({"type": "media_save", "path": ".code-arena/media/draw-1.png", "to": "art/cat.png"}));
        assert_eq!((got["to"].as_str(), got.get("error")), (Some("art/cat.png"), None), "{got}");
        assert_eq!(std::fs::read(d.path().join("art/cat.png")).expect("saved"), [137, 80]);
        for to in ["/tmp/cat.png", "../cat.png", "art", ".git/cat.png"] {
            let got = ask(json!({"type": "media_save", "path": ".code-arena/media/draw-1.png", "to": to}));
            assert!(got["error"].is_string(), "{to}: {got}");
        }
    }

    #[test]
    fn what_a_tool_made_is_found_in_its_result() {
        let text = "Done.\n(Saved image/png as /home/a/p/.code-arena/media/draw-20261128-101500.png: tell the person \
                    where it is.)\n(Saved audio/wav as C:\\p\\.code-arena\\media\\say-1-2.wav: tell…)\n\
                    again .code-arena/media/draw-20261128-101500.png. and .code-arena/media/.gitignore";
        assert_eq!(made(text), [".code-arena/media/draw-20261128-101500.png", ".code-arena/media/say-1-2.wav"]);
        assert!(made("nothing made").is_empty());
    }

    #[test]
    fn a_files_type_is_known_by_its_ending() {
        assert_eq!(mime("a/b.JPEG"), "image/jpeg");
        assert_eq!(mime("clip.mov"), "video/quicktime");
        assert_eq!(mime("voice.weba"), "audio/webm");
        assert_eq!(mime("Makefile"), "application/octet-stream");
    }

    fn asked(source: &str) -> Asked {
        Asked { id: json!("d1"), kind: "mermaid".into(), source: source.into(), dark: true, theme: Value::Null }
    }

    /// A program of this shell script in the folder, made runnable. A shell of its own writes it, not this process:
    /// a file this process held open for writing is open too in every child another test's thread forks meanwhile,
    /// until that child execs (close-on-exec or a rename after closing do not shorten that), and running the script
    /// then fails with "Text file busy".
    #[cfg(unix)]
    fn program(dir: &Path, name: &str, script: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join(name);
        let wrote = std::process::Command::new("/bin/sh")
            .args(["-c", r#"printf '%s\n' "$2" > "$1""#, "sh"])
            .arg(&p)
            .arg(format!("#!/bin/sh\n{script}"))
            .status()
            .expect("sh");
        assert!(wrote.success(), "{wrote}");
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).expect("mode");
        p
    }

    #[test]
    fn mermaid_cli_is_found_before_chrome_and_chrome_only_with_a_local_mermaid() {
        let d = tempfile::tempdir().expect("temp");
        let (root, bin) = (d.path().join("project"), d.path().join("prefix/bin"));
        std::fs::create_dir_all(&root).expect("dir");
        std::fs::create_dir_all(&bin).expect("dir");
        let path = bin.clone().into_os_string();
        let found = |trusted| drawer(&root, Some(&path), trusted, None);
        assert_eq!((found(false), found(true)), (None, None));
        std::fs::write(bin.join("chromium"), "").expect("w");
        assert_eq!(found(true), None, "Chrome alone has no mermaid.js");
        let global = d.path().join("prefix/lib/node_modules/mermaid/dist");
        std::fs::create_dir_all(&global).expect("dir");
        std::fs::write(global.join("mermaid.min.js"), "").expect("w");
        let chrome = Some(Drawer::Chrome { chrome: bin.join("chromium"), mermaid: global.join("mermaid.min.js") });
        assert_eq!((&found(false), &found(true)), (&chrome, &chrome));
        // The browser the person chose (`browser.executable`) in its place; one not here, none.
        let other = d.path().join("other/brave");
        std::fs::create_dir_all(d.path().join("other")).expect("dir");
        std::fs::write(&other, "").expect("w");
        let chosen = drawer(&root, Some(&path), false, Some(&other.to_string_lossy()));
        assert_eq!(chosen, Some(Drawer::Chrome { chrome: other.clone(), mermaid: global.join("mermaid.min.js") }));
        assert_eq!(drawer(&root, Some(&path), false, Some("/nowhere/chrome")), None);
        std::fs::write(bin.join("mmdc"), "").expect("w");
        let on_path = Some(Drawer::Mmdc(bin.join("mmdc")));
        assert_eq!(found(true), on_path);
        std::fs::create_dir_all(root.join("node_modules/.bin")).expect("dir");
        std::fs::write(root.join("node_modules/.bin/mmdc"), "").expect("w");
        assert_eq!(found(true), Some(Drawer::Mmdc(root.join("node_modules/.bin/mmdc"))));
        // The folder's own only once it is trusted: until then the one on `PATH` draws.
        assert_eq!(found(false), on_path);
    }

    #[test]
    fn a_folders_own_drawer_is_refused_however_it_is_found_until_the_folder_is_trusted() {
        let d = tempfile::tempdir().expect("temp");
        let root = d.path().join("project");
        // A folder of the project's on `PATH`, and the npm folders beside it, are the project's own.
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).expect("dir");
        std::fs::write(bin.join("mmdc"), "").expect("w");
        std::fs::write(bin.join("chromium"), "").expect("w");
        let js = root.join("lib/node_modules/mermaid/dist");
        std::fs::create_dir_all(&js).expect("dir");
        std::fs::write(js.join("mermaid.min.js"), "").expect("w");
        let path = bin.clone().into_os_string();
        assert_eq!((drawer(&root, Some(&path), false, None), mermaid_js(&root, Some(&path), false)), (None, None));
        assert_eq!(drawer(&root, Some(&path), true, None), Some(Drawer::Mmdc(bin.join("mmdc"))));
        assert_eq!(mermaid_js(&root, Some(&path), true), Some(js.join("mermaid.min.js")));
        // A file by a `PATH` folder named from wherever this program started is not known to be elsewhere.
        assert!(!usable(Path::new("node_modules/.bin/mmdc"), &root, false));
        assert!(usable(Path::new("node_modules/.bin/mmdc"), &root, true));
        assert!(usable(&d.path().join("elsewhere/mmdc"), &root, false));
        // Nor is a link into the folder.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(bin.join("mmdc"), d.path().join("mmdc")).expect("link");
            assert!(!usable(&d.path().join("mmdc"), &root, false));
        }
    }

    #[test]
    fn nothing_to_draw_with_says_so_and_what_is_not_drawn_says_why() {
        let d = tempfile::tempdir().expect("temp");
        let got = asked("graph TD; A-->B").drawn(d.path(), None, false, None, None, DRAW_TIMEOUT);
        assert_eq!((got["id"].as_str(), got["missing"].as_bool()), (Some("d1"), Some(true)), "{got}");
        assert!(got["error"].as_str().is_some_and(|e| e.contains("mermaid-cli")));
        let got = asked("  ").drawn(d.path(), None, false, None, None, DRAW_TIMEOUT);
        assert_eq!((got["error"].is_string(), got.get("missing")), (true, None));
        let got =
            Asked { kind: "plantuml".into(), ..asked("a") }.drawn(d.path(), None, false, None, None, DRAW_TIMEOUT);
        assert!(got["error"].as_str().is_some_and(|e| e.contains("plantuml")), "{got}");
        // Only the folder's own would draw it: the note says it waits for the folder's trust.
        std::fs::create_dir_all(d.path().join("node_modules/.bin")).expect("dir");
        std::fs::write(d.path().join("node_modules/.bin/mmdc"), "").expect("w");
        let got = asked("graph TD; A-->B").drawn(d.path(), None, false, None, None, DRAW_TIMEOUT);
        assert_eq!(got["missing"], true, "{got}");
        assert!(got["error"].as_str().is_some_and(|e| e.contains("only once it is trusted")), "{got}");
    }

    #[cfg(unix)]
    #[test]
    fn mermaid_cli_draws_into_its_file_and_its_error_and_its_slowness_are_told() {
        let d = tempfile::tempdir().expect("temp");
        let (root, bin) = (d.path().join("project"), d.path().join("bin"));
        std::fs::create_dir_all(&bin).expect("dir");
        let path = bin.clone().into_os_string();
        // Writes the theme it was given and its input into the file after -o.
        let draws = r#"while [ $# -gt 0 ]; do case $1 in -o) o=$2; shift;; -t) t=$2; shift;; -i) i=$2; shift;; esac; shift; done
printf '<svg data-theme="%s">%s</svg>' "$t" "$(cat "$i")" > "$o""#;
        program(&bin, "mmdc", draws);
        let got = asked("graph TD; A-->B").drawn(&root, Some(&path), false, None, None, DRAW_TIMEOUT);
        assert_eq!(got["svg"], r#"<svg data-theme="dark">graph TD; A-->B</svg>"#, "{got}");
        program(&bin, "mmdc", "echo 'Error: Parse error on line 2:' >&2\necho '    at parse (x.js:1)' >&2\nexit 1");
        let got = asked("graph TD; A-->").drawn(&root, Some(&path), false, None, None, DRAW_TIMEOUT);
        assert_eq!(got["error"], "Error: Parse error on line 2:", "{got}");
        program(&bin, "mmdc", "sleep 5");
        let got = asked("graph TD; A-->B").drawn(&root, Some(&path), false, None, None, Duration::from_millis(300));
        assert!(got["error"].as_str().is_some_and(|e| e.contains("longer than")), "{got}");
    }

    /// Through the driver, as the window asks: the folder's trust is read for each diagram.
    #[cfg(unix)]
    #[test]
    fn a_folders_own_mermaid_cli_runs_only_once_the_folder_is_trusted() {
        let d = tempfile::tempdir().expect("temp");
        let (root, data, mark) = (d.path().join("project"), d.path().join("data"), d.path().join("ran"));
        std::fs::create_dir_all(root.join("node_modules/.bin")).expect("dir");
        let draws = format!(
            r#"touch '{}'
while [ $# -gt 0 ]; do case $1 in -o) o=$2; shift;; esac; shift; done
printf '<svg>own</svg>' > "$o""#,
            mark.display()
        );
        program(&root.join("node_modules/.bin"), "mmdc", &draws);
        let ws = Arc::new(ca_workspace::Workspace::open(&root, &[]).expect("ws"));
        let (out, mut rx) = tokio::sync::broadcast::channel(16);
        let side = Side::new(ws, Arc::default(), out, None, &data);
        let mut draw = || -> Value {
            let m = json!({"type": "diagram", "id": "d1", "kind": "mermaid", "source": "graph TD; A-->B"});
            assert!(side.handle(&m));
            serde_json::from_str(&rx.blocking_recv().expect("a reply")).expect("json")
        };
        // Not trusted: whatever else draws it (nothing, or the system's own mermaid-cli), the folder's does not run.
        let got = draw();
        assert!(!mark.exists(), "{got}");
        assert_ne!(got["svg"], "<svg>own</svg>", "{got}");
        let mut folders = serde_json::Map::new();
        folders.insert(side.workspace().root().display().to_string(), json!(true));
        std::fs::create_dir_all(&data).expect("dir");
        std::fs::write(data.join("trust.json"), json!({"folders": folders}).to_string()).expect("w");
        let got = draw();
        assert_eq!(got["svg"], "<svg>own</svg>", "{got}");
        assert!(mark.exists());
    }

    #[cfg(unix)]
    #[test]
    fn chrome_draws_with_mermaid_js_in_its_page_reading_no_file_and_reaching_no_network() {
        let d = tempfile::tempdir().expect("temp");
        let (root, bin) = (d.path().join("project"), d.path().join("prefix/bin"));
        std::fs::create_dir_all(&bin).expect("dir");
        let global = d.path().join("prefix/lib/node_modules/mermaid/dist");
        let own = root.join("node_modules/mermaid/dist");
        for (dir, js) in [(&global, "var who = 'global', end = '</SCRIPT><!--';"), (&own, "var who = 'own';")] {
            std::fs::create_dir_all(dir).expect("dir");
            std::fs::write(dir.join("mermaid.min.js"), js).expect("w");
        }
        // Keeps what it was given and the page it was opened on, and prints a drawing as that page would.
        let (args, page) = (d.path().join("args"), d.path().join("page.html"));
        let script = format!(
            r#"printf '%s\n' "$@" > '{}'
for a; do last=$a; done
cp "${{last#file://}}" '{}'
printf '<html><head></head><body>SVG:PHN2Zy8+</body></html>'"#,
            args.display(),
            page.display()
        );
        program(&bin, "chromium", &script);
        let path = bin.clone().into_os_string();
        let got = asked("graph TD; A-->B").drawn(&root, Some(&path), false, None, None, DRAW_TIMEOUT);
        assert_eq!(got["svg"], "<svg/>", "{got}");
        let said = std::fs::read_to_string(&args).expect("args");
        assert!(!said.contains("--allow-file-access-from-files"), "{said}");
        assert!(said.lines().any(|a| a == "--proxy-bypass-list=<-loopback>"), "{said}");
        assert!(said.lines().any(|a| a == "--proxy-server=http://127.0.0.1:9"), "{said}");
        let html = std::fs::read_to_string(&page).expect("page");
        assert!(!html.contains("src=") && !html.contains("file:"), "{html}");
        assert!(html.contains("<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none';"), "{html}");
        assert!(html.contains(r"var who = 'global', end = '<\/SCRIPT><\x21--';"), "{html}");
        // The folder's own mermaid.js once it is trusted.
        let got = asked("graph TD; A-->B").drawn(&root, Some(&path), true, None, None, DRAW_TIMEOUT);
        assert_eq!(got["svg"], "<svg/>", "{got}");
        let html = std::fs::read_to_string(&page).expect("page");
        assert!(html.contains("var who = 'own';"), "{html}");
    }

    #[test]
    fn the_browsers_page_draws_with_the_folders_own_mermaid_js_only_once_it_is_trusted() {
        let d = tempfile::tempdir().expect("temp");
        let own = d.path().join("node_modules/mermaid/dist/mermaid.min.js");
        std::fs::create_dir_all(own.parent().expect("dir")).expect("dir");
        std::fs::write(&own, "").expect("w");
        // A source of this test's own: the page is named by its source, in a folder every test shares.
        let a = asked(&format!("graph TD; P[{}]-->Q", d.path().display()));
        let html = std::fs::read_to_string(a.page(d.path(), None, false).expect("page")).expect("read");
        assert!(html.contains(MERMAID_CDN) && !html.contains(&file_url(&own)), "{html}");
        let html = std::fs::read_to_string(a.page(d.path(), None, true).expect("page")).expect("read");
        assert!(html.contains(&file_url(&own)) && !html.contains(MERMAID_CDN), "{html}");
    }

    /// This program's own drawer, as a shell script in a folder of the test's: the drawing in a data folder there.
    #[cfg(unix)]
    fn own(d: &Path, script: &str) -> native::Native {
        let bin = d.join("own");
        std::fs::create_dir_all(&bin).expect("dir");
        let queue = Box::leak(Box::new(native::Queue::new(native::AT_ONCE, native::MOST_WAITING)));
        native::Native { program: program(&bin, "code-arena", script), folder: d.join("data/diagrams"), queue }
    }

    /// A drawing of a box and its label, as the library writes one, with a link around it: in a file of the test's.
    #[cfg(unix)]
    fn boxed(d: &Path) -> PathBuf {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg"><rect width="9" height="9" fill="#000"/><a href="javascript:x"><rect x="1"/><text>A</text></a></svg>"##;
        std::fs::write(d.join("boxed.svg"), svg).expect("w");
        d.join("boxed.svg")
    }

    #[cfg(unix)]
    #[test]
    fn where_nothing_else_draws_this_program_draws_in_a_process_of_its_own_in_the_data_folder() {
        let d = tempfile::tempdir().expect("temp");
        let args = d.path().join("args");
        // Keeps what it was given and where, writes a font's copy where the library keeps one, and draws.
        let script = format!(
            r#"printf '%s\n' "$@" "$PWD" "$XDG_CACHE_HOME" > '{}'
cp in.mmd '{}.mmd'
mkdir -p "$XDG_CACHE_HOME/mmdr/font-cache" && : > "$XDG_CACHE_HOME/mmdr/font-cache/1.font"
cp '{}' out.svg"#,
            args.display(),
            args.display(),
            boxed(d.path()).display()
        );
        let own = own(d.path(), &script);
        let got = asked("graph TD\r\n  A[\u{0}x]-->B").drawn(d.path(), None, false, None, Some(&own), DRAW_TIMEOUT);
        let svg = got["svg"].as_str().unwrap_or_else(|| panic!("{got}"));
        assert!(svg.contains("<rect x=\"1\"/><text>A</text>") && !svg.contains("href"), "{svg}");
        let said = std::fs::read_to_string(&args).expect("args");
        let said: Vec<&str> = said.lines().collect();
        assert_eq!(&said[..2], [native::CHILD, "10"]);
        let data = d.path().join("data/diagrams");
        // `$PWD` is the folder's real path: on macOS the temporary folder is reached through a link (/var is
        // /private/var), so the real path of the work folder is what it starts with.
        let work = std::fs::canonicalize(data.join("work")).expect("work");
        assert!(Path::new(said[2]).starts_with(&work), "{said:?} in {}", work.display());
        assert_eq!(Path::new(said[3]), data, "the font's copy in the data folder");
        assert_eq!(std::fs::read_to_string(args.with_extension("mmd")).expect("source"), "graph TD\n  A[x]-->B");
        // Its folder is gone with it.
        assert_eq!(std::fs::read_dir(data.join("work")).expect("work").count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn this_programs_drawing_says_what_failed_and_where_it_cannot_draw_the_code_is_shown() {
        let d = tempfile::tempdir().expect("temp");
        let draw = |script: &str, timeout| {
            asked("graph TD; A-->B").drawn(d.path(), None, false, None, Some(&own(d.path(), script)), timeout)
        };
        // What it could not read: its words, under the code.
        let got = draw("echo 'unknown or missing Mermaid diagram header' >&2; exit 1", DRAW_TIMEOUT);
        assert_eq!(
            (got["error"].as_str(), got.get("missing")),
            (Some("unknown or missing Mermaid diagram header"), None)
        );
        // A drawing of nothing: an error, not an empty picture; one that would run something: refused.
        let font = r#"mkdir -p "$XDG_CACHE_HOME/mmdr/font-cache" && : > "$XDG_CACHE_HOME/mmdr/font-cache/1.font""#;
        let got = draw(&format!("{font}\nprintf '<svg><rect/></svg>' > out.svg"), DRAW_TIMEOUT);
        assert!(got["error"].as_str().is_some_and(|e| e.contains("drew nothing")), "{got}");
        let got =
            draw(&format!("{font}\nprintf '<svg><rect/><rect/><script>x</script></svg>' > out.svg"), DRAW_TIMEOUT);
        assert!(got["error"].as_str().is_some_and(|e| e.contains("refused")), "{got}");
        // Too slow: stopped, and nothing of it is left running.
        let pid = d.path().join("pid");
        let got = draw(&format!("echo $$ > '{}'\nexec sleep 30", pid.display()), Duration::from_millis(300));
        assert!(got["error"].as_str().is_some_and(|e| e.contains("longer than")), "{got}");
        let pid = std::fs::read_to_string(&pid).expect("pid");
        assert!(
            !Path::new(&format!("/proc/{}", pid.trim())).exists() || !cfg!(target_os = "linux"),
            "{pid} still runs"
        );
        // No font: the code, with what to install.
        std::fs::remove_dir_all(d.path().join("data/diagrams/mmdr")).expect("rm");
        let got = draw(&format!("cp '{}' out.svg", boxed(d.path()).display()), DRAW_TIMEOUT);
        assert_eq!(got["missing"], true, "{got}");
        assert!(got["error"].as_str().is_some_and(|e| e.contains("DejaVu Sans") && e.contains("mermaid-cli")), "{got}");
        // It could not be run at all: as if it were not here.
        let gone = native::Native { program: d.path().join("nowhere"), ..own(d.path(), "") };
        let got = asked("graph TD; A-->B").drawn(d.path(), None, false, None, Some(&gone), DRAW_TIMEOUT);
        assert_eq!(got["missing"], true, "{got}");
        assert!(got["error"].as_str().is_some_and(|e| e.starts_with("Nothing here draws diagrams")), "{got}");
    }

    #[cfg(unix)]
    #[test]
    fn this_programs_drawings_wait_for_no_slow_one_nor_in_a_queue_too_long_and_one_too_slow_is_not_drawn_again() {
        use std::time::Instant;
        let d = tempfile::tempdir().expect("temp");
        let runs = d.path().join("runs");
        // A source that says "slow" takes 3 s to draw; each drawing is counted.
        let script = format!(
            r#"echo x >> '{}'
mkdir -p "$XDG_CACHE_HOME/mmdr/font-cache" && : > "$XDG_CACHE_HOME/mmdr/font-cache/1.font"
if grep -q slow in.mmd; then sleep 3; fi
cp '{}' out.svg"#,
            runs.display(),
            boxed(d.path()).display()
        );
        let own = own(d.path(), &script);
        let draw = |own: &native::Native, src: &str, timeout| {
            asked(src).drawn(d.path(), None, false, None, Some(own), timeout)
        };
        std::thread::scope(|s| {
            let slow = s.spawn(|| draw(&own, "graph TD; slow-->B", DRAW_TIMEOUT));
            std::thread::sleep(Duration::from_millis(300));
            let start = Instant::now();
            let fast = draw(&own, "graph TD; A-->B", DRAW_TIMEOUT);
            assert!(fast["svg"].is_string(), "{fast}");
            assert!(start.elapsed() < Duration::from_secs(2), "the other waited {:?}", start.elapsed());
            assert!(slow.join().expect("slow")["svg"].is_string());
        });
        // Too slow once: said at once the next time, not drawn again.
        let count = || std::fs::read_to_string(&runs).map(|r| r.lines().count()).unwrap_or(0);
        let before = count();
        let got = draw(&own, "graph TD; slow-->C", Duration::from_millis(500));
        assert!(got["error"].as_str().is_some_and(|e| e.contains("longer than")), "{got}");
        let start = Instant::now();
        let again = draw(&own, "graph TD; slow-->C", Duration::from_millis(500));
        assert!(again["error"].as_str().is_some_and(|e| e.contains("drawn before")), "{again}");
        assert!(start.elapsed() < Duration::from_millis(400), "{:?}", start.elapsed());
        assert_eq!(count(), before + 1);
        // So many waiting: one more is told so at once.
        let narrow = native::Native { queue: Box::leak(Box::new(native::Queue::new(1, 1))), ..own };
        std::thread::scope(|s| {
            let first = s.spawn(|| draw(&narrow, "graph TD; slow-->D", DRAW_TIMEOUT));
            std::thread::sleep(Duration::from_millis(300));
            let second = s.spawn(|| draw(&narrow, "graph TD; A-->D", DRAW_TIMEOUT));
            std::thread::sleep(Duration::from_millis(300));
            let start = Instant::now();
            let third = draw(&narrow, "graph TD; A-->E", DRAW_TIMEOUT);
            assert!(third["error"].as_str().is_some_and(|e| e.contains("wait to be drawn")), "{third}");
            assert!(start.elapsed() < Duration::from_secs(1), "{:?}", start.elapsed());
            assert!(first.join().expect("first")["svg"].is_string());
            assert!(second.join().expect("second")["svg"].is_string());
        });
    }

    #[cfg(unix)]
    #[test]
    fn mermaid_cli_draws_before_this_program() {
        let d = tempfile::tempdir().expect("temp");
        let (bin, mark) = (d.path().join("bin"), d.path().join("ran"));
        std::fs::create_dir_all(&bin).expect("dir");
        program(
            &bin,
            "mmdc",
            "while [ $# -gt 0 ]; do case $1 in -o) o=$2; shift;; esac; shift; done\nprintf '<svg>cli</svg>' > \"$o\"",
        );
        let own = own(d.path(), &format!("touch '{}'", mark.display()));
        let path = bin.into_os_string();
        let got =
            asked("graph TD; A-->B").drawn(&d.path().join("p"), Some(&path), false, None, Some(&own), DRAW_TIMEOUT);
        assert_eq!(got["svg"], "<svg>cli</svg>", "{got}");
        assert!(!mark.exists());
    }

    #[test]
    fn chromes_page_is_read_for_its_svg_or_mermaids_error() {
        let b64 = |s: &str| base64::engine::general_purpose::STANDARD.encode(s);
        let page = |body: &str| format!("<html><head></head><body>{body}</body></html>");
        assert_eq!(dumped(&page(&format!("SVG:{}", b64("<svg/>")))), Ok("<svg/>".into()));
        assert_eq!(dumped(&page(&format!("ERR:{}", b64("Parse error")))), Err("Parse error".into()));
        // The page's own script, when mermaid.js did not run, is not read as a drawing.
        assert!(dumped(&asked("a").page_html(&Mermaid::At("file:///none.js"), true)).is_err());
        assert!(dumped(&asked("a").page_html(&Mermaid::Inline(""), true)).is_err());
        // Nothing in the source or in mermaid.js ends the script it is in, or makes the page read past it.
        let html = asked("A[\"</script>\"] <!--<script>").page_html(&Mermaid::Inline("s = '</Script>'"), false);
        assert_eq!(html.to_ascii_lowercase().matches("</script").count(), 2, "{html}");
        assert!(!html.contains("<!--"), "{html}");
        assert_eq!(in_script("é</sCrIpt><!--x"), r"é<\/sCrIpt><\x21--x");
        let html = asked("a").page_html(&Mermaid::At("m.js"), false);
        assert_eq!((html.matches("</script>").count(), html.contains("Content-Security-Policy")), (2, false), "{html}");
    }

    /// What is opened may be named by a host (a file of its own, a link in its terminal): on no system is the name
    /// read by a shell, where an `&` in it would start a program here.
    #[test]
    fn what_the_system_opens_is_never_read_by_a_shell() {
        for system in ["linux", "macos", "windows", "freebsd"] {
            for web in [false, true] {
                let (program, before) = opens_with(system, web);
                assert!(!["cmd", "cmd.exe", "sh", "powershell"].contains(&program), "{system}: {program}");
                assert_eq!(before.is_empty(), !(web && system == "windows"), "{system}: {before:?}");
            }
        }
    }
}
