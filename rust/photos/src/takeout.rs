//! Google's own download of a photo library (takeout.google.com): `takeout-20240712T101010Z-001.zip` and so on, as they
//! came or unzipped (ADR-195).
//!
//! In it, `Takeout/Google Photos/` (the words are in the person's language) has a folder a year and a folder an album.
//! Beside a picture is a JSON file with what Google Photos knows about it: when and where it was taken, its caption,
//! whether it's a favourite, archived or in the bin. Google cuts long names short, so a JSON file is told by its name
//! as far as it goes; a picture and its JSON can be in two different zips, and a picture in an album is there twice.
//! An edited picture is `IMG_1-edited.jpg` beside `IMG_1.jpg`; a Live or motion photo's video has the picture's name.

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::export::{Export, Found, Plan};
use crate::{From, Part, Role, Thing, is_picture, is_video, split};

/// What Google Photos knows about a picture.
#[derive(Debug, Clone, Default, PartialEq)]
struct Said {
    /// Its whole name, however short the file's was cut.
    title: String,
    description: String,
    taken: Option<i64>,
    gps: Option<(f64, f64)>,
    people: Vec<String>,
    favourite: bool,
    archived: bool,
    trashed: bool,
    locked: bool,
}

/// The parts of the folder's name after the zip's: the same folder comes in several zips.
fn folder(dir: &str) -> String {
    let parts: Vec<&str> = dir.split('/').filter(|p| !p.is_empty()).collect();
    match parts.iter().position(|p| p.eq_ignore_ascii_case("takeout")) {
        Some(i) => parts[i + 1..].join("/"),
        None => dir.trim_end_matches('/').to_string(),
    }
}

/// Whether a download is Google's: its folder is there, or a JSON file of its kind beside a picture.
pub(crate) fn is(found: &[Found]) -> bool {
    let named: HashSet<(&str, &str)> = found
        .iter()
        .map(|f| (f.dir.as_str(), f.name.as_str()))
        .collect();
    found.iter().any(|f| {
        f.dir
            .split('/')
            .any(|d| d.eq_ignore_ascii_case("takeout") || d.starts_with("takeout-"))
            || f.name.contains(".supplemental-metadata")
            || f.name
                .strip_suffix(".json")
                .is_some_and(|of| is_picture(of) && named.contains(&(f.dir.as_str(), of)))
    })
}

fn said(v: &Value) -> Option<Said> {
    let s = |k: &str| v[k].as_str().map(str::trim).unwrap_or_default().to_string();
    let when = v.get("photoTakenTime").or_else(|| v.get("creationTime"))?;
    let is = |k: &str| v[k].as_bool().unwrap_or(false);
    let at = &when["timestamp"];
    let place = |k: &str| {
        let (lat, lon) = (v[k]["latitude"].as_f64()?, v[k]["longitude"].as_f64()?);
        // (0, 0 is how Google says it doesn't know)
        (lat != 0.0 || lon != 0.0).then_some((lat, lon))
    };
    Some(Said {
        title: s("title"),
        description: s("description"),
        taken: at
            .as_str()
            .and_then(|t| t.parse().ok())
            .or_else(|| at.as_i64()),
        gps: place("geoData").or_else(|| place("geoDataExif")),
        people: v["people"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|p| p["name"].as_str())
            .map(|n| n.trim().to_string())
            .filter(|n| !n.is_empty())
            .collect(),
        favourite: is("favorited"),
        archived: is("archived"),
        trashed: is("trashed"),
        locked: is("inLockedFolder"),
    })
}

/// `name(2)` as `name` and `(2)`.
fn numbered(name: &str) -> (&str, &str) {
    if let Some(i) = name.rfind('(')
        && let Some(n) = name[i + 1..].strip_suffix(')')
        && !n.is_empty()
        && n.bytes().all(|b| b.is_ascii_digit())
    {
        return name.split_at(i);
    }
    (name, "")
}

/// The picture's name a JSON file's name stands for, as far as it goes: `IMG_1.jpg.supplemental-metadata(2).json` is
/// `IMG_1(2).jpg`. The second is whether it may have been cut short.
fn stands_for(json: &str) -> (String, bool) {
    let base = json
        .strip_suffix(".json")
        .or_else(|| json.strip_suffix(".JSON"))
        .unwrap_or(json);
    let (base, n) = numbered(base);
    // (the longer kind is cut anywhere: `IMG_1.jpg.supplemen`, `IMG_1.jpg.s`)
    let mut of = base;
    if let Some((before, last)) = base.rsplit_once('.')
        && (last.is_empty()
            || ("supplemental-metadata".starts_with(last)
                && (is_picture(before) || is_video(before) || last.len() > 4)))
    {
        of = before;
    }
    let cut = !(is_picture(of) || is_video(of));
    let name = match of.rsplit_once('.') {
        Some((stem, ext)) if !cut && !n.is_empty() => format!("{stem}{n}.{ext}"),
        _ => format!("{of}{n}"),
    };
    (name.to_lowercase(), cut || of.chars().count() > 40)
}

/// What Google adds to the name of an edited copy, in the languages people have reported.
const EDITED: [&str; 14] = [
    "-edited",
    "-bearbeitet",
    "-modifié",
    "-modifie",
    "-editado",
    "-editada",
    "-ha editado",
    "-modificato",
    "-bewerkt",
    "-edytowane",
    "-redigerad",
    "-redigeret",
    "-編集済み",
    "-изменено",
];

/// `Photos from 2023`, in the languages people have reported.
const YEARS: [&str; 15] = [
    "photos from",
    "photos de",
    "fotos von",
    "fotos aus",
    "fotos de",
    "foto dal",
    "foto del",
    "foto's uit",
    "foton från",
    "billeder fra",
    "bilder fra",
    "zdjęcia z",
    "valokuvat vuodelta",
    "фото за",
    "фотографии за",
];

/// The words before a year at a name's end.
fn before_year(name: &str) -> Option<String> {
    let cut = name.len().checked_sub(4)?;
    let (words, year) = (name.get(..cut)?, name.get(cut..)?);
    let y: u32 = year.parse().ok()?;
    (1800..2200)
        .contains(&y)
        .then(|| words.trim().to_lowercase())
}

/// Folders that are a year of everything rather than an album: known words, or the same ones before several years.
fn years(folders: &HashSet<String>) -> HashSet<String> {
    let mut by: HashMap<String, Vec<&String>> = HashMap::new();
    for f in folders {
        let last = f.rsplit('/').next().unwrap_or_default();
        if let Some(words) = before_year(last) {
            by.entry(words).or_default().push(f);
        } else if last
            .get(..4)
            .and_then(|y| y.parse::<u32>().ok())
            .is_some_and(|y| (1800..2200).contains(&y))
            && last.get(4..).is_some_and(|r| r.contains('写'))
        {
            by.entry("写".into()).or_default().push(f);
        }
    }
    by.into_iter()
        .filter(|(words, of)| YEARS.contains(&words.as_str()) || words == "写" || of.len() >= 4)
        .flat_map(|(_, of)| of.into_iter().cloned())
        .collect()
}

/// The zip files of a set that aren't there: what's missing below the highest number.
fn gaps(names: &[String]) -> Vec<String> {
    let mut sets: HashMap<&str, HashSet<usize>> = HashMap::new();
    for n in names {
        let n = n.rsplit('/').next().unwrap_or_default();
        if let Some(stem) = n.strip_suffix(".zip")
            && let Some((set, part)) = stem.rsplit_once('-')
            && set.to_lowercase().starts_with("takeout-")
            && let Ok(part) = part.get(..3).unwrap_or(part).parse()
        {
            sets.entry(set).or_default().insert(part);
        }
    }
    let mut out: Vec<String> = sets
        .into_iter()
        .flat_map(|(set, have)| {
            let last = have.iter().copied().max().unwrap_or(0).min(9999);
            (1..last)
                .filter(|n| !have.contains(n))
                .map(|n| format!("{set}-{n:03}.zip"))
                .collect::<Vec<_>>()
        })
        .collect();
    out.sort();
    out
}

/// The video of a Pixel's motion photo has an ending of its own.
fn motion(name: &str) -> bool {
    let ext = split(name).1;
    ext == "mp" || ext.starts_with("mp~")
}

pub(crate) fn plan(e: &mut Export, found: Vec<Found>) -> Result<Plan, String> {
    let mut plan = Plan {
        parts_missing: gaps(&e.names),
        google: true,
        ..Plan::default()
    };
    if let Some(t) = found.iter().find(|f| {
        [".tgz", ".tar.gz", ".tar"]
            .iter()
            .any(|x| f.name.to_lowercase().ends_with(x))
    }) {
        return Err(format!(
            "{} is packed another way. Unpack it first and show Fusion the folder, or ask Google for .zip files.",
            t.name
        ));
    }
    // a zip holds other Google things too when more than photos were asked for: only what's beside photos is looked at
    let photos: HashSet<String> = found
        .iter()
        .filter(|f| is_picture(&f.name) || is_video(&f.name))
        .map(|f| folder(&f.dir))
        .collect();
    // where Google Photos is (`Google Photos`, `Google Fotos`), when it says
    let home = photos
        .iter()
        .filter_map(|f| f.split_once('/').map(|(a, _)| a.to_string()))
        .find(|a| {
            let a = a.to_lowercase();
            a.contains("google") && !a.contains("drive")
        });
    let ours = |dir: &str| {
        home.as_ref()
            .is_none_or(|h| dir == h || dir.starts_with(&format!("{h}/")))
    };
    let mut files: Vec<(String, Found)> = Vec::new();
    let mut about: Vec<(String, String, Said)> = Vec::new();
    let mut titles: HashMap<String, String> = HashMap::new();
    for f in found {
        let dir = folder(&f.dir);
        if !ours(&dir) {
            continue;
        }
        if split(&f.name).1 == "json" {
            let Ok(v) = serde_json::from_slice::<Value>(&e.text(&f)?) else {
                continue;
            };
            if let Some(s) = said(&v) {
                about.push((dir, f.name, s));
            } else if let Some(t) = v["title"].as_str().map(str::trim).filter(|t| !t.is_empty()) {
                titles.insert(dir, t.to_string());
            }
        } else if is_picture(&f.name) || is_video(&f.name) || motion(&f.name) {
            files.push((dir, f));
        } else if home.is_some() && dir.contains('/') {
            // (anything else put in an album: brought, and counted)
            files.push((dir, f));
        }
    }
    let folders: HashSet<String> = files
        .iter()
        .map(|f| f.0.clone())
        .chain(titles.keys().cloned())
        .collect();
    let years = years(&folders);
    let album = |dir: &str| -> Option<String> {
        if years.contains(dir) || !titles.contains_key(dir) {
            return None;
        }
        titles.get(dir).cloned()
    };
    plan.listed = about.len();

    // each JSON with its picture: by its whole name in that folder, else by as much of it as was kept
    let mut at: HashMap<(String, String), usize> = HashMap::new();
    let mut inside: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, (dir, f)) in files.iter().enumerate() {
        at.insert((dir.clone(), f.name.to_lowercase()), i);
        inside.entry(dir.clone()).or_default().push(i);
    }
    let mut of: HashMap<usize, Said> = HashMap::new();
    let mut lost: Vec<(String, Said)> = Vec::new();
    about.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
    for (dir, json, s) in about {
        let (name, cut) = stands_for(&json);
        let mut i = at.get(&(dir.clone(), name.clone())).copied();
        if i.is_none() && cut {
            let (start, n) = numbered(&name);
            let like: Vec<usize> = inside
                .get(&dir)
                .into_iter()
                .flatten()
                .copied()
                .filter(|i| {
                    let whole = files[*i].1.name.to_lowercase();
                    let stem = split(&whole).0;
                    let (stem, m) = numbered(stem);
                    !of.contains_key(i)
                        && m == n
                        && edited(stem).is_none()
                        && (whole.starts_with(start) || start.starts_with(stem))
                        && stem.len() >= 20
                })
                .collect();
            // (a Live Photo's picture and video both fit: the picture)
            i = like
                .iter()
                .copied()
                .find(|i| is_picture(&files[*i].1.name))
                .or_else(|| like.first().copied());
        }
        if i.is_none() {
            // a name Google changed in the file and not in the JSON
            i = at
                .get(&(dir.clone(), s.title.to_lowercase()))
                .copied()
                .filter(|i| !of.contains_key(i));
        }
        match i {
            Some(i) => {
                of.insert(i, s);
            }
            None => lost.push((dir, s)),
        }
    }

    // files that belong to another: an edited copy, a Live or motion photo's video
    let mut into: HashMap<usize, (usize, Role)> = HashMap::new();
    for (i, (dir, f)) in files.iter().enumerate() {
        let low = f.name.to_lowercase();
        let (stem, ext) = split(&low);
        let (plain, n) = numbered(stem);
        if let Some(first) = edited(plain) {
            let first = format!("{first}{n}");
            let main = at
                .get(&(dir.clone(), format!("{first}.{ext}")))
                .or_else(|| {
                    // (an edited HEIC comes as a JPEG)
                    inside.get(dir)?.iter().find(|j| {
                        let o = files[**j].1.name.to_lowercase();
                        is_picture(&o) == is_picture(&low) && split(&o).0 == first
                    })
                });
            if let Some(main) = main.copied().filter(|m| *m != i) {
                into.insert(main, (i, Role::Before));
            }
        }
    }
    for (i, (dir, f)) in files.iter().enumerate() {
        if of.contains_key(&i) || into.contains_key(&i) {
            continue;
        }
        let low = f.name.to_lowercase();
        let (stem, ext) = split(&low);
        if !motion(&f.name) && !["mov", "mp4"].contains(&ext.as_str()) {
            continue;
        }
        let Some(p) = inside.get(dir).and_then(|all| {
            all.iter().copied().find(|j| {
                let o = files[*j].1.name.to_lowercase();
                // (`PXL_1.MP.jpg` with `PXL_1.MP`)
                *j != i && is_picture(&o) && (split(&o).0 == stem || split(&o).0 == low)
            })
        }) else {
            continue;
        };
        // the picture as the person sees it: the edited one, when there's one
        let p = into
            .get(&p)
            .filter(|(_, r)| *r == Role::Before)
            .map_or(p, |(q, _)| *q);
        into.insert(i, (p, Role::Live));
    }

    // an edited picture has what's said of the one it was made from
    for (main, (copy, role)) in &into {
        if *role == Role::Before
            && !of.contains_key(copy)
            && let Some(s) = of.get(main).cloned()
        {
            of.insert(*copy, s);
        }
    }

    let mut all: Vec<Option<Whole>> = Vec::with_capacity(files.len());
    for (i, (dir, f)) in files.into_iter().enumerate() {
        let s = of.remove(&i).unwrap_or_default();
        // its whole name, where Google cut the file's
        let mut name = f.name.clone();
        if name.chars().count() >= 47
            && split(&s.title).1 == split(&name).1
            && s.title.starts_with(numbered(split(&name).0).0)
        {
            name.clone_from(&s.title);
        }
        if motion(&name) {
            name.push_str(".mp4");
        }
        all.push(Some(Whole {
            marks: vec![(f.size, f.mark)],
            zipped: matches!(f.from, From::Zip(..)),
            thing: Thing {
                key: format!("{dir}/{} {:x}-{:x}", f.name, f.size, f.mark),
                taken: s.taken,
                favourite: s.favourite,
                hidden: s.locked,
                deleted: s.trashed,
                archived: s.archived,
                other: !is_picture(&name) && !is_video(&name),
                albums: album(&dir).into_iter().collect(),
                gps: s.gps,
                description: s.description,
                people: s.people,
                parts: vec![Part {
                    role: Role::Main,
                    name,
                    size: Some(f.size),
                    from: f.from,
                    unsure: false,
                }],
                rows: Vec::new(),
            },
        }));
    }
    let mut join: Vec<(usize, (usize, Role))> = into.into_iter().collect();
    join.sort_by_key(|j| j.0);
    for (i, (to, role)) in join {
        if let Some(mut w) = all[i].take() {
            if let Some(t) = all.get_mut(to).and_then(Option::as_mut) {
                let mut part = w.thing.parts.remove(0);
                part.role = role;
                t.marks.append(&mut w.marks);
                t.thing.parts.push(part);
            } else {
                all[i] = Some(w);
            }
        }
    }

    // a picture in an album is in its year's folder too: the same bytes, by the zip's own checksum, are one picture
    let mut same: HashMap<(String, Vec<(u64, u64)>), usize> = HashMap::new();
    for w in all.into_iter().flatten() {
        let mut marks = w.marks;
        marks.sort_unstable();
        let name = w.thing.parts[0].name.to_lowercase();
        if w.zipped
            && let Some(i) = same.get(&(name.clone(), marks.clone()))
        {
            plan.things[*i].join(w.thing);
            continue;
        }
        same.insert((name, marks), plan.things.len());
        plan.things.push(w.thing);
    }
    plan.albums = plan
        .things
        .iter()
        .flat_map(|t| &t.albums)
        .collect::<HashSet<_>>()
        .len();
    // told about in an album and there under its year: it isn't missing, and it's in that album
    let mut by_title: HashMap<(String, Option<i64>), usize> = HashMap::new();
    for (i, t) in plan.things.iter().enumerate() {
        by_title.insert((t.parts[0].name.to_lowercase(), t.taken), i);
    }
    for (dir, s) in lost {
        match by_title.get(&(s.title.to_lowercase(), s.taken)) {
            Some(i) => {
                if let Some(a) = album(&dir)
                    && !plan.things[*i].albums.contains(&a)
                {
                    plan.things[*i].albums.push(a);
                }
            }
            None if !s.trashed => plan.missing.push(s.title),
            None => {}
        }
    }
    plan.missing.sort();
    plan.missing.dedup();
    Ok(plan)
}

struct Whole {
    thing: Thing,
    /// Size and checksum of each of its files.
    marks: Vec<(u64, u64)>,
    zipped: bool,
}

/// What an edited copy is a copy of.
fn edited(stem: &str) -> Option<&str> {
    EDITED.iter().find_map(|e| stem.strip_suffix(e))
}
