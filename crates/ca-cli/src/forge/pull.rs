//! A pull request (GitLab: a merge request) read, with its diff, and a review put up on it: what
//! `code-arena review --pr N` asks of a forge.
//!
//! One review is kept for each request and each person: it is known again by a mark in it and by who wrote it, and a
//! second review of the same request changes that one. GitHub has an object for a review, whose line comments go up
//! with it at once. GitLab has none: there it is one note that sums up, and a thread for each line.
//!
//! A comment is never taken away, as somebody may have answered it: one whose finding is not found again says so.

pub mod patch;

use serde_json::{Value, json};

use super::{Client, Forge, NOT_JSON, Refused, Repo, visible};

/// What marks the review itself, and each comment on a line. Forges keep such a comment and show nothing of it.
pub const REVIEW_MARK: &str = "<!-- code-arena:review -->";
pub const LINE_MARK: &str = "<!-- code-arena:finding -->";
/// What a comment ends with once its finding is not found any more.
const GONE: &str = "*Not found again when the request was last reviewed.*";

/// The most files read of a request (GitHub gives no more of one), and the most of their diffs.
const MOST_FILES: usize = 3000;
const MOST_DIFF: usize = 4 << 20;
/// The most pages of notes looked through for an earlier review, twenty on each.
const MOST_PAGES: usize = 250;
/// This many entries on end that cannot be read, each asked for alone, are no large ones: the forge (or what stands
/// before it) answers with something else.
const MOST_ODD: usize = 20;

/// A request as it is now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pull {
    pub number: u64,
    pub url: String,
    pub title: String,
    pub body: String,
    pub author: String,
    pub open: bool,
    /// The branch it asks to be merged into.
    pub base: String,
    /// The commit it is at.
    pub commit: String,
    /// GitLab's three commits that a place in the diff is told by: the base, the start and the head.
    refs: Option<[String; 3]>,
}

#[cfg(test)]
impl Pull {
    pub fn sample(number: u64) -> Pull {
        Pull {
            number,
            url: format!("https://github.com/o/r/pull/{number}"),
            title: "A title".into(),
            body: String::new(),
            author: "who".into(),
            open: true,
            base: "main".into(),
            commit: "a".repeat(40),
            refs: None,
        }
    }
}

/// A file a request changes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct File {
    pub path: String,
    /// The name it had before, where that is another.
    pub was: Option<String>,
    /// What was done to it, in a word: added, deleted, renamed, changed.
    pub what: &'static str,
    /// Its hunks. None: the forge gives none, for a picture, a change of its mode or a diff too large to show.
    pub hunks: Vec<patch::Hunk>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Diff {
    pub files: Vec<File>,
    /// Files that could not be read of the forge or were past what is read.
    pub unread: usize,
    /// There are more files, how many is not known.
    pub more: bool,
}

/// A comment to stand on a line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comment {
    pub path: String,
    /// The file's name before the request.
    pub was: String,
    /// Its first line in the request's version, when it is on several.
    pub first: Option<u64>,
    pub line: u64,
    /// The line's number before the request, for a line that was there.
    pub old: Option<u64>,
    pub body: String,
}

/// What was put up.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Put {
    pub url: Option<String>,
    /// An earlier review was changed.
    pub updated: bool,
    /// Comments that stand on a line, new and kept.
    pub on_lines: usize,
    /// Comments of an earlier review now said to be no more.
    pub gone: usize,
}

/// A note of the person's own, from an earlier review.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Kept {
    id: u64,
    body: String,
    /// Where it stands (none: the forge can no longer say).
    at: Option<(String, u64)>,
}

#[derive(Debug, Default)]
struct Earlier {
    review: Option<Kept>,
    lines: Vec<Kept>,
}

fn words(v: &Value) -> String {
    visible(v.as_str().unwrap_or_default())
}

/// A text with its line ends alone, as a forge may keep it.
fn same(a: &str, b: &str) -> bool {
    a.replace("\r\n", "\n").trim() == b.replace("\r\n", "\n").trim()
}

impl Client {
    /// The request with this number.
    pub fn pull(&self, repo: &Repo, number: u64) -> Result<Pull, Refused> {
        let v = self.get(&self.pull_at(repo, number))?;
        let odd = || Refused::Said(format!("the forge's answer has no {} in it", self.forge.request()));
        let known = self.request(&v).filter(|r| r.number == number).ok_or_else(odd)?;
        let text = |v: &Value| v.as_str().filter(|s| super::is_commit(s)).map(str::to_string);
        let (commit, refs, open, body, author, base) = match self.forge {
            Forge::GitHub => (
                text(&v["head"]["sha"]),
                None,
                v["state"] == "open",
                &v["body"],
                &v["user"]["login"],
                &v["base"]["ref"],
            ),
            Forge::GitLab => {
                let r = &v["diff_refs"];
                let refs = (|| Some([text(&r["base_sha"])?, text(&r["start_sha"])?, text(&r["head_sha"])?]))();
                let head = refs.as_ref().map(|r| r[2].clone()).or_else(|| text(&v["sha"]));
                (head, refs, v["state"] == "opened", &v["description"], &v["author"]["username"], &v["target_branch"])
            }
        };
        Ok(Pull {
            number,
            url: known.url,
            title: words(&v["title"]).replace('\n', " "),
            body: words(body),
            author: words(author),
            open,
            base: words(base),
            commit: commit.ok_or_else(odd)?,
            refs,
        })
    }

    fn pull_at(&self, repo: &Repo, number: u64) -> String {
        match self.forge {
            Forge::GitHub => format!("{}/pulls/{number}", repo.at),
            Forge::GitLab => format!("{}/merge_requests/{number}", repo.at),
        }
    }

    /// The files it changes, with their diffs. A page that is too large to be read whole is asked for in smaller ones,
    /// down to a file at a time, and a file too large alone is counted and passed over.
    pub fn pull_diff(&self, repo: &Repo, pull: &Pull) -> Result<Diff, Refused> {
        const SIZES: [usize; 3] = [50, 10, 1];
        let at = self.pull_at(repo, pull.number);
        let at = match self.forge {
            Forge::GitHub => format!("{at}/files"),
            Forge::GitLab => format!("{at}/diffs"),
        };
        let (mut all, mut from, mut read) = (Diff::default(), 0usize, 0usize);
        let (mut size, mut odd) = (0, 0);
        loop {
            if from >= MOST_FILES || read >= MOST_DIFF {
                all.more = true;
                return Ok(all);
            }
            let n = SIZES[size];
            match self.get(&format!("{at}?per_page={n}&page={}", from / n + 1)) {
                Ok(v) => {
                    odd = 0;
                    let got = v.as_array().ok_or_else(|| Refused::Said("the forge gave no list of files".into()))?;
                    for f in got {
                        read += f["patch"].as_str().or(f["diff"].as_str()).unwrap_or_default().len();
                        all.files.extend(self.file(f));
                    }
                    if got.len() < n {
                        return Ok(all);
                    }
                    from += n;
                    size = if from.is_multiple_of(SIZES[0]) { 0 } else { size };
                }
                Err(Refused::Said(why)) if why.ends_with(NOT_JSON) && size + 1 < SIZES.len() => size += 1,
                Err(Refused::Said(why)) if why.ends_with(NOT_JSON) && odd + 1 < MOST_ODD => {
                    odd += 1;
                    all.unread += 1;
                    from += 1;
                    size = if from.is_multiple_of(SIZES[0]) { 0 } else { size };
                }
                Err(e) => return Err(e),
            }
        }
    }

    fn file(&self, v: &Value) -> Option<File> {
        let name = |v: &Value| v.as_str().filter(|n| !n.is_empty()).map(str::to_string);
        let (path, was, what, diff) = match self.forge {
            Forge::GitHub => {
                let what = match v["status"].as_str() {
                    Some("added") => "added",
                    Some("removed") => "deleted",
                    Some("renamed") => "renamed",
                    _ => "changed",
                };
                (name(&v["filename"])?, name(&v["previous_filename"]), what, &v["patch"])
            }
            Forge::GitLab => {
                let what = match () {
                    () if v["new_file"] == true => "added",
                    () if v["deleted_file"] == true => "deleted",
                    () if v["renamed_file"] == true => "renamed",
                    () => "changed",
                };
                (name(&v["new_path"])?, name(&v["old_path"]), what, &v["diff"])
            }
        };
        let was = was.filter(|w| *w != path);
        Some(File { path, was, what, hunks: patch::hunks(diff.as_str().unwrap_or_default()) })
    }

    /// The name the person's program is signed in by.
    fn me(&self) -> Result<String, Refused> {
        let unknown = || {
            Refused::Said(format!(
                "{} did not say who it is signed in as, so an earlier review of yours cannot be told from another's",
                self.forge.program()
            ))
        };
        let name = match self.forge {
            // The other way to ask, `user`, is refused to the sign-in that a workflow is given.
            Forge::GitHub => {
                self.post("graphql", &json!({"query": "query{viewer{login}}"}))?["data"]["viewer"]["login"]
                    .as_str()
                    .map(str::to_string)
            }
            Forge::GitLab => self.get("user")?["username"].as_str().map(str::to_string),
        };
        name.filter(|n| !n.is_empty()).ok_or_else(unknown)
    }

    /// Whether a note's author is the person. A program's account is told with `[bot]` after its name or without.
    fn mine(&self, me: &str, author: &Value) -> bool {
        let plain = |n: &str| n.strip_suffix("[bot]").unwrap_or(n).to_ascii_lowercase();
        match self.forge {
            Forge::GitHub => author["login"].as_str().is_some_and(|a| {
                a.eq_ignore_ascii_case(me)
                    || (author["type"] == "Bot" && me.ends_with("[bot]") && plain(a) == plain(me))
            }),
            Forge::GitLab => author["username"].as_str().is_some_and(|a| a.eq_ignore_ascii_case(me)),
        }
    }

    /// Every entry of a list that comes in pages, each given to `take`. A page too large to be read whole is read an
    /// entry at a time, and one too large alone is passed over: ours never are.
    fn each(&self, at: &str, mut take: impl FnMut(&Value)) -> Result<(), Refused> {
        const PAGE: usize = 20;
        let read = |n: usize, page: usize| {
            let v = self.get(&format!("{at}?per_page={n}&page={page}"))?;
            Ok(v.as_array().cloned().unwrap_or_default())
        };
        let too_large = |e: &Refused| matches!(e, Refused::Said(why) if why.ends_with(NOT_JSON));
        for page in 1..=MOST_PAGES {
            let last = match read(PAGE, page) {
                Ok(list) => {
                    list.iter().for_each(&mut take);
                    list.len() < PAGE
                }
                Err(e) if too_large(&e) => {
                    let mut odd = 0;
                    for one in (page - 1) * PAGE + 1..=page * PAGE {
                        match read(1, one) {
                            Ok(list) => list.iter().for_each(&mut take),
                            Err(e) if too_large(&e) && odd + 1 < MOST_ODD => odd += 1,
                            Err(e) => return Err(e),
                        }
                    }
                    false
                }
                Err(e) => return Err(e),
            };
            if last {
                return Ok(());
            }
        }
        // What was put up before could be past here: a second review beside it is what this is to keep from.
        Err(Refused::Said("the request has too many notes to look for an earlier review in".into()))
    }

    /// What the person put up here before: only what is theirs and has our mark, as anybody may write the mark.
    fn earlier(&self, repo: &Repo, pull: &Pull) -> Result<Earlier, Refused> {
        let me = self.me()?;
        let at = self.pull_at(repo, pull.number);
        let mut found = Earlier::default();
        let kept = |v: &Value, mark: &str| -> Option<Kept> {
            let body = v["body"].as_str().filter(|b| b.trim_start().starts_with(mark))?;
            Some(Kept { id: v["id"].as_u64()?, body: body.to_string(), at: None })
        };
        match self.forge {
            Forge::GitHub => {
                self.each(&format!("{at}/reviews"), |v| {
                    if self.mine(&me, &v["user"])
                        && let Some(k) = kept(v, REVIEW_MARK)
                    {
                        found.review.get_or_insert(k);
                    }
                })?;
                if found.review.is_some() {
                    self.each(&format!("{at}/comments"), |v| {
                        if self.mine(&me, &v["user"])
                            && let Some(mut k) = kept(v, LINE_MARK)
                        {
                            k.at = v["path"].as_str().map(str::to_string).zip(v["line"].as_u64());
                            found.lines.push(k);
                        }
                    })?;
                }
            }
            Forge::GitLab => self.each(&format!("{at}/notes"), |v| {
                if !self.mine(&me, &v["author"]) {
                    return;
                }
                if let Some(k) = kept(v, REVIEW_MARK) {
                    found.review.get_or_insert(k);
                } else if let Some(mut k) = kept(v, LINE_MARK) {
                    let p = &v["position"];
                    let now = p["head_sha"].as_str() == Some(pull.commit.as_str());
                    k.at = p["new_path"].as_str().map(str::to_string).zip(p["new_line"].as_u64()).filter(|_| now);
                    found.lines.push(k);
                }
            })?,
        }
        Ok(found)
    }

    /// Puts the review up, or changes the one put up before. `summary` is asked for the review's own words once it is
    /// known which of the comments (by their place in the list) the forge did not take on their line, so that those
    /// are said there.
    pub fn put_review(
        &self,
        repo: &Repo,
        pull: &Pull,
        comments: &[Comment],
        summary: &dyn Fn(&[usize]) -> String,
    ) -> Result<Put, Refused> {
        let earlier = self.earlier(repo, pull)?;
        let at = self.pull_at(repo, pull.number);
        if self.forge == Forge::GitHub && earlier.review.is_none() {
            return self.first_review(&at, pull, comments, summary);
        }
        let mut put = Put { updated: earlier.review.is_some(), ..Put::default() };
        let (mut used, mut left) = (vec![false; earlier.lines.len()], Vec::new());
        for (i, c) in comments.iter().enumerate() {
            let there = |k: &Kept| k.at.as_ref().is_some_and(|(p, l)| *p == c.path && *l == c.line);
            if let Some(j) = (0..used.len()).find(|j| !used[*j] && there(&earlier.lines[*j])) {
                used[j] = true;
                self.change(&at, repo, &earlier.lines[j], &c.body)?;
                put.on_lines += 1;
                continue;
            }
            match self.comment(&at, pull, c) {
                Ok(()) => put.on_lines += 1,
                // The forge does not take the line, as where the diff it shows is cut: it is said in the summary.
                Err(Refused::Said(_)) => left.push(i),
                Err(e) => return Err(e),
            }
        }
        for (k, _) in earlier.lines.iter().zip(&used).filter(|(k, used)| !**used && k.at.is_some()) {
            if !k.body.trim_end().ends_with(GONE) {
                self.change(&at, repo, k, &format!("{}\n\n{GONE}", k.body.trim_end()))?;
            }
            put.gone += 1;
        }
        let body = summary(&left);
        let said = match (self.forge, &earlier.review) {
            (Forge::GitHub, Some(r)) => {
                self.api("PUT", &format!("{at}/reviews/{}", r.id), Some(&json!({"body": body})))?
            }
            (_, Some(r)) => self.api("PUT", &format!("{at}/notes/{}", r.id), Some(&json!({"body": body})))?,
            (_, None) => self.post(&format!("{at}/notes"), &json!({"body": body}))?,
        };
        put.url = self.address_of(pull, &said);
        Ok(put)
    }

    /// GitHub's first review of a request: all of it in one go, so that it is told of once.
    fn first_review(
        &self,
        at: &str,
        pull: &Pull,
        comments: &[Comment],
        summary: &dyn Fn(&[usize]) -> String,
    ) -> Result<Put, Refused> {
        let lines: Vec<Value> = comments.iter().map(on_github).collect();
        let send = |body: String, lines: &[Value]| {
            let v = json!({"commit_id": pull.commit, "event": "COMMENT", "body": body, "comments": lines});
            self.post(&format!("{at}/reviews"), &v)
        };
        let (said, on_lines) = match send(summary(&[]), &lines) {
            Ok(v) => (v, lines.len()),
            // It takes all of the lines or none, and says of none which it was. Only its own refusal of what was sent
            // is asked again without them: after another failure the review may be there already.
            Err(Refused::Said(why)) if !lines.is_empty() && not_taken(&why) => {
                let every: Vec<usize> = (0..comments.len()).collect();
                (send(summary(&every), &[])?, 0)
            }
            Err(e) => return Err(e),
        };
        Ok(Put { url: self.address_of(pull, &said), updated: false, on_lines, gone: 0 })
    }

    fn change(&self, at: &str, repo: &Repo, kept: &Kept, body: &str) -> Result<(), Refused> {
        if same(&kept.body, body) {
            return Ok(());
        }
        let body = json!({"body": body});
        match self.forge {
            Forge::GitHub => self.api("PATCH", &format!("{}/pulls/comments/{}", repo.at, kept.id), Some(&body)),
            Forge::GitLab => self.api("PUT", &format!("{at}/notes/{}", kept.id), Some(&body)),
        }
        .map(|_| ())
    }

    /// One more comment on a line of a request that has a review already.
    fn comment(&self, at: &str, pull: &Pull, c: &Comment) -> Result<(), Refused> {
        match self.forge {
            Forge::GitHub => {
                let mut v = on_github(c);
                v["commit_id"] = json!(pull.commit);
                self.post(&format!("{at}/comments"), &v)
            }
            Forge::GitLab => {
                let Some([base, start, head]) = &pull.refs else {
                    return Err(Refused::Said("the forge did not say the commits a line is told by".into()));
                };
                let mut place = json!({
                    "position_type": "text", "base_sha": base, "start_sha": start, "head_sha": head,
                    "old_path": c.was, "new_path": c.path, "new_line": c.line,
                });
                if let Some(old) = c.old {
                    place["old_line"] = json!(old);
                }
                self.post(&format!("{at}/discussions"), &json!({"body": c.body, "position": place}))
            }
        }
        .map(|_| ())
    }

    /// Where the review is, as the forge says it.
    fn address_of(&self, pull: &Pull, said: &Value) -> Option<String> {
        match self.forge {
            Forge::GitHub => {
                said["html_url"].as_str().filter(|u| u.starts_with("https://") || u.starts_with("http://")).map(visible)
            }
            Forge::GitLab => said["id"].as_u64().map(|id| format!("{}#note_{id}", pull.url)),
        }
    }
}

/// Whether GitHub refused what a review says (its answer 422), in either of the ways it words that.
fn not_taken(why: &str) -> bool {
    let why = why.to_lowercase();
    ["unprocessable", "validation failed", "http 422"].iter().any(|w| why.contains(w))
}

fn on_github(c: &Comment) -> Value {
    let mut v = json!({"path": c.path, "line": c.line, "side": "RIGHT", "body": c.body});
    if let Some(first) = c.first.filter(|f| *f < c.line) {
        v["start_line"] = json!(first);
        v["start_side"] = json!("RIGHT");
    }
    v
}

#[cfg(all(test, unix))]
#[allow(dead_code)]
mod stand_in;
#[cfg(all(test, unix))]
mod tests;
