//! `fusion hooks ...`: webhooks (ADR-062) from a terminal, through the running app's own API, so the app, its pages and
//! a script see the same hooks.

use std::process::ExitCode;

use serde_json::{Map, Value, json};

const USAGE: &str = "usage: fusion hooks [list] [--flow <flow>]
       fusion hooks new <flow> [--action start|resume|event] [--title <words>] [--per-minute <n>]
       fusion hooks show|on|off|delete|token|new-token <id>
       fusion hooks limit <id> <calls a minute>
       fusion hooks test <id> [<json body>]
  Webhooks let another program start a workflow, or let a run waiting at a `Wait for a webhook` step go on.
  list       the webhooks there are, and the last call to each
  new        makes one, and prints its address and token
  show       its settings and last calls
  on, off    whether calls to it are taken
  limit      the most calls it takes in a minute (0: no limit)
  token      prints its token; new-token makes another, and the old one stops working
  test       calls it as another program would
  delete     removes it: calls to it are refused from then on
Fusion must be running (start it with `fusion`). Add --json for the API's own answer.";

/// What was asked, as one call to the API.
#[derive(Debug, PartialEq)]
struct Call {
    method: &'static str,
    path: Vec<String>,
    query: Vec<(String, String)>,
    body: Value,
}

/// How the answer is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Show {
    List,
    Made,
    One,
    Token,
    Said(&'static str),
}

fn call(method: &'static str, rest: &[&str], body: Value) -> Call {
    let mut path = vec!["api".to_string(), "hooks".to_string()];
    path.extend(rest.iter().map(|s| (*s).to_string()));
    Call {
        method,
        path,
        query: Vec::new(),
        body,
    }
}

fn parse(words: &[String]) -> Result<(Call, Show), String> {
    let mut plain: Vec<&str> = Vec::new();
    let mut options: Map<String, Value> = Map::new();
    let mut it = words.iter().map(String::as_str);
    while let Some(w) = it.next() {
        let Some(name) = w.strip_prefix("--") else {
            plain.push(w);
            continue;
        };
        let (name, value) = match name.split_once('=') {
            Some((n, v)) => (n, v.to_string()),
            None => (
                name,
                it.next()
                    .ok_or_else(|| format!("--{name} needs a value"))?
                    .to_string(),
            ),
        };
        let v = match name {
            "flow" | "action" | "title" => json!(value),
            "per-minute" => json!(number(&value)?),
            _ => return Err(format!("`--{name}` isn't an option here")),
        };
        options.insert(name.replace('-', "_"), v);
    }
    let what = plain.first().copied().unwrap_or("list");
    let takes = |names: &[&str]| match options.keys().find(|k| !names.contains(&k.as_str())) {
        Some(k) => Err(format!("`{what}` doesn't take --{}", k.replace('_', "-"))),
        None => Ok(()),
    };
    let at = |i: usize, name: &str| {
        plain
            .get(i)
            .copied()
            .ok_or_else(|| format!("`{what}` needs {name}"))
    };
    let most = |n: usize| match plain.get(n) {
        Some(extra) => Err(format!("`{extra}` is one word too many")),
        None => Ok(()),
    };
    match what {
        "list" => {
            takes(&["flow"])?;
            most(1)?;
            let mut c = call("GET", &[], Value::Null);
            if let Some(f) = options.get("flow").and_then(Value::as_str) {
                c.query.push(("flow".into(), f.into()));
            }
            Ok((c, Show::List))
        }
        "new" => {
            takes(&["action", "title", "per_minute"])?;
            let flow = at(1, "the workflow's id")?;
            most(2)?;
            options.insert("flow".into(), json!(flow));
            Ok((call("POST", &[], Value::Object(options)), Show::Made))
        }
        "test" => {
            takes(&[])?;
            let id = at(1, "the webhook's id")?;
            most(3)?;
            let body = match plain.get(2) {
                Some(b) => {
                    serde_json::from_str(b).map_err(|e| format!("the body isn't JSON: {e}"))?
                }
                None => json!({}),
            };
            Ok((call("POST", &[id, "test"], body), Show::Said("Called")))
        }
        "limit" => {
            takes(&[])?;
            let id = at(1, "the webhook's id")?;
            let n = number(at(2, "the calls a minute")?)?;
            most(3)?;
            Ok((call("PATCH", &[id], json!({"per_minute": n})), Show::One))
        }
        "show" | "on" | "off" | "delete" | "token" | "new-token" => {
            takes(&[])?;
            let id = at(1, "the webhook's id")?;
            most(2)?;
            Ok(match what {
                "show" => (call("GET", &[id], Value::Null), Show::One),
                "on" | "off" => (
                    call("PATCH", &[id], json!({"enabled": what == "on"})),
                    Show::One,
                ),
                "delete" => (call("DELETE", &[id], Value::Null), Show::Said("Deleted")),
                "token" => (call("GET", &[id, "token"], Value::Null), Show::Token),
                _ => (call("POST", &[id, "token"], json!({})), Show::Token),
            })
        }
        other => Err(format!("`fusion hooks {other}` isn't a command")),
    }
}

fn number(s: &str) -> Result<u32, String> {
    s.parse()
        .map_err(|_| format!("`{s}` isn't a whole number of calls"))
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}

/// One webhook on a line or two.
fn line(h: &Value) -> String {
    let does = match text(h, "action") {
        "resume" => "resumes waiting runs",
        "event" => "sends an event",
        _ => "starts a run",
    };
    let limit = match h["per_minute"].as_u64() {
        Some(n) => format!("{n} calls a minute"),
        None => "no limit".into(),
    };
    let on = if h["enabled"] == true { "on" } else { "off" };
    let title = match text(h, "title") {
        "" => String::new(),
        t => format!("  \"{t}\""),
    };
    let last = match &h["last"] {
        Value::Null => "never called".to_string(),
        c => format!("last call: {} {}", c["status"], text(c, "message")),
    };
    format!(
        "{}  {on}  {}  {does}  {limit}{title}\n    {last}",
        text(h, "id"),
        text(h, "flow")
    )
}

fn shown(v: &Value, how: Show, base: &str) -> String {
    match how {
        Show::List => {
            let all = v["hooks"].as_array().cloned().unwrap_or_default();
            if all.is_empty() {
                return "No webhooks yet. Make one with `fusion hooks new <flow>`.".into();
            }
            all.iter().map(line).collect::<Vec<_>>().join("\n")
        }
        Show::Made => {
            let h = &v["hook"];
            format!(
                "{}\n  address  {base}{}\n  token    {}\n  try it   curl -X POST {base}{} -H \"Authorization: Bearer <token>\" -d '{{}}'",
                line(h),
                text(h, "path"),
                text(v, "token"),
                text(h, "path"),
            )
        }
        Show::One => {
            let mut out = line(v);
            for c in v["recent"].as_array().into_iter().flatten().rev() {
                out.push_str(&format!(
                    "\n    {}  {}  {}",
                    c["status"],
                    text(c, "via"),
                    text(c, "message")
                ));
            }
            out
        }
        Show::Token => text(v, "token").to_string(),
        Show::Said(done) => match text(v, "message") {
            "" => done.to_string(),
            m => format!("{done}: {m}"),
        },
    }
}

async fn send(c: &Call) -> Result<(Value, String), String> {
    let api = crate::flowcli::app_api()?;
    let path: Vec<&str> = c.path.iter().map(String::as_str).collect();
    let v = match c.method {
        "GET" => api.get(&path, &c.query).await?,
        "PATCH" => api.patch(&path, &c.body).await?,
        "DELETE" => api.delete(&path).await?,
        _ => api.post(&path, &c.body).await?,
    };
    Ok((v, api.base().to_string()))
}

pub fn main(args: &[String]) -> ExitCode {
    if args
        .first()
        .is_some_and(|a| matches!(a.as_str(), "-h" | "--help" | "help"))
    {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let as_json = args.iter().any(|a| a == "--json");
    let words: Vec<String> = args.iter().filter(|a| *a != "--json").cloned().collect();
    let (c, how) = match parse(&words) {
        Ok(x) => x,
        Err(e) => {
            eprintln!("fusion hooks: {e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("fusion hooks: {e}");
            return ExitCode::FAILURE;
        }
    };
    match rt.block_on(send(&c)) {
        Ok((v, _)) if as_json => {
            println!("{v:#}");
            ExitCode::SUCCESS
        }
        Ok((v, base)) => {
            println!("{}", shown(&v, how, base.trim_end_matches('/')));
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("fusion hooks: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(s: &str) -> Result<(Call, Show), String> {
        parse(&s.split_whitespace().map(str::to_string).collect::<Vec<_>>())
    }

    #[test]
    fn words_become_one_call() {
        let (c, how) = asked("").unwrap();
        assert_eq!((c.method, c.path.join("/")), ("GET", "api/hooks".into()));
        assert_eq!(how, Show::List);
        let (c, _) = asked("list --flow=notes").unwrap();
        assert_eq!(c.query, vec![("flow".to_string(), "notes".to_string())]);
        let (c, how) = asked("new notes --action resume --per-minute 5").unwrap();
        assert_eq!(
            c.body,
            json!({"flow": "notes", "action": "resume", "per_minute": 5})
        );
        assert_eq!((c.method, how), ("POST", Show::Made));
        let (c, _) = asked("off h1").unwrap();
        assert_eq!(
            (c.method, c.path.join("/"), c.body),
            ("PATCH", "api/hooks/h1".into(), json!({"enabled": false}))
        );
        let (c, _) = asked("limit h1 0").unwrap();
        assert_eq!(c.body, json!({"per_minute": 0}));
        let (c, _) = asked("test h1 {\"a\":1}").unwrap();
        assert_eq!(c.body, json!({"a": 1}));
        let (c, _) = asked("delete h1").unwrap();
        assert_eq!(c.method, "DELETE");
    }

    #[test]
    fn what_cant_be_done_is_said() {
        for (words, says) in [
            ("off", "needs the webhook's id"),
            ("new", "needs the workflow's id"),
            ("limit h1 lots", "whole number"),
            ("list --title x", "doesn't take --title"),
            ("show h1 h2", "one word too many"),
            ("fly h1", "isn't a command"),
            ("new f --colour red", "isn't an option"),
            ("test h1 {", "isn't JSON"),
        ] {
            let e = asked(words).unwrap_err();
            assert!(e.contains(says), "{words}: {e}");
        }
    }

    #[test]
    fn the_token_shows_only_when_asked_for() {
        let h = json!({"id": "h1", "flow": "f", "action": "start", "enabled": true, "path": "/hooks/h1",
            "per_minute": 60, "title": "Scanner", "last": {"status": 202, "message": "run r1 started"}, "recent": []});
        let list = shown(&json!({"hooks": [h]}), Show::List, "http://x");
        assert!(
            list.contains("60 calls a minute") && list.contains("last call: 202 run r1 started")
        );
        let made = shown(&json!({"hook": h, "token": "fh_1"}), Show::Made, "http://x");
        assert!(made.contains("http://x/hooks/h1") && made.contains("fh_1"));
        assert_eq!(shown(&json!({"token": "fh_1"}), Show::Token, ""), "fh_1");
    }
}
