//! pytts/iiif.py: IIIF Presentation API 3.0 for the archive. A recording is a Manifest (one Canvas
//! painted by the audio or video; the lines, translation, captions, highlights and notes as
//! annotations; speakers and chapters as Ranges; its metadata as label/value pairs); a collection
//! is a IIIF Collection of manifests.

use std::collections::HashMap;
use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_config::Result;
use pycompat::{Dict, Py};

use crate::db::{self, at, set};
use crate::py::{dict, get_or_none as g, int, s};
use crate::{catalog as C, collect as K, detail as D};

pub const CONTEXT: &str = "http://iiif.io/api/presentation/3/context.json";

fn mime(ext: &str) -> Option<&'static str> {
    Some(match ext {
        "mp3" => "audio/mpeg",
        "m4a" | "m4b" => "audio/mp4",
        "aac" => "audio/aac",
        "wav" => "audio/wav",
        "flac" => "audio/flac",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "webm" => "video/webm",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "amr" => "audio/amr",
        "wma" => "audio/x-ms-wma",
        _ => return None,
    })
}

fn lang_code(l: &str) -> Option<&'static str> {
    Some(match l {
        "roman-urdu" => "ur-Latn",
        "urdu" => "ur",
        "english" | "en" => "en",
        "mixed" => "und",
        _ => return None,
    })
}

fn css(color: &str) -> &'static str {
    match color {
        "green" => "#a8e6a1",
        "blue" => "#a5d8ff",
        "pink" => "#ffc9de",
        "purple" => "#d0bfff",
        _ => "#ffe066",
    }
}

/// A IIIF language map.
fn lm(value: &Py, lang: &str) -> Py {
    let items = match value {
        Py::List(l) => l.iter().map(|v| s(v.to_str())).collect(),
        other => vec![s(other.to_str())],
    };
    let mut d = Dict::new();
    d.insert(s(lang), Py::List(items));
    Py::Dict(d)
}

fn lmt(text: &str, lang: &str) -> Py {
    lm(&s(text), lang)
}

fn pair(label: &str, value: Py, lang: &str) -> Option<Py> {
    if matches!(value, Py::None) || value == s("") || matches!(&value, Py::List(l) if l.is_empty())
    {
        return None;
    }
    Some(dict([
        ("label", lmt(label, "en")),
        ("value", lm(&value, lang)),
    ]))
}

fn num(v: &Py) -> Option<f64> {
    crate::py::number(v)
}

fn hms(t: &Py) -> String {
    let Some(t) = num(t) else {
        return String::new();
    };
    let s_ = t.round_ties_even() as i64;
    format!(
        "{:02}:{:02}:{:02}",
        s_.div_euclid(3600),
        s_.rem_euclid(3600).div_euclid(60),
        s_.rem_euclid(60)
    )
}

/// `datetime.fromtimestamp(epoch, utc).replace(microsecond=0).isoformat()` with a Z.
fn iso(epoch: &Py) -> Py {
    let Some(e) = num(epoch).filter(|e| *e != 0.0) else {
        return Py::None;
    };
    let mut whole = e.floor();
    if ((e - whole) * 1e6).round_ties_even() >= 1e6 {
        whole += 1.0;
    }
    let secs = whole as i64;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // days since 0001-01-01 for 1970-01-01 is 719162 (ordinal 719163)
    let (y, m, d) = pycompat::datetime::ord_to_ymd(days + 719_163);
    s(format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    ))
}

/// Python's `min(a, b)` and `max(a, b)`: the first when they're equal.
fn pmin(a: f64, b: f64) -> f64 {
    if b < a { b } else { a }
}

fn pmax(a: f64, b: f64) -> f64 {
    if b > a { b } else { a }
}

/// A media fragment `t=start,end` inside the recording.
fn frag(t0: &Py, t1: &Py, duration: f64) -> String {
    let t0v = if t0.truthy() {
        num(t0).unwrap_or(0.0)
    } else {
        0.0
    };
    let a = pmax(0.0, t0v);
    let dur = if duration != 0.0 { duration } else { a + 0.01 };
    let end = match t1 {
        Py::None => a + 0.01,
        v => num(v).unwrap_or(0.0),
    };
    let b = pmin(dur, end);
    format!("t={a:.2},{:.2}", pmax(b, a + 0.01))
}

fn chars(t: &str) -> Vec<char> {
    t.chars().collect()
}

fn slice(c: &[char], a: usize, b: usize) -> String {
    let b = b.min(c.len());
    let a = a.min(b);
    c[a..b].iter().collect()
}

fn list(v: &Py) -> Vec<Py> {
    match v {
        Py::List(l) => l.clone(),
        _ => Vec::new(),
    }
}

/// Highlights as W3C annotations aimed at the canvas over their time and at the exact text in the
/// lines, coloured by a CSS class from the annotation's stylesheet.
fn highlights(doc: &Py, me: &str, canvas: &str, duration: f64) -> Vec<Py> {
    let lines: HashMap<i64, Py> = list(g(doc, "segments"))
        .into_iter()
        .filter_map(|x| db::i(g(&x, "idx")).map(|i| (i, x.clone())))
        .collect();
    let mut out = Vec::new();
    for h in list(g(doc, "highlights")) {
        let t0 = num(g(&h, "t0"))
            .filter(|_| g(&h, "t0").truthy())
            .unwrap_or(0.0);
        let mut t1 = match g(&h, "t1") {
            Py::None => t0,
            v => num(v).unwrap_or(0.0),
        };
        if t1 <= t0 {
            t1 = t0 + 1.0;
        }
        let color = {
            let c = g(&h, "color");
            if c.truthy() {
                c.to_str()
            } else {
                "yellow".into()
            }
        };
        let class = format!("pytts-{color}");
        let mut targets: Vec<Py> = vec![dict([
            ("type", s("SpecificResource")),
            (
                "source",
                dict([
                    ("id", s(canvas)),
                    ("type", s("Canvas")),
                    (
                        "partOf",
                        Py::List(vec![dict([("id", s(me)), ("type", s("Manifest"))])]),
                    ),
                ]),
            ),
            (
                "selector",
                dict([
                    ("type", s("FragmentSelector")),
                    ("conformsTo", s("http://www.w3.org/TR/media-frags/")),
                    ("value", s(frag(&Py::Float(t0), &Py::Float(t1), duration))),
                ]),
            ),
            ("styleClass", s(class.clone())),
        ])];
        if !g(&h, "stale").truthy() {
            let (i0, i1) = (
                db::i(g(&h, "idx0")).unwrap_or(0),
                db::i(g(&h, "idx1")).unwrap_or(0),
            );
            for idx in i0..=i1 {
                let text = lines
                    .get(&idx)
                    .map(|l| crate::py::str_or_empty(g(l, "text")))
                    .unwrap_or_default();
                let c = chars(&text);
                let a = if idx == i0 {
                    db::i(g(&h, "off0")).unwrap_or(0)
                } else {
                    0
                };
                let b = if idx == i1 {
                    db::i(g(&h, "off1")).unwrap_or(0)
                } else {
                    c.len() as i64
                };
                if pycompat::strip(&text).is_empty() || b <= a {
                    continue;
                }
                let (au, bu) = (a.max(0) as usize, b.max(0) as usize);
                let around = crate::metadata::AROUND;
                targets.push(dict([
                    ("type", s("SpecificResource")),
                    ("source", s(format!("{me}/annotation/line/{idx}/text"))),
                    (
                        "selector",
                        Py::List(vec![
                            dict([
                                ("type", s("TextQuoteSelector")),
                                ("exact", s(slice(&c, au, bu))),
                                ("prefix", s(slice(&c, au.saturating_sub(around), au))),
                                ("suffix", s(slice(&c, bu, bu + around))),
                            ]),
                            dict([
                                ("type", s("TextPositionSelector")),
                                ("start", int(a)),
                                ("end", int(b)),
                            ]),
                        ]),
                    ),
                    ("styleClass", s(class.clone())),
                ]));
            }
        }
        let quote = g(&h, "quote").to_str();
        let qc = chars(&quote);
        let label = if qc.len() <= 120 {
            quote.clone()
        } else {
            format!("{}\u{2026}", slice(&qc, 0, 119))
        };
        let notes = list(g(&h, "notes"));
        let mut ann = Dict::new();
        set(
            &mut ann,
            "id",
            s(format!(
                "{me}/annotation/highlight/{}",
                g(&h, "id").to_str()
            )),
        );
        set(&mut ann, "type", s("Annotation"));
        set(
            &mut ann,
            "motivation",
            if notes.is_empty() {
                s("highlighting")
            } else {
                crate::py::strs(&["highlighting", "commenting"])
            },
        );
        set(&mut ann, "label", lmt(&label, "none"));
        set(
            &mut ann,
            "stylesheet",
            dict([
                ("type", s("CssStylesheet")),
                (
                    "value",
                    s(format!(
                        ".pytts-{color} {{ background-color: {}; }}",
                        css(&color)
                    )),
                ),
            ]),
        );
        set(
            &mut ann,
            "target",
            if targets.len() > 1 {
                Py::List(targets)
            } else {
                targets.remove(0)
            },
        );
        if g(&h, "created").truthy() {
            set(&mut ann, "created", iso(g(&h, "created")));
        }
        if g(&h, "updated").truthy() {
            set(&mut ann, "modified", iso(g(&h, "updated")));
        }
        if !notes.is_empty() {
            let body: Vec<Py> = notes
                .iter()
                .map(|n| {
                    let mut b = Dict::new();
                    set(&mut b, "type", s("TextualBody"));
                    set(&mut b, "purpose", s("commenting"));
                    set(&mut b, "value", g(n, "text").clone());
                    set(&mut b, "format", s("text/plain"));
                    if g(n, "created").truthy() {
                        set(&mut b, "created", iso(g(n, "created")));
                    }
                    Py::Dict(b)
                })
                .collect();
            set(&mut ann, "body", Py::List(body));
        }
        out.push(Py::Dict(ann));
    }
    out
}

fn dget<'a>(d: &'a Py, k: &str) -> &'a Py {
    g(d, k)
}

/// The recording as a IIIF Presentation 3 manifest. public: the published form (its own
/// addresses, no sign-in; only the parts the access settings open: media, text, index).
pub fn manifest(st: &Arc<Store>, media_id: i64, base: &str, public: bool) -> Result<Py> {
    let Some(mut doc) = C::file_doc(st, media_id)? else {
        return Err(db::lookup_error("no such recording"));
    };
    let base = base.trim_end_matches('/').to_string();
    let m = g(&doc, "media").clone();
    let desc_all = D::description(st, media_id)?;
    let desc = g(&desc_all, "description").clone();
    let opened = {
        let o = dget(&desc, "open");
        if o.truthy() {
            o.clone()
        } else {
            Py::Dict(Dict::new())
        }
    };
    if public && *g(&desc_all, "access") != s("public") {
        return Err(db::lookup_error("no such recording"));
    }
    let open = |k: &str| crate::py::get(&opened, k).is_none_or(Py::truthy);
    let show_text = !public || open("text");
    let show_index = !public || open("index");
    let show_media = !public || open("media");
    let me = if public {
        format!("{base}/iiif/{media_id}/manifest")
    } else {
        format!("{base}/api/files/{media_id}/iiif")
    };
    if public && !show_text {
        crate::py::set(&mut doc, "segments", Py::List(Vec::new()));
        crate::py::set(&mut doc, "notes", Py::List(Vec::new()));
        crate::py::set(&mut doc, "highlights", Py::List(Vec::new()));
    }
    let canvas = format!("{me}/canvas/1");
    let segments = list(g(&doc, "segments"));
    // `float(duration or 0.0) or max([t1 or 0 ...] + [1.0])`: the number as it is (an int stays one)
    let mdur = g(&m, "duration");
    let dur_f = if mdur.truthy() {
        num(mdur).unwrap_or(0.0)
    } else {
        0.0
    };
    let (duration, duration_py) = if dur_f != 0.0 {
        (dur_f, Py::Float(dur_f))
    } else {
        let mut best: Py = Py::Float(1.0);
        let mut best_v = f64::NEG_INFINITY;
        let mut first = true;
        for sg in &segments {
            let t1 = g(sg, "t1");
            let v = if t1.truthy() { t1.clone() } else { int(0) };
            let x = num(&v).unwrap_or(0.0);
            if first || x > best_v {
                best = v;
                best_v = x;
                first = false;
            }
        }
        if first || 1.0 > best_v {
            best = Py::Float(1.0);
            best_v = 1.0;
        }
        (best_v, best)
    };
    let rounded = match &duration_py {
        Py::Float(f) => Py::Float(pycompat::round_float(*f, 3)),
        other => other.clone(),
    };
    let name = g(&m, "name").to_str();
    let stem = name
        .rsplit_once('.')
        .map_or(name.clone(), |(a, _)| a.to_string());
    let title = {
        let t = g(&m, "title");
        if t.truthy() { t.to_str() } else { stem.clone() }
    };
    let lang = lang_code(&pycompat::lower(&crate::py::str_or_empty(g(
        &m, "language",
    ))))
    .unwrap_or("und");
    let mut names: Vec<(Py, Py)> = Vec::new();
    for sp in list(g(&doc, "speakers")) {
        let label = g(&sp, "label").clone();
        let voice = g(&sp, "voice");
        let v = if voice.truthy() {
            voice.clone()
        } else {
            label.clone()
        };
        match names.iter_mut().find(|(k, _)| *k == label) {
            Some(slot) => slot.1 = v,
            None => names.push((label, v)),
        }
    }
    let name_of = |k: &Py| names.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
    let mut speakers: Vec<String> = names
        .iter()
        .filter(|(_, v)| v.truthy())
        .map(|(_, v)| v.to_str())
        .collect();
    speakers.sort();
    speakers.dedup();
    let mut meta: Vec<Option<Py>> = vec![
        pair("Title", g(&m, "title").clone(), "none"),
        pair("Recorded", iso(g(&m, "dated")), "none"),
        pair("Length", s(hms(g(&m, "duration"))), "none"),
        pair("Language", g(&m, "language").clone(), "none"),
        pair("Speakers", crate::py::strs(&speakers), "none"),
        pair(
            "Collections",
            Py::List(
                list(g(&doc, "collections"))
                    .iter()
                    .map(|c| g(c, "name").clone())
                    .collect(),
            ),
            "none",
        ),
        pair("File", g(&m, "name").clone(), "none"),
        pair(
            "Format",
            {
                let f = g(&m, "format_name");
                if f.truthy() {
                    f.clone()
                } else {
                    let e = g(&m, "ext");
                    if e.truthy() { e.clone() } else { s("") }
                }
            },
            "none",
        ),
        pair("Description", g(&m, "description").clone(), "none"),
        pair("Notes", g(&m, "notes").clone(), "none"),
    ];
    for f in list(g(&doc, "fields")) {
        let v = g(&f, "value");
        if !matches!(v, Py::None) {
            let label = {
                let l = g(&f, "label");
                if l.truthy() {
                    l.to_str()
                } else {
                    g(&f, "name").to_str()
                }
            };
            let shown = crate::metadata::shown(&g(&f, "type").to_str(), &s(db::dumps_u(v)));
            meta.push(pair(&label, s(shown), "none"));
        }
    }
    for role in ["creator", "contributor"] {
        let names_: Vec<Py> = list(dget(&desc, "people"))
            .iter()
            .filter(|p| *g(p, "role") == s(role))
            .map(|p| g(p, "name").clone())
            .collect();
        meta.push(if names_.is_empty() {
            None
        } else {
            pair(&pycompat::capitalize(role), Py::List(names_), "none")
        });
    }
    for (key, label) in [
        ("subjects", "Subject"),
        ("identifiers", "Identifier"),
        ("languages", "Languages"),
    ] {
        let v = dget(&desc, key);
        meta.push(if v.truthy() {
            pair(label, v.clone(), "none")
        } else {
            None
        });
    }
    for x in list(dget(&desc, "pairs")) {
        meta.push(pair(
            &g(&x, "label").to_str(),
            g(&x, "value").clone(),
            "none",
        ));
    }
    for x in list(dget(&desc, "dcterms")) {
        meta.push(Some(dict([
            (
                "label",
                lmt(&format!("dcterms:{}", g(&x, "term").to_str()), "en"),
            ),
            ("value", lm(g(&x, "value"), "none")),
        ])));
    }
    let ext = pycompat::lower(&crate::py::str_or_empty(g(&m, "ext")));
    let body_type = if g(&m, "has_video").truthy() {
        "Video"
    } else {
        "Sound"
    };
    let painting = dict([
        ("id", s(format!("{me}/annotation/painting"))),
        ("type", s("Annotation")),
        ("motivation", s("painting")),
        (
            "body",
            dict([
                (
                    "id",
                    s(format!(
                        "{base}/{}/{media_id}",
                        if public { "public/media" } else { "media" }
                    )),
                ),
                ("type", s(body_type)),
                (
                    "format",
                    s(mime(&ext).unwrap_or(if body_type == "Video" {
                        "video/mp4"
                    } else {
                        "audio/mpeg"
                    })),
                ),
                ("duration", rounded.clone()),
            ]),
        ),
        ("target", s(canvas.clone())),
    ]);
    let mut lines: Vec<Py> = Vec::new();
    let mut translations: Vec<Py> = Vec::new();
    let mut notes: Vec<Py> = Vec::new();
    for sg in &segments {
        if pycompat::strip(&crate::py::str_or_empty(g(sg, "text"))).is_empty() {
            continue;
        }
        let spk = g(sg, "speaker");
        let spk_key = if spk.truthy() { spk.clone() } else { s("") };
        let who =
            name_of(&spk_key).unwrap_or_else(|| if spk.truthy() { spk.clone() } else { s("") });
        let target = format!("{canvas}#{}", frag(g(sg, "t0"), g(sg, "t1"), duration));
        let idx = g(sg, "idx").to_str();
        let line_lang = lang_code(&pycompat::lower(&crate::py::str_or_empty(g(
            sg, "language",
        ))))
        .unwrap_or(lang);
        let mut ann = Dict::new();
        set(&mut ann, "id", s(format!("{me}/annotation/line/{idx}")));
        set(&mut ann, "type", s("Annotation"));
        set(&mut ann, "motivation", s("supplementing"));
        set(
            &mut ann,
            "body",
            dict([
                ("id", s(format!("{me}/annotation/line/{idx}/text"))),
                ("type", s("TextualBody")),
                ("value", g(sg, "text").clone()),
                ("format", s("text/plain")),
                ("language", s(line_lang)),
            ]),
        );
        set(&mut ann, "target", s(target.clone()));
        if who.truthy() {
            set(&mut ann, "label", lm(&who, "none"));
        }
        lines.push(Py::Dict(ann));
        if g(sg, "translation").truthy() {
            let mut t = Dict::new();
            set(
                &mut t,
                "id",
                s(format!("{me}/annotation/translation/{idx}")),
            );
            set(&mut t, "type", s("Annotation"));
            set(&mut t, "motivation", s("supplementing"));
            set(
                &mut t,
                "body",
                dict([
                    ("type", s("TextualBody")),
                    ("value", g(sg, "translation").clone()),
                    ("format", s("text/plain")),
                    ("language", s("en")),
                ]),
            );
            set(&mut t, "target", s(target));
            if who.truthy() {
                set(&mut t, "label", lm(&who, "none"));
            }
            translations.push(Py::Dict(t));
        }
    }
    for n in list(g(&doc, "notes")) {
        if g(&n, "highlight_id").truthy() {
            continue; // a comment on a highlight: with its highlight
        }
        let t = g(&n, "t");
        let target = if matches!(t, Py::None) {
            canvas.clone()
        } else {
            let t_f = if t.truthy() {
                num(t).unwrap_or(0.0)
            } else {
                0.0
            };
            format!("{canvas}#{}", frag(t, &Py::Float(t_f + 1.0), duration))
        };
        notes.push(dict([
            (
                "id",
                s(format!("{me}/annotation/note/{}", g(&n, "id").to_str())),
            ),
            ("type", s("Annotation")),
            ("motivation", s("commenting")),
            (
                "body",
                dict([
                    ("type", s("TextualBody")),
                    ("value", g(&n, "text").clone()),
                    ("format", s("text/plain")),
                ]),
            ),
            ("target", s(target)),
        ]));
    }
    let mut pages: Vec<Py> = Vec::new();
    let page = |id: &str, label: &str, items: Vec<Py>| {
        dict([
            ("id", s(format!("{me}/page/{id}"))),
            ("type", s("AnnotationPage")),
            ("label", lmt(label, "en")),
            ("items", Py::List(items)),
        ])
    };
    let has_lines = !lines.is_empty();
    if has_lines {
        pages.push(page("transcript", "Transcript", lines));
    }
    if !translations.is_empty() {
        pages.push(page("translation", "Translation", translations));
    }
    if has_lines {
        pages.push(page(
            "captions",
            "Captions",
            vec![dict([
                ("id", s(format!("{me}/annotation/captions"))),
                ("type", s("Annotation")),
                ("motivation", s("supplementing")),
                (
                    "body",
                    dict([
                        (
                            "id",
                            s(format!("{base}/api/files/{media_id}/export?format=vtt")),
                        ),
                        ("type", s("Text")),
                        ("format", s("text/vtt")),
                        ("language", s(lang)),
                        ("label", lmt("Captions", "en")),
                    ]),
                ),
                ("target", s(canvas.clone())),
            ])],
        ));
    }
    let marks = highlights(&doc, &me, &canvas, duration);
    if !marks.is_empty() {
        pages.push(page("highlights", "Highlights", marks));
    }
    if !notes.is_empty() {
        pages.push(page("notes", "Notes", notes));
    }
    let mut ranges: Vec<Py> = Vec::new();
    let mut by_speaker: Vec<(Py, Vec<Py>)> = Vec::new();
    for t in list(g(&doc, "turns")) {
        let item = dict([
            (
                "id",
                s(format!(
                    "{canvas}#{}",
                    frag(g(&t, "t0"), g(&t, "t1"), duration)
                )),
            ),
            ("type", s("Canvas")),
        ]);
        let label = g(&t, "label").clone();
        match by_speaker.iter_mut().find(|(l, _)| *l == label) {
            Some(slot) => slot.1.push(item),
            None => by_speaker.push((label, vec![item])),
        }
    }
    for (label, parts) in by_speaker {
        let shown = name_of(&label)
            .filter(Py::truthy)
            .unwrap_or_else(|| label.clone());
        ranges.push(dict([
            ("id", s(format!("{me}/range/speaker/{}", label.to_str()))),
            ("type", s("Range")),
            ("label", lm(&shown, "none")),
            ("items", Py::List(parts)),
        ]));
    }
    if show_index {
        let chap = D::chapters(st, media_id)?;
        let items = list(g(&chap, "items"));
        if !items.is_empty() {
            let mut kids = Vec::new();
            for (k, c) in items.iter().enumerate() {
                let end = match items.get(k + 1) {
                    Some(nx) => g(nx, "t").clone(),
                    None => Py::Float(duration),
                };
                let mut r = Dict::new();
                set(&mut r, "id", s(format!("{me}/range/chapter/{}", k + 1)));
                set(&mut r, "type", s("Range"));
                set(&mut r, "label", lm(g(c, "title"), "none"));
                if g(c, "text").truthy() {
                    set(&mut r, "summary", lm(g(c, "text"), "none"));
                }
                set(
                    &mut r,
                    "items",
                    Py::List(vec![dict([
                        (
                            "id",
                            s(format!("{canvas}#{}", frag(g(c, "t"), &end, duration))),
                        ),
                        ("type", s("Canvas")),
                    ])]),
                );
                kids.push(Py::Dict(r));
            }
            ranges.insert(
                0,
                dict([
                    ("id", s(format!("{me}/range/chapters"))),
                    ("type", s("Range")),
                    ("label", lmt("Chapters", "en")),
                    ("items", Py::List(kids)),
                ]),
            );
        }
    }
    let summary = {
        let d = g(&m, "description");
        if d.truthy() {
            d.clone()
        } else {
            list(g(&doc, "ai_docs"))
                .iter()
                .find(|x| *g(x, "workflow") == s("summary"))
                .map_or(Py::None, |x| g(x, "title").clone())
        }
    };
    let mut item = Dict::new();
    set(&mut item, "id", s(canvas.clone()));
    set(&mut item, "type", s("Canvas"));
    set(&mut item, "label", lmt(&title, "none"));
    set(&mut item, "duration", rounded.clone());
    set(
        &mut item,
        "items",
        Py::List(vec![dict([
            ("id", s(format!("{me}/page/painting"))),
            ("type", s("AnnotationPage")),
            ("items", Py::List(vec![painting])),
        ])]),
    );
    if !pages.is_empty() {
        set(&mut item, "annotations", Py::List(pages));
    }
    let renderings: Vec<Py> = [
        ("txt", "Text", "Transcript (text)", "text/plain"),
        ("dialog", "Text", "Transcript with speakers", "text/plain"),
        ("srt", "Text", "Subtitles (SRT)", "application/x-subrip"),
        ("vtt", "Text", "Subtitles (WebVTT)", "text/vtt"),
        ("pdf", "Text", "Transcript (PDF)", "application/pdf"),
    ]
    .iter()
    .map(|(fmt, kind, label, mt)| {
        dict([
            (
                "id",
                s(format!("{base}/api/files/{media_id}/export?format={fmt}")),
            ),
            ("type", s(*kind)),
            ("label", lmt(label, "en")),
            ("format", s(*mt)),
        ])
    })
    .collect();
    let mut out = Dict::new();
    set(&mut out, "@context", s(CONTEXT));
    set(&mut out, "id", s(me.clone()));
    set(&mut out, "type", s("Manifest"));
    set(&mut out, "label", lmt(&title, "none"));
    set(
        &mut out,
        "metadata",
        Py::List(meta.into_iter().flatten().collect()),
    );
    set(&mut out, "items", Py::List(vec![Py::Dict(item)]));
    set(
        &mut out,
        "homepage",
        Py::List(vec![dict([
            ("id", s(format!("{base}/file/{media_id}"))),
            ("type", s("Text")),
            ("label", lmt("Open in Fusion", "en")),
            ("format", s("text/html")),
        ])]),
    );
    set(&mut out, "rendering", Py::List(renderings));
    set(
        &mut out,
        "seeAlso",
        Py::List(vec![dict([
            (
                "id",
                s(format!("{base}/api/files/{media_id}/export?format=json")),
            ),
            ("type", s("Dataset")),
            (
                "label",
                lmt("Transcript, speakers and timings (Fusion JSON)", "en"),
            ),
            ("format", s("application/json")),
        ])]),
    );
    set(
        &mut out,
        "provider",
        Py::List(vec![dict([
            ("id", s(format!("{base}/"))),
            ("type", s("Agent")),
            ("label", lmt("pytts", "none")),
            (
                "homepage",
                Py::List(vec![dict([
                    ("id", s(format!("{base}/"))),
                    ("type", s("Text")),
                    ("label", lmt("Fusion archive", "en")),
                    ("format", s("text/html")),
                ])]),
            ),
        ])]),
    );
    if summary.truthy() {
        set(&mut out, "summary", lm(&summary, "none"));
    }
    // your titles and summaries per language win; the rest of the description fills in the manifest
    if let Py::Dict(lab) = dget(&desc, "label")
        && !lab.is_empty()
    {
        let mut l = if lab.get_str("none").is_some() {
            Dict::new()
        } else {
            match at(&out, "label") {
                Py::Dict(d) => d.clone(),
                _ => Dict::new(),
            }
        };
        for (k, v) in lab.iter() {
            l.insert(k.clone(), Py::List(vec![v.clone()]));
        }
        set(&mut out, "label", Py::Dict(l));
    }
    if let Py::Dict(sm) = dget(&desc, "summary")
        && !sm.is_empty()
    {
        let mut l = Dict::new();
        for (k, v) in sm.iter() {
            l.insert(k.clone(), Py::List(vec![v.clone()]));
        }
        set(&mut out, "summary", Py::Dict(l));
    }
    let nav_given = dget(&desc, "navDate");
    let nav = if nav_given.truthy() {
        let t = fusion_config::filters::parse_when(nav_given, fusion_catalogue::clock::time())?;
        iso(&Py::Float(t))
    } else {
        iso(g(&m, "dated"))
    };
    if nav.truthy() {
        set(&mut out, "navDate", nav);
    }
    if dget(&desc, "rights").truthy() {
        set(&mut out, "rights", dget(&desc, "rights").clone());
    }
    let rs = dget(&desc, "requiredStatement");
    if g(rs, "value").truthy() {
        let label = {
            let l = g(rs, "label");
            if l.truthy() {
                l.to_str()
            } else {
                "Attribution".into()
            }
        };
        set(
            &mut out,
            "requiredStatement",
            dict([
                ("label", lmt(&label, "en")),
                ("value", lm(g(rs, "value"), "none")),
            ]),
        );
    }
    let pv = dget(&desc, "provider");
    if g(pv, "label").truthy() {
        let home = g(pv, "homepage");
        let mut agent = Dict::new();
        set(
            &mut agent,
            "id",
            if home.truthy() {
                home.clone()
            } else {
                s(format!("{base}/"))
            },
        );
        set(&mut agent, "type", s("Agent"));
        set(&mut agent, "label", lm(g(pv, "label"), "none"));
        if home.truthy() {
            set(
                &mut agent,
                "homepage",
                Py::List(vec![dict([
                    ("id", home.clone()),
                    ("type", s("Text")),
                    ("label", lm(g(pv, "label"), "none")),
                    ("format", s("text/html")),
                ])]),
            );
        }
        if g(pv, "logo").truthy() {
            set(
                &mut agent,
                "logo",
                Py::List(vec![dict([
                    ("id", g(pv, "logo").clone()),
                    ("type", s("Image")),
                ])]),
            );
        }
        set(&mut out, "provider", Py::List(vec![Py::Dict(agent)]));
    }
    if dget(&desc, "homepage").truthy()
        && let Some(Py::List(h)) = out
            .0
            .iter_mut()
            .find(|(k, _)| *k == s("homepage"))
            .map(|(_, v)| v)
    {
        h.insert(
            0,
            dict([
                ("id", dget(&desc, "homepage").clone()),
                ("type", s("Text")),
                ("label", lmt("Homepage", "en")),
                ("format", s("text/html")),
            ]),
        );
    }
    for x in list(dget(&desc, "related")) {
        let label = {
            let l = g(&x, "label");
            if l.truthy() {
                l.clone()
            } else {
                g(&x, "url").clone()
            }
        };
        if let Some(Py::List(sa)) = out
            .0
            .iter_mut()
            .find(|(k, _)| *k == s("seeAlso"))
            .map(|(_, v)| v)
        {
            sa.push(dict([
                ("id", g(&x, "url").clone()),
                ("type", s("Text")),
                ("label", lm(&label, "none")),
                ("format", s("text/html")),
            ]));
        }
    }
    if public {
        // published: no links into the signed-in app or its exports
        for key in ["homepage", "seeAlso"] {
            let kept: Vec<Py> = list(at(&out, key))
                .into_iter()
                .filter(|h| !g(h, "id").to_str().starts_with(&base))
                .collect();
            set(&mut out, key, Py::List(kept));
        }
        out.remove_str("rendering");
        for key in ["homepage", "seeAlso"] {
            if list(at(&out, key)).is_empty() {
                out.remove_str(key);
            }
        }
        if !show_media
            && let Some(Py::List(items)) = out
                .0
                .iter_mut()
                .find(|(k, _)| *k == s("items"))
                .map(|(_, v)| v)
            && let Some(Py::Dict(first)) = items.first_mut()
        {
            set(first, "items", Py::List(Vec::new()));
        }
    }
    if !ranges.is_empty() {
        let speakers_: Vec<Py> = ranges
            .iter()
            .filter(|r| g(r, "id").to_str().contains("/range/speaker/"))
            .cloned()
            .collect();
        let mut structures: Vec<Py> = ranges
            .iter()
            .filter(|r| g(r, "id").to_str().ends_with("/range/chapters"))
            .cloned()
            .collect();
        if !speakers_.is_empty() {
            structures.push(dict([
                ("id", s(format!("{me}/range/speakers"))),
                ("type", s("Range")),
                ("label", lmt("Speakers", "en")),
                ("items", Py::List(speakers_)),
            ]));
        }
        set(&mut out, "structures", Py::List(structures));
    }
    Ok(Py::Dict(out))
}

pub fn collection(st: &Arc<Store>, collection_id: &Py, base: &str) -> Result<Py> {
    let cid = K::resolve(st, collection_id)?;
    let c = K::get(st, cid)?;
    let base = base.trim_end_matches('/');
    let ids = K::member_ids(st, cid)?;
    let rows = if ids.is_empty() {
        Vec::new()
    } else {
        db::all(
            st,
            &format!(
                "SELECT id, name, title, dated, duration FROM media WHERE id IN ({}) ORDER BY dated",
                db::marks(ids.len())
            ),
            &db::ints(&ids),
        )?
    };
    let meta: Vec<Py> = [
        pair("Recordings", int(rows.len() as i64), "none"),
        pair("Rules", at(&c, "text").clone(), "none"),
        pair("Updated", iso(at(&c, "updated")), "none"),
    ]
    .into_iter()
    .flatten()
    .collect();
    let items: Vec<Py> = rows
        .iter()
        .map(|r| {
            let mut d = Dict::new();
            set(
                &mut d,
                "id",
                s(format!("{base}/api/files/{}/iiif", at(r, "id").to_str())),
            );
            set(&mut d, "type", s("Manifest"));
            let t = at(r, "title");
            let label = if t.truthy() {
                t.to_str()
            } else {
                let n = at(r, "name").to_str();
                n.rsplit_once('.').map_or(n.clone(), |(a, _)| a.to_string())
            };
            set(&mut d, "label", lmt(&label, "none"));
            if at(r, "dated").truthy() {
                set(&mut d, "navDate", iso(at(r, "dated")));
            }
            Py::Dict(d)
        })
        .collect();
    let mut out = Dict::new();
    set(&mut out, "@context", s(CONTEXT));
    set(
        &mut out,
        "id",
        s(format!("{base}/api/collections/{cid}/iiif")),
    );
    set(&mut out, "type", s("Collection"));
    set(&mut out, "label", lm(at(&c, "name"), "none"));
    set(&mut out, "metadata", Py::List(meta));
    set(&mut out, "items", Py::List(items));
    set(
        &mut out,
        "homepage",
        Py::List(vec![dict([
            ("id", s(format!("{base}/collections/{cid}"))),
            ("type", s("Text")),
            ("label", lmt("Open in Fusion", "en")),
            ("format", s("text/html")),
        ])]),
    );
    if at(&c, "description").truthy() {
        set(&mut out, "summary", lm(at(&c, "description"), "none"));
    }
    Ok(Py::Dict(out))
}

/// `json.dumps(doc, ensure_ascii=False, indent=1)`.
pub fn text(doc: &Py) -> String {
    pycompat::json_dumps_opts(
        doc,
        &pycompat::JsonOpts {
            ensure_ascii: false,
            indent: Some(1),
            separators: None,
            sort_keys: false,
        },
    )
    .unwrap_or_default()
}
