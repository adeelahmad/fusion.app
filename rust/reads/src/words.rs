//! pytts/words.py: word clouds, the words said most (or most distinctively) in a recording, a
//! collection, a search, a person's lines, or the whole archive, Roman Urdu and English stopwords
//! left out, and an SVG of them. The whole archive and the "distinctive" weights read the
//! full-text index's own vocabulary (fts5vocab).

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use fusion_catalogue::Store;
use fusion_config::Result;
use pycompat::{Dict, Py, combining, html_escape, nfkd, re, round_float};

pub type Words = HashSet<String>;

fn set(words: &str) -> Words {
    words.split_whitespace().map(str::to_string).collect()
}

pub static STOP_EN: LazyLock<Words> = LazyLock::new(|| {
    set("
a about above after again against all also am an and any are aren't as at be because been before being below
between both but by can can't cannot could couldn't did didn't do does doesn't doing don't down during each few for
from further get got had hadn't has hasn't have haven't having he he'd he'll he's her here here's hers herself him
himself his how how's i i'd i'll i'm i've if in into is isn't it it's its itself just let's like me more most
mustn't my myself no nor not now of off ok okay on once one only or other ought our ours ourselves out over own
really same shan't she she'd she'll she's should shouldn't so some such than that that's the their theirs them
themselves then there there's these they they'd they'll they're they've this those through to too under until up
us very was wasn't we we'd we'll we're we've were weren't what what's when when's where where's which while who
who's whom why why's will with won't would wouldn't yeah yes you you'd you'll you're you've your yours yourself
yourselves um uh hmm hm oh ah right well know think going go gonna want said say also okay alright actually
")
});
pub static STOP_UR: LazyLock<Words> = LazyLock::new(|| {
    set("
hai hain ho hon hona hota hoti hote hua hui hue huey tha thi the thay thin ka ke ki ko se mein main me mai mujhe
mujh mera meri mere hum ham hamara hamari hamare humara humari humare tum tumhara tumhari tumhare tumhe tumhein aap
ap apka apki apke aapka aapki aapke apna apni apne woh wo vo voh yeh ye yah is us in un iss uss inn unn isko usko
inko unko isne usne inhon unhon unho kya kia kyun kyon kiun kab kaise kaisa kaisi kahan kidhar kaun kis kisi koi
kuch kuchh sab sabhi bhi to toh na nahi nahin nai mat aur ya lekin magar par pe per tak liye liya lie diya diye
dena dene deti deta karo karna karne karte karta karti kar kiya kiye gaya gayi gaye gya gyi gye jana jane jata jati
jate raha rahi rahe rha rhi rhe ga gi ge sakta sakti sakte chahiye wala wali wale abhi ab jab tab phir fir yahan
wahan idhar udhar bas haan han ji jee acha accha achha theek thik thek yaar bhi hee hi ne jo jis jin jaise waise
aise vaise itna utna kitna bohat bahut zyada ziada thoda thora ek do teen hoga hogi honge hoge kahin kabhi sirf
lag lagta lagti rahi wali waala jab ke liye mai mein hy hay hn ha he
")
});
/// Everyday Roman Urdu, Punjabi and Hindi words that are never a name, though speech-to-text often writes them
/// with a capital (a sentence's start, a new line): "Hoon", "Dekhi", "Kaha", "Ghar", "Bahar". Only the knowledge
/// graph leaves them out (stopwords_use `graph`; stopwords_keep takes one back); search and word clouds don't.
/// Words that are also common given names (Zara, Naila, Sabah, Noor, Bala, Puri...) aren't here: those are kept
/// when written with a capital and dropped when written in lower case (graph_build).
pub static NOT_NAMES_UR: LazyLock<Words> = LazyLock::new(|| {
    set("
hoon hun hu hoo hoga hogaya hogya hojata hojaye hoye hoya hoyi hoiya hovega honda hondi honde si san sii c
dekh dekha dekhi dekhe dekho dekhna dekhne dekhta dekhti dekhte dekhiye dekhein dekhain vekh vekhya vekho
kaha kahi kahe kaho kehna kehne kehta kehti kehte keh kahna kahne kehndi kehnda kehnde aakhya akhya
bol bola boli bole bolo bolna bolne bolta bolti bolte
sun suna suni sune suno sunna sunne sunta sunti sunte sunao sunaya
ja jao jaa jaye jayega jayegi jaana jaenge jayenge jaate jaati jaata ja-ke jake jaake chal chalo chala chali chale
chalna chalne chalta chalti chalte chaliye
aa aao aaya aayi aaye aana aate aata aati aaja aajao aayega aayegi aunda aundi aaunde
le lo liya lena lene leta leti lete lele lelo de do dete deti deta dedo dijiye dijye
rakh rakho rakha rakhi rakhe rakhna rakhne mil mila mili mile milo milna milne milta milti milte
baith baitho baitha baithi baithe uth utho utha uthi uthe khana khao khaya khaya khaye khani khane
peena piyo piya pani chai doodh roti
bata batao bataya batayi bataye batana batane batata batati batate bataan baatan baat baatein baten batein
samajh samjha samjhi samjhe samjho samajhna sochna socha sochi soche socho
kar karo karna karen karein karun karoon karega karegi karenge kiya kiye kari kare karke krke kro krna krte
ghar gharwale gharwalon bahar andar upar neeche niche oopar peeche peechay aage agay saath sath paas pass door dur
baar bar dafa dafa martaba waqt time din raat raat subah sham shaam saam dopahar aaj kal parson
zara zra thora thoda zyada ziyada bohat bahut bht boht bilkul shayad zaroor zarur pakka sach jhoot
bada bade badi bara baray bari chota chote choti chhota chhote chhoti acha ache achi achay achhe achhi bura bure buri
sare sari saray poora pura pure puray sab saare saari
tumara tumhara tumari tumhari tumare tumhare tuhada tuhadi tuhade sada sadi sade mainu tainu ohnu ehnu
asi assi tusi tussi tuseen asaan ohna ehna oh eh ethe othe kithe jithe kidda kida kiven kivein ki-hal
atna itna utna jitna kitna aisa aise aisi waisa waise waisi jaisa jaise jaisi kaisa kaise kaisi
banda bande bandi log logon logo admi aadmi aurat bacha bache bachay bachi larka larki ladka ladki munda kudi
pati patni
baise waise vaise bas buss chalo khair yaani yani matlab mtlb kyunke kyunki kyonki isliye islye phir fir
haan han hanji nahi nahin nai nhi na naa ji jee jii sahi theek thik galat
paisa paise pesa pese rupay rupaye rupee kaam kam naukri dukaan dukan gaadi gari
khush khushi pyar pyaar dost yaar yar
lagta lagti lagte laga lagi lage lagna rahega rahegi rahenge rehta rehti rehte rehna reh
sakta sakti sakte saka saki sake chahta chahti chahte chahiye chaiye
wapas wapis jaldi abhi abhe ab tab jab kab sirf bas
koi kuch kuj kujh kise kisi kaun kon kya kyaa kiya kyon kyun kahan kidhar idhar udhar yahan wahan
mera meri mere tera teri tere uska uski uske iska iski iske unka unki unke inka inki inke
")
});
pub static STOPWORDS: LazyLock<Words> =
    LazyLock::new(|| STOP_EN.union(&STOP_UR).cloned().collect());

fn token() -> &'static re::Re {
    pycompat::re!(r"[^\W\d_]+(?:['’][^\W\d_]+)?")
}

/// `FIELDS[field]`: the SQL for the text and the full-text column (None: both columns).
pub fn field(name: &str) -> (&'static str, Option<&'static str>) {
    match name {
        "transcript" | "text" => ("s.text", Some("text")),
        "translation" => ("COALESCE(s.translation, '')", Some("translation")),
        "both" => ("(s.text || ' ' || COALESCE(s.translation, ''))", None),
        _ => ("s.text", Some("text")),
    }
}

/// Lower case, Latin accents off (as the full-text index folds them).
pub fn norm(word: &str) -> String {
    let w = word.to_lowercase().replace('’', "'");
    if w.chars().any(|c| (c as u32) < 0x250) {
        nfkd(&w).chars().filter(|&c| combining(c) == 0).collect()
    } else {
        w
    }
}

fn stopped(w: &str, stop: &Words) -> bool {
    stop.contains(w) || w.split('\'').next().is_some_and(|head| stop.contains(head))
}

pub fn tokens(text: &str, min_len: usize, stop: &Words) -> Vec<String> {
    let mut out = Vec::new();
    for m in token().find_iter(text) {
        let w = norm(m.as_str());
        if w.chars().count() >= min_len && !stopped(&w, stop) {
            out.push(w);
        }
    }
    out
}

pub fn extra_stopwords(setting: &str) -> Words {
    pycompat::re!(r"[\s,;]+")
        .split_plain(setting)
        .into_iter()
        .filter(|w| !w.is_empty())
        .map(|w| norm(&w))
        .collect()
}

/// Terms with a count, in the index's order.
type Counts = Vec<(String, i64)>;

/// (term -> lines containing it, term -> times said) from the full-text index, in its order.
fn vocab(
    store: &Store,
    column: Option<&str>,
    terms: Option<&[String]>,
    limit: usize,
) -> Result<(Counts, Counts)> {
    store.with(|db| {
        // a temp table: per connection, nothing written to the catalogue (no write lock)
        db.execute(
            "CREATE VIRTUAL TABLE IF NOT EXISTS temp.vocab_col USING fts5vocab(main, segments_fts, 'col')",
            &[],
        )?;
        let mut wheres: Vec<String> = Vec::new();
        let mut args: Vec<Py> = Vec::new();
        if let Some(c) = column {
            wheres.push("col = ?".into());
            args.push(Py::Str(c.into()));
        }
        if let Some(terms) = terms {
            if terms.is_empty() {
                return Ok((Vec::new(), Vec::new()));
            }
            wheres.push(format!(
                "term IN ({})",
                vec!["?"; terms.len()].join(", ")
            ));
            args.extend(terms.iter().map(|t| Py::Str(t.clone())));
        }
        let mut sql = String::from("SELECT term, SUM(doc), SUM(cnt) FROM temp.vocab_col");
        if !wheres.is_empty() {
            sql += &format!(" WHERE {}", wheres.join(" AND "));
        }
        sql += " GROUP BY term";
        if terms.is_none() {
            sql += &format!(" ORDER BY 3 DESC LIMIT {limit}");
        }
        let rows = db.all(&sql, &args)?;
        let int = |v: &Py| fusion_catalogue::store::as_i64(v).unwrap_or(0);
        let df = rows
            .iter()
            .map(|r| (r.values[0].to_str(), int(&r.values[1])))
            .collect();
        let cnt = rows
            .iter()
            .map(|r| (r.values[0].to_str(), int(&r.values[2])))
            .collect();
        Ok((df, cnt))
    })
}

/// A Counter: counts in first-seen order.
#[derive(Default)]
struct Counter {
    order: Vec<String>,
    n: HashMap<String, i64>,
}

impl Counter {
    fn add(&mut self, w: &str, by: i64) {
        match self.n.get_mut(w) {
            Some(c) => *c += by,
            None => {
                self.order.push(w.to_string());
                self.n.insert(w.to_string(), by);
            }
        }
    }

    fn get(&self, w: &str) -> i64 {
        self.n.get(w).copied().unwrap_or(0)
    }

    /// `most_common(k)`: highest first, ties in first-seen order.
    fn most_common(&self, k: usize) -> Vec<String> {
        let mut v: Vec<&String> = self.order.iter().collect();
        v.sort_by(|a, b| self.n[*b].cmp(&self.n[*a]));
        v.into_iter().take(k).cloned().collect()
    }
}

fn s(x: &str) -> Py {
    Py::Str(x.into())
}

fn int(i: i64) -> Py {
    Py::Int(i.into())
}

fn empty(lines: i64, field: &str, mode: &str) -> Py {
    let mut d = Dict::new();
    d.insert(s("words"), Py::List(Vec::new()));
    d.insert(s("lines"), int(lines));
    d.insert(s("total"), int(0));
    d.insert(s("field"), s(field));
    d.insert(s("mode"), s(mode));
    Py::Dict(d)
}

/// What `counts` is asked.
pub struct Ask<'a> {
    pub media_ids: Option<&'a [i64]>,
    pub field: &'a str,
    pub top: usize,
    pub mode: &'a str,
    pub speaker: Option<&'a str>,
    pub extra_stop: &'a Words,
    pub min_len: usize,
    pub stop: Option<&'a Words>,
}

/// The top words in scope: [{word, count, files, weight}] best first. mode 'distinctive' weighs
/// each word by how rare it is across the archive (tf-idf over lines), so a collection's own words
/// rise.
pub fn counts(store: &Store, a: &Ask<'_>) -> Result<Py> {
    let (expr, column) = field(a.field);
    let base = a.stop.unwrap_or(&STOPWORDS);
    let stop: Words = base.union(a.extra_stop).cloned().collect();
    let total_lines = store
        .with(|db| db.all("SELECT COUNT(*) FROM segments", &[]))?
        .first()
        .and_then(|r| fusion_catalogue::store::as_i64(&r.values[0]))
        .filter(|&n| n != 0)
        .unwrap_or(1);
    let mut count = Counter::default();
    let mut files: Option<HashMap<String, usize>> = None;
    let mut lines: i64 = 0;
    if a.media_ids.is_none() && a.speaker.is_none() && store.fts() && total_lines > 150_000 {
        let (_, cnt) = vocab(store, column, None, 3000)?;
        for (term, n) in cnt {
            if term.chars().count() >= a.min_len
                && !stop.contains(&term)
                && !pycompat::str_is_digit(&term)
            {
                count.add(&term, n);
            }
        }
        lines = total_lines;
    } else {
        let mut wheres: Vec<String> = Vec::new();
        let mut args: Vec<Py> = Vec::new();
        if let Some(ids) = a.media_ids {
            if ids.is_empty() {
                return Ok(empty(0, a.field, a.mode));
            }
            wheres.push(format!(
                "s.media_id IN ({})",
                vec!["?"; ids.len()].join(", ")
            ));
            args.extend(ids.iter().map(|&i| int(i)));
        } else {
            // the whole archive: music left out (it has its own page)
            wheres.push(crate::audioclass::not_music("s.media_id"));
        }
        let mut join = "";
        if let Some(sp) = a.speaker.filter(|s| !s.is_empty()) {
            join = " LEFT JOIN speakers sp ON sp.media_id = s.media_id AND sp.label = s.speaker \
                    LEFT JOIN voices v ON v.id = sp.voice_id";
            wheres.push("(v.name = ? COLLATE NOCASE OR (v.id IS NULL AND s.speaker = ?))".into());
            args.push(s(sp));
            args.push(s(sp));
        }
        // A page at a time, each read in one go (a query left open across many fetches kept the
        // connection reading an old state, and writes on it were refused meanwhile).
        let sql = format!(
            "SELECT s.id, s.media_id, {expr} FROM segments s{join} WHERE s.id > ?{} ORDER BY s.id LIMIT 5000",
            wheres
                .iter()
                .map(|w| format!(" AND {w}"))
                .collect::<String>()
        );
        let mut seen_in: HashMap<String, HashSet<i64>> = HashMap::new();
        let mut last: i64 = 0;
        loop {
            let mut params = vec![int(last)];
            params.extend(args.iter().cloned());
            let batch = store.with(|db| db.all(&sql, &params))?;
            let Some(tail) = batch.last() else {
                break;
            };
            last = fusion_catalogue::store::as_i64(&tail.values[0]).unwrap_or(last);
            for r in &batch {
                lines += 1;
                let mid = fusion_catalogue::store::as_i64(&r.values[1]).unwrap_or(0);
                let text = match &r.values[2] {
                    Py::Str(t) => t.clone(),
                    Py::None => String::new(),
                    other => other.to_str(),
                };
                for w in tokens(&text, a.min_len, &stop) {
                    count.add(&w, 1);
                    seen_in.entry(w).or_default().insert(mid);
                }
            }
        }
        files = Some(seen_in.into_iter().map(|(w, s)| (w, s.len())).collect());
    }
    if count.order.is_empty() {
        return Ok(empty(lines, a.field, a.mode));
    }
    let candidates = count.most_common((a.top * 6).max(300));
    let mut mode = a.mode.to_string();
    let scored: HashMap<String, f64> = if a.mode == "distinctive"
        && store.fts()
        && (a.media_ids.is_some() || a.speaker.is_some_and(|s| !s.is_empty()))
    {
        let (df, _) = vocab(store, column, Some(&candidates), 3000)?;
        let df: HashMap<String, i64> = df.into_iter().collect();
        candidates
            .iter()
            .map(|w| {
                let d = df.get(w).copied().unwrap_or(0);
                (
                    w.clone(),
                    count.get(w) as f64 * ((total_lines + 1) as f64 / (d + 1) as f64).ln(),
                )
            })
            .collect()
    } else {
        if mode != "distinctive" {
            mode = "frequent".into();
        }
        candidates
            .iter()
            .map(|w| (w.clone(), count.get(w) as f64))
            .collect()
    };
    let mut best: Vec<&String> = candidates.iter().collect();
    best.sort_by(|a, b| {
        scored[*b]
            .partial_cmp(&scored[*a])
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.cmp(b))
    });
    best.truncate(a.top);
    let hi = best
        .iter()
        .map(|w| scored[*w])
        .fold(f64::NEG_INFINITY, f64::max);
    let hi = if hi == 0.0 { 1.0 } else { hi };
    let words: Vec<Py> = best
        .iter()
        .map(|w| {
            let mut d = Dict::new();
            d.insert(s("word"), s(w));
            d.insert(s("count"), int(count.get(w)));
            d.insert(
                s("files"),
                files
                    .as_ref()
                    .and_then(|f| f.get(*w))
                    .map_or(Py::None, |&n| int(n as i64)),
            );
            d.insert(s("weight"), Py::Float(round_float(scored[*w] / hi, 4)));
            Py::Dict(d)
        })
        .collect();
    let total: i64 = count.n.values().sum();
    let mut d = Dict::new();
    d.insert(s("words"), Py::List(words));
    d.insert(s("lines"), int(lines));
    d.insert(s("total"), int(total));
    d.insert(s("field"), s(a.field));
    d.insert(s("mode"), s(&mode));
    Ok(Py::Dict(d))
}

/// How often a word is said per month (lines with it, per 1000 lines that month).
pub fn trend(
    store: &Store,
    word: &str,
    media_ids: Option<&[i64]>,
    field_name: &str,
) -> Result<Vec<Py>> {
    let (expr, column) = field(field_name);
    let w = norm(pycompat::strip(word));
    if w.is_empty() {
        return Ok(Vec::new());
    }
    let mut args: Vec<Py> = Vec::new();
    let scope = if let Some(ids) = media_ids {
        args.extend(ids.iter().map(|&i| int(i)));
        format!(" AND s.media_id IN ({})", vec!["?"; ids.len()].join(", "))
    } else {
        // the whole archive: music left out (it has its own page)
        format!(" AND {}", crate::audioclass::not_music("s.media_id"))
    };
    let month = "strftime('%Y-%m', m.dated, 'unixepoch', 'localtime')";
    let totals = store.with(|db| {
        db.all(
            &format!(
                "SELECT {month}, COUNT(*) FROM segments s JOIN media m ON m.id = s.media_id WHERE m.dated IS NOT NULL{scope} GROUP BY 1"
            ),
            &args,
        )
    })?;
    let hits = if store.fts() {
        let q = format!(
            "{}\"{}\"*",
            column.map(|c| format!("{c} : ")).unwrap_or_default(),
            w.replace('"', "\"\"")
        );
        let mut params = vec![s(&q)];
        params.extend(args.iter().cloned());
        store.with(|db| {
            db.all(
                &format!(
                    "SELECT {month}, COUNT(*) FROM segments_fts JOIN segments s ON s.id = segments_fts.rowid JOIN media m ON m.id = s.media_id WHERE segments_fts MATCH ? AND m.dated IS NOT NULL{scope} GROUP BY 1"
                ),
                &params,
            )
        })?
    } else {
        let mut params = vec![s(&format!("%{w}%"))];
        params.extend(args.iter().cloned());
        store.with(|db| {
            db.all(
                &format!(
                    "SELECT {month}, COUNT(*) FROM segments s JOIN media m ON m.id = s.media_id WHERE lower({expr}) LIKE ? AND m.dated IS NOT NULL{scope} GROUP BY 1"
                ),
                &params,
            )
        })?
    };
    let got: HashMap<String, i64> = hits
        .iter()
        .map(|r| {
            (
                r.values[0].to_str(),
                fusion_catalogue::store::as_i64(&r.values[1]).unwrap_or(0),
            )
        })
        .collect();
    let mut months: Vec<(Py, i64)> = totals
        .iter()
        .map(|r| {
            (
                r.values[0].clone(),
                fusion_catalogue::store::as_i64(&r.values[1]).unwrap_or(0),
            )
        })
        .collect();
    months.sort_by_key(|m| m.0.to_str());
    Ok(months
        .into_iter()
        .map(|(k, v)| {
            let n = got.get(&k.to_str()).copied().unwrap_or(0);
            let mut d = Dict::new();
            d.insert(s("month"), k);
            d.insert(s("lines"), int(n));
            d.insert(
                s("per_1000"),
                if v != 0 {
                    Py::Float(round_float(1000.0 * n as f64 / v as f64, 2))
                } else {
                    int(0)
                },
            );
            Py::Dict(d)
        })
        .collect())
}

/// One word of a cloud, as `svg` takes it.
pub struct Cloud {
    pub word: String,
    pub count: String,
    pub weight: f64,
}

/// A word cloud as SVG: bigger = said more; laid out on a spiral from the middle; no overlaps.
pub fn svg(words: &[Cloud], width_px: i64, height_px: i64, title: &str, font: &str) -> String {
    let (width, height) = (width_px as f64, height_px as f64);
    let mut placed: Vec<(f64, f64, f64, f64)> = Vec::new();
    let mut parts = String::new();
    let lo = 13.0;
    let hi = 72.0f64.min(height / 5.0);
    let (cx, cy) = (width / 2.0, height / 2.0);
    let fits = |placed: &[(f64, f64, f64, f64)], x0: f64, y0: f64, x1: f64, y1: f64| {
        if x0 < 4.0 || y0 < 4.0 || x1 > width - 4.0 || y1 > height - 4.0 {
            return false;
        }
        placed
            .iter()
            .all(|&(a, b, c, d)| x1 <= a || x0 >= c || y1 <= b || y0 >= d)
    };
    let ink_top = 3.max(words.len() / 10);
    for (i, w) in words.iter().enumerate() {
        let size = lo + (hi - lo) * w.weight.max(0.0).sqrt();
        // a proportional face averages a bit over half an em per letter
        let tw = w.word.chars().count() as f64 * size * 0.56 + 6.0;
        let th = size * 1.05;
        let mut t = 0.0f64;
        let mut spot = None;
        while t < 120.0 {
            let r = 3.2 * t;
            let x = cx + r * t.cos() * (width / height) - tw / 2.0;
            let y = cy + r * t.sin() - th / 2.0;
            if fits(&placed, x, y, x + tw, y + th) {
                spot = Some((x, y));
                break;
            }
            t += 0.07;
        }
        let Some((x, y)) = spot else {
            continue;
        };
        placed.push((x - 2.0, y - 1.0, x + tw + 2.0, y + th + 1.0));
        let ink = if i < ink_top { "#0e5e63" } else { "#3c474b" };
        let word = html_escape(&w.word, true);
        parts.push_str(&format!(
            "<text x=\"{:.1}\" y=\"{:.1}\" font-size=\"{size:.1}\" text-anchor=\"middle\" fill=\"{ink}\"><title>{word}: {}</title>{word}</text>",
            x + tw / 2.0,
            y + th * 0.8,
            w.count
        ));
    }
    let head = if title.is_empty() {
        String::new()
    } else {
        format!("<title>{}</title>", html_escape(title, true))
    };
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {w} {h}\" width=\"{w}\" height=\"{h}\" font-family=\"{f}\" font-weight=\"600\" role=\"img\"><rect width=\"100%\" height=\"100%\" fill=\"#f6f7f5\"/>{head}{parts}</svg>",
        w = width_px,
        h = height_px,
        f = html_escape(font, true)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_as_python() {
        assert_eq!(norm("Café’s"), "cafe's");
        assert_eq!(
            tokens("Mujhe party ki tareekh 15th yaad hai; don't", 3, &STOPWORDS),
            ["party", "tareekh", "yaad"]
        );
    }
}
