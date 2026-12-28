//! Try everything (ADR-153): a guided session of Fusion on an invented family's files, in a namespace of its own
//! (ADR-076), so nothing of the user's is touched and one press removes it all.
//!
//! The pack (`rust/tools/make_family.py`) holds three recordings Fusion read when the pack was made, and files it has
//! never seen: email, pictures, documents and a voice message. Those are read by this computer's own Fusion while the
//! user watches, so what the session shows is what Fusion does. Nothing here answers for it.
//!
//! Every date is set from today as the family is made: "a week on Saturday" is always still to come.
//!
//! - `GET /api/try`: whether the family is there and open, what was brought in, and how each step was marked.
//! - `POST /api/try` (`{again?}`): makes the family (afresh with `again`) and opens it; the app restarts on it.
//! - `POST /api/try/live` (`{what}`): `post` (the email, pictures and documents) or `note` (a voice message) arrive.
//! - `GET /api/try/files?what=`: what was brought in, and which of it has been read.
//! - `POST /api/try/mark` (`{step, mark?, note?}`): works, broken, skipped, or nothing.
//! - `POST /api/try/leave` (`{delete?}`): back to the namespace that was open before.
//!
//! The steps themselves are the web app's (`web/src/tryout/steps.tsx`): a new one is an entry there.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use fusion_catchup::when::Day;
use fusion_config::Env;
use fusion_config::namespaces::{self as ns, Registry};
use fusion_reads::api::{Api, Reply, Request};
use pycompat::Py;
use serde_json::{Map, Value, json};

/// The pack: `home/`, `media/`, `post/`, `note/` and `plan.json`, from `rust/tools/make_family.py`.
static PACK: &[u8] = include_bytes!("../../demo/family.tar.gz");

pub const NAME: &str = "The Hartleys";
const COLOR: &str = "#c2571a";
/// Kept in the family's home; its being there is what makes a namespace the family's.
const STATE: &str = "try.json";
/// Where the catalogue's recordings point before the pack is unpacked.
const MARK: &str = "@TRY_MEDIA@";

pub const ROUTES: [&str; 6] = [
    "GET /api/try",
    "GET /api/try/files",
    "POST /api/try",
    "POST /api/try/live",
    "POST /api/try/mark",
    "POST /api/try/leave",
];

fn root(env: &Env) -> PathBuf {
    crate::namespaces::root(env)
}

fn read_state(home: &Path) -> Option<Map<String, Value>> {
    let text = std::fs::read_to_string(home.join(STATE)).ok()?;
    match serde_json::from_str(&text) {
        Ok(Value::Object(m)) => Some(m),
        _ => None,
    }
}

fn write_state(home: &Path, state: &Map<String, Value>) -> Result<(), String> {
    let (to, part) = (home.join(STATE), home.join("try.json.part"));
    std::fs::write(&part, Value::Object(state.clone()).to_string())
        .and_then(|()| std::fs::rename(&part, &to))
        .map_err(|e| format!("{}: {e}", to.display()))
}

/// A family: its namespace's id, its home, and what `try.json` holds.
type Family = (String, PathBuf, Map<String, Value>);

/// The family's namespaces: the one in use, and those to be thrown away.
fn families(env: &Env) -> Result<Vec<Family>, String> {
    let reg = Registry::load(&root(env))?;
    Ok(reg
        .spaces()
        .iter()
        .filter_map(|s| {
            let home = reg.home_of(&s.id);
            Some((s.id.clone(), home.clone(), read_state(&home)?))
        })
        .collect())
}

fn is_gone(state: &Map<String, Value>) -> bool {
    state.get("gone") == Some(&Value::Bool(true))
}

fn existing(env: &Env) -> Result<Option<Family>, String> {
    Ok(families(env)?.into_iter().find(|(_, _, s)| !is_gone(s)))
}

/// Families the user is done with, thrown away once they aren't open any more (as the server starts).
pub fn tidy(env: &Env) {
    let open = crate::namespaces::open_now(env);
    for (id, _, state) in families(env).unwrap_or_default() {
        if is_gone(&state) && id != open {
            let thrown = Registry::load(&root(env)).and_then(|mut r| {
                r.delete(&id, &open)?;
                r.save()
            });
            if let Err(e) = thrown {
                fusion_reads::logs::info(&format!("try everything: {e}"));
            }
        }
    }
}

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const DAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

fn name_of(list: &[&'static str], i: i64) -> &'static str {
    usize::try_from(i)
        .ok()
        .and_then(|i| list.get(i))
        .copied()
        .unwrap_or("")
}

/// The Monday the story hangs on: this week's, or next week's from Friday on, so that what's to come still is.
fn monday(today: Day) -> Day {
    let w = today.weekday();
    Day(today.0 - w + if w >= 4 { 7 } else { 0 })
}

/// A day as a file writes it: `long` Friday 8 January 2027, `date` 8 January 2027, `mail` an email's Date, `short`
/// 08 JAN 2027, `code` 270108.
fn written(day: Day, how: &str) -> String {
    let (y, m, d) = day.ymd();
    let (month, week) = (name_of(&MONTHS, m - 1), name_of(&DAYS, day.weekday()));
    let three = |s: &str| s.chars().take(3).collect::<String>();
    match how {
        "long" => format!("{week} {d} {month} {y}"),
        "mail" => format!("{}, {d:02} {} {y}", three(week), three(month)),
        "short" => format!("{d:02} {} {y}", three(month).to_uppercase()),
        "code" => format!("{:02}{m:02}{d:02}", y.rem_euclid(100)),
        _ => format!("{d} {month} {y}"),
    }
}

/// `{{11|long}}` in a file: the day that many days from the story's Monday, written that way.
fn filled(text: &str, monday: Day) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("{{") {
        out.push_str(before);
        let Some((slot, next)) = after.split_once("}}") else {
            out.push_str("{{");
            rest = after;
            continue;
        };
        let (n, how) = slot.split_once('|').unwrap_or((slot, "date"));
        match n.trim().parse::<i64>() {
            Ok(n) => out.push_str(&written(Day(monday.0 + n), how)),
            Err(_) => {
                out.push_str("{{");
                out.push_str(slot);
                out.push_str("}}");
            }
        }
        rest = next;
    }
    out.push_str(rest);
    out
}

/// The check digit of a passport's strip (ICAO 9303): weights 7, 3, 1.
fn check(s: &str) -> char {
    let sum: u32 = s
        .chars()
        .zip([7, 3, 1].into_iter().cycle())
        .map(|(c, w)| {
            w * match c {
                '0'..='9' => u32::from(c) - u32::from('0'),
                'A'..='Z' => u32::from(c) - u32::from('A') + 10,
                _ => 0,
            }
        })
        .sum();
    char::from_digit(sum % 10, 10).unwrap_or('0')
}

/// The second line of the strip, for a passport that runs out on `expires`.
fn strip(number: &str, country: &str, born: &str, sex: &str, expires: Day) -> String {
    let number = format!("{number:<<9}");
    let e = written(expires, "code");
    let (a, b, c) = (check(&number), check(born), check(&e));
    let rest = "<".repeat(14);
    let d = check(&rest);
    let all = check(&format!("{number}{a}{born}{b}{e}{c}{rest}{d}"));
    format!("{number}{a}{country}{born}{b}{sex}{e}{c}{rest}{d}{all}")
}

/// What the pack's `plan.json` says of a picture with days in it: the characters' own pictures side by side
/// (`letters`, in the order of `order`), and where each text goes.
fn draw(picture: &[u8], letters: &[u8], plan: &Value, monday: Day) -> Result<Vec<u8>, String> {
    let bad = |e: image::ImageError| format!("the family's pictures: {e}");
    let mut page = image::load_from_memory(picture).map_err(bad)?.to_rgb8();
    let sheet = image::load_from_memory(letters).map_err(bad)?.to_luma8();
    let order: Vec<char> = plan["order"].as_str().unwrap_or("").chars().collect();
    let Some(wide) = u32::try_from(order.len())
        .ok()
        .and_then(|n| sheet.width().checked_div(n))
    else {
        return Err("the family's pictures: no letters".into());
    };
    for t in plan["texts"].as_array().into_iter().flatten() {
        let n = |k: &str| t[k].as_i64().unwrap_or(0);
        let text = if t["strip"] == true {
            let s = |k: &str| t[k].as_str().unwrap_or("");
            strip(
                s("number"),
                s("country"),
                s("born"),
                s("sex"),
                Day(monday.0 + n("day")),
            )
        } else {
            filled(t["text"].as_str().unwrap_or(""), monday)
        };
        let scale = t["scale"].as_f64().unwrap_or(1.0);
        let step = t["step"].as_f64().unwrap_or(f64::from(wide));
        for (k, c) in text.chars().enumerate() {
            let Some(at) = order.iter().position(|o| *o == c) else {
                continue;
            };
            let left = u32::try_from(at).unwrap_or(0) * wide;
            let glyph = image::imageops::crop_imm(&sheet, left, 0, wide, sheet.height()).to_image();
            let size = |v: u32| ((f64::from(v) * scale).round() as u32).max(1);
            let glyph = image::imageops::resize(
                &glyph,
                size(wide),
                size(sheet.height()),
                image::imageops::FilterType::CatmullRom,
            );
            let x0 = n("x") + (k as f64 * step).round() as i64;
            for (gx, gy, ink) in glyph.enumerate_pixels() {
                let (Ok(x), Ok(y)) = (
                    u32::try_from(x0 + i64::from(gx)),
                    u32::try_from(n("y") + i64::from(gy)),
                ) else {
                    continue;
                };
                if let Some(p) = page.get_pixel_mut_checked(x, y) {
                    let dark = u16::from(255 - ink.0[0]);
                    for v in &mut p.0 {
                        let kept = u16::from(*v) * (255 - dark) / 255;
                        *v = u8::try_from(kept + 24 * dark / 255).unwrap_or(255);
                    }
                }
            }
        }
    }
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(page)
        .write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(
            &mut out, 88,
        ))
        .map_err(bad)?;
    Ok(out.into_inner())
}

fn entries() -> Result<Vec<(String, Vec<u8>)>, String> {
    let bad = |e: std::io::Error| format!("the family's files: {e}");
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(PACK));
    let mut out = Vec::new();
    for entry in tar.entries().map_err(bad)? {
        let mut entry = entry.map_err(bad)?;
        let path = entry
            .path()
            .map_err(bad)?
            .to_string_lossy()
            .replace('\\', "/");
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).map_err(bad)?;
        // (flat folders, as the script makes them)
        if path.matches('/').count() <= 1 && !path.contains("..") && !path.ends_with('/') {
            out.push((path, bytes));
        }
    }
    Ok(out)
}

/// The family's files into `home`: the catalogue and recordings in place, what arrives later in `home/try`.
fn unpack(home: &Path) -> Result<(), String> {
    let files = entries()?;
    let get = |name: &str| files.iter().find(|(n, _)| n == name).map(|(_, b)| b);
    let plan: Value = get("plan.json")
        .and_then(|b| serde_json::from_slice(b).ok())
        .ok_or("the family's files have no plan")?;
    let media = home.join("recordings");
    let put = |to: PathBuf, bytes: &[u8]| -> Result<(), String> {
        if let Some(d) = to.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        std::fs::write(&to, bytes).map_err(|e| format!("{}: {e}", to.display()))
    };
    for (name, bytes) in &files {
        match name.split_once('/') {
            Some(("home", "config.yml")) => {
                // the namespace's own settings (the install's addresses) stay; the family's come after them
                let to = home.join("config.yml");
                let mut had = std::fs::read_to_string(&to).unwrap_or_default();
                if !had.is_empty() && !had.ends_with('\n') {
                    had.push('\n');
                }
                had.push_str(&String::from_utf8_lossy(bytes));
                put(to, had.as_bytes())?;
            }
            Some(("home", f)) => put(home.join(f), bytes)?,
            Some(("media", f)) => put(media.join(f), bytes)?,
            _ => {}
        }
    }
    let db = home.join("pytts.db");
    let bad = |e: fusion_config::PyError| format!("the family's catalogue: {}", e.message);
    let conn =
        fusion_catalogue::sql::Conn::open(&db.to_string_lossy(), 30.0, false).map_err(bad)?;
    let today = conn
        .first("SELECT date('now', 'localtime') AS d", &[])
        .map_err(bad)?
        .and_then(|r| Day::parse(&r.get("d").to_str()))
        .ok_or("this computer's date can't be read")?;
    let monday = monday(today);
    let to = media.to_string_lossy().to_string();
    let text = |s: &str| Py::Str(s.into());
    for sql in [
        "UPDATE media SET path = replace(path, ?1, ?2) WHERE path LIKE '@TRY_MEDIA@%'",
        "UPDATE media SET dir = ?2 WHERE dir = ?1",
    ] {
        conn.execute(sql, &[text(MARK), text(&to)]).map_err(bad)?;
    }
    let when = |v: &Value| -> Option<(String, f64)> {
        let day = Day(monday.0 + v["day"].as_i64()?).text();
        let at = format!("{day} {}", v["time"].as_str().unwrap_or("12:00"));
        let secs = conn
            .first(
                "SELECT CAST(strftime('%s', ?, 'utc') AS REAL) AS t",
                &[text(&at)],
            )
            .ok()??
            .get("t")
            .to_str()
            .parse()
            .ok()?;
        Some((day, secs))
    };
    let stamp = |path: &Path, secs: f64| {
        if let Ok(f) = std::fs::File::options().write(true).open(path)
            && let Ok(since) = Duration::try_from_secs_f64(secs)
        {
            let _ = f.set_times(std::fs::FileTimes::new().set_modified(UNIX_EPOCH + since));
        }
    };
    for (name, v) in plan["recordings"].as_object().into_iter().flatten() {
        let Some((_, secs)) = when(v) else { continue };
        let path = media.join(name);
        for sql in [
            "UPDATE media SET dated = ?1, mtime_ns = CAST(?1 AS INTEGER) * 1000000000 WHERE path = ?2",
            "UPDATE resources SET dated = ?1 WHERE id IN (SELECT r.id FROM resources r JOIN media m ON m.id = r.media_id WHERE m.path = ?2)",
        ] {
            conn.execute(sql, &[Py::Float(secs), text(&path.to_string_lossy())])
                .map_err(bad)?;
        }
        stamp(&path, secs);
    }
    conn.commit().map_err(bad)?;
    for (name, v) in plan["files"].as_object().into_iter().flatten() {
        let Some(bytes) = get(name) else { continue };
        let out = if let Some(letters) = v["letters"].as_str().and_then(get) {
            draw(bytes, letters, v, monday)?
        } else if v["filled"] == true {
            filled(&String::from_utf8_lossy(bytes), monday).into_bytes()
        } else {
            bytes.clone()
        };
        let path = home.join("try").join(name);
        put(path.clone(), &out)?;
        if let Some((_, secs)) = when(v) {
            stamp(&path, secs);
        }
    }
    Ok(())
}

/// Makes the family (afresh with `again`) and, with `open`, has the next start open it.
pub fn load(env: &Env, again: bool, open: bool) -> Result<Value, String> {
    let now = crate::namespaces::open_now(env);
    let mut back = now.clone();
    if let Some((id, home, mut state)) = existing(env)? {
        if id == now {
            back = state
                .get("back")
                .and_then(Value::as_str)
                .unwrap_or(ns::DEFAULT)
                .to_string();
        }
        if !again {
            state.insert("back".into(), json!(back));
            write_state(&home, &state)?;
            if open {
                crate::namespaces::choose(env, &id)?;
            }
            return Ok(
                json!({"id": id, "name": NAME, "made": false, "restarting": open && id != now}),
            );
        }
        // the old one goes once it isn't open: tidy()
        state.insert("gone".into(), json!(true));
        write_state(&home, &state)?;
        let mut reg = Registry::load(&root(env))?;
        reg.rename(&id, &format!("{NAME}, before {}", now_secs()))?;
        reg.save()?;
    }
    let made = crate::namespaces::create(env, NAME, COLOR, false)?;
    let id = made["space"]["id"].as_str().unwrap_or_default().to_string();
    let home = ns::home_in(&root(env), &id);
    if let Err(e) = unpack(&home) {
        // half a family is worse than none
        let mut reg = Registry::load(&root(env))?;
        reg.delete(&id, &now)?;
        reg.save()?;
        return Err(e);
    }
    let mut state = Map::new();
    state.insert("back".into(), json!(back));
    state.insert("started".into(), json!(now_secs()));
    write_state(&home, &state)?;
    if open {
        crate::namespaces::choose(env, &id)?;
    }
    Ok(json!({"id": id, "name": NAME, "made": true, "restarting": open}))
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn show(env: &Env) -> Result<Value, String> {
    let open = crate::namespaces::open_now(env);
    Ok(match existing(env)? {
        Some((id, _, s)) => json!({
            "exists": true, "id": id, "name": NAME, "open": open == id, "started": s.get("started"),
            "brought": s.get("brought").cloned().unwrap_or_else(|| json!({})),
            "marks": s.get("marks").cloned().unwrap_or_else(|| json!({})),
        }),
        None => {
            json!({"exists": false, "id": Value::Null, "name": NAME, "open": false, "started": Value::Null, "brought": {}, "marks": {}})
        }
    })
}

/// The family's home, when it's the one that's open: nothing here ever writes into another.
fn here(env: &Env) -> Result<(PathBuf, Map<String, Value>), String> {
    let open = crate::namespaces::open_now(env);
    existing(env)?
        .filter(|(id, _, _)| *id == open)
        .map(|(_, home, state)| (home, state))
        .ok_or_else(|| "The family isn’t open. Start the session first.".to_string())
}

fn live(api: &Arc<Api>, what: &str) -> Result<Value, String> {
    let (home, mut state) = here(&api.env)?;
    if !matches!(what, "post" | "note") {
        return Err("what: post or note".into());
    }
    let from = home.join("try").join(what);
    let mut files: Vec<PathBuf> = std::fs::read_dir(&from)
        .map_err(|e| format!("{}: {e}", from.display()))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect();
    files.sort();
    let names = crate::added::bring(api, &files)?;
    let brought = state
        .entry("brought")
        .or_insert_with(|| json!({}))
        .as_object_mut();
    if let Some(b) = brought {
        b.insert(what.into(), json!({"at": now_secs(), "files": names}));
    }
    write_state(&home, &state)?;
    Ok(json!({"files": names}))
}

/// The files that were brought in, and how far reading each of them is.
fn files(api: &Arc<Api>, what: &str) -> Result<Value, String> {
    let (home, state) = here(&api.env)?;
    let folder = home.join(crate::added::FOLDER);
    let bad = |e: fusion_config::PyError| format!("the catalogue: {}", e.message);
    let db = home.join("pytts.db");
    let conn =
        fusion_catalogue::sql::Conn::open(&db.to_string_lossy(), 30.0, false).map_err(bad)?;
    let mut out = Vec::new();
    for name in state
        .get("brought")
        .and_then(|b| b[what]["files"].as_array())
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        let row = conn
            .first(
                "SELECT media_id, resource_id, state, CASE WHEN media_id IS NOT NULL \
                 THEN EXISTS (SELECT 1 FROM results x WHERE x.media_id = a.media_id) \
                 ELSE EXISTS (SELECT 1 FROM resource_text t WHERE t.resource_id = a.resource_id) END AS done \
                 FROM resources_all a WHERE path = ? ORDER BY resource_id IS NULL LIMIT 1",
                &[Py::Str(folder.join(name).to_string_lossy().to_string())],
            )
            .map_err(bad)?;
        let text = |k: &str| {
            row.as_ref()
                .map(|r| r.get(k))
                .filter(|v| !matches!(v, Py::None))
                .map_or(String::new(), |v| v.to_str())
        };
        let (media, resource) = (text("media_id"), text("resource_id"));
        let to = if !media.is_empty() {
            format!("/file/{media}")
        } else if !resource.is_empty() {
            format!("/resource/x{resource}")
        } else {
            String::new()
        };
        let known = text("state");
        out.push(json!({
            "name": name, "ref": to, "read": text("done") == "1",
            "failed": !matches!(known.as_str(), "" | "ok"),
        }));
    }
    Ok(json!({"files": out}))
}

fn mark(env: &Env, b: &Value) -> Result<Value, String> {
    let (home, mut state) = here(env)?;
    let step = b["step"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 60)
        .ok_or("step: which one")?;
    let how = b["mark"].as_str().unwrap_or("");
    if !matches!(how, "" | "works" | "broken" | "skipped") {
        return Err("mark: works, broken, skipped, or nothing".into());
    }
    let note: String = b["note"]
        .as_str()
        .unwrap_or("")
        .trim()
        .chars()
        .take(2000)
        .collect();
    if let Some(m) = state
        .entry("marks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
    {
        if how.is_empty() && note.is_empty() {
            m.remove(step);
        } else {
            m.insert(
                step.into(),
                json!({"mark": how, "note": note, "at": now_secs()}),
            );
        }
    }
    write_state(&home, &state)?;
    Ok(json!({"marks": state.get("marks")}))
}

/// Back to the namespace that was open before; with `delete`, the family goes to the trash as the next one opens.
fn leave(env: &Env, delete: bool) -> Result<Value, String> {
    let (home, mut state) = here(env)?;
    let back = state
        .get("back")
        .and_then(Value::as_str)
        .unwrap_or(ns::DEFAULT)
        .to_string();
    // (it may have been deleted since)
    let id = crate::namespaces::choose(env, &back)
        .or_else(|_| crate::namespaces::choose(env, ns::DEFAULT))?;
    if delete {
        state.insert("gone".into(), json!(true));
        write_state(&home, &state)?;
    }
    Ok(json!({"id": id, "restarting": true}))
}

/// `/api/try…` (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<fusion_config::Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    let env = &api.env;
    let b: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
    let restart = |v: &Value| {
        if v["restarting"] == true {
            crate::namespaces::restart_soon();
        }
    };
    let out = match route {
        "GET /api/try" => show(env),
        "GET /api/try/files" => files(api, req.q("what").unwrap_or("")),
        "POST /api/try" => load(env, b["again"] == true, true).inspect(restart),
        "POST /api/try/live" => live(api, b["what"].as_str().unwrap_or("")),
        "POST /api/try/mark" => mark(env, &b),
        _ => leave(env, b["delete"] == true).inspect(restart),
    };
    Some(Ok(match out {
        Ok(v) => Reply::Json {
            status: 200,
            body: fusion_resources::model::py_of_json(&v),
        },
        Err(e) => fusion_reads::api::fail(&e, 400),
    }))
}

const USAGE: &str = "fusion try: a guided session of what Fusion does, on an invented family's files
  fusion try           make the family (The Hartleys) in a namespace of its own and open it; then open /try
  fusion try again     the same, from the beginning
  fusion ns list       every namespace; fusion ns use <name> goes back to yours";

/// `fusion try …`.
pub fn command(words: &[String]) -> std::process::ExitCode {
    let env = Env::process();
    let again = match words.first().map(String::as_str) {
        None => false,
        Some("again") => true,
        Some(w) => {
            println!("{USAGE}");
            return std::process::ExitCode::from(
                u8::from(!matches!(w, "help" | "-h" | "--help")) * 2,
            );
        }
    };
    let done = load(&env, again, false)
        .and_then(|v| crate::namespaces::use_one(&env, v["id"].as_str().unwrap_or_default()));
    match done {
        Ok(said) => {
            println!("{NAME} are ready. {said} Then open the page Try everything (/try).");
            std::process::ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("fusion try: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_to_come_still_is_on_any_day() {
        // 4 January 2027 is a Monday
        let Some(first) = Day::of(2027, 1, 4) else {
            unreachable!("a real day")
        };
        for n in 0..7 {
            let today = Day(first.0 + n);
            let m = monday(today);
            assert_eq!(m.weekday(), 0);
            // the party is on day 5, the trip on day 11; the last recording on day -6
            assert!((-3..=3).contains(&(today.0 - m.0)), "{n}");
        }
    }

    #[test]
    fn days_are_written_into_the_files() {
        let Some(m) = Day::of(2027, 1, 4) else {
            unreachable!("a real day")
        };
        assert_eq!(
            filled(
                "{{11|long}}, {{ 0 }}, {{-9|mail}}, {{70|short}}, {{x}} {{",
                m
            ),
            "Friday 15 January 2027, 4 January 2027, Sat, 26 Dec 2026, 15 MAR 2027, {{x}} {{"
        );
    }

    #[test]
    fn the_strip_of_a_passport_checks() {
        // ICAO 9303's own specimen, without its optional number
        let Some(d) = Day::of(2012, 4, 15) else {
            unreachable!("a real day")
        };
        assert!(
            strip("L898902C3", "UTO", "740812", "F", d).starts_with("L898902C36UTO7408122F1204159")
        );
        assert_eq!(strip("L898902C3", "UTO", "740812", "F", d).len(), 44);
    }

    #[test]
    fn the_family_unpacks_with_its_dates_around_today() {
        let home = std::env::temp_dir().join(format!("fusion-try-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        assert!(std::fs::create_dir_all(&home).is_ok());
        assert_eq!(unpack(&home), Ok(()));
        assert!(crate::namespaces::count(&home) >= 3);
        let mail = std::fs::read_dir(home.join("try/post"))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| std::fs::read_to_string(e.path()).ok())
            .collect::<String>();
        assert!(!mail.contains("{{") && mail.contains("Lisbon"));
        let conn =
            fusion_catalogue::sql::Conn::open(&home.join("pytts.db").to_string_lossy(), 5.0, false);
        let old = conn.ok().and_then(|c| {
            c.first(
                "SELECT COUNT(*) AS n FROM media WHERE path LIKE '@TRY%' OR ABS(dated - strftime('%s', 'now')) > 86400 * 17",
                &[],
            )
            .ok()
            .flatten()
        });
        assert_eq!(old.map(|r| r.get("n").to_str()), Some("0".to_string()));
        let _ = std::fs::remove_dir_all(&home);
    }
}
