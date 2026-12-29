//! Apple's own download of a photo library: `iCloud Photos Part 1 of 9.zip` and so on, as they came or unzipped.
//!
//! What's in them is known from people's reports, since Apple doesn't document it: pictures and videos under their
//! own names; `Photo Details.csv` (or `Photo Details-1.csv`…) with a row a file (`imgName, fileChecksum, favorite,
//! hidden, deleted, originalCreationDate, viewCount, importDate`); a CSV an album, a list of names; and folders for
//! Recently Deleted and shared albums. So files are told by what's in them rather than by where they are, and what
//! isn't recognised is brought along and counted, never dropped in silence.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use zip::ZipArchive;

use crate::{Fetch, From, Part, Role, Thing, Trouble, is_picture, is_video, split, takeout, when};

/// Apple's row about a file.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Row {
    pub name: String,
    pub checksum: String,
    pub favourite: bool,
    pub hidden: bool,
    pub deleted: bool,
    pub taken: Option<i64>,
}

/// What a download holds, looked at without unpacking it.
#[derive(Debug, Default)]
pub struct Plan {
    pub things: Vec<Thing>,
    /// Files Apple's lists name that aren't in the download.
    pub missing: Vec<String>,
    /// Zip files of the set that aren't there: `Part 3 of 9`.
    pub parts_missing: Vec<String>,
    /// How many files Apple's lists name.
    pub listed: usize,
    pub albums: usize,
    /// Pictures of an album that share their name with others, so which one is meant can't be told.
    pub unsure: usize,
    /// Rows whose date couldn't be read.
    pub undated_rows: usize,
    /// It's Google's download rather than Apple's.
    pub google: bool,
}

trait Reads: Read + Seek + Send {}
impl<T: Read + Seek + Send> Reads for T {}
type Zip = ZipArchive<Box<dyn Reads>>;

/// A download, open.
pub struct Export {
    zips: Vec<Zip>,
    pub(crate) names: Vec<String>,
}

/// Part of a file read as a file of its own: a zip kept whole inside another.
struct Window {
    f: BufReader<File>,
    start: u64,
    len: u64,
    at: u64,
}

impl Read for Window {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let left = usize::try_from(self.len.saturating_sub(self.at)).unwrap_or(usize::MAX);
        let n = buf.len().min(left);
        let got = self.f.read(&mut buf[..n])?;
        self.at += got as u64;
        Ok(got)
    }
}

impl Seek for Window {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        let at = match to {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::End(n) => self.len.checked_add_signed(n),
            SeekFrom::Current(n) => self.at.checked_add_signed(n),
        }
        .ok_or_else(|| std::io::Error::other("before the start"))?;
        self.f.seek(SeekFrom::Start(self.start + at))?;
        self.at = at;
        Ok(at)
    }
}

/// A file of the download.
pub(crate) struct Found {
    /// Its folder, the zip's name first.
    pub dir: String,
    pub name: String,
    pub size: u64,
    /// Tells it from another download's file of the same name: its checksum in the zip, or when it was written.
    pub mark: u64,
    pub from: From,
}

const MOST_CSV: u64 = 256 * 1024 * 1024;

fn say(e: impl std::fmt::Display, what: &str) -> String {
    format!("{what} couldn't be read: {e}")
}

/// Left out without a word: what computers put beside files.
fn junk(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.is_empty()
        || name.starts_with("._")
        || path.contains("__MACOSX/")
        || [".DS_Store", "Thumbs.db", "desktop.ini", ".localized"].contains(&name)
}

impl Export {
    /// Opens the zip files and folders at `paths` (a zip, or a folder with either in it) and works out what's there.
    pub fn open(paths: &[PathBuf]) -> Result<(Export, Plan), String> {
        let mut e = Export {
            zips: Vec::new(),
            names: Vec::new(),
        };
        let mut found = Vec::new();
        for p in paths {
            let root = p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            if p.is_dir() {
                e.folder(p, &root, &mut found)?;
            } else if p.is_file() {
                e.file(p, &root, "", &mut found)?;
            } else {
                return Err(format!("{} isn't there.", p.display()));
            }
        }
        let plan = if takeout::is(&found) {
            takeout::plan(&mut e, found)?
        } else {
            e.plan(found)?
        };
        Ok((e, plan))
    }

    fn folder(&mut self, dir: &Path, name: &str, found: &mut Vec<Found>) -> Result<(), String> {
        let mut inside: Vec<_> = std::fs::read_dir(dir)
            .map_err(|e| say(e, &dir.display().to_string()))?
            .flatten()
            .collect();
        inside.sort_by_key(std::fs::DirEntry::file_name);
        for f in inside {
            let n = f.file_name().to_string_lossy().into_owned();
            // (links aren't followed: they could lead out of the download, or round and round)
            let Ok(kind) = f.file_type() else { continue };
            if kind.is_dir() {
                self.folder(&f.path(), &format!("{name}/{n}"), found)?;
            } else if kind.is_file() && !junk(&n) {
                self.file(&f.path(), &n, name, found)?;
            }
        }
        Ok(())
    }

    fn file(
        &mut self,
        path: &Path,
        name: &str,
        dir: &str,
        found: &mut Vec<Found>,
    ) -> Result<(), String> {
        let f = File::open(path).map_err(|e| say(e, &path.display().to_string()))?;
        let about = f.metadata().ok();
        let size = about.as_ref().map_or(0, std::fs::Metadata::len);
        if split(name).1 != "zip" {
            let mark = about
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs());
            found.push(Found {
                dir: dir.into(),
                name: name.into(),
                size,
                mark,
                from: From::File(path.into()),
            });
            return Ok(());
        }
        self.zip(
            Box::new(BufReader::new(f)),
            name,
            Some((path, 0, size)),
            found,
        )
        .map_err(|e| {
            format!("{name} is damaged or didn't finish downloading ({e}). Download it again.")
        })
    }

    /// The files in a zip. `at`: the file on disk it is (or sits whole inside), so one in it can be read in place.
    fn zip(
        &mut self,
        r: Box<dyn Reads>,
        name: &str,
        at: Option<(&Path, u64, u64)>,
        found: &mut Vec<Found>,
    ) -> Result<(), String> {
        let mut z = ZipArchive::new(r).map_err(|e| e.to_string())?;
        let n = self.zips.len();
        let mut inner = Vec::new();
        for i in 0..z.len() {
            let f = z.by_index_raw(i).map_err(|e| e.to_string())?;
            let path = f.name().map_err(|e| e.to_string())?.replace('\\', "/");
            if f.is_dir() || junk(&path) {
                continue;
            }
            let (dir, file) = path.rsplit_once('/').unwrap_or(("", &path));
            let whole = f.compression() == zip::CompressionMethod::Stored;
            if split(file).1 == "zip"
                && whole
                && let (Some((p, start, _)), Some(data)) = (at, f.data_start())
            {
                inner.push((
                    file.to_string(),
                    p.to_path_buf(),
                    start + data,
                    f.compressed_size(),
                ));
                continue;
            }
            found.push(Found {
                dir: format!("{name}/{dir}"),
                name: file.into(),
                size: f.size(),
                mark: f.crc32().into(),
                from: From::Zip(n, i),
            });
        }
        self.zips.push(z);
        self.names.push(name.to_string());
        for (file, p, start, len) in inner {
            let mut f = BufReader::new(File::open(&p).map_err(|e| e.to_string())?);
            f.seek(SeekFrom::Start(start)).map_err(|e| e.to_string())?;
            let w = Window {
                f,
                start,
                len,
                at: 0,
            };
            self.zip(
                Box::new(w),
                &format!("{name}/{file}"),
                Some((&p, start, len)),
                found,
            )?;
        }
        Ok(())
    }

    pub(crate) fn text(&mut self, f: &Found) -> Result<Vec<u8>, String> {
        let mut out = Vec::new();
        match &f.from {
            From::File(p) => File::open(p)
                .and_then(|f| f.take(MOST_CSV).read_to_end(&mut out))
                .map_err(|e| say(e, &f.name))?,
            From::Zip(z, i) => self.zips[*z]
                .by_index(*i)
                .map_err(|e| say(e, &f.name))?
                .take(MOST_CSV)
                .read_to_end(&mut out)
                .map_err(|e| say(e, &f.name))?,
            _ => 0,
        };
        Ok(out)
    }

    fn plan(&mut self, found: Vec<Found>) -> Result<Plan, String> {
        let mut plan = Plan {
            parts_missing: parts_missing(&self.names),
            ..Plan::default()
        };
        // Apple's lists: rows by the folder they're about, and albums
        let (lists, files): (Vec<_>, Vec<_>) =
            found.into_iter().partition(|f| split(&f.name).1 == "csv");
        let mut rows: Vec<(String, Row)> = Vec::new();
        let mut albums: Vec<(String, String, Vec<String>)> = Vec::new();
        let mut kept = Vec::new();
        for f in lists {
            match csv_of(&self.text(&f)?) {
                Csv::Details(r, undated) => {
                    plan.undated_rows += undated;
                    rows.extend(r.into_iter().map(|r| (f.dir.clone(), r)));
                }
                Csv::Names(names) => {
                    // (Memories are albums Apple makes up by itself: they're not the person's)
                    if !f.dir.split('/').any(|d| d.eq_ignore_ascii_case("memories")) {
                        albums.push((f.dir.clone(), split(&f.name).0.to_string(), names));
                    }
                }
                Csv::Other => kept.push(f),
            }
        }
        plan.listed = rows.len();

        let mut things: Vec<Thing> = Vec::new();
        let mut dirs: Vec<String> = Vec::new();
        for f in files.into_iter().chain(kept) {
            let inside = |what: &str| {
                f.dir
                    .split('/')
                    .any(|d| split(d).0.to_lowercase().starts_with(what))
            };
            let shared = inside("shared album").then(|| {
                let last = f.dir.rsplit('/').next().unwrap_or_default();
                last.to_string()
            });
            things.push(Thing {
                key: format!("{}/{} {:x}-{:x}", f.dir, f.name, f.size, f.mark),
                deleted: inside("recently deleted"),
                other: !is_picture(&f.name) && !is_video(&f.name),
                albums: shared
                    .filter(|a| {
                        !a.is_empty() && !split(a).0.to_lowercase().starts_with("shared album")
                    })
                    .into_iter()
                    .collect(),
                parts: vec![Part {
                    role: Role::Main,
                    name: f.name,
                    size: Some(f.size),
                    from: f.from,
                    unsure: false,
                }],
                ..Thing::default()
            });
            dirs.push(f.dir);
        }
        let by_name = |things: &[Thing]| {
            let mut m: HashMap<String, Vec<usize>> = HashMap::new();
            for (i, t) in things.iter().enumerate() {
                m.entry(t.parts[0].name.to_lowercase()).or_default().push(i);
            }
            m
        };
        let named = by_name(&things);

        // each row with its file: the one of that name in the same folder, else in the same zip, else anywhere
        let mut has = vec![false; things.len()];
        let mut left: Vec<(String, Row)> = Vec::new();
        for near in [same_dir as Near, same_zip, anywhere] {
            let todo = if left.is_empty() {
                std::mem::take(&mut rows)
            } else {
                std::mem::take(&mut left)
            };
            let mut groups: HashMap<(String, String), Vec<(String, Row)>> = HashMap::new();
            for (dir, r) in todo {
                groups
                    .entry((near(&dir), r.name.to_lowercase()))
                    .or_default()
                    .push((dir, r));
            }
            let mut groups: Vec<_> = groups.into_iter().collect();
            groups.sort_by(|a, b| a.0.cmp(&b.0));
            for ((place, name), of) in groups {
                let free: Vec<usize> = named
                    .get(&name)
                    .into_iter()
                    .flatten()
                    .copied()
                    .filter(|i| !has[*i] && near(&dirs[*i]) == place)
                    .collect();
                if free.is_empty() {
                    left.extend(of);
                } else if let ([one], [i]) = (&of[..], &free[..]) {
                    things[*i].take(&one.1);
                    has[*i] = true;
                } else {
                    // several of one name: each keeps every row that may be its own, for its checksum to pick from
                    for i in &free {
                        things[*i].rows = of.iter().map(|(_, r)| r.clone()).collect();
                        let first = &of[0].1;
                        if of.iter().all(|(_, r)| r.taken == first.taken) {
                            things[*i].taken = first.taken;
                        }
                        has[*i] = true;
                    }
                    if of.len() > free.len() {
                        plan.missing
                            .extend(of[free.len()..].iter().map(|(_, r)| r.name.clone()));
                    }
                }
            }
            if left.is_empty() {
                break;
            }
        }
        plan.missing.extend(
            left.into_iter()
                .filter(|(_, r)| !r.deleted)
                .map(|(_, r)| r.name),
        );
        plan.missing.sort();

        // albums: by name, the nearest first
        let mut names = HashSet::new();
        for (dir, album, of) in albums {
            names.insert(album.clone());
            for n in of {
                let all = named.get(&n.to_lowercase()).cloned().unwrap_or_default();
                let near: Vec<usize> = all
                    .iter()
                    .copied()
                    .filter(|i| same_zip(&dirs[*i]) == same_zip(&dir))
                    .collect();
                match (&near[..], &all[..]) {
                    ([i], _) | (_, [i]) => {
                        if !things[*i].albums.contains(&album) {
                            things[*i].albums.push(album.clone());
                        }
                    }
                    (_, []) => {}
                    _ => plan.unsure += 1,
                }
            }
        }
        for t in &things {
            names.extend(t.albums.iter().cloned());
        }
        plan.albums = names.len();
        plan.things = pairs(things, &dirs, &has);
        Ok(plan)
    }
}

type Near = fn(&str) -> String;

fn same_dir(d: &str) -> String {
    d.to_lowercase()
}

fn same_zip(d: &str) -> String {
    d.split('/').next().unwrap_or_default().to_lowercase()
}

fn anywhere(_: &str) -> String {
    String::new()
}

impl Thing {
    /// The same picture in another place: what's said of it there is added.
    pub(crate) fn join(&mut self, other: Thing) {
        self.taken = self.taken.or(other.taken);
        self.gps = self.gps.or(other.gps);
        self.favourite |= other.favourite;
        self.archived |= other.archived;
        self.hidden |= other.hidden;
        self.deleted |= other.deleted;
        if self.description.is_empty() {
            self.description = other.description;
        }
        for (mine, theirs) in [
            (&mut self.albums, other.albums),
            (&mut self.people, other.people),
        ] {
            for x in theirs {
                if !mine.contains(&x) {
                    mine.push(x);
                }
            }
        }
    }

    pub(crate) fn take(&mut self, r: &Row) {
        self.taken = r.taken.or(self.taken);
        self.favourite |= r.favourite;
        self.hidden |= r.hidden;
        self.deleted |= r.deleted;
        self.rows = vec![r.clone()];
    }
}

/// A Live Photo comes as a picture and a video of the same name in the same folder: made one again.
fn pairs(things: Vec<Thing>, dirs: &[String], has: &[bool]) -> Vec<Thing> {
    let mut at: HashMap<(String, String), Vec<usize>> = HashMap::new();
    for (i, t) in things.iter().enumerate() {
        let (stem, ext) = split(&t.parts[0].name);
        // (a camera's own MP4 beside a picture is a video; Live Photos are always QuickTime)
        if ext == "mov" || is_picture(&t.parts[0].name) {
            at.entry((dirs[i].to_lowercase(), stem.to_lowercase()))
                .or_default()
                .push(i);
        }
    }
    let mut into: HashMap<usize, usize> = HashMap::new();
    for of in at.values() {
        let (videos, pictures): (Vec<usize>, Vec<usize>) = of
            .iter()
            .partition(|i| split(&things[**i].parts[0].name).1 == "mov");
        if let ([v], [p, ..]) = (&videos[..], &pictures[..]) {
            // the HEIC or JPEG, when a RAW is there as well
            let p = pictures
                .iter()
                .find(|i| {
                    ["heic", "jpg", "jpeg"].contains(&split(&things[**i].parts[0].name).1.as_str())
                })
                .unwrap_or(p);
            into.insert(*v, *p);
        }
    }
    let mut all: Vec<Option<Thing>> = things.into_iter().map(Some).collect();
    for (v, p) in &into {
        if let Some(mut video) = all[*v].take()
            && let Some(picture) = all[*p].as_mut()
        {
            let mut part = video.parts.remove(0);
            part.role = Role::Live;
            // Apple's list has the picture and not the video: that's one Live Photo. Else the video says.
            part.unsure = has[*v] || !has[*p];
            picture.parts.push(part);
        }
    }
    all.into_iter().flatten().collect()
}

/// `iCloud Photos Part 2 of 9.zip`: the parts of a set that aren't there.
fn parts_missing(names: &[String]) -> Vec<String> {
    let mut sets: HashMap<(String, usize), HashSet<usize>> = HashMap::new();
    for n in names {
        let l = n.rsplit('/').next().unwrap_or_default().to_lowercase();
        let Some(i) = l.find("part ") else { continue };
        let mut w = l[i + 5..].split(|c: char| !c.is_alphanumeric());
        if let (Some(Ok(a)), Some("of"), Some(Ok(b))) =
            (w.next().map(str::parse), w.next(), w.next().map(str::parse))
        {
            sets.entry((l[..i].to_string(), b)).or_default().insert(a);
        }
    }
    let mut out = Vec::new();
    for ((_, of), have) in sets {
        if of < 10_000 {
            out.extend(
                (1..=of)
                    .filter(|n| !have.contains(n))
                    .map(|n| format!("Part {n} of {of}")),
            );
        }
    }
    out.sort();
    out
}

enum Csv {
    Details(Vec<Row>, usize),
    Names(Vec<String>),
    /// Not one of Apple's lists: a file like any other.
    Other,
}

fn csv_of(bytes: &[u8]) -> Csv {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let mut r = csv::ReaderBuilder::new().flexible(true).from_reader(bytes);
    let Ok(head) = r.byte_headers().cloned() else {
        return Csv::Other;
    };
    let head: Vec<String> = head
        .iter()
        .map(|h| {
            String::from_utf8_lossy(h)
                .chars()
                .filter(|c| c.is_alphanumeric())
                .collect::<String>()
                .to_lowercase()
        })
        .collect();
    let col = |names: &[&str]| head.iter().position(|h| names.contains(&h.as_str()));
    let Some(name) = col(&["imgname", "imagename", "images"]) else {
        return Csv::Other;
    };
    let (date, sum) = (
        col(&["originalcreationdate"]),
        col(&["filechecksum", "checksum"]),
    );
    let flags = (
        col(&["favorite", "favourite"]),
        col(&["hidden"]),
        col(&["deleted"]),
    );
    let details = date.is_some() || sum.is_some();
    let (mut rows, mut names, mut undated) = (Vec::new(), Vec::new(), 0);
    for rec in r.byte_records().flatten() {
        let get = |i: Option<usize>| {
            i.and_then(|i| rec.get(i))
                .map(|v| String::from_utf8_lossy(v).trim().to_string())
                .unwrap_or_default()
        };
        let yes = |i| {
            matches!(
                get(i).to_lowercase().as_str(),
                "yes" | "true" | "1" | "y" | "ja" | "oui" | "sí" | "si"
            )
        };
        let n = get(Some(name));
        if n.is_empty() {
            continue;
        }
        if details {
            let text = get(date);
            let taken = when::apple(&text);
            undated += usize::from(taken.is_none() && !text.is_empty());
            rows.push(Row {
                name: n,
                checksum: get(sum),
                favourite: yes(flags.0),
                hidden: yes(flags.1),
                deleted: yes(flags.2),
                taken,
            });
        } else {
            names.push(n);
        }
    }
    if details {
        Csv::Details(rows, undated)
    } else {
        Csv::Names(names)
    }
}

impl Fetch for Export {
    fn fetch(
        &mut self,
        part: &Part,
        to: &Path,
        going: &mut dyn FnMut(u64) -> bool,
    ) -> Result<(), Trouble> {
        let bad = |e: String| Trouble::This(format!("it couldn't be read: {e}"));
        match &part.from {
            From::File(p) => {
                let mut f = File::open(p).map_err(|e| bad(e.to_string()))?;
                copy(&mut f, to, part.size, going)
            }
            From::Zip(z, i) => {
                let mut f = self
                    .zips
                    .get_mut(*z)
                    .ok_or_else(|| bad("its zip is gone".into()))?
                    .by_index(*i)
                    .map_err(|e| bad(e.to_string()))?;
                // (the zip's own checksum is looked at when its end is read)
                copy(&mut f, to, part.size, going)
            }
            _ => Err(bad("it isn't in the download".into())),
        }
    }
}

/// `from` written to a new file, whole or not at all.
fn copy(
    from: &mut dyn Read,
    to: &Path,
    size: Option<u64>,
    going: &mut dyn FnMut(u64) -> bool,
) -> Result<(), Trouble> {
    let mut out = File::create(to).map_err(|e| cannot_write(&e))?;
    let mut buf = vec![0; 256 * 1024];
    let mut done = 0;
    loop {
        let n = match from.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(Trouble::This(format!("it couldn't be read: {e}"))),
        };
        out.write_all(&buf[..n]).map_err(|e| cannot_write(&e))?;
        done += n as u64;
        if !going(done) {
            return Err(Trouble::Stopped);
        }
    }
    if size.is_some_and(|s| s != done) {
        return Err(Trouble::This(
            "it's shorter or longer than it should be".into(),
        ));
    }
    out.sync_all().map_err(|e| cannot_write(&e))
}

/// A write that failed: nothing else will fit or go there either.
pub(crate) fn cannot_write(e: &std::io::Error) -> Trouble {
    Trouble::End(match e.kind() {
        std::io::ErrorKind::StorageFull => {
            "The disk is full. Free some room, then carry on: it goes on from here.".into()
        }
        std::io::ErrorKind::NotFound => {
            "The folder isn't there any more. Connect its disk, then carry on.".into()
        }
        _ => format!("Nothing can be written in the folder: {e}."),
    })
}
