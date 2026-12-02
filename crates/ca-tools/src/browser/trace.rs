//! A performance trace said short: when the largest contentful paint was (from the navigation's start), the layout
//! shift (its largest session window, as Web Vitals count it), the long tasks on the page's main thread (over 50 ms,
//! with the blocking time they add), and the largest requests. The trace itself is kept whole, for DevTools'
//! Performance panel to open.

use std::collections::HashMap;

use serde_json::Value;

/// The categories a trace records: what DevTools' Performance panel records.
pub const CATEGORIES: &[&str] = &[
    "-*",
    "devtools.timeline",
    "disabled-by-default-devtools.timeline",
    "disabled-by-default-devtools.timeline.frame",
    "disabled-by-default-devtools.timeline.stack",
    "v8.execute",
    "blink.console",
    "blink.user_timing",
    "latencyInfo",
    "loading",
    "toplevel",
];

/// A task longer than this blocks the page (Web Vitals' long task).
const LONG_TASK_US: f64 = 50_000.0;

fn ms(us: f64) -> String {
    format!("{:.0} ms", us / 1000.0)
}

fn kb(bytes: f64) -> String {
    if bytes >= 1024.0 * 1024.0 {
        format!("{:.1} MB", bytes / 1024.0 / 1024.0)
    } else {
        format!("{:.1} KB", bytes / 1024.0)
    }
}

/// What a trace (its JSON: `{"traceEvents": [...]}` or the bare list) says, short.
pub fn summary(trace: &Value) -> String {
    let empty = vec![];
    let events = trace["traceEvents"].as_array().or(trace.as_array()).unwrap_or(&empty);
    let ts = |e: &Value| e["ts"].as_f64().unwrap_or(0.0);
    fn name(e: &Value) -> &str {
        e["name"].as_str().unwrap_or("")
    }
    if events.is_empty() {
        return "The trace has no events.".into();
    }
    let first = events.iter().map(ts).filter(|t| *t > 0.0).fold(f64::MAX, f64::min);
    let last = events.iter().map(|e| ts(e) + e["dur"].as_f64().unwrap_or(0.0)).fold(0.0, f64::max);
    // The page's main threads.
    let main: Vec<(i64, i64)> = events
        .iter()
        .filter(|e| name(e) == "thread_name" && e["args"]["name"] == "CrRendererMain")
        .map(|e| (e["pid"].as_i64().unwrap_or(0), e["tid"].as_i64().unwrap_or(0)))
        .collect();
    let on_main = |e: &Value| main.contains(&(e["pid"].as_i64().unwrap_or(0), e["tid"].as_i64().unwrap_or(0)));
    let start = events
        .iter()
        .filter(|e| name(e) == "navigationStart")
        .map(ts)
        .fold(None, |a: Option<f64>, t| Some(a.map_or(t, |a| a.max(t))));
    let mut lines = vec![format!("The trace is {} long, {} events.", ms(last - first), events.len())];
    // The largest contentful paint: its last candidate.
    let lcp =
        events.iter().filter(|e| name(e) == "largestContentfulPaint::Candidate").max_by(|a, b| ts(a).total_cmp(&ts(b)));
    match (lcp, start) {
        (Some(l), Some(s)) => lines.push(format!(
            "Largest contentful paint: {} after the navigation began ({} px²).",
            ms(ts(l) - s),
            l["args"]["data"]["size"].as_f64().unwrap_or(0.0)
        )),
        (Some(l), None) => lines.push(format!("Largest contentful paint: {} into the trace.", ms(ts(l) - first))),
        _ => lines.push(
            "Largest contentful paint: none in the trace (reload the page while tracing, and stop a second after it \
             loaded: the browser says it a moment after the paint)."
                .into(),
        ),
    }
    // The first contentful paint: the last navigation's.
    let fcp = events
        .iter()
        .filter(|e| name(e) == "firstContentfulPaint")
        .map(ts)
        .fold(None, |a: Option<f64>, t| Some(a.map_or(t, |a| a.max(t))));
    if let (Some(f), Some(s)) = (fcp, start) {
        lines.push(format!("First contentful paint: {} after the navigation began.", ms(f - s)));
    }
    // Layout shifts without a recent input, in session windows of at most 5 s with gaps under 1 s.
    let mut shifts: Vec<(f64, f64)> = events
        .iter()
        .filter(|e| name(e) == "LayoutShift" && !e["args"]["data"]["had_recent_input"].as_bool().unwrap_or(false))
        .map(|e| {
            let d = &e["args"]["data"];
            (ts(e), d["weighted_score_delta"].as_f64().or(d["score"].as_f64()).unwrap_or(0.0))
        })
        .collect();
    shifts.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (mut cls, mut window, mut began, mut prev) = (0.0f64, 0.0f64, 0.0f64, f64::MIN);
    for (t, score) in &shifts {
        if *t - prev > 1_000_000.0 || *t - began > 5_000_000.0 {
            window = 0.0;
            began = *t;
        }
        window += score;
        prev = *t;
        cls = cls.max(window);
    }
    lines.push(format!("Cumulative layout shift: {cls:.3} ({} shifts).", shifts.len()));
    // Long tasks on the main thread.
    let mut tasks: Vec<(f64, f64)> = events
        .iter()
        .filter(|e| name(e) == "RunTask" && e["ph"] == "X" && (main.is_empty() || on_main(e)))
        .filter_map(|e| Some((ts(e), e["dur"].as_f64()?)))
        .filter(|(_, d)| *d > LONG_TASK_US)
        .collect();
    let blocking: f64 = tasks.iter().map(|(_, d)| d - LONG_TASK_US).sum();
    tasks.sort_by(|a, b| b.1.total_cmp(&a.1));
    if tasks.is_empty() {
        lines.push("Long tasks: none over 50 ms.".into());
    } else {
        let top: Vec<String> =
            tasks.iter().take(5).map(|(t, d)| format!("{} at {}", ms(*d), ms(t - start.unwrap_or(first)))).collect();
        lines.push(format!(
            "Long tasks: {} over 50 ms, {} of blocking time; the longest: {}.",
            tasks.len(),
            ms(blocking),
            top.join(", ")
        ));
    }
    // The largest requests, by the bytes they took.
    let mut urls: HashMap<&str, &str> = HashMap::new();
    let mut sizes: HashMap<&str, f64> = HashMap::new();
    for e in events {
        let d = &e["args"]["data"];
        let Some(id) = d["requestId"].as_str() else { continue };
        match name(e) {
            "ResourceSendRequest" => {
                urls.insert(id, d["url"].as_str().unwrap_or(""));
            }
            "ResourceFinish" | "ResourceReceiveResponse" => {
                if let Some(n) = d["encodedDataLength"].as_f64() {
                    let s = sizes.entry(id).or_insert(0.0);
                    *s = s.max(n);
                }
            }
            _ => {}
        }
    }
    let mut big: Vec<(&str, f64)> = sizes.iter().filter_map(|(id, n)| Some((*urls.get(id)?, *n))).collect();
    big.sort_by(|a, b| b.1.total_cmp(&a.1));
    if big.is_empty() {
        lines.push("Requests: none in the trace.".into());
    } else {
        let total: f64 = big.iter().map(|(_, n)| n).sum();
        lines.push(format!("Requests: {}, {} in all; the largest:", big.len(), kb(total)));
        for (u, n) in big.iter().take(5) {
            let u: String = u.chars().take(160).collect();
            lines.push(format!("  {} {u}", kb(*n)));
        }
    }
    lines.join("\n")
}

/// A small trace: a navigation, two paint candidates, two shifts (one after an input), a long task and two
/// requests (what the fake browser gives).
#[cfg(any(test, feature = "fake"))]
pub const TRACE: &str = r#"{"traceEvents":[
        {"name":"thread_name","ph":"M","pid":1,"tid":7,"args":{"name":"CrRendererMain"}},
        {"name":"navigationStart","ph":"R","pid":1,"tid":7,"ts":1000000,"args":{}},
        {"name":"firstContentfulPaint","ph":"I","pid":1,"tid":7,"ts":1350000,"args":{}},
        {"name":"largestContentfulPaint::Candidate","ph":"I","pid":1,"tid":7,"ts":1400000,"args":{"data":{"size":5000}}},
        {"name":"largestContentfulPaint::Candidate","ph":"I","pid":1,"tid":7,"ts":1820000,"args":{"data":{"size":90000}}},
        {"name":"LayoutShift","ph":"I","pid":1,"tid":7,"ts":1500000,"args":{"data":{"score":0.08,"had_recent_input":false}}},
        {"name":"LayoutShift","ph":"I","pid":1,"tid":7,"ts":1600000,"args":{"data":{"score":0.5,"had_recent_input":true}}},
        {"name":"RunTask","ph":"X","pid":1,"tid":7,"ts":1100000,"dur":120000},
        {"name":"RunTask","ph":"X","pid":1,"tid":7,"ts":1300000,"dur":20000},
        {"name":"RunTask","ph":"X","pid":2,"tid":9,"ts":1300000,"dur":900000},
        {"name":"ResourceSendRequest","ph":"I","pid":1,"tid":7,"ts":1010000,"args":{"data":{"requestId":"a","url":"http://localhost:3000/"}}},
        {"name":"ResourceFinish","ph":"I","pid":1,"tid":7,"ts":1050000,"args":{"data":{"requestId":"a","encodedDataLength":2048}}},
        {"name":"ResourceSendRequest","ph":"I","pid":1,"tid":7,"ts":1060000,"args":{"data":{"requestId":"b","url":"http://localhost:3000/big.js"}}},
        {"name":"ResourceFinish","ph":"I","pid":1,"tid":7,"ts":1090000,"args":{"data":{"requestId":"b","encodedDataLength":524288}}}
    ]}"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_trace_is_said_short() {
        let s = summary(&serde_json::from_str(TRACE).expect("json"));
        assert!(s.contains("Largest contentful paint: 820 ms after the navigation began (90000 px²)."), "{s}");
        assert!(s.contains("First contentful paint: 350 ms after the navigation began."), "{s}");
        assert!(s.contains("Cumulative layout shift: 0.080 (1 shifts)."), "{s}");
        // Only the main thread's task over 50 ms, its 70 ms past 50 the blocking time.
        assert!(s.contains("Long tasks: 1 over 50 ms, 70 ms of blocking time; the longest: 120 ms at 100 ms."), "{s}");
        assert!(
            s.contains("Requests: 2, 514.0 KB in all; the largest:\n  512.0 KB http://localhost:3000/big.js"),
            "{s}"
        );
    }
}
