//! A job: a goal, its status, the plan that holds its steps, the skills in use and the session that works on it,
//! kept as `.code-arena/jobs/<id>.json` so that the work can be listed, read, cancelled and taken up again (see
//! docs/jobs.md).
//!
//! The job holds no steps of its own. Its steps are the steps of the plan's file (`.code-arena/plans/NAME.md`, see
//! `ca_tools::plan::file`), named by the job's `plan`: the model keeps them with the `plan` tool, the person edits them
//! in the file or through [`set_step`], and both are the same list. One source of truth, so nothing here can drift.
//!
//! A job file is written whole and moved into place (a reader never meets half of it) and says its format (`version`).

use std::path::{Path, PathBuf};

use ca_tools::plan::file as plan_file;
use ca_tools::plan::{BLOCKED, DOING, DONE, Plan, TODO};
use serde::{Deserialize, Serialize};

/// The format of the job file. A file of a newer one is not read (nothing is written over it either).
pub const FORMAT: u32 = 1;
/// Where the jobs are kept, below the folder.
pub const DIR: &str = ".code-arena/jobs";
const MOST_GOAL: usize = 4_000;
const MOST_ID: usize = 64;

/// Where a job stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Planned,
    Running,
    Blocked,
    Done,
    Failed,
    Cancelled,
}

impl Status {
    pub const ALL: [Status; 6] =
        [Status::Planned, Status::Running, Status::Blocked, Status::Done, Status::Failed, Status::Cancelled];

    pub fn word(self) -> &'static str {
        match self {
            Status::Planned => "planned",
            Status::Running => "running",
            Status::Blocked => "blocked",
            Status::Done => "done",
            Status::Failed => "failed",
            Status::Cancelled => "cancelled",
        }
    }

    pub fn parse(s: &str) -> Option<Status> {
        Status::ALL.into_iter().find(|x| x.word() == s.trim().to_ascii_lowercase())
    }

    /// A job that is over: it is taken up again only by `resume`, which says so.
    pub fn over(self) -> bool {
        matches!(self, Status::Done | Status::Failed | Status::Cancelled)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub version: u32,
    pub id: String,
    pub goal: String,
    pub status: Status,
    /// The plan's file below the folder (`.code-arena/plans/NAME.md`, with `/`): where the steps are. None until the
    /// plan has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    /// The skills loaded for the job, by name.
    #[serde(default)]
    pub skills: Vec<String>,
    pub created_at: String,
    pub updated_at: String,
    /// The session that works, or last worked, on it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// Why it failed, is blocked or was cancelled, in words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// One step as the job shows it: the plan file's own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct JobStep {
    pub number: u32,
    pub title: String,
    /// `todo`, `doing`, `blocked` or `done`, as the plan says.
    pub status: String,
}

/// The time now, as the plan's file says it.
pub fn now() -> String {
    (plan_file::system_clock())()
}

/// Whether `id` is fit to be a file's name: letters, digits, `-`, `_` and `.`, not starting with a dot, 64 at most.
pub fn good_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MOST_ID
        && !id.starts_with('.')
        && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// An id a program gave, made fit to be a file's name (anything else becomes `-`); none where nothing is left.
pub fn clean_id(id: &str) -> Option<String> {
    let s: String =
        id.trim().chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '_' | '.') { c } else { '-' }).collect();
    let s: String = s.trim_start_matches(['.', '-']).chars().take(MOST_ID).collect();
    good_id(&s).then_some(s)
}

fn fresh_id() -> String {
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let mut x = (n as u64) ^ (u64::from(std::process::id()) << 40);
    let mut s = String::new();
    for _ in 0..9 {
        s.push(char::from_digit((x % 36) as u32, 36).unwrap_or('0'));
        x /= 36;
    }
    format!("j-{s}")
}

/// The jobs of a folder.
#[derive(Debug, Clone)]
pub struct Store {
    root: PathBuf,
}

impl Store {
    pub fn at(root: &Path) -> Store {
        Store { root: root.to_path_buf() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn dir(&self) -> PathBuf {
        self.root.join(DIR)
    }

    pub fn path(&self, id: &str) -> PathBuf {
        self.dir().join(format!("{id}.json"))
    }

    /// A new job with its file written. `id`: a program's own (made fit, and refused when a job has it already);
    /// none: one is made.
    pub fn create(&self, goal: &str, id: Option<&str>, status: Status) -> Result<Job, String> {
        let goal: String = goal.trim().chars().take(MOST_GOAL).collect();
        if goal.is_empty() {
            return Err("A job needs a goal: say what it is to do.".into());
        }
        let id = match id {
            Some(i) => clean_id(i).ok_or_else(|| format!("\"{i}\" cannot be a job's id"))?,
            None => fresh_id(),
        };
        if self.path(&id).exists() {
            return Err(format!("A job {id} is there already."));
        }
        let at = now();
        let job = Job {
            version: FORMAT,
            id,
            goal,
            status,
            plan: None,
            skills: vec![],
            created_at: at.clone(),
            updated_at: at,
            session: None,
            note: None,
        };
        self.save(&job)?;
        Ok(job)
    }

    /// The job with this id, or why it cannot be read.
    pub fn get(&self, id: &str) -> Result<Job, String> {
        if !good_id(id) {
            return Err(format!("\"{id}\" is not a job's id."));
        }
        let path = self.path(id);
        let text =
            std::fs::read_to_string(&path).map_err(|_| format!("There is no job {id} (code-arena job list)."))?;
        read(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Every job that can be read, the last changed first. A file that cannot be read is left out.
    pub fn list(&self) -> Vec<Job> {
        let mut all: Vec<Job> = std::fs::read_dir(self.dir())
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
            .filter_map(|e| std::fs::read_to_string(e.path()).ok())
            .filter_map(|t| read(&t).ok())
            .collect();
        all.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then_with(|| a.id.cmp(&b.id)));
        all
    }

    /// Writes the job: the file is made whole beside it, then moved into place.
    pub fn save(&self, job: &Job) -> Result<(), String> {
        if !good_id(&job.id) {
            return Err(format!("\"{}\" is not a job's id.", job.id));
        }
        let dir = self.dir();
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let body = serde_json::to_vec_pretty(job).map_err(|e| e.to_string())?;
        let tmp = dir.join(format!(".{}.{}.part", job.id, std::process::id()));
        std::fs::write(&tmp, body).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, self.path(&job.id)).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("{}: {e}", self.path(&job.id).display())
        })
    }

    /// Changes a job and keeps it; its time of change is now.
    pub fn update(&self, id: &str, f: impl FnOnce(&mut Job)) -> Result<Job, String> {
        let mut job = self.get(id)?;
        f(&mut job);
        job.updated_at = now();
        self.save(&job)?;
        Ok(job)
    }

    /// `cancel`: the job ends as cancelled, saying why when given. A job that is over stays as it is.
    pub fn cancel(&self, id: &str, why: Option<&str>) -> Result<Job, String> {
        let job = self.get(id)?;
        if job.status.over() {
            return Err(format!("Job {id} is {} already.", job.status.word()));
        }
        self.update(id, |j| {
            j.status = Status::Cancelled;
            j.note = why.map(str::to_string);
        })
    }

    /// The steps of the job's plan, as its file holds them now (none where the job has no plan yet).
    pub fn steps(&self, job: &Job) -> Result<Vec<JobStep>, String> {
        let Some(rel) = job.plan.as_deref() else { return Ok(vec![]) };
        let text = self.plan_text(rel)?;
        let edited = plan_file::parse(&text).map_err(|e| format!("{rel}, {e}"))?;
        Ok(edited
            .steps
            .iter()
            .enumerate()
            .map(|(i, s)| JobStep {
                number: s.number.unwrap_or(i as u32 + 1),
                title: s.title.clone(),
                status: status_word(s.status).into(),
            })
            .collect())
    }

    fn plan_text(&self, rel: &str) -> Result<String, String> {
        if !plan_file::is_plan_path(rel) {
            return Err(format!("{rel} is not a plan's file."));
        }
        std::fs::read_to_string(self.root.join(rel)).map_err(|e| format!("{rel}: {e}"))
    }

    /// The job's plan as the file says it, for a session to carry on with; `plan.file` is the file.
    pub fn plan(&self, job: &Job) -> Result<Option<Plan>, String> {
        let Some(rel) = job.plan.as_deref() else { return Ok(None) };
        let text = self.plan_text(rel)?;
        let edited = plan_file::parse(&text).map_err(|e| format!("{rel}, {e}"))?;
        let (mut plan, _) =
            plan_file::apply_edit(&Plan::default(), &edited, None).map_err(|e| format!("{rel}, {e}"))?;
        plan.file = Some(rel.to_string());
        Ok(Some(plan))
    }

    /// The person's edit of one step, written into the plan's file: its words and/or its status (`todo`, `doing`,
    /// `blocked`, `done`). The session that works on the job reads the file again at its next `plan` call.
    pub fn set_step(
        &self,
        id: &str,
        number: u32,
        title: Option<&str>,
        status: Option<&str>,
    ) -> Result<Vec<JobStep>, String> {
        let job = self.get(id)?;
        let rel = job.plan.clone().ok_or_else(|| format!("Job {id} has no plan yet, so no step to change."))?;
        if let Some(s) = status
            && ![TODO, DOING, BLOCKED, DONE].contains(&s)
        {
            return Err(format!("A step's status is todo, doing, blocked or done, not {s}."));
        }
        let title = title.map(|t| t.split_whitespace().collect::<Vec<_>>().join(" "));
        if title.as_deref() == Some("") {
            return Err("A step needs its words.".into());
        }
        let text = self.plan_text(&rel)?;
        let edited = plan_file::parse(&text).map_err(|e| format!("{rel}, {e}"))?;
        let Some((_, step)) =
            edited.steps.iter().enumerate().find(|(i, s)| s.number.unwrap_or(*i as u32 + 1) == number)
        else {
            return Err(format!("Job {id} has no step {number}."));
        };
        let mark = match status.unwrap_or(step.status) {
            DOING => '/',
            DONE => 'x',
            BLOCKED => '!',
            _ => ' ',
        };
        let words = title.unwrap_or_else(|| step.title.clone());
        let line = format!("- [{mark}] {number}. {words}");
        let mut lines: Vec<String> = text.lines().map(String::from).collect();
        let at = step.line.checked_sub(1).filter(|a| *a < lines.len()).ok_or("the step's line is not in the file")?;
        lines[at] = line;
        let mut body = lines.join("\n");
        body.push('\n');
        // What is written must read back as a plan: a change the plan refuses is not made.
        let again = plan_file::parse(&body).map_err(|e| format!("{rel}, {e}"))?;
        plan_file::apply_edit(&Plan::default(), &again, None).map_err(|e| format!("{rel}, {e}"))?;
        let path = self.root.join(&rel);
        let tmp = path.with_extension(format!("md.{}.part", std::process::id()));
        std::fs::write(&tmp, body).map_err(|e| format!("{rel}: {e}"))?;
        std::fs::rename(&tmp, &path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("{rel}: {e}")
        })?;
        let _ = self.update(id, |_| {});
        self.steps(&self.get(id)?)
    }

    /// Follows the plan: the job's plan file and status are what the session has now. `plan` is the session's plan
    /// file (its `rel`), `steps` its steps' statuses. A cancelled or failed job is not brought back to running by a
    /// session's end; one that is planned begins running.
    pub fn follow(
        &self,
        id: &str,
        plan: Option<&str>,
        session: Option<&str>,
        skills: &[String],
    ) -> Result<Job, String> {
        let job = self.get(id)?;
        let steps = match plan {
            Some(rel) => {
                let mut j = job.clone();
                j.plan = Some(rel.to_string());
                self.steps(&j).unwrap_or_default()
            }
            None => self.steps(&job).unwrap_or_default(),
        };
        let mut next = job.clone();
        if let Some(p) = plan {
            next.plan = Some(p.to_string());
        }
        if let Some(s) = session {
            next.session = Some(s.to_string());
        }
        for s in skills {
            if !next.skills.contains(s) {
                next.skills.push(s.clone());
            }
        }
        next.status = settled(next.status, &steps);
        // Nothing is written where nothing changed: a session asks after each plan change.
        if next == job {
            return Ok(job);
        }
        next.updated_at = now();
        self.save(&next)?;
        Ok(next)
    }
}

fn status_word(s: &str) -> &'static str {
    match s {
        DOING => DOING,
        DONE => DONE,
        BLOCKED => BLOCKED,
        _ => TODO,
    }
}

/// What a job's status is, given its steps: a planned one begins running; a running one is done when every step is,
/// and blocked when a step is blocked and none is doing; a blocked one runs again when no step is blocked. A job that
/// is over (done, failed, cancelled) stays so.
pub fn settled(now: Status, steps: &[JobStep]) -> Status {
    let all_done = !steps.is_empty() && steps.iter().all(|s| s.status == DONE);
    let blocked = steps.iter().any(|s| s.status == BLOCKED) && !steps.iter().any(|s| s.status == DOING);
    match now {
        Status::Planned | Status::Running | Status::Blocked => {
            if all_done {
                Status::Done
            } else if blocked {
                Status::Blocked
            } else {
                Status::Running
            }
        }
        over => over,
    }
}

fn read(text: &str) -> Result<Job, String> {
    let v: serde_json::Value = serde_json::from_str(text).map_err(|e| format!("not a job: {e}"))?;
    let version = v.get("version").and_then(serde_json::Value::as_u64).unwrap_or(0);
    if version > u64::from(FORMAT) {
        return Err(format!("made by a newer Code Arena (job format {version}; this one reads {FORMAT})"));
    }
    if version == 0 {
        return Err("not a job: it has no version".into());
    }
    serde_json::from_value(v).map_err(|e| format!("not a job: {e}"))
}

/// What a session that takes the job up is told: the goal, the steps left (and those done), and the skills to load.
pub fn resume_prompt(job: &Job, steps: &[JobStep]) -> String {
    let mut out = format!("Carry on the job {}.\n\nGoal: {}\n", job.id, job.goal);
    let left: Vec<&JobStep> = steps.iter().filter(|s| s.status != DONE).collect();
    if steps.is_empty() {
        out.push_str("\nNo plan was made yet: make one with the plan tool, then work through it.\n");
    } else {
        out.push_str(&format!("\nSteps ({} of {} done):\n", steps.len() - left.len(), steps.len()));
        for s in steps {
            let m = match s.status.as_str() {
                DONE => 'x',
                DOING => '/',
                BLOCKED => '!',
                _ => ' ',
            };
            out.push_str(&format!("- [{m}] {}. {}\n", s.number, s.title));
        }
        out.push_str("\nThe plan is loaded: keep it current with the plan tool. Look at what the earlier work changed (git status, git log) before going on from the first step that is not done.\n");
    }
    if !job.skills.is_empty() {
        out.push_str(&format!(
            "\nSkills in use for this job: {}. Load each with the skill tool before you start, and follow it.\n",
            job.skills.join(", ")
        ));
    }
    out
}

/// One line for the chat's status line and the lists: `job j-1: the goal … · running · 2/5`.
pub fn line(job: &Job, steps: &[JobStep]) -> String {
    let goal: String = job.goal.lines().next().unwrap_or("").chars().take(60).collect();
    let done = steps.iter().filter(|s| s.status == DONE).count();
    let count = if steps.is_empty() { String::new() } else { format!(" · {done}/{}", steps.len()) };
    format!("job {}: {goal} · {}{count}", job.id, job.status.word())
}

#[cfg(test)]
mod tests;
