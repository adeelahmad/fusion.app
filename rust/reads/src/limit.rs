//! pytts/limit.py: how many files this node works on at once. The configured numbers (workers,
//! cpu_workers, translate_workers), a schedule if one is set (the first row that matches the time
//! now replaces them while it lasts), and a limit set from the app, which caps whatever the others
//! say; never more than the node's CPU count. Kept in workers.json beside the catalogue.

use std::path::PathBuf;

use fusion_config::{Env, PyError, Result, Settings};
use pycompat::datetime::{Moment, fromtimestamp, ymd_to_ord};
use pycompat::{Dict, Py};

use crate::db::at;
use crate::py::{dict, int, s};

pub const DAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

fn day_name(d: &str) -> &'static str {
    match d {
        "mon" => "Monday",
        "tue" => "Tuesday",
        "wed" => "Wednesday",
        "thu" => "Thursday",
        "fri" => "Friday",
        "sat" => "Saturday",
        _ => "Sunday",
    }
}

fn shorthand(k: &str) -> Option<&'static [&'static str]> {
    match k {
        "weekdays" => Some(&DAYS[..5]),
        "weekend" | "weekends" => Some(&DAYS[5..]),
        "every day" | "daily" | "all" => Some(&DAYS[..]),
        _ => None,
    }
}

fn value_error(m: impl Into<String>) -> PyError {
    PyError::new("ValueError", m)
}

fn py_int(v: &Py) -> std::result::Result<i64, String> {
    crate::py::py_int(v)
}

/// workers.json: beside the catalogue (or in the home).
pub fn path_for(cfg: &Settings, env: &Env) -> PathBuf {
    let db = cfg.get("db");
    let base = if db.truthy() {
        let p = fusion_config::path::expanduser(&db.to_str(), env);
        fusion_config::path::PurePath::new(&p).parent().to_string()
    } else {
        fusion_config::brand::home(env).to_string()
    };
    PathBuf::from(base).join("workers.json")
}

/// This node's CPU count: the most workers it ever runs at once.
pub fn cpus() -> i64 {
    fusion_config::settings::cpu_count()
        .and_then(|n| i64::try_from(n).ok())
        .unwrap_or(1)
        .max(1)
}

pub fn load(cfg: &Settings, env: &Env) -> Dict {
    if let Ok(text) = std::fs::read_to_string(path_for(cfg, env))
        && let Ok(Py::Dict(d)) = pycompat::json_loads(&text)
    {
        return d;
    }
    let mut d = Dict::new();
    d.insert(s("limit"), Py::None);
    d
}

fn write(cfg: &Settings, env: &Env, d: Dict) -> Result<Dict> {
    let p = path_for(cfg, env);
    let shown = p.to_string_lossy().to_string();
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent).map_err(|e| fusion_config::path::os_error(&e, &shown))?;
    }
    let tmp = p.with_extension("tmp");
    let text = pycompat::json_dumps_opts(
        &Py::Dict(d.clone()),
        &pycompat::JsonOpts {
            indent: Some(1),
            ..pycompat::JsonOpts::default()
        },
    )
    .map_err(|e| PyError::parse(&e, "TypeError"))?;
    std::fs::write(&tmp, text).map_err(|e| fusion_config::path::os_error(&e, &shown))?;
    std::fs::rename(&tmp, &p).map_err(|e| fusion_config::path::os_error(&e, &shown))?;
    Ok(d)
}

/// The limit set from the app, when there is one.
pub fn limit(cfg: &Settings, env: &Env) -> Option<i64> {
    let v = load(cfg, env).get_str("limit").cloned().unwrap_or(Py::None);
    if v == Py::None || v == s("") || v == int(0) {
        return None;
    }
    py_int(&v).ok().map(|n| n.max(1))
}

/// The limit set from the app (None: as configured, or as the schedule says). The schedule stays.
pub fn save(cfg: &Settings, env: &Env, value: Option<i64>, by: &str) -> Result<Dict> {
    let mut d = load(cfg, env);
    d.insert(
        s("limit"),
        match value {
            Some(v) if v != 0 => int(v.max(1)),
            _ => Py::None,
        },
    );
    d.insert(s("since"), Py::Float(fusion_catalogue::clock::time()));
    d.insert(s("by"), s(by));
    write(cfg, env, d)
}

// --------------------------------------------------------------------------- the schedule

fn minutes(v: &Py, what: &str) -> Result<i64> {
    let text = pycompat::strip(&if v.truthy() {
        v.to_str()
    } else {
        String::new()
    })
    .to_string();
    let mut parts: Vec<&str> = text.split(':').collect();
    parts.push("0");
    let parse = |t: &str| {
        pycompat::int_from_str(t)
            .ok()
            .and_then(|n| i64::try_from(n).ok())
    };
    let (Some(h), Some(m)) = (parse(parts[0]), parse(parts[1])) else {
        return Err(value_error(format!(
            "{what}: a time like 07:30 (24-hour clock), not {}",
            pycompat::str_repr(&text)
        )));
    };
    if !((0..=24).contains(&h) && (0..60).contains(&m)) || (h == 24 && m != 0) {
        return Err(value_error(format!(
            "{what}: a time from 00:00 to 24:00, not {}",
            pycompat::str_repr(&text)
        )));
    }
    Ok(h * 60 + m)
}

fn days(v: &Py) -> Result<Vec<String>> {
    if *v == Py::None || *v == s("") || matches!(v, Py::List(x) if x.is_empty()) {
        return Ok(DAYS.iter().map(|d| d.to_string()).collect());
    }
    let items: Vec<Py> = match v {
        Py::Str(_) => vec![v.clone()],
        Py::List(x) | Py::Tuple(x) => x.clone(),
        Py::Dict(d) => d.iter().map(|(k, _)| k.clone()).collect(),
        other => {
            return Err(PyError::new(
                "TypeError",
                format!("'{}' object is not iterable", other.type_name()),
            ));
        }
    };
    let mut out: Vec<String> = Vec::new();
    for item in &items {
        let k = pycompat::lower(pycompat::strip(&item.to_str()));
        if let Some(all) = shorthand(&k) {
            out.extend(all.iter().map(|d| d.to_string()));
            continue;
        }
        let k: String = k.chars().take(3).collect();
        if !DAYS.contains(&k.as_str()) {
            return Err(value_error(format!(
                "days: mon, tue, wed, thu, fri, sat, sun (or weekdays, weekend), not {}",
                item.repr()
            )));
        }
        out.push(k);
    }
    Ok(DAYS
        .iter()
        .filter(|d| out.iter().any(|o| o == *d))
        .map(|d| d.to_string())
        .collect())
}

/// Schedule rows as given, checked: `[{days, from, to, workers, cpu_workers?, label?}]`.
pub fn clean_schedule(rows: &Py) -> Result<Vec<Dict>> {
    if *rows == Py::None || *rows == s("") {
        return Ok(Vec::new());
    }
    let Py::List(rows) = rows else {
        return Err(value_error(
            "schedule: a list of rows like {days: [sat, sun], from: '00:00', to: '24:00', workers: 10}",
        ));
    };
    let mut out = Vec::new();
    for (i, r) in rows.iter().enumerate() {
        let i = i + 1;
        let Py::Dict(r) = r else {
            return Err(value_error(format!(
                "schedule row {i}: days, from, to and workers"
            )));
        };
        let or = |k: &str, d: &str| r.get_str(k).cloned().unwrap_or_else(|| s(d));
        let start = minutes(&or("from", "00:00"), &format!("row {i}: from"))?;
        let end = minutes(&or("to", "24:00"), &format!("row {i}: to"))?;
        let workers = py_int(at(r, "workers")).map_err(|_| {
            value_error(format!(
                "row {i}: workers is a number (files on the GPU at once)"
            ))
        })?;
        if workers < 1 {
            return Err(value_error(format!(
                "row {i}: at least 1 worker (pause Fusion to stop work for a while)"
            )));
        }
        let ds = days(at(r, "days"))?;
        let mut row = Dict::new();
        row.insert(s("days"), Py::List(ds.iter().map(s).collect()));
        row.insert(s("from"), s(format!("{:02}:{:02}", start / 60, start % 60)));
        row.insert(s("to"), s(format!("{:02}:{:02}", end / 60, end % 60)));
        row.insert(s("workers"), int(workers));
        let cpu = at(r, "cpu_workers");
        if *cpu != Py::None && *cpu != s("") {
            let n = py_int(cpu)
                .map_err(|_| value_error(format!("row {i}: cpu_workers is a number")))?;
            row.insert(s("cpu_workers"), int(n.max(0)));
        }
        if at(r, "label").truthy() {
            row.insert(
                s("label"),
                s(at(r, "label").to_str().chars().take(60).collect::<String>()),
            );
        }
        if ds.is_empty() {
            return Err(value_error(format!("row {i}: pick at least one day")));
        }
        out.push(row);
    }
    Ok(out)
}

pub fn schedule(cfg: &Settings, env: &Env) -> Vec<Dict> {
    let d = load(cfg, env);
    let rows = match d.get_str("schedule") {
        Some(v) if v.truthy() => v.clone(),
        _ => Py::List(Vec::new()),
    };
    // (a hand-edited file that doesn't parse: as configured, and the app says so when it's opened)
    clean_schedule(&rows).unwrap_or_default()
}

pub fn save_schedule(cfg: &Settings, env: &Env, rows: &Py, by: &str) -> Result<Dict> {
    let mut d = load(cfg, env);
    let clean = clean_schedule(rows)?;
    d.insert(
        s("schedule"),
        Py::List(clean.into_iter().map(Py::Dict).collect()),
    );
    d.insert(s("schedule_by"), s(by));
    d.insert(
        s("schedule_since"),
        Py::Float(fusion_catalogue::clock::time()),
    );
    write(cfg, env, d)
}

fn weekday(now: &Moment) -> usize {
    ((ymd_to_ord(now.year, now.month, now.day) + 6).rem_euclid(7)) as usize
}

fn row_days(row: &Dict) -> Vec<String> {
    match at(row, "days") {
        Py::List(x) => x.iter().map(Py::to_str).collect(),
        _ => Vec::new(),
    }
}

/// Whether a row covers this moment; a row past midnight covers the early hours of the next day.
pub fn matches(row: &Dict, now: &Moment) -> Result<bool> {
    let start = minutes(at(row, "from"), "from")?;
    let end = minutes(at(row, "to"), "to")?;
    let m = now.hour * 60 + now.minute;
    let wd = weekday(now);
    let (today, yesterday) = (DAYS[wd], DAYS[(wd + 6) % 7]);
    let ds = row_days(row);
    let has = |d: &str| ds.iter().any(|x| x == d);
    Ok(if start < end {
        has(today) && start <= m && m < end
    } else if start == end {
        has(today) // all day
    } else {
        (has(today) && m >= start) || (has(yesterday) && m < end)
    })
}

fn now_local() -> Moment {
    fromtimestamp(fusion_catalogue::clock::time()).unwrap_or(Moment {
        year: 1970,
        month: 1,
        day: 1,
        hour: 0,
        minute: 0,
        second: 0,
        micro: 0,
        offset_us: None,
    })
}

/// The index of the schedule row in force now (the first that matches).
pub fn active(cfg: &Settings, env: &Env, now: Option<&Moment>) -> Result<Option<usize>> {
    let now = now.copied().unwrap_or_else(now_local);
    for (i, row) in schedule(cfg, env).iter().enumerate() {
        if matches(row, &now)? {
            return Ok(Some(i));
        }
    }
    Ok(None)
}

pub fn describe(row: &Dict) -> String {
    let ds = row_days(row);
    let all: Vec<String> = DAYS.iter().map(|d| d.to_string()).collect();
    let when = if ds == all {
        "every day".to_string()
    } else if ds == all[..5] {
        "weekdays".to_string()
    } else if ds == all[5..] {
        "weekends".to_string()
    } else {
        ds.iter()
            .map(|d| &day_name(d)[..3])
            .collect::<Vec<_>>()
            .join(", ")
    };
    let (from, to) = (at(row, "from").to_str(), at(row, "to").to_str());
    let hours = if from == "00:00" && (to == "24:00" || to == "00:00") {
        "all day".to_string()
    } else {
        format!("{from}-{to}")
    };
    let label = at(row, "label");
    format!(
        "{} {hours}",
        if label.truthy() { label.to_str() } else { when }
    )
}

fn setting(cfg: &Settings, name: &str) -> Result<i64> {
    py_int(cfg.get(name)).map_err(|e| PyError::parse(&e, "ValueError"))
}

/// What the settings and the schedule ask for now, capped at the CPU count.
pub fn planned(cfg: &Settings, env: &Env, now: Option<&Moment>) -> Result<Dict> {
    let rows = schedule(cfg, env);
    let i = active(cfg, env, now)?;
    let (mut w, mut c, t) = (
        setting(cfg, "workers")?,
        setting(cfg, "cpu_workers")?,
        setting(cfg, "translate_workers")?,
    );
    let mut why = "settings".to_string();
    if let Some(i) = i {
        w = py_int(at(&rows[i], "workers")).map_err(|e| PyError::parse(&e, "ValueError"))?;
        if let Some(v) = rows[i].get_str("cpu_workers") {
            c = py_int(v).map_err(|e| PyError::parse(&e, "ValueError"))?;
        }
        why = format!("schedule: {}", describe(&rows[i]));
    }
    Ok(capped(w, c, t, &why, i))
}

fn capped(w0: i64, c0: i64, t0: i64, why: &str, row: Option<usize>) -> Dict {
    let n = cpus();
    let (w, c, t) = (w0.max(1), c0.max(0), t0.max(0));
    let asked = w + c;
    let (w, c, t) = (w.min(n), c.min(n), t.min(n));
    let lanes = (w + c).min(n);
    let Py::Dict(d) = dict([
        ("workers", int(w)),
        ("cpu_workers", int(c)),
        ("translate_workers", int(t)),
        ("lanes", int(lanes)),
        ("why", s(why)),
        ("row", row.map_or(Py::None, |r| int(r as i64))),
        ("cpus", int(n)),
        ("capped", Py::Bool(asked > lanes || w0 > n || c0 > n)),
    ]) else {
        return Dict::new();
    };
    d
}

/// The most a run may need, for sizing it at its start: the settings and every schedule row, each
/// capped at the CPU count.
pub fn capacity(cfg: &Settings, env: &Env) -> Result<Dict> {
    let (w, c, t) = (
        setting(cfg, "workers")?,
        setting(cfg, "cpu_workers")?,
        setting(cfg, "translate_workers")?,
    );
    let mut options = vec![planned(cfg, env, None)?, capped(w, c, t, "settings", None)];
    for row in schedule(cfg, env) {
        let rw = py_int(at(&row, "workers")).unwrap_or(1);
        let rc = row
            .get_str("cpu_workers")
            .map_or(Ok(c), py_int)
            .unwrap_or(c);
        options.push(capped(rw, rc, t, "schedule", None));
    }
    let mut out = Dict::new();
    for k in ["workers", "cpu_workers", "translate_workers", "lanes"] {
        let most = options
            .iter()
            .filter_map(|o| crate::db::i(at(o, k)))
            .max()
            .unwrap_or(0);
        out.insert(s(k), int(most));
    }
    Ok(out)
}

/// What a run uses now: the settings or the schedule row in force, capped at the CPU count, then
/// every number down to the app's limit when one is set.
pub fn effective(
    cfg: &Settings,
    env: &Env,
    lim: Option<i64>,
    now: Option<&Moment>,
) -> Result<Dict> {
    let lim = lim.or_else(|| limit(cfg, env));
    let mut p = planned(cfg, env, now)?;
    let Some(lim) = lim.filter(|l| *l != 0) else {
        return Ok(p);
    };
    let get = |p: &Dict, k: &str| crate::db::i(at(p, k)).unwrap_or(0);
    let t = get(&p, "translate_workers");
    let changes = [
        ("workers", int(get(&p, "workers").min(lim))),
        ("cpu_workers", int(get(&p, "cpu_workers").min(lim))),
        (
            "translate_workers",
            int(if t != 0 { t.min(lim) } else { 0 }),
        ),
        ("lanes", int(get(&p, "lanes").min(lim))),
        ("why", s(format!("limited to {lim} from the app"))),
    ];
    for (k, v) in changes {
        p.insert(s(k), v);
    }
    Ok(p)
}

/// Set for a transcription run Fusion started by itself: the file that says how far it slows down ([`ease_file`]).
pub const EASE_ENV: &str = "FUSION_EASE";
/// The process id of the app that started a run: a run whose app is gone (it crashed, or was stopped at once) stops
/// too, or the app started next would transcribe the same recordings beside it.
pub const APP_ENV: &str = "FUSION_RUN_OF";

static EASE_FILE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Where this computer says how far background work slows down (ADR-185): `half` or `one`; no file, not at all.
pub fn set_ease_file(p: PathBuf) {
    let _ = EASE_FILE.set(p);
}

pub fn ease_file() -> Option<&'static PathBuf> {
    EASE_FILE.get()
}

/// What a run uses ([`effective`]) while the computer is busy with something else: half of it, or one at a time.
pub fn eased(mut p: Dict, env: &Env) -> Dict {
    let how = env.get(EASE_ENV).filter(|f| !f.is_empty());
    let how = how.and_then(|f| std::fs::read_to_string(f).ok());
    let less = |n: i64| match how.as_deref().map(str::trim) {
        Some("half") => (n + 1) / 2,
        Some("one") => n.min(1),
        _ => n,
    };
    let mut changed = false;
    for k in ["workers", "cpu_workers", "translate_workers", "lanes"] {
        let n = crate::db::i(at(&p, k)).unwrap_or(0);
        if less(n) != n {
            p.insert(s(k), int(less(n)));
            changed = true;
        }
    }
    if changed {
        p.insert(s("why"), s("this computer is busy with something else"));
    }
    p
}

/// Everything the app shows about this node's workers.
pub fn view(cfg: &Settings, env: &Env) -> Result<Dict> {
    let d = load(cfg, env);
    let lim = limit(cfg, env);
    let rows = match d.get_str("schedule") {
        Some(v) if v.truthy() => v.clone(),
        _ => Py::List(Vec::new()),
    };
    let problem = match clean_schedule(&rows) {
        Err(e) if e.kind == "ValueError" => format!(
            "workers.json's schedule doesn't read ({}): as configured until it's saved again",
            e.message
        ),
        Err(e) => return Err(e),
        Ok(_) => String::new(),
    };
    let eff = effective(cfg, env, lim, None)?;
    let given = |k: &str| {
        if lim.is_some() {
            d.get_str(k).cloned().unwrap_or(Py::None)
        } else {
            Py::None
        }
    };
    let Py::Dict(out) = dict([
        ("limit", lim.map_or(Py::None, int)),
        ("since", given("since")),
        ("by", given("by")),
        (
            "configured",
            dict([
                ("workers", int(setting(cfg, "workers")?)),
                ("cpu_workers", int(setting(cfg, "cpu_workers")?)),
                ("translate_workers", int(setting(cfg, "translate_workers")?)),
            ]),
        ),
        (
            "schedule",
            Py::List(schedule(cfg, env).into_iter().map(Py::Dict).collect()),
        ),
        ("active", at(&eff, "row").clone()),
        ("now", Py::Dict(eff)),
        ("cpus", int(cpus())),
        ("problem", s(problem)),
    ]) else {
        return Ok(Dict::new());
    };
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(days: Py, from: &str, to: &str) -> Dict {
        let Py::Dict(d) = dict([
            ("days", days),
            ("from", s(from)),
            ("to", s(to)),
            ("workers", int(2)),
        ]) else {
            unreachable!()
        };
        clean_schedule(&Py::List(vec![Py::Dict(d)]))
            .unwrap()
            .remove(0)
    }

    #[test]
    fn schedules() {
        let r = row(s("weekend"), "22:00", "06:00");
        assert_eq!(describe(&r), "weekends 22:00-06:00");
        let sat_night = Moment {
            year: 2026,
            month: 11,
            day: 28,
            hour: 23,
            minute: 0,
            second: 0,
            micro: 0,
            offset_us: None,
        };
        let sun_dawn = Moment {
            day: 29,
            hour: 5,
            ..sat_night
        };
        let mon_dawn = Moment {
            day: 30,
            hour: 5,
            ..sat_night
        };
        let mon_noon = Moment {
            day: 30,
            hour: 12,
            ..sat_night
        };
        assert!(matches(&r, &sat_night).unwrap());
        assert!(matches(&r, &sun_dawn).unwrap());
        assert!(matches(&r, &mon_dawn).unwrap()); // after Sunday night
        assert!(!matches(&r, &mon_noon).unwrap());
        assert_eq!(
            describe(&row(
                Py::List(vec![s("Tuesday"), s("mon")]),
                "00:00",
                "24:00"
            )),
            "Mon, Tue all day"
        );
        let bad = clean_schedule(&Py::List(vec![dict([("workers", int(0))])])).unwrap_err();
        assert_eq!(
            bad.message,
            "row 1: at least 1 worker (pause Fusion to stop work for a while)"
        );
        let bad = minutes(&s("25:00"), "row 1: from").unwrap_err();
        assert_eq!(
            bad.message,
            "row 1: from: a time from 00:00 to 24:00, not '25:00'"
        );
    }
}
