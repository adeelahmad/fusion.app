//! What a chat bot says of Fusion: a command read, an answer with its sources, what a search found, what runs now.

use serde_json::Value;

use crate::format::{self, escape};

/// A command and what follows it (`/search@pytts_bot budget` is ("search", "budget")); None: not a command.
pub fn command(text: &str) -> Option<(String, String)> {
    let rest = text.trim().strip_prefix('/')?;
    let (word, arg) = rest
        .split_once(char::is_whitespace)
        .map_or((rest, ""), |(w, a)| (w, a.trim()));
    let name = word.split_once('@').map_or(word, |(n, _)| n);
    Some((name.to_ascii_lowercase(), arg.to_string()))
}

/// An error as one plain sentence, pointing at /search.
pub fn couldnt(why: &str) -> String {
    let why = why.trim().trim_end_matches('.');
    format!("Fusion couldn't answer that: {why}. Try /search with a few words instead.")
}

pub fn trim_dot(text: &str) -> &str {
    text.trim().trim_end_matches('.')
}

/// The answer, with the recordings it cites (Ask's citations read [#12 @ 00:03:21]).
pub fn with_sources(answer: &str, sources: Option<&Value>) -> String {
    let list: Vec<String> = sources
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|s| {
                    let id = s.get("id")?.as_i64()?;
                    let name = s.get("name").and_then(Value::as_str).unwrap_or("").trim();
                    // (an earlier chat is no file to look up by its number)
                    let of = match s["kind"].as_str() {
                        Some("document") => "x",
                        Some("conversation") => return None,
                        _ => "#",
                    };
                    Some(format!("- {of}{id} {name}").trim_end().to_string())
                })
                .collect()
        })
        .unwrap_or_default();
    if list.is_empty() {
        answer.to_string()
    } else {
        format!("{answer}\n\n**Sources**\n{}", list.join("\n"))
    }
}

fn num(v: &Value, k: &str) -> i64 {
    v.get(k).and_then(Value::as_i64).unwrap_or(0)
}

/// /search's answer: how many recordings match and the first five, each with its name, date, the time of the
/// line found and the line (its words in bold).
pub fn search_html(v: &Value, words: &str) -> String {
    let results: &[Value] = v
        .get("results")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice);
    let shown = results.len().min(5);
    let total = v
        .get("total")
        .and_then(Value::as_u64)
        .and_then(|t| usize::try_from(t).ok())
        .unwrap_or(results.len());
    let quoted = format!("“{}”", escape(words));
    if shown == 0 {
        return format!("Nothing found for {quoted}.");
    }
    // (a search of everything says what each result is; one of the recordings only doesn't)
    let one = if results.iter().any(|r| r.get("type").is_some()) {
        "file"
    } else {
        "recording"
    };
    let mut out = if v["any"] == true {
        format!("No {one} has every word of {quoted}. The closest:")
    } else if total > shown {
        format!("{total} {one}s match {quoted}; the first {shown}:")
    } else if total == 1 {
        format!("1 {one} matches {quoted}:")
    } else {
        format!("{total} {one}s match {quoted}:")
    };
    for (i, r) in results.iter().take(shown).enumerate() {
        let title = r
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|t| !t.is_empty());
        let name = title
            .or_else(|| r.get("name").and_then(Value::as_str))
            .unwrap_or("?");
        let mut head = format!("{}. <b>{}</b>", i + 1, escape(name));
        if let Some(d) = r
            .get("dated")
            .and_then(Value::as_f64)
            .map(format::date)
            .filter(|d| !d.is_empty())
        {
            head.push_str(&format!(" · {d}"));
        }
        let snip = r
            .get("snippets")
            .and_then(Value::as_array)
            .and_then(|s| s.first());
        if let Some(t0) = snip.and_then(|s| s.get("t0")).and_then(Value::as_f64) {
            head.push_str(&format!(" · at {}", format::clock(t0)));
        }
        out.push_str("\n\n");
        out.push_str(&head);
        if let Some(s) = snip {
            out.push('\n');
            if let Some(who) = s
                .get("speaker")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|w| !w.is_empty())
            {
                out.push_str(&format!("{}: ", escape(who)));
            }
            for p in s
                .get("parts")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let t = escape(p.get("t").and_then(Value::as_str).unwrap_or(""));
                if p.get("hit").and_then(Value::as_bool) == Some(true) {
                    out.push_str(&format!("<b>{t}</b>"));
                } else {
                    out.push_str(&t);
                }
            }
            out.push_str(&format::snippet_html(
                s.get("html").and_then(Value::as_str).unwrap_or(""),
            ));
        }
    }
    out
}

/// /status's answer: the transcription (paused, the run going on, what waits) and the jobs running, from the
/// watched folders' route and the jobs' route.
pub fn status_html(watch: &Result<Value, String>, jobs: &Result<Value, String>) -> String {
    let mut lines: Vec<String> = Vec::new();
    match watch {
        Ok(w) => match w.get("status").filter(|s| s.is_object()) {
            None => lines.push("Watching folders is off: nothing is transcribed by itself.".into()),
            Some(st) => {
                if st.get("paused").and_then(Value::as_bool) == Some(true) {
                    lines.push("<b>Transcription is paused.</b>".into());
                }
                match st.get("running").filter(|r| r.is_object()) {
                    Some(r) => {
                        let current = r
                            .get("current")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .trim();
                        let name = current.rsplit(['/', '\\']).next().unwrap_or(current);
                        let mut line = format!(
                            "Transcribing: {} of {} done in this run",
                            num(r, "done"),
                            num(r, "files")
                        );
                        if !name.is_empty() {
                            line.push_str(&format!(", now {}", escape(name)));
                        }
                        lines.push(format!("{line}."));
                    }
                    None => lines.push("Not transcribing now.".into()),
                }
                let waiting: Vec<String> = [
                    ("queued", "queued"),
                    ("settling", "still being written"),
                    ("waiting", "waiting to be fetched"),
                ]
                .iter()
                .filter(|(k, _)| num(st, k) > 0)
                .map(|(k, what)| format!("{} {what}", num(st, k)))
                .collect();
                if !waiting.is_empty() {
                    lines.push(format!("Recordings: {}.", waiting.join(", ")));
                }
            }
        },
        Err(e) => lines.push(format!(
            "The transcription's state isn't available: {}.",
            escape(trim_dot(e))
        )),
    }
    match jobs {
        Ok(Value::Array(list)) => {
            let running: Vec<String> = list
                .iter()
                .filter(|j| j.get("status").and_then(Value::as_str) == Some("running"))
                .map(|j| {
                    let kind = j.get("kind").and_then(Value::as_str).unwrap_or("job");
                    let title = j
                        .get("title")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|t| !t.is_empty());
                    match title {
                        Some(t) => format!("• {} ({})", escape(t), escape(kind)),
                        None => format!("• {}", escape(kind)),
                    }
                })
                .collect();
            if running.is_empty() {
                lines.push("No jobs are running.".into());
            } else {
                lines.push(format!("Jobs running: {}", running.len()));
                lines.extend(running);
            }
        }
        Ok(_) => {}
        Err(e) => lines.push(format!(
            "The jobs aren't available: {}.",
            escape(trim_dot(e))
        )),
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn commands_are_read() {
        assert_eq!(
            command("/start abcDEF12"),
            Some(("start".into(), "abcDEF12".into()))
        );
        assert_eq!(
            command("  /Search@pytts_bot   budget  meeting "),
            Some(("search".into(), "budget  meeting".into()))
        );
        assert_eq!(command("/status"), Some(("status".into(), String::new())));
        assert_eq!(command("what about /search?"), None);
        assert_eq!(command("plain question"), None);
    }

    #[test]
    fn errors_are_one_sentence_pointing_at_search() {
        assert_eq!(
            couldnt("AI isn't set up: no API key (Settings)."),
            "Fusion couldn't answer that: AI isn't set up: no API key (Settings). Try /search with a few words instead."
        );
    }

    #[test]
    fn sources_follow_the_answer() {
        let s = json!([{"id": 5, "name": "2023-11-11 Budget review.wav"}, {"id": 7}, {"kind": "document", "id": 14, "name": "Lease"}]);
        assert_eq!(
            with_sources("It was [#5 @ 00:00:02].", Some(&s)),
            "It was [#5 @ 00:00:02].\n\n**Sources**\n- #5 2023-11-11 Budget review.wav\n- #7\n- x14 Lease"
        );
        assert_eq!(with_sources("No sources.", Some(&json!([]))), "No sources.");
    }

    #[test]
    fn search_answers_name_time_and_line() {
        let v = json!({"total": 7, "results": [
            {"id": 5, "name": "2023-11-11 Budget review.wav", "title": null, "dated": 1699693200.0,
             "snippets": [{"idx": 0, "t0": 62.5, "speaker": "Ali", "html": "go through the <mark>budget</mark> &amp; more"}]},
            {"id": 6, "name": "b.wav", "title": "Planning <draft>", "dated": null, "snippets": []}]});
        let html = search_html(&v, "budget");
        let mut some = v.clone();
        some["any"] = json!(true);
        assert!(
            search_html(&some, "budget plan")
                .starts_with("No recording has every word of “budget plan”. The closest:")
        );
        assert!(
            html.starts_with("7 recordings match “budget”; the first 2:"),
            "{html}"
        );
        assert!(
            html.contains("1. <b>2023-11-11 Budget review.wav</b> · "),
            "{html}"
        );
        assert!(
            html.contains(" · at 1:02\nAli: go through the <b>budget</b> &amp; more"),
            "{html}"
        );
        assert!(html.contains("2. <b>Planning &lt;draft&gt;</b>"), "{html}");
        assert_eq!(
            search_html(&json!({"total": 0, "results": []}), "x<y"),
            "Nothing found for “x&lt;y”."
        );
        // a search of everything
        let v = json!({"total": 1, "results": [{"ref": "x1", "type": "document", "title": "Garden, 27 December 2026",
            "snippets": [{"t0": null, "parts": [{"t": "The ", "hit": false}, {"t": "tree", "hit": true}, {"t": " <3", "hit": false}]}]}]});
        assert_eq!(
            search_html(&v, "tree"),
            "1 file matches “tree”:\n\n1. <b>Garden, 27 December 2026</b>\nThe <b>tree</b> &lt;3"
        );
    }

    #[test]
    fn status_says_what_runs() {
        let watch = Ok(
            json!({"active": true, "status": {"paused": true, "queued": 5, "settling": 0, "waiting": 2,
            "running": {"files": 10, "done": 3, "current": "/rec/2024/call one.m4a"}}}),
        );
        let jobs = Ok(
            json!([{"kind": "ask", "title": "Who went to Lahore?", "status": "running"},
                             {"kind": "workflow", "title": "Summary", "status": "done"}]),
        );
        let html = status_html(&watch, &jobs);
        assert_eq!(
            html,
            "<b>Transcription is paused.</b>\nTranscribing: 3 of 10 done in this run, now call one.m4a.\n\
             Recordings: 5 queued, 2 waiting to be fetched.\nJobs running: 1\n• Who went to Lahore? (ask)"
        );
        let html = status_html(
            &Ok(json!({"active": false, "status": null})),
            &Err("Fusion didn't answer".into()),
        );
        assert_eq!(
            html,
            "Watching folders is off: nothing is transcribed by itself.\nThe jobs aren't available: Fusion didn't answer."
        );
    }
}
