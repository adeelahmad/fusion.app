//! Duplicates across the library (pytts/dedup.py): recordings that are the same file, the same sound once
//! decoded, or whose transcripts say the same thing - over the whole library, a search's results, or some
//! collections.
//!
//! Transcripts are compared word for word (the share of words that line up, in order: 1.0 is the same
//! text, as difflib's ratio). Pairs at dedup_same or more are duplicates: each group keeps one (transcribed,
//! not a copy of another's transcript, edited by hand, then the oldest). Pairs from dedup_review up to it
//! are to look at side by side. "Not duplicates" is remembered.
//!
//! A hidden duplicate stays in the catalogue with what it's a duplicate of (media_dupes); its class is
//! 'duplicate' while it's hidden, so it's left out as music is. Undo puts it back as it was.
//!
//! Pairs worth comparing are found without comparing every pair: each transcript's word pairs as a
//! MinHash signature (blake2b of each pair, the same 60 permutations as the original: its numpy draws,
//! folded to 32 bits, are the constants here), in buckets by bands of it.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use indexmap::IndexMap;
use pycompat::difflib::SequenceMatcher;
use pycompat::{Dict, Py};

use crate::db;
use crate::py::{dict, float, int, list, s};

pub const PERMS: usize = 60;
pub const BANDS: usize = 20;
pub const ROWS: usize = PERMS / BANDS;
/// Signatures agreeing less than this aren't compared.
pub const ESTIMATE: f64 = 0.25;
/// Nor recordings one of which is less than this share of the other's length.
pub const LENGTH: f64 = 0.6;
pub const MAX_PAIRS: usize = 200_000;
const MASK: u64 = (1 << 61) - 1;
// numpy.random.default_rng(20261130).integers(1, MASK, 60) and (0, MASK, 60), each & 0xFFFFFFFF
const A32: [u64; 60] = [
    430478700, 1309500021, 3707622905, 489899411, 386393513, 854177056, 1817519939, 3167507790,
    1329914028, 824782099, 264322615, 961583142, 422521050, 2441865713, 1104273398, 1581883401,
    2610623540, 1702525677, 2979200194, 3439068647, 2680889857, 3672824157, 3133011800, 103767737,
    1453336103, 1049248250, 3534250921, 2169760166, 728786295, 1045036062, 2806260422, 3969958095,
    2332435135, 101569290, 1882589741, 319906384, 3124160612, 1621288375, 3951426971, 3575359373,
    2206933324, 3276713154, 1050096611, 2277548653, 4046679995, 754994626, 3141398166, 1937351378,
    2308056166, 342350072, 1737472721, 727813977, 1922258291, 1411641903, 1467142806, 3793624881,
    2215581133, 1047210902, 2803625381, 3220172021,
];
const B32: [u64; 60] = [
    3179251119, 3477872261, 3688033886, 2408759470, 110483097, 3918631222, 1703420605, 2472093903,
    3026754, 4259433102, 1221205102, 3371068164, 1893134877, 2169789193, 286722177, 891535141,
    1710231643, 712223709, 2545144403, 384845296, 1421331696, 212303374, 903684312, 2012961773,
    3491862807, 1813348211, 899683943, 3052004623, 2946157887, 1013302238, 2084878830, 2850236320,
    1522117375, 3116253559, 2911181993, 2216040917, 3746890490, 1731747267, 3812504216, 1590992683,
    802067633, 3358421321, 2708091625, 1767840039, 927396457, 559098976, 3806578170, 1902688321,
    1122649539, 1282728311, 3981311347, 346425983, 3002128868, 1536807955, 2057702855, 3699523548,
    417539081, 2417569999, 663923458, 93230354,
];

/// The words of a text: NFKC, case folded, runs of letters and numbers.
pub fn words(text: &str) -> Vec<String> {
    let folded = pycompat::casefold(&pycompat::nfkc(text));
    let mut out = Vec::new();
    let mut cur = String::new();
    for ch in folded.chars() {
        if pycompat::is_word(ch) && ch != '_' {
            cur.push(ch);
        } else if !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// MinHash over the transcript's word pairs (None: too short to say).
pub fn signature(ws: &[String]) -> Option<[u64; PERMS]> {
    use blake2::Blake2bVar;
    use blake2::digest::{Update, VariableOutput};
    if ws.len() < 8 {
        return None;
    }
    let grams: HashSet<String> = ws
        .windows(2)
        .map(|p| format!("{} {}", p[0], p[1]))
        .collect();
    let mut out = [u64::MAX; PERMS];
    for g in &grams {
        let mut hasher = Blake2bVar::new(8).ok()?;
        hasher.update(g.as_bytes());
        let mut buf = [0u8; 8];
        hasher.finalize_variable(&mut buf).ok()?;
        let h = u64::from_le_bytes(buf) & MASK;
        let h32 = (h ^ (h >> 32)) & 0xFFFF_FFFF;
        for p in 0..PERMS {
            let v = (h32 * A32[p] + B32[p]) % MASK;
            if v < out[p] {
                out[p] = v;
            }
        }
    }
    Some(out)
}

/// Pairs worth comparing: sharing a bucket, of about the same length, signatures agreeing enough.
pub fn candidates(
    sigs: &IndexMap<i64, [u64; PERMS]>,
    lengths: &HashMap<i64, usize>,
) -> Vec<(i64, i64, f64)> {
    let mut buckets: IndexMap<(usize, [u64; ROWS]), Vec<i64>> = IndexMap::new();
    for (mid, sig) in sigs {
        for b in 0..BANDS {
            let mut key = [0u64; ROWS];
            key.copy_from_slice(&sig[b * ROWS..(b + 1) * ROWS]);
            buckets.entry((b, key)).or_default().push(*mid);
        }
    }
    let mut seen: HashSet<(i64, i64)> = HashSet::new();
    let mut out = Vec::new();
    for ids in buckets.values() {
        if ids.len() < 2 || ids.len() > 500 {
            continue; // (a bucket everyone is in says nothing)
        }
        for i in 0..ids.len() {
            for j in i + 1..ids.len() {
                let (a, b) = (ids[i].min(ids[j]), ids[i].max(ids[j]));
                if !seen.insert((a, b)) {
                    continue;
                }
                let (la, lb) = (lengths[&a], lengths[&b]);
                #[expect(
                    clippy::cast_precision_loss,
                    reason = "word counts, as Python compares them"
                )]
                let (fa, fb) = (la as f64, lb as f64);
                if fa.min(fb) < LENGTH * fa.max(fb) {
                    continue;
                }
                let same = sigs[&a]
                    .iter()
                    .zip(sigs[&b].iter())
                    .filter(|(x, y)| x == y)
                    .count();
                #[expect(clippy::cast_precision_loss, reason = "at most 60")]
                let est = same as f64 / PERMS as f64;
                if est >= ESTIMATE {
                    out.push((a, b, est));
                }
                if out.len() >= MAX_PAIRS {
                    return out;
                }
            }
        }
    }
    out
}

/// The share of words that line up, in order (1.0: the same words).
pub fn similarity(a: &[String], b: &[String]) -> f64 {
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    let mut sm = SequenceMatcher::new(a, b, a.len() + b.len() > 6000);
    if sm.real_quick_ratio() < 0.3 || sm.quick_ratio() < 0.3 {
        return sm.quick_ratio();
    }
    sm.ratio()
}

fn g<'a>(r: &'a Dict, k: &str) -> &'a Py {
    r.get_str(k).unwrap_or(&Py::None)
}

fn id_of(r: &Dict) -> i64 {
    crate::py::py_int(g(r, "id")).unwrap_or(0)
}

/// Which of a group stays: transcribed, its own transcript (not a copy of another's), edited by hand,
/// oldest.
fn keeper_order(r: &Dict) -> (bool, bool, bool, i64) {
    (
        !matches!(g(r, "kind"), Py::Str(k) if k == "ok"),
        !matches!(g(r, "reused_from"), Py::None),
        !g(r, "edited").truthy(),
        id_of(r),
    )
}

pub fn item(r: &Dict) -> Py {
    let mut out = Dict::new();
    for k in [
        "id",
        "name",
        "title",
        "dir",
        "dated",
        "duration",
        "size",
        "kind",
        "reused_from",
        "edited",
    ] {
        out.insert(s(k), g(r, k).clone());
    }
    Py::Dict(out)
}

fn qmarks(n: usize) -> String {
    vec!["?"; n].join(", ")
}

/// The recordings to look at: transcribed, not set apart (music, hidden duplicates); all, or of these.
pub fn transcribed(st: &Store, ids: Option<&[i64]>) -> Result<Vec<Dict>> {
    let (cond, args): (String, Vec<Py>) = match ids {
        None => (String::new(), Vec::new()),
        Some([]) => return Ok(Vec::new()),
        Some(ids) => (
            format!(" AND m.id IN ({})", qmarks(ids.len())),
            ids.iter().map(|i| int(*i)).collect(),
        ),
    };
    db::all(
        st,
        &format!(
            "SELECT m.id, m.name, m.title, m.dir, m.dated, m.duration, m.size, m.content_key, m.audio_key, r.kind, \
             r.reused_from, r.edited FROM media m JOIN results r ON r.media_id = m.id WHERE r.kind IN ('ok', \
             'english') AND m.id NOT IN {}{cond} ORDER BY m.id",
            fusion_catalogue::MUSIC
        ),
        &args,
    )
}

pub fn texts(st: &Store, ids: &[i64]) -> Result<IndexMap<i64, Vec<String>>> {
    let mut out: IndexMap<i64, Vec<String>> = ids.iter().map(|i| (*i, Vec::new())).collect();
    for part in ids.chunks(400) {
        let rows = db::rows(
            st,
            &format!(
                "SELECT media_id, text FROM segments WHERE media_id IN ({}) ORDER BY media_id, idx",
                qmarks(part.len())
            ),
            &part.iter().map(|i| int(*i)).collect::<Vec<_>>(),
        )?;
        for r in rows {
            let mid = crate::py::py_int(&r[0]).unwrap_or(0);
            let text = match &r[1] {
                Py::Str(t) => t.clone(),
                Py::None => String::new(),
                other => other.to_str(),
            };
            out.entry(mid).or_default().extend(words(&text));
        }
    }
    Ok(out)
}

pub fn distinct_pairs(st: &Store) -> Result<HashSet<(i64, i64)>> {
    Ok(db::rows(
        st,
        "SELECT a, b FROM dupe_pairs WHERE verdict = 'distinct'",
        &[],
    )?
    .iter()
    .map(|r| {
        (
            crate::py::py_int(&r[0]).unwrap_or(0),
            crate::py::py_int(&r[1]).unwrap_or(0),
        )
    })
    .collect())
}

/// Duplicates among these recordings (all transcribed ones when None): `{groups: [{keep, copies, items,
/// scores}], maybe: [{a, b, score, how, keep, items}], ...}`.
pub fn scan(
    st: &Store,
    ids: Option<&[i64]>,
    same: f64,
    review: f64,
    log: &dyn Fn(&str),
    progress: &dyn Fn(usize, usize),
) -> Result<Py> {
    let t0 = fusion_catalogue::clock::time();
    let rows = transcribed(st, ids)?;
    let info: IndexMap<i64, &Dict> = rows.iter().map(|r| (id_of(r), r)).collect();
    let told_apart = distinct_pairs(st)?;
    let mut pairs: IndexMap<(i64, i64), (f64, String)> = IndexMap::new();
    // the same file, the same sound: duplicates whatever the transcripts say
    for key in ["content_key", "audio_key"] {
        let mut by: IndexMap<String, Vec<i64>> = IndexMap::new();
        for r in &rows {
            let v = g(r, key);
            if v.truthy() {
                by.entry(v.to_str()).or_default().push(id_of(r));
            }
        }
        for group in by.values() {
            for i in 0..group.len() {
                for j in i + 1..group.len() {
                    let (a, b) = (group[i].min(group[j]), group[i].max(group[j]));
                    let how = if key == "content_key" {
                        "same file"
                    } else {
                        "same sound"
                    };
                    pairs.insert((a, b), (1.0, how.into()));
                }
            }
        }
    }
    log(&format!("reading {} transcripts", rows.len()));
    let ids_here: Vec<i64> = rows.iter().map(id_of).collect();
    let words_of = texts(st, &ids_here)?;
    let sigs: IndexMap<i64, [u64; PERMS]> = words_of
        .iter()
        .filter_map(|(mid, ws)| signature(ws).map(|s| (*mid, s)))
        .collect();
    let lengths: HashMap<i64, usize> = words_of.iter().map(|(m, ws)| (*m, ws.len())).collect();
    let cands = candidates(&sigs, &lengths);
    log(&format!(
        "comparing {} pairs of transcripts that look alike",
        cands.len()
    ));
    for (n, (a, b, _)) in cands.iter().enumerate() {
        if pairs.contains_key(&(*a, *b)) || told_apart.contains(&(*a, *b)) {
            continue;
        }
        let score = similarity(&words_of[a], &words_of[b]);
        if score >= review {
            let how = if score >= 0.9999 {
                "same words"
            } else {
                "alike"
            };
            pairs.insert((*a, *b), (pycompat::round_float(score, 4), how.into()));
        }
        if n % 20 == 0 {
            progress(n, cands.len());
        }
    }
    progress(cands.len(), cands.len());
    // duplicates: grouped (union of the pairs at `same` or more); the rest to look at
    let mut up: HashMap<i64, i64> = HashMap::new();
    fn top(up: &mut HashMap<i64, i64>, mut i: i64) -> i64 {
        while up.get(&i).copied().unwrap_or(i) != i {
            let parent = up[&i];
            let grand = up.get(&parent).copied().unwrap_or(parent);
            up.insert(i, grand);
            i = grand;
        }
        i
    }
    let mut sorted: Vec<_> = pairs.iter().collect();
    sorted.sort_by(|x, y| x.0.cmp(y.0));
    let mut maybe: Vec<(f64, Py, i64, i64)> = Vec::new();
    for ((a, b), (score, how)) in sorted {
        if told_apart.contains(&(*a, *b)) {
            continue;
        }
        if *score >= same {
            let (ra, rb) = (top(&mut up, *a), top(&mut up, *b));
            if ra != rb {
                up.insert(ra.max(rb), ra.min(rb));
            }
        } else {
            let (ia, ib) = (info[a], info[b]);
            let keep = if keeper_order(ia) <= keeper_order(ib) {
                id_of(ia)
            } else {
                id_of(ib)
            };
            maybe.push((
                *score,
                dict([
                    ("a", int(*a)),
                    ("b", int(*b)),
                    ("score", float(*score)),
                    ("how", s(how.as_str())),
                    ("keep", int(keep)),
                    ("items", list(vec![item(ia), item(ib)])),
                ]),
                *a,
                *b,
            ));
        }
    }
    let mut members: IndexMap<i64, Vec<&Dict>> = IndexMap::new();
    for ((a, b), (score, _)) in &pairs {
        if *score >= same && !told_apart.contains(&(*a, *b)) {
            for x in [*a, *b] {
                let root = top(&mut up, x);
                members.entry(root).or_default();
            }
        }
    }
    for (x, r) in &info {
        let root = top(&mut up, *x);
        if let Some(ms) = members.get_mut(&root)
            && !ms.iter().any(|m| id_of(m) == *x)
        {
            ms.push(r);
        }
    }
    let mut groups: Vec<(i64, Py, Vec<i64>)> = Vec::new();
    for ms in members.values_mut() {
        if ms.len() < 2 {
            continue;
        }
        ms.sort_by_key(|m| keeper_order(m));
        let keep = id_of(ms[0]);
        let mut best = Dict::new();
        for m in &ms[1..] {
            let mid = id_of(m);
            let (a, b) = (keep.min(mid), keep.max(mid));
            let got = pairs.get(&(a, b)).cloned().unwrap_or_else(|| {
                // (in the group through another copy)
                pairs
                    .iter()
                    .find(|((x, y), (sc, _))| (*x == mid || *y == mid) && *sc >= same)
                    .map_or((same, "alike".to_string()), |(_, v)| v.clone())
            });
            best.insert(int(mid), dict([("score", float(got.0)), ("how", s(got.1))]));
        }
        let copies: Vec<i64> = ms[1..].iter().map(|m| id_of(m)).collect();
        groups.push((
            keep,
            dict([
                ("keep", int(keep)),
                ("copies", list(copies.iter().map(|c| int(*c)).collect())),
                ("items", list(ms.iter().map(|m| item(m)).collect())),
                ("scores", Py::Dict(best)),
            ]),
            copies,
        ));
    }
    groups.sort_by_key(|g| g.0);
    let going: HashSet<i64> = groups.iter().flat_map(|g| g.2.iter().copied()).collect();
    maybe.retain(|m| !going.contains(&m.2) && !going.contains(&m.3));
    maybe.sort_by(|x, y| y.0.partial_cmp(&x.0).unwrap_or(std::cmp::Ordering::Equal));
    let copies: usize = groups.iter().map(|g| g.2.len()).sum();
    Ok(dict([
        ("groups", list(groups.into_iter().map(|g| g.1).collect())),
        ("maybe", list(maybe.into_iter().map(|m| m.1).collect())),
        ("copies", int(i64::try_from(copies).unwrap_or(i64::MAX))),
        (
            "recordings",
            int(i64::try_from(rows.len()).unwrap_or(i64::MAX)),
        ),
        (
            "compared",
            int(i64::try_from(cands.len()).unwrap_or(i64::MAX)),
        ),
        ("same", float(same)),
        ("review", float(review)),
        (
            "seconds",
            float(pycompat::round_float(
                fusion_catalogue::clock::time() - t0,
                1,
            )),
        ),
    ]))
}

/// Two transcripts side by side: the stretches that are the same and those that differ, in order.
pub fn compare(st: &Store, a: i64, b: i64) -> Result<Py> {
    let rows = db::all(
        st,
        &format!(
            "SELECT m.id, m.name, m.title, m.dir, m.dated, m.duration, m.size, r.kind, r.reused_from, r.edited, \
             r.language, {} AS class FROM media m LEFT JOIN results r ON r.media_id = m.id WHERE m.id IN (?, ?)",
            crate::audioclass::CLASS
        ),
        &[int(a), int(b)],
    )?;
    let by: HashMap<i64, &Dict> = rows.iter().map(|r| (id_of(r), r)).collect();
    let (Some(left), Some(right)) = (by.get(&a), by.get(&b)) else {
        return Err(PyError::new("LookupError", "no such recording"));
    };
    let mut speakers: HashMap<i64, Vec<Py>> = HashMap::new();
    let mut raw: HashMap<i64, String> = HashMap::new();
    for mid in [a, b] {
        let names = db::rows(
            st,
            "SELECT COALESCE(v.name, sp.label) FROM speakers sp LEFT JOIN voices v ON v.id = sp.voice_id \
             WHERE sp.media_id = ? ORDER BY sp.seconds DESC",
            &[int(mid)],
        )?;
        speakers.insert(
            mid,
            names.into_iter().map(|mut r| r.swap_remove(0)).collect(),
        );
        let lines = db::rows(
            st,
            "SELECT text FROM segments WHERE media_id = ? AND text != '' ORDER BY idx",
            &[int(mid)],
        )?;
        let joined: Vec<String> = lines.iter().map(|r| r[0].to_str()).collect();
        raw.insert(mid, joined.join(" "));
    }
    let ta: Vec<String> = pycompat::split_words(&raw[&a])
        .into_iter()
        .map(str::to_string)
        .collect();
    let tb: Vec<String> = pycompat::split_words(&raw[&b])
        .into_iter()
        .map(str::to_string)
        .collect();
    let ka: Vec<Vec<String>> = ta.iter().map(|w| words(w)).collect();
    let kb: Vec<Vec<String>> = tb.iter().map(|w| words(w)).collect();
    let na: Vec<String> = ka.iter().map(|x| x.join(" ")).collect();
    let nb: Vec<String> = kb.iter().map(|x| x.join(" ")).collect();
    let mut sm = SequenceMatcher::new(&na, &nb, na.len() + nb.len() > 6000);
    let parts: Vec<Py> = sm
        .opcodes()
        .iter()
        .map(|o| {
            dict([
                ("op", s(o.tag.as_str())),
                ("a", s(ta[o.i1..o.i2].join(" "))),
                ("b", s(tb[o.j1..o.j2].join(" "))),
            ])
        })
        .collect();
    let fa: Vec<String> = ka.into_iter().flatten().collect();
    let fb: Vec<String> = kb.into_iter().flatten().collect();
    let score = similarity(&fa, &fb);
    let side = |r: &Dict, mid: i64, n: usize| -> Py {
        let mut out = match item(r) {
            Py::Dict(d) => d,
            _ => Dict::new(),
        };
        out.insert(s("language"), g(r, "language").clone());
        out.insert(s("class"), g(r, "class").clone());
        out.insert(s("speakers"), list(speakers[&mid].clone()));
        out.insert(s("words"), int(i64::try_from(n).unwrap_or(i64::MAX)));
        Py::Dict(out)
    };
    let keep = if keeper_order(left) <= keeper_order(right) {
        a
    } else {
        b
    };
    Ok(dict([
        ("a", side(left, a, ta.len())),
        ("b", side(right, b, tb.len())),
        ("score", float(pycompat::round_float(score, 4))),
        ("parts", list(parts)),
        ("keep", int(keep)),
    ]))
}

/// Hide each copy as a duplicate of what it's kept for: `[{copy, keep, how?, score?}]`.
pub fn hide(st: &Store, pairs: &[(i64, i64, Py, Py)], by: &str) -> Result<i64> {
    let mut n = 0;
    let now = fusion_catalogue::clock::time();
    for (copy, keep, how, score) in pairs {
        if copy == keep {
            continue;
        }
        let row = db::one(
            st,
            "SELECT chosen FROM media_class WHERE media_id = ?",
            &[int(*copy)],
        )?;
        let already = db::one(
            st,
            "SELECT prior FROM media_dupes WHERE media_id = ?",
            &[int(*copy)],
        )?;
        let prior = match (&already, &row) {
            (Some(a), _) => g(a, "prior").clone(),
            (None, Some(r)) => g(r, "chosen").clone(),
            (None, None) => Py::None,
        };
        if db::one(st, "SELECT id FROM media WHERE id = ?", &[int(*copy)])?.is_none() {
            continue;
        }
        let how = if how.truthy() {
            how.to_str()
        } else {
            "alike".into()
        };
        let how: String = how.chars().take(40).collect();
        let by: String = by.chars().take(20).collect();
        db::exec(
            st,
            "INSERT INTO media_dupes(media_id, of_id, how, score, by, at, prior) VALUES (?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT(media_id) DO UPDATE SET of_id = excluded.of_id, how = excluded.how, score = \
             excluded.score, by = excluded.by, at = excluded.at",
            &[
                int(*copy),
                int(*keep),
                s(how),
                score.clone(),
                s(by),
                float(now),
                prior,
            ],
        )?;
        db::exec(
            st,
            "INSERT INTO media_class(media_id, chosen, chosen_at) VALUES (?, 'duplicate', ?) ON \
             CONFLICT(media_id) DO UPDATE SET chosen = 'duplicate', chosen_at = excluded.chosen_at",
            &[int(*copy), float(now)],
        )?;
        for table in ["kg_evidence", "kg_claims", "kg_files"] {
            // out of the graph (built again if it's put back)
            db::exec(
                st,
                &format!("DELETE FROM {table} WHERE media_id = ?"),
                &[int(*copy)],
            )?;
        }
        n += 1;
    }
    db::commit(st)?;
    Ok(n)
}

/// Put hidden duplicates back as they were (these, or all).
pub fn undo(st: &Store, ids: Option<&[i64]>) -> Result<i64> {
    let rows = match ids {
        None => db::all(st, "SELECT media_id, prior FROM media_dupes", &[])?,
        Some([]) => return Ok(0),
        Some(ids) => db::all(
            st,
            &format!(
                "SELECT media_id, prior FROM media_dupes WHERE media_id IN ({})",
                qmarks(ids.len())
            ),
            &ids.iter().map(|i| int(*i)).collect::<Vec<_>>(),
        )?,
    };
    for r in &rows {
        let prior = g(r, "prior").clone();
        let at = if prior.truthy() {
            float(fusion_catalogue::clock::time())
        } else {
            Py::None
        };
        db::exec(
            st,
            "UPDATE media_class SET chosen = ?, chosen_at = ? WHERE media_id = ?",
            &[prior, at, g(r, "media_id").clone()],
        )?;
        db::exec(
            st,
            "DELETE FROM media_dupes WHERE media_id = ?",
            &[g(r, "media_id").clone()],
        )?;
    }
    db::commit(st)?;
    Ok(i64::try_from(rows.len()).unwrap_or(i64::MAX))
}

/// These pairs aren't duplicates: not asked about again.
pub fn tell_apart(st: &Store, pairs: &[(i64, i64)]) -> Result<i64> {
    let mut n = 0;
    for (a, b) in pairs {
        let (a, b) = ((*a).min(*b), (*a).max(*b));
        if a == b {
            continue;
        }
        db::exec(
            st,
            "INSERT INTO dupe_pairs(a, b, verdict, at) VALUES (?, ?, 'distinct', ?) ON CONFLICT(a, b) DO UPDATE \
             SET verdict = 'distinct', at = excluded.at",
            &[int(a), int(b), float(fusion_catalogue::clock::time())],
        )?;
        n += 1;
    }
    db::commit(st)?;
    Ok(n)
}

/// The hidden duplicates, newest first, with what each is a duplicate of.
pub fn hidden(st: &Store) -> Result<Vec<Dict>> {
    db::all(
        st,
        "SELECT d.media_id AS id, m.name, m.title, m.dated, m.duration, d.of_id, o.name AS of_name, o.title AS \
         of_title, d.how, d.score, d.by, d.at FROM media_dupes d JOIN media m ON m.id = d.media_id LEFT JOIN \
         media o ON o.id = d.of_id ORDER BY d.at DESC, d.media_id",
        &[],
    )
}

/// Whether a recording is hidden as a duplicate, and of what.
pub fn of(st: &Store, media_id: i64) -> Result<Option<Dict>> {
    db::one(
        st,
        "SELECT d.media_id AS id, d.of_id, o.name AS of_name, o.title AS of_title, d.how, d.score, d.by, d.at \
         FROM media_dupes d LEFT JOIN media o ON o.id = d.of_id WHERE d.media_id = ?",
        &[int(media_id)],
    )
}

/// What the AI is told when asked about a pair.
pub const JUDGE: &str = "Two transcripts of recordings follow, A and B, with what's known about each. Say whether they are the
same conversation: one recorded twice (two phones, a copy, a re-encoding), or transcribed twice - not two different
conversations about the same things. Small differences in wording, spelling (Roman Urdu is spelled many ways),
speaker labels and where it starts or ends are expected of the same conversation.

Answer with JSON only: {\"same\": true or false, \"confidence\": 0 to 1, \"keep\": \"A\" or \"B\" (the better one to keep:
complete, better transcribed, the original), \"why\": \"one or two sentences\"}.";

fn excerpt(text: &str, limit: usize) -> String {
    let n = text.chars().count();
    if n <= limit {
        return text.to_string();
    }
    let half = limit / 2;
    let head: String = text.chars().take(half).collect();
    let tail: String = text.chars().skip(n - half).collect();
    format!("{head}\n[...]\n{tail}")
}

fn side(name: &str, r: &Py, text: &str) -> String {
    let get = |k: &str| crate::py::get_or_none(r, k).clone();
    let title = if get("title").truthy() {
        get("title")
    } else {
        get("name")
    };
    let duration = if get("duration").truthy() {
        crate::py::number(&get("duration")).unwrap_or(0.0)
    } else {
        0.0
    };
    let speakers: Vec<String> = match get("speakers") {
        Py::List(v) => v.iter().map(Py::to_str).collect(),
        _ => Vec::new(),
    };
    let mut facts = vec![
        format!("name: {}", title.to_str()),
        format!(
            "length: {} min",
            pycompat::float_repr(pycompat::round_float(duration / 60.0, 1))
        ),
        format!("words: {}", get("words").to_str()),
        format!(
            "speakers: {}",
            if speakers.is_empty() {
                "unknown".to_string()
            } else {
                speakers.join(", ")
            }
        ),
    ];
    if get("dated").truthy()
        && let Some(t) = crate::py::number(&get("dated"))
        && let Ok(m) = pycompat::datetime::fromtimestamp(t)
    {
        facts.push(format!(
            "date: {:04}-{:02}-{:02} {:02}:{:02}",
            m.year, m.month, m.day, m.hour, m.minute
        ));
    }
    format!("## {name}\n{}\n\n{}", facts.join("; "), excerpt(text, 9000))
}

/// The AI's verdict on a pair (compare's answer): `{a, b, same, confidence, keep: id, why}`.
pub fn judge(client: &mut crate::llm::Client, pair: &Py) -> Result<Py> {
    let (a, b) = (
        crate::py::get_or_none(pair, "a"),
        crate::py::get_or_none(pair, "b"),
    );
    let parts = match crate::py::get_or_none(pair, "parts") {
        Py::List(v) => v.clone(),
        _ => Vec::new(),
    };
    let joined = |k: &str| -> String {
        parts
            .iter()
            .map(|p| crate::py::get_or_none(p, k).to_str())
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    };
    let (ta, tb) = (joined("a"), joined("b"));
    let messages = [
        dict([("role", s("system")), ("content", s(JUDGE))]),
        dict([
            ("role", s("user")),
            (
                "content",
                s(format!("{}\n\n{}", side("A", a, &ta), side("B", b, &tb))),
            ),
        ]),
    ];
    let reply = client.chat(
        &messages,
        None,
        None,
        Some(400),
        Some(0.0),
        "Duplicates: are these the same?",
    )?;
    let text = pycompat::strip(&reply.content).to_string();
    let found = match (text.find('{'), text.rfind('}')) {
        (Some(i), Some(j)) if j > i => Some(&text[i..=j]),
        _ => None,
    };
    let doc = match pycompat::json_loads(found.unwrap_or(&text)) {
        Ok(Py::Dict(d)) => d,
        Ok(_) => {
            return Err(PyError::new(
                "AttributeError",
                "the AI's answer isn't a JSON object",
            ));
        }
        Err(_) => {
            let head: String = text.chars().take(200).collect();
            return Err(PyError::new(
                "ValueError",
                format!("the AI's answer wasn't JSON: {head}"),
            ));
        }
    };
    let id = |v: &Py| crate::py::get_or_none(v, "id").clone();
    let keep_a = doc
        .get_str("keep")
        .map_or_else(|| "A".to_string(), Py::to_str)
        .trim()
        .to_uppercase()
        .starts_with('A');
    let confidence = doc
        .get_str("confidence")
        .map_or(Ok(0.5), crate::py::py_float)
        .map_or(0.5, |c| c.clamp(0.0, 1.0));
    let why: String = match doc.get_str("why") {
        Some(v) if v.truthy() => v.to_str().chars().take(500).collect(),
        _ => String::new(),
    };
    Ok(dict([
        ("a", id(a)),
        ("b", id(b)),
        (
            "same",
            Py::Bool(doc.get_str("same").is_some_and(Py::truthy)),
        ),
        ("confidence", float(confidence)),
        ("keep", if keep_a { id(a) } else { id(b) }),
        ("why", s(why)),
    ]))
}

/// After a hide or an undo: collections brought up to date (what's hidden leaves them).
pub fn refresh(st: &Arc<Store>) {
    crate::collect::up_to_date(st, 5.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ws(t: &str) -> Vec<String> {
        words(t)
    }

    #[test]
    fn words_as_the_original() {
        assert_eq!(
            ws("Party_ki BAAT, ﬁne! 12x"),
            vec!["party", "ki", "baat", "fine", "12x"]
        );
        assert_eq!(ws("Straße"), vec!["strasse"]);
    }

    #[test]
    fn alike_transcripts_share_buckets() {
        let base: Vec<String> = (0..120).map(|i| format!("w{}", i % 37 + i / 5)).collect();
        let mut other = base.clone();
        other[10] = "changed".into();
        other[70] = "also".into();
        let (sa, sb) = (signature(&base).unwrap(), signature(&other).unwrap());
        let agree = sa.iter().zip(sb.iter()).filter(|(x, y)| x == y).count();
        assert!(agree > 30, "{agree}");
        let mut sigs = IndexMap::new();
        sigs.insert(1, sa);
        sigs.insert(2, sb);
        let lengths: HashMap<i64, usize> =
            [(1, base.len()), (2, other.len())].into_iter().collect();
        let c = candidates(&sigs, &lengths);
        assert_eq!(c.len(), 1);
        assert!(similarity(&base, &other) > 0.97);
        assert!(signature(&base[..5]).is_none());
    }
}
