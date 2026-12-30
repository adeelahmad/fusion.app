//! `/api/mail…` for the mail page (ADR-196), beside [`crate::api`]'s:
//!
//! - `GET /api/mail/box?view=&folder=&account=&q=&tab=&off=&offset=&limit=`: a page of conversations
//!   ([`boxes::list`]).
//! - `GET /api/mail/boxes`: the folders, what's unread, what waits to go.
//! - `GET /api/mail/contacts?q=`: who to write to, for what's typed.
//! - `POST /api/mail/act` `{do, ids, whole?, to?, from?, until?}`: read, unread, star, unstar, archive, trash, spam,
//!   inbox, move, snooze, unsnooze or delete; `ids` are messages, and with `whole` their conversations;
//!   `{do, every: true, view…}` for a whole view; `{undo: […]}` takes back what `undo` in the answer says.
//!   `mute` and `unmute` too: a muted conversation's answers skip the inbox.
//! - `GET|PUT /api/mail/own`: the person's rules, templates and kept searches ([`rules`]); `PUT` replaces the lists it's
//!   given. `POST /api/mail/rules` `{q, read, star, put, folder, now?}` adds one (`now`: does it to the inbox too),
//!   `POST /api/mail/rules/{id}/run` does it to the inbox, `DELETE /api/mail/rules/{id}`. With `{ask, by, yes, no}` a
//!   model says which email it's about ([`crate::judge`]): doing it to the inbox is then a job, and
//!   `POST /api/mail/rules/try` says what it would say of the newest email, with nothing done.
//! - `GET /api/mail/servers?address=`: the servers of an address's provider ([`servers`]).
//! - `GET /api/mail/inbox/{id}/html?pictures=1`: the message as it was written, made safe, as a page for a frame.
//! - `GET /api/mail/inbox/{id}/files/{n}`: its `n`th attachment. `POST …/files/{n}/keep`: that attachment as a
//!   resource of its own, for a document or a collection.
//! - `GET|POST /api/mail/drafts`, `GET|PUT|DELETE /api/mail/drafts/{id}`, `POST …/files?name=`,
//!   `DELETE …/files/{n}`, `POST …/send` `{at?}`, `POST …/unsend`: writing ([`compose`]).

use std::path::Path;
use std::sync::Arc;

use fusion_config::PyError;
use fusion_reads::api::{Api, Reply, Request};
use fusion_reads::db;
use fusion_reads::py::{dict, s};
use fusion_resources::model::py_of_json;
use pycompat::Py;
use serde_json::{Map, Value, json};

use crate::api::{Done, Failure, body, inbox_id};
use crate::boxes::{self, Asked, Do};
use crate::{compose, hands, html, inbox, parse, rules, servers, settings, watch};

pub const ROUTES: [&str; 23] = [
    "GET /api/mail/own",
    "PUT /api/mail/own",
    "POST /api/mail/rules",
    "POST /api/mail/rules/try",
    "DELETE /api/mail/rules/{id}",
    "POST /api/mail/rules/{id}/run",
    "GET /api/mail/servers",
    "GET /api/mail/contacts",
    "GET /api/mail/box",
    "GET /api/mail/boxes",
    "POST /api/mail/act",
    "GET /api/mail/inbox/{id}/html",
    "GET /api/mail/inbox/{id}/files/{n}",
    "POST /api/mail/inbox/{id}/files/{n}/keep",
    "GET /api/mail/drafts",
    "POST /api/mail/drafts",
    "GET /api/mail/drafts/{id}",
    "PUT /api/mail/drafts/{id}",
    "DELETE /api/mail/drafts/{id}",
    "POST /api/mail/drafts/{id}/files",
    "DELETE /api/mail/drafts/{id}/files/{n}",
    "POST /api/mail/drafts/{id}/send",
    "POST /api/mail/drafts/{id}/unsend",
];

fn went_wrong(e: PyError) -> Failure {
    match e.kind {
        "KeyError" => Failure::missing(e.message),
        "ValueError" => Failure::bad(e.message),
        _ => Failure::server(e.message),
    }
}

/// A rule done to the inbox: `{done, undo}` at once when it's a search, `{job}` when a model reads each email.
fn run_rule(api: &Arc<Api>, home: &Path, r: &crate::settings::Rule) -> Done<Value> {
    if !crate::judge::asks(r) {
        return rules::run(api, home, r.id, &|_, _| true).map_err(went_wrong);
    }
    let (a, h, id) = (api.clone(), home.to_path_buf(), r.id);
    let work: fusion_reads::jobs::Work = Arc::new(move |job| {
        let step = |n: usize, of: usize| {
            job.add(py_of_json(
                &json!({"type": "progress", "done": n, "total": of,
                                       "text": format!("{n} of {of} emails read")}),
            ));
            !job.is_cancelled()
        };
        Ok(py_of_json(&rules::run(&a, &h, id, &step)?))
    });
    let job = fusion_reads::jobs::new_job(api, "mail-rule", "Going through your inbox", work);
    Ok(json!({"job": job.id.as_str()}))
}

fn number(what: &str) -> Done<usize> {
    what.parse::<usize>()
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(|| Failure::bad(format!("{what:?} isn't a file's number")))
}

fn json_reply(v: &Value) -> Reply {
    Reply::ok(py_of_json(v))
}

fn asked(get: &dyn Fn(&str) -> Option<String>) -> Done<Asked> {
    let num = |k: &str, d: i64| get(k).and_then(|v| v.parse::<i64>().ok()).unwrap_or(d);
    let view = get("view").unwrap_or_else(|| "inbox".into());
    if !boxes::VIEWS.contains(&view.as_str()) {
        return Err(Failure::bad(format!(
            "view: one of {}, not {view:?}",
            boxes::VIEWS.join(", ")
        )));
    }
    Ok(Asked {
        view,
        folder: get("folder"),
        account: get("account"),
        q: get("q"),
        tab: get("tab"),
        off: num("off", 0).clamp(-86400, 86400),
        offset: num("offset", 0),
        limit: num("limit", 50),
    })
}

fn act_of(b: &Map<String, Value>) -> Done<Do> {
    let text = |k: &str| b.get(k).and_then(Value::as_str).map(str::to_string);
    Ok(
        match b.get("do").and_then(Value::as_str).unwrap_or_default() {
            "read" => Do::Read(true),
            "unread" => Do::Read(false),
            "star" => Do::Star(true),
            "unstar" => Do::Star(false),
            "archive" => Do::Archive,
            "trash" => Do::Trash,
            "spam" => Do::Spam,
            "inbox" => Do::Inbox,
            "move" => Do::Move {
                to: text("to").ok_or_else(|| Failure::bad("to: the folder it goes to"))?,
                from: text("from"),
            },
            "snooze" => Do::Snooze(Some(b.get("until").and_then(Value::as_f64).ok_or_else(
                || Failure::bad("until: when it comes back, in seconds since 1970"),
            )?)),
            "unsnooze" => Do::Snooze(None),
            "delete" => Do::Delete,
            "mute" => Do::Mute(true),
            "unmute" => Do::Mute(false),
            other => return Err(Failure::bad(format!("do: there's no {other:?}"))),
        },
    )
}

pub(crate) fn answer(api: &Arc<Api>, route: &str, req: &Request) -> Done<Reply> {
    let home = fusion_reads::api::home(api);
    let st = api.store().map_err(went_wrong)?;
    let id = || inbox_id(req.param("id"));
    let v = match route {
        "GET /api/mail/box" => {
            inbox::backfill(&st, 500).map_err(went_wrong)?;
            let a = asked(&|k| req.q_given(k).map(str::to_string))?;
            boxes::list(&st, &a, &boxes::mine(&settings::load(&home))).map_err(went_wrong)?
        }
        "GET /api/mail/contacts" => boxes::contacts(
            &st,
            req.q_given("q").unwrap_or_default(),
            &boxes::mine(&settings::load(&home)),
            8,
        )
        .map_err(went_wrong)?,
        "GET /api/mail/boxes" => {
            boxes::overview(&st, &settings::load(&home).searches).map_err(went_wrong)?
        }
        "POST /api/mail/act" => {
            let b = body(req)?;
            let set = settings::load(&home);
            let (v, told) = if let Some(Value::Array(was)) = b.get("undo") {
                boxes::undo(&st, &set, was).map_err(went_wrong)?
            } else {
                let d = act_of(&b)?;
                let every = b.get("every").and_then(Value::as_bool) == Some(true);
                let ids: Vec<i64> = if every {
                    let a = asked(&|k| match b.get(k) {
                        Some(Value::String(t)) if !t.is_empty() => Some(t.clone()),
                        Some(Value::Number(n)) => Some(n.to_string()),
                        _ => None,
                    })?;
                    boxes::all_of(&st, &a).map_err(went_wrong)?
                } else {
                    b.get("ids")
                        .and_then(Value::as_array)
                        .map(|l| l.iter().filter_map(Value::as_i64).collect())
                        .ok_or_else(|| Failure::bad("ids: the messages' numbers"))?
                };
                let whole = !every && b.get("whole").and_then(Value::as_bool) == Some(true);
                boxes::act(&st, &set, &ids, whole, &d).map_err(went_wrong)?
            };
            for a in &told {
                hands::wake(a);
            }
            hands::changed(api, "");
            v
        }
        "GET /api/mail/inbox/{id}/html" => {
            let raw = file(&st, id()?)?;
            let look = parse::look(&raw);
            let pictures = matches!(req.q("pictures"), Some("1" | "true"));
            let clean = match &look.html {
                Some(h) => html::clean(h, &look.inline, pictures),
                None => {
                    let e = parse::parse(&raw).map_err(|e| Failure::bad(e.to_string()))?;
                    html::Clean {
                        html: html::of_text(&e.body),
                        blocked: 0,
                    }
                }
            };
            return Ok(Reply::Raw {
                status: 200,
                headers: vec![
                    ("Content-Type".into(), "text/html; charset=utf-8".into()),
                    (
                        "Content-Security-Policy".into(),
                        if pictures {
                            html::POLICY_PICTURES
                        } else {
                            html::POLICY
                        }
                        .into(),
                    ),
                    ("X-Content-Type-Options".into(), "nosniff".into()),
                    ("Referrer-Policy".into(), "no-referrer".into()),
                    ("Cache-Control".into(), "private, max-age=3600".into()),
                    ("X-Fusion-Blocked".into(), clean.blocked.to_string()),
                ],
                body: html::page(&clean).into_bytes(),
            });
        }
        "GET /api/mail/inbox/{id}/files/{n}" => {
            let (_, at) = attachment(&st, id()?, number(req.param("n"))?)?;
            // (what a browser shows by itself; anything that could run is only downloaded)
            let shows = matches!(
                at.mime.as_str(),
                "image/png"
                    | "image/jpeg"
                    | "image/gif"
                    | "image/webp"
                    | "image/avif"
                    | "application/pdf"
                    | "text/plain"
            ) || at.mime.starts_with("audio/")
                || at.mime.starts_with("video/");
            let shows = shows && req.q("download").is_none();
            let mime = match at.mime.as_str() {
                "text/plain" => "text/plain; charset=utf-8",
                m if shows => m,
                _ => "application/octet-stream",
            };
            let plain: String = at
                .name
                .chars()
                .map(|c| {
                    if c.is_ascii_graphic() && !matches!(c, '"' | '\\' | '%' | ';') || c == ' ' {
                        c
                    } else {
                        '_'
                    }
                })
                .collect();
            let full: String = at
                .name
                .bytes()
                .map(|b| {
                    if b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_') {
                        (b as char).to_string()
                    } else {
                        format!("%{b:02X}")
                    }
                })
                .collect();
            let how = if shows { "inline" } else { "attachment" };
            return Ok(Reply::Raw {
                status: 200,
                headers: vec![
                    ("Content-Type".into(), mime.into()),
                    (
                        "Content-Disposition".into(),
                        format!("{how}; filename=\"{plain}\"; filename*=UTF-8''{full}"),
                    ),
                    ("X-Content-Type-Options".into(), "nosniff".into()),
                    ("Cache-Control".into(), "private, max-age=3600".into()),
                ],
                body: at.data,
            });
        }
        "POST /api/mail/inbox/{id}/files/{n}/keep" => keep(api, id()?, number(req.param("n"))?)?,
        "GET /api/mail/own" => rules::own(&home, &settings::load(&home)),
        "PUT /api/mail/own" => {
            let v = rules::put(api, &home, &body(req)?).map_err(went_wrong)?;
            hands::changed(api, "");
            v
        }
        "POST /api/mail/rules" => {
            let b = body(req)?;
            let made = rules::add(api, &home, &b).map_err(went_wrong)?;
            let mut v = json!({"rule": rules::shown(&made)});
            if b.get("now").and_then(Value::as_bool) == Some(true) {
                let ran = run_rule(api, &home, &made)?;
                match ran.get("job") {
                    Some(job) => v["job"] = job.clone(),
                    None => v["ran"] = ran,
                }
            }
            v
        }
        "POST /api/mail/rules/try" => rules::tried(api, &body(req)?).map_err(went_wrong)?,
        "DELETE /api/mail/rules/{id}" => {
            let n = number(req.param("id"))? as u64;
            rules::remove(&home, n).map_err(went_wrong)?;
            json!({"deleted": n})
        }
        "POST /api/mail/rules/{id}/run" => {
            let r = rules::get(&home, number(req.param("id"))? as u64).map_err(went_wrong)?;
            run_rule(api, &home, &r)?
        }
        "GET /api/mail/servers" => {
            servers::find(req.q_given("address").unwrap_or_default()).map_err(Failure::bad)?
        }
        "GET /api/mail/drafts" => compose::list(&st).map_err(went_wrong)?,
        "POST /api/mail/drafts" => compose::begin(&st, &home, &body(req)?).map_err(went_wrong)?,
        "GET /api/mail/drafts/{id}" => compose::get(&st, id()?).map_err(went_wrong)?,
        "PUT /api/mail/drafts/{id}" => {
            compose::change(&st, id()?, &body(req)?).map_err(went_wrong)?
        }
        "DELETE /api/mail/drafts/{id}" => {
            let d = id()?;
            compose::discard(&st, &home, d).map_err(went_wrong)?;
            json!({"deleted": d})
        }
        "POST /api/mail/drafts/{id}/files" => {
            let name = req
                .q_given("name")
                .ok_or_else(|| Failure::bad("name: the file's name"))?;
            let mime = req
                .header("content-type")
                .unwrap_or("application/octet-stream");
            compose::add_file(&st, &home, id()?, name, mime, &req.body).map_err(went_wrong)?
        }
        "DELETE /api/mail/drafts/{id}/files/{n}" => {
            compose::drop_file(&st, &home, id()?, number(req.param("n"))?).map_err(went_wrong)?
        }
        "POST /api/mail/drafts/{id}/send" => {
            let at = body(req)?.get("at").and_then(Value::as_f64);
            let v = compose::send_it(&st, &home, id()?, at).map_err(went_wrong)?;
            hands::changed(api, "");
            v
        }
        "POST /api/mail/drafts/{id}/unsend" => compose::unsend(&st, id()?).map_err(went_wrong)?,
        _ => return Err(Failure::missing(format!("no route {route}"))),
    };
    Ok(json_reply(&v))
}

fn file(st: &fusion_catalogue::Store, id: i64) -> Done<Vec<u8>> {
    let r = inbox::row(st, id).map_err(went_wrong)?;
    fusion_crypt::door::read(db::at(&r, "path").to_str())
        .map_err(|_| Failure::missing("The message's file is no longer there."))
}

fn attachment(
    st: &fusion_catalogue::Store,
    id: i64,
    n: usize,
) -> Done<(parse::Email, parse::Attachment)> {
    let mut e = parse::parse(&file(st, id)?).map_err(|e| Failure::bad(e.to_string()))?;
    if n > e.attachments.len() {
        return Err(Failure::missing(format!("this email has no file {n}")));
    }
    let a = e.attachments.remove(n - 1);
    Ok((e, a))
}

/// An attachment as a resource, now: the same one the `email` flow makes of it (`att:<n>` of the email's resource),
/// so nothing is there twice whichever comes first.
fn keep(api: &Arc<Api>, id: i64, n: usize) -> Done<Value> {
    use fusion_resources::model::{self, NewDerivative};
    let st = api.store().map_err(went_wrong)?;
    let (e, a) = attachment(&st, id, n)?;
    let rid = watch::import(api, id).map_err(Failure::server)?;
    let kind = model::kind_of_file(&a.name, Some(&a.mime));
    let cid =
        model::add_part(&st, rid, &format!("att:{n}"), kind, Some(&a.name)).map_err(went_wrong)?;
    let there = db::one(
        &st,
        "SELECT 1 FROM derivatives WHERE resource_id = ? AND kind = 'content' AND file IS NOT NULL",
        &[Py::Int(cid.into())],
    )
    .map_err(went_wrong)?;
    if there.is_none() {
        let home = fusion_reads::api::home(api);
        let digest = fusion_flow::memo::sha256_hex(&a.data);
        let key = fusion_flow::MemoKey(fusion_flow::memo::sha256_hex(
            format!("mail attachment {digest} {}", a.name).as_bytes(),
        ));
        let stored = fusion_resources::DerivedStore::for_home(&home, &api.env)
            .put(&key, &a.name, &a.data)
            .map_err(went_wrong)?;
        let producer = crate::steps::PARSE_PRODUCER;
        let mut d = NewDerivative::new(cid, "content", "", producer);
        d.mime = Some(a.mime.clone());
        d.file = Some(stored.file);
        d.size = i64::try_from(a.data.len()).ok();
        d.digest = Some(digest.clone());
        d.memo = Some(key.0);
        db::exec(
            &st,
            "UPDATE resources SET mime = ?, digest = ?, size = ?, updated = ? WHERE id = ?",
            &[
                Py::Str(a.mime.clone()),
                Py::Str(digest),
                d.size.map_or(Py::None, |x| Py::Int(x.into())),
                Py::Float(fusion_catalogue::clock::time()),
                Py::Int(cid.into()),
            ],
        )
        .map_err(went_wrong)?;
        db::commit(&st).map_err(went_wrong)?;
        model::add_derivative(&st, &d).map_err(went_wrong)?;
        let mut facts = json!({"title": a.name});
        if let Some(m) = &e.message_id {
            facts["attached_to"] = json!({"message_id": m});
        }
        if let Some(d) = e.date {
            facts["dated"] = json!(d as f64);
        }
        model::write_facts(
            &st,
            cid,
            model::Source::Derived,
            producer,
            &model::py_of_json(&facts),
            None,
        )
        .map_err(went_wrong)?;
        api.publish(&dict([
            ("type", s("resource.added")),
            ("resource_id", Py::Int(cid.into())),
        ]));
    }
    Ok(
        json!({"resource_id": cid, "ref": format!("x{cid}"), "email": format!("x{rid}"), "name": a.name,
              "kind": kind.as_str()}),
    )
}
