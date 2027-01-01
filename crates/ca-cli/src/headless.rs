//! A run that a program starts and reads (`-p` with `--job-file`, `--result-file`, `--skills`, `--max-tokens`): what a
//! server that puts Code Arena in a sandbox uses (docs/headless.md). The job says what to do and within which
//! limits; the result file says what came of it: the answer, the findings the agent reported with `report_finding`,
//! the checklist (the plan's steps) as it ended, the transcript, the usage and why the run ended.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use ca_llm::ToolDef;
use ca_tools::{Context, Kind, Output, Tool};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The most findings one run keeps, and the most characters of each of their words.
pub const MOST_FINDINGS: usize = 500;
const FIELD_CHARS: usize = 4_000;
const SEVERITIES: [&str; 5] = ["info", "low", "medium", "high", "critical"];

/// A job file: every key is optional, and a flag given on the command line wins over the file's key.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Job {
    /// The job's id, told to Arena's request log (`X-Arena-Job`) with each request.
    pub id: Option<String>,
    pub prompt: Option<String>,
    /// Only these skills may be loaded (by name); the others are off for the run.
    pub skills: Option<Vec<String>>,
    pub max_tokens: Option<u64>,
    pub max_seconds: Option<u64>,
    pub max_turns: Option<usize>,
    /// An amount in the prices' currency, as `--max-cost` takes it.
    pub max_cost: Option<String>,
    pub only_tools: Option<Vec<String>>,
    pub model: Option<String>,
    pub mode: Option<String>,
}

impl Job {
    pub fn read(path: &Path) -> anyhow::Result<Job> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| anyhow::anyhow!("the job file {} could not be read: {e}", path.display()))?;
        serde_json::from_str(&text).map_err(|e| anyhow::anyhow!("the job file {} is not a job: {e}", path.display()))
    }
}

/// What the run is given beyond `-p`, as the command line and the job file together say it.
#[derive(Debug, Clone, Default)]
pub struct Headless {
    pub max_tokens: Option<u64>,
    /// The file the result is written to, whole, before the run ends.
    pub result_file: Option<PathBuf>,
    /// What the agent handed over so far: kept here so that a run ended from outside (its time, a signal) still says it.
    pub findings: Findings,
}

impl Headless {
    /// The result of a run that was ended from outside, before it could say its own: what it had found, and why it
    /// ended. Nothing where no result file was asked for.
    pub fn ended_from_outside(&self, said: &str, reason: &str, ms: Option<u64>) {
        crate::job::ended_outside(reason);
        let Some(file) = &self.result_file else { return };
        let found = self.findings.lock().map(|f| f.clone()).unwrap_or_default();
        let body =
            json!({"result": said, "is_error": true, "exit_reason": reason, "duration_ms": ms, "unfinished": said});
        let _ = write_result(file, Some(body), &found, &ca_tools::plan::Plan::default(), &[]);
    }
}

static JOB_ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// The job file's `id`, for this run: told to Arena with each request.
pub fn set_job_id(id: String) {
    let _ = JOB_ID.set(id);
}

pub fn job_id() -> Option<String> {
    JOB_ID.get().cloned()
}

/// One finding, as the server's review takes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    pub path: String,
    pub line: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cwe: String,
    pub severity: String,
    pub title: String,
    pub evidence: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub fix: String,
}

pub type Findings = Arc<Mutex<Vec<Finding>>>;

/// `report_finding`: how the agent hands over what it found, one call for each finding.
pub struct ReportFinding {
    pub findings: Findings,
    /// The folder the run works in: a path outside it is refused.
    pub root: PathBuf,
}

fn clip(s: &str) -> String {
    s.trim().chars().take(FIELD_CHARS).collect()
}

/// A finding from a call's arguments, or what is wrong with them.
pub fn finding_of(args: &Value, root: &Path) -> Result<Finding, String> {
    let text = |k: &str| args.get(k).and_then(Value::as_str).map(clip).unwrap_or_default();
    let path = text("path");
    if path.is_empty()
        || path.split(['/', '\\']).any(|p| p == "..")
        || Path::new(&path).is_absolute() && !Path::new(&path).starts_with(root)
    {
        return Err("path: the file's path inside the workspace, with no `..`".into());
    }
    let path = Path::new(&path).strip_prefix(root).map_or(path.clone(), |p| p.to_string_lossy().into_owned());
    let line = args.get("line").and_then(Value::as_u64).filter(|l| *l >= 1).ok_or("line: the line's number, from 1")?;
    let severity = text("severity").to_ascii_lowercase();
    if !SEVERITIES.contains(&severity.as_str()) {
        return Err(format!("severity: one of {}", SEVERITIES.join(", ")));
    }
    let (title, evidence) = (text("title"), text("evidence"));
    if title.is_empty() || evidence.is_empty() {
        return Err("title and evidence: say what it is and what shows it".into());
    }
    let cwe = text("cwe");
    if !cwe.is_empty()
        && !cwe.strip_prefix("CWE-").is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
    {
        return Err("cwe: like CWE-79, or left out".into());
    }
    Ok(Finding { path, line, cwe, severity, title, evidence, fix: text("fix") })
}

#[async_trait::async_trait]
impl Tool for ReportFinding {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "report_finding".into(),
            description: "Hands over one finding of your review: a defect or risk you found and can show. Call it once for each, with the file, the line, how serious it is, what it is and the evidence (what you read or ran). Do not report what you did not check.".into(),
            parameters: json!({"type": "object", "properties": {
                "path": {"type": "string", "description": "The file, relative to the workspace."},
                "line": {"type": "integer", "description": "The line, from 1."},
                "cwe": {"type": "string", "description": "A weakness id such as CWE-79, when one fits."},
                "severity": {"type": "string", "enum": SEVERITIES},
                "title": {"type": "string", "description": "What it is, in one line."},
                "evidence": {"type": "string", "description": "What shows it: the code read, the command run and its output."},
                "fix": {"type": "string", "description": "How to mend it."}
            }, "required": ["path", "line", "severity", "title", "evidence"]}),
        }
    }
    fn kind(&self) -> Kind {
        Kind::Read
    }
    fn subject(&self, args: &Value) -> String {
        args.get("title").and_then(Value::as_str).unwrap_or_default().chars().take(80).collect()
    }
    async fn run(&self, args: Value, _ctx: &Context) -> Output {
        let f = match finding_of(&args, &self.root) {
            Ok(f) => f,
            Err(why) => return Output::error(format!("The finding was not kept: {why}.")),
        };
        let Ok(mut all) = self.findings.lock() else { return Output::error("The findings could not be kept.") };
        if all.contains(&f) {
            return Output::ok(format!("Already reported ({} kept).", all.len()));
        }
        if all.len() >= MOST_FINDINGS {
            return Output::error(format!("{MOST_FINDINGS} findings are kept: no more are taken."));
        }
        all.push(f);
        Output::ok(format!("Kept as finding {}.", all.len()))
    }
}

/// The result file: the run's result body with the findings, the checklist and the transcript.
pub fn write_result(
    path: &Path,
    body: Option<Value>,
    findings: &[Finding],
    plan: &ca_tools::plan::Plan,
    transcript: &[ca_llm::Message],
) -> std::io::Result<()> {
    let mut v = body.unwrap_or_else(|| json!({}));
    let checklist: Vec<Value> =
        plan.steps.iter().map(|s| json!({"id": s.number, "text": s.title, "status": s.status})).collect();
    v["findings"] = json!(findings);
    v["checklist"] = json!(checklist);
    v["transcript"] = json!(transcript);
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    // Written whole and moved into place, so that a reader never meets half of it.
    let tmp = path.with_extension("part");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&v).unwrap_or_default())?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args() -> Value {
        json!({"path": "src/a.rs", "line": 7, "cwe": "CWE-79", "severity": "High", "title": "XSS", "evidence": "echo of input", "fix": "escape"})
    }

    #[test]
    fn a_finding_is_read_from_the_calls_arguments_and_bad_ones_say_what_is_wrong() {
        let root = Path::new("/w");
        let f = finding_of(&args(), root).expect("finding");
        assert_eq!((f.path.as_str(), f.line, f.severity.as_str(), f.cwe.as_str()), ("src/a.rs", 7, "high", "CWE-79"));
        let mut a = args();
        a["path"] = json!("/w/src/b.rs");
        assert_eq!(finding_of(&a, root).expect("inside").path, "src/b.rs");
        for (key, bad, word) in [
            ("path", json!("../x"), "path"),
            ("path", json!("/etc/passwd"), "path"),
            ("line", json!(0), "line"),
            ("severity", json!("scary"), "severity"),
            ("cwe", json!("79"), "cwe"),
            ("title", json!(""), "title"),
        ] {
            let mut a = args();
            a[key] = bad;
            assert!(finding_of(&a, root).is_err_and(|e| e.starts_with(word)), "{key}");
        }
    }

    #[tokio::test]
    async fn the_tool_keeps_each_finding_once_and_refuses_the_rest() {
        let dir = tempfile::tempdir().expect("temp");
        let findings = Findings::default();
        let tool = ReportFinding { findings: findings.clone(), root: dir.path().to_path_buf() };
        let ws = ca_workspace::Workspace::open(dir.path(), &[]).expect("ws");
        let ctx = Context::new(Arc::new(ws), None, std::time::Duration::from_secs(5));
        assert!(tool.run(args(), &ctx).await.text.starts_with("Kept as finding 1"));
        assert!(tool.run(args(), &ctx).await.text.starts_with("Already reported"));
        let mut bad = args();
        bad["line"] = json!("x");
        assert!(tool.run(bad, &ctx).await.is_error);
        assert_eq!(findings.lock().expect("lock").len(), 1);
    }

    #[test]
    fn a_job_reads_its_keys_and_refuses_one_it_does_not_know() {
        let dir = tempfile::tempdir().expect("temp");
        let p = dir.path().join("job.json");
        std::fs::write(&p, r#"{"prompt": "Review src", "skills": ["debug"], "maxTokens": 5000, "maxSeconds": 60}"#)
            .expect("write");
        let j = Job::read(&p).expect("job");
        assert_eq!((j.prompt.as_deref(), j.max_tokens, j.max_seconds), (Some("Review src"), Some(5000), Some(60)));
        std::fs::write(&p, r#"{"maxToken": 1}"#).expect("write");
        assert!(Job::read(&p).is_err_and(|e| e.to_string().contains("not a job")));
    }

    #[test]
    fn the_result_file_holds_the_body_with_findings_checklist_and_transcript_and_no_half_file() {
        let dir = tempfile::tempdir().expect("temp");
        let path = dir.path().join("out/result.json");
        let f = finding_of(&args(), Path::new("/w")).expect("finding");
        let plan = ca_tools::plan::Plan::default();
        let said = [ca_llm::Message::user("Review".to_string())];
        write_result(&path, Some(json!({"exit_reason": "completed"})), &[f], &plan, &said).expect("written");
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&path).expect("read")).expect("json");
        assert_eq!(v["exit_reason"], "completed");
        assert_eq!(v["findings"][0]["path"], "src/a.rs");
        assert!(v["checklist"].as_array().is_some_and(Vec::is_empty));
        assert_eq!(v["transcript"].as_array().map(Vec::len), Some(1));
        assert!(!path.with_extension("part").exists());
    }
}
