//! `archive.split` (derive): the files in a zip, tar or gz, each catalogued as a resource of its own, so its kind's
//! flows read it. A chat exported from a phone (`WhatsApp Chat - Ada.zip`) and a folder someone sent are both this.
//! Limits keep a small file from unpacking into a full disk, and no entry can name a place outside its own folder.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use fusion_flow::step::{
    Class, Inputs, NewFacts, NewResource, Step, StepCtx, StepOutputs, StepSpec,
};
use fusion_flow::{FactSource, Port, PortType, Predicate, Role, StepError};
use fusion_resources::model::kind_of_path;
use fusion_steps::meta::file_of;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::read::ReadError;

/// How much one archive may bring.
#[derive(Clone, Copy, Debug)]
pub struct Room {
    pub files: usize,
    pub file_bytes: u64,
    pub all_bytes: u64,
}

/// A file taken out.
#[derive(Clone, Debug, PartialEq)]
pub struct Taken {
    /// Its place in the archive, from 0.
    pub n: usize,
    /// Its name in the archive, folders and all.
    pub inside: String,
    pub path: PathBuf,
    pub size: u64,
}

/// What unpacking gave.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Unpacked {
    pub taken: Vec<Taken>,
    /// Names left where they are, and why.
    pub left: Vec<(String, &'static str)>,
    pub bytes: u64,
}

fn is_recording(p: &Path) -> bool {
    matches!(kind_of_path(p).as_str(), "audio" | "video")
}

/// Files a computer puts in archives for itself.
fn is_litter(inside: &str) -> bool {
    let last = inside.rsplit('/').next().unwrap_or(inside);
    inside.starts_with("__MACOSX/")
        || last.starts_with("._")
        || matches!(last, ".DS_Store" | "Thumbs.db" | "desktop.ini")
}

/// A name that's safe as a file's, whatever the archive says.
pub(crate) fn file_name(inside: &str) -> String {
    let last = inside.rsplit(['/', '\\']).next().unwrap_or_default();
    let clean: String = last
        .chars()
        .map(|c| {
            if c.is_control() || "<>:\"|?*".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let clean = clean.trim_matches([' ', '.']);
    let mut keep = clean.len();
    // (the ending matters most: a long name loses its start)
    while keep > 180 {
        keep -= 1;
    }
    let mut from = clean.len() - keep;
    while !clean.is_char_boundary(from) {
        from += 1;
    }
    match &clean[from..] {
        "" => "file".into(),
        c => c.into(),
    }
}

struct Out<'a> {
    dir: &'a Path,
    room: Room,
    got: Unpacked,
    cancel: &'a CancellationToken,
}

impl Out<'_> {
    fn full(&self) -> bool {
        self.got.taken.len() >= self.room.files || self.got.bytes >= self.room.all_bytes
    }

    fn leave(&mut self, inside: &str, why: &'static str) {
        // (a list of what was left, not a second copy of the archive's index)
        if self.got.left.len() < 1000 {
            self.got.left.push((inside.to_string(), why));
        }
    }

    fn take(&mut self, n: usize, inside: &str, from: &mut dyn Read) -> Result<(), ReadError> {
        if self.full() {
            self.leave(inside, "the archive holds more than is taken from one");
            return Ok(());
        }
        let dir = self.dir.join(format!("f{n:06}"));
        let path = dir.join(file_name(inside));
        std::fs::create_dir_all(&dir).map_err(|e| ReadError::io(&dir, &e))?;
        let mut to = std::fs::File::create(&path).map_err(|e| ReadError::io(&path, &e))?;
        let most = self
            .room
            .file_bytes
            .min(self.room.all_bytes - self.got.bytes);
        let mut size = 0u64;
        let mut buf = vec![0u8; 128 * 1024];
        let why = loop {
            if self.cancel.is_cancelled() {
                return Err(ReadError::unsupported("stopped"));
            }
            let k = match from.read(&mut buf) {
                Ok(0) => break None,
                Ok(k) => k,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break Some("it's damaged"),
            };
            size += k as u64;
            if size > most {
                break Some("it unpacks to more than is taken from one archive");
            }
            to.write_all(&buf[..k])
                .map_err(|e| ReadError::io(&path, &e))?;
        };
        drop(to);
        if let Some(why) = why {
            let _ = std::fs::remove_file(&path);
            self.leave(inside, why);
            return Ok(());
        }
        self.got.bytes += size;
        self.got.taken.push(Taken {
            n,
            inside: inside.to_string(),
            path,
            size,
        });
        Ok(())
    }
}

/// Unpacks an archive into `dir`: a folder for each file, so two of one name are both kept.
pub fn unpack(
    path: &Path,
    dir: &Path,
    room: Room,
    cancel: &CancellationToken,
) -> Result<Unpacked, ReadError> {
    let mut head = [0u8; 512];
    let mut f = std::fs::File::open(path).map_err(|e| ReadError::io(path, &e))?;
    let mut n = 0;
    while n < head.len() {
        match f
            .read(&mut head[n..])
            .map_err(|e| ReadError::io(path, &e))?
        {
            0 => break,
            k => n += k,
        }
    }
    drop(f);
    let mut out = Out {
        dir,
        room,
        got: Unpacked::default(),
        cancel,
    };
    if head.starts_with(b"PK") {
        zipped(path, &mut out)?;
    } else if head.starts_with(&[0x1f, 0x8b]) {
        let open = || {
            std::fs::File::open(path)
                .map(|f| flate2::read::MultiGzDecoder::new(std::io::BufReader::new(f)))
                .map_err(|e| ReadError::io(path, &e))
        };
        let mut start = [0u8; 512];
        let mut z = open()?;
        let tarred = z.read_exact(&mut start).is_ok() && is_tar(&start);
        if tarred {
            tarred_in(open()?, &mut out)?;
        } else {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let inside = name
                .strip_suffix(".gz")
                .or_else(|| name.strip_suffix(".GZ"))
                .unwrap_or(&name)
                .to_string();
            out.take(0, &inside, &mut open()?)?;
        }
    } else if is_tar(&head) {
        let f = std::fs::File::open(path).map_err(|e| ReadError::io(path, &e))?;
        tarred_in(std::io::BufReader::new(f), &mut out)?;
    } else {
        return Err(ReadError::unsupported(
            "Fusion opens .zip, .tar, .tar.gz and .gz archives. Unpack this one, then add its files.",
        ));
    }
    Ok(out.got)
}

fn is_tar(head: &[u8]) -> bool {
    head.get(257..262) == Some(b"ustar")
}

fn zipped(path: &Path, out: &mut Out<'_>) -> Result<(), ReadError> {
    let f = std::fs::File::open(path).map_err(|e| ReadError::io(path, &e))?;
    let mut z = zip::ZipArchive::new(std::io::BufReader::new(f))
        .map_err(|e| ReadError::broken(format!("this zip can't be opened: {e}")))?;
    let mut locked = 0;
    for i in 0..z.len() {
        let mut e = match z.by_index(i) {
            Ok(e) => e,
            Err(zip::result::ZipError::UnsupportedArchive(why)) if why.contains("assword") => {
                locked += 1;
                continue;
            }
            Err(_) => {
                out.leave(&format!("entry {}", i + 1), "it can't be read");
                continue;
            }
        };
        let inside = e.name().map(|n| n.into_owned()).unwrap_or_default();
        if e.is_dir() || is_litter(&inside) {
            continue;
        }
        if e.encrypted() {
            locked += 1;
            continue;
        }
        out.take(i, &inside, &mut e)?;
    }
    if locked > 0 && out.got.taken.is_empty() {
        return Err(ReadError::locked(
            "the archive is locked with a password: unpack it, then add its files",
        ));
    }
    if locked > 0 {
        out.leave(&format!("{locked} files"), "they're locked with a password");
    }
    Ok(())
}

fn tarred_in(from: impl Read, out: &mut Out<'_>) -> Result<(), ReadError> {
    let mut t = tar::Archive::new(from);
    let broken = |e: std::io::Error| ReadError::broken(format!("this tar can't be read: {e}"));
    for (i, e) in t.entries().map_err(broken)?.enumerate() {
        let mut e = match e {
            Ok(e) => e,
            Err(err) if out.got.taken.is_empty() => return Err(broken(err)),
            Err(_) => {
                out.leave("the rest", "the archive is cut short");
                break;
            }
        };
        let inside = String::from_utf8_lossy(&e.path_bytes()).into_owned();
        if !e.header().entry_type().is_file() || is_litter(&inside) {
            continue;
        }
        out.take(i, &inside, &mut e)?;
    }
    Ok(())
}

/// Puts a recording where new recordings are transcribed from: the unpacked file, its name, the archive it was in.
pub type TakeRecording = Arc<dyn Fn(&Path, &str, &str) -> Result<(), String> + Send + Sync>;

/// Takes a whole archive when it's an export of notes (Notion, Trilium, Apple Notes), to be brought in as notes: the
/// app's name when it did. Unpacked here, its files would lose their folders, links and dates.
pub type TakeNotes = Arc<dyn Fn(&Path) -> Option<String> + Send + Sync>;

/// `archive.split`.
pub struct SplitArchive {
    spec: StepSpec,
    /// Without it, a recording is catalogued like the other files.
    recordings: Option<TakeRecording>,
    notes: Option<TakeNotes>,
}

impl SplitArchive {
    pub fn new() -> SplitArchive {
        SplitArchive {
            recordings: None,
            notes: None,
            spec: StepSpec::new("archive.split", 1, Class::Io)
                .title("Open an archive")
                .doc(
                    "Takes the files out of a zip, tar or gz: each becomes an item of its own, read by the flows of \
                     its kind. The archive stays as it is.",
                )
                .group("take-in/document")
                .role(Role::Derive)
                .output(Port::new("files", PortType::Json).doc("the files found (name, kind, size)"))
                .accepts(Predicate::Kind {
                    any: vec!["archive".into()],
                })
                .params(json!({
                    "type": "object",
                    "properties": {
                        "files": {"type": "integer", "minimum": 1, "maximum": 100_000, "default": 5000,
                                  "title": "At most", "description": "Files taken from one archive."},
                        "gigabytes": {"type": "integer", "minimum": 1, "maximum": 1000, "default": 20,
                                      "title": "Space (GB)",
                                      "description": "What one archive may unpack to. The rest stays inside it."}
                    }
                })),
        }
    }
}

impl Default for SplitArchive {
    fn default() -> SplitArchive {
        SplitArchive::new()
    }
}

/// The step itself, with where the recordings it finds go, and who takes an export of notes.
pub fn step(recordings: Option<TakeRecording>, notes: Option<TakeNotes>) -> Arc<dyn Step> {
    Arc::new(SplitArchive {
        recordings,
        notes,
        ..SplitArchive::new()
    })
}

#[async_trait::async_trait]
impl Step for SplitArchive {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, _inputs: Inputs) -> Result<StepOutputs, StepError> {
        let path = file_of(&ctx).ok_or_else(|| {
            StepError::permanent("this archive has no file to open").with_kind("no file")
        })?;
        let n = |k: &str, d: u64| ctx.params.get(k).and_then(Value::as_u64).unwrap_or(d);
        let all = n("gigabytes", 20).clamp(1, 1000) << 30;
        let room = Room {
            files: usize::try_from(n("files", 5000).clamp(1, 100_000)).unwrap_or(5000),
            file_bytes: all,
            all_bytes: all,
        };
        let (dir, cancel) = (ctx.work_dir.clone(), ctx.cancel.clone());
        let recordings = self.recordings.clone();
        let of = ctx
            .resource
            .name
            .clone()
            .or_else(|| path.file_name().map(|n| n.to_string_lossy().into_owned()))
            .unwrap_or_default();
        if let Some(take) = self.notes.clone() {
            let whole = path.clone();
            let app = tokio::task::spawn_blocking(move || take(&whole))
                .await
                .map_err(|e| StepError::crash(format!("the step's work stopped: {e}")))?;
            if let Some(app) = app {
                (ctx.progress)(1.0);
                return Ok(StepOutputs {
                    facts: vec![NewFacts {
                        source: FactSource::Embedded,
                        data: json!({"archive": {"notes": app}}),
                        confidence: None,
                    }],
                    ..StepOutputs::default()
                }
                .value("files", json!([])));
            }
        }
        let done = tokio::task::spawn_blocking(move || {
            let got = unpack(&path, &dir, room, &cancel)?;
            // (a recording that couldn't be put there is catalogued like the other files)
            let kept: std::collections::HashSet<usize> = recordings
                .map(|take| {
                    got.taken
                        .iter()
                        .filter(|t| is_recording(&t.path))
                        .filter(|t| match take(&t.path, &file_name(&t.inside), &of) {
                            Ok(()) => true,
                            Err(e) => {
                                fusion_reads::logs::warning(&format!(
                                    "archives: a recording in {of} isn't transcribed: {e}"
                                ));
                                false
                            }
                        })
                        .map(|t| t.n)
                        .collect()
                })
                .unwrap_or_default();
            Ok::<_, ReadError>((got, kept))
        })
        .await;
        let (got, recorded) = match done {
            Ok(Ok(g)) => g,
            Ok(Err(_)) if ctx.cancel.is_cancelled() => return Err(StepError::cancelled()),
            Ok(Err(e)) => return Err(crate::steps::step_error(e)),
            Err(e) => return Err(StepError::crash(format!("the step's work stopped: {e}"))),
        };
        (ctx.progress)(1.0);
        let mut listed = Vec::new();
        let mut children = Vec::new();
        for t in &got.taken {
            let name = t.inside.rsplit('/').next().unwrap_or(&t.inside).to_string();
            let mime = fusion_reads::mime::guess_type(&name);
            let kind = kind_of_path(&t.path);
            listed.push(json!({"name": t.inside, "kind": kind.as_str(), "size": t.size}));
            if recorded.contains(&t.n) {
                continue;
            }
            children.push(NewResource {
                kind: kind.as_str().to_string(),
                part: Some(format!("file:{}", t.n)),
                path: Some(t.path.clone()),
                name: Some(name.clone()),
                mime,
                facts: Some(json!({"title": name, "inside": t.inside})),
            });
        }
        let left: Vec<Value> = got
            .left
            .iter()
            .take(100)
            .map(|(n, why)| json!({"name": n, "why": why}))
            .collect();
        let facts = json!({"archive": {"files": got.taken.len(), "bytes": got.bytes, "left": got.left.len(),
                                       "left_first": left}});
        Ok(StepOutputs {
            facts: vec![NewFacts {
                source: FactSource::Embedded,
                data: facts,
                confidence: None,
            }],
            children,
            ..StepOutputs::default()
        }
        .value("files", json!(listed)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOM: Room = Room {
        files: 10,
        file_bytes: 1000,
        all_bytes: 1500,
    };

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("fusion-archives-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn zip_of(path: &Path, files: &[(&str, &[u8])]) {
        let mut z = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        for (n, b) in files {
            z.start_file(*n, zip::write::SimpleFileOptions::default())
                .unwrap();
            z.write_all(b).unwrap();
        }
        z.finish().unwrap();
    }

    #[test]
    fn a_zips_files_come_out_inside_their_own_folders() {
        let d = dir("zip");
        let z = d.join("a.zip");
        zip_of(
            &z,
            &[
                ("notes/a.txt", b"one"),
                ("more/a.txt", b"two"),
                ("../../out.txt", b"three"),
                ("__MACOSX/._a.txt", b"x"),
                ("big.bin", &[0; 1200]),
            ],
        );
        let got = unpack(&z, &d.join("w"), ROOM, &CancellationToken::new()).unwrap();
        let names: Vec<_> = got.taken.iter().map(|t| t.inside.as_str()).collect();
        assert_eq!(names, ["notes/a.txt", "more/a.txt", "../../out.txt"]);
        assert!(got.taken.iter().all(|t| t.path.starts_with(d.join("w"))));
        assert_eq!(std::fs::read(&got.taken[1].path).unwrap(), b"two");
        assert_eq!(got.left.len(), 1);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_tar_gz_and_a_lone_gz() {
        let d = dir("tar");
        let mut t = tar::Builder::new(Vec::new());
        let mut h = tar::Header::new_ustar();
        h.set_size(5);
        h.set_mode(0o644);
        h.set_cksum();
        t.append_data(&mut h, "x/hello.txt", &b"hello"[..]).unwrap();
        let raw = t.into_inner().unwrap();
        let gz = |b: &[u8]| {
            let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            e.write_all(b).unwrap();
            e.finish().unwrap()
        };
        std::fs::write(d.join("a.tar"), &raw).unwrap();
        std::fs::write(d.join("a.tgz"), gz(&raw)).unwrap();
        std::fs::write(d.join("log.txt.gz"), gz(b"line")).unwrap();
        for (f, inside) in [
            ("a.tar", "x/hello.txt"),
            ("a.tgz", "x/hello.txt"),
            ("log.txt.gz", "log.txt"),
        ] {
            let got = unpack(&d.join(f), &d.join("w"), ROOM, &CancellationToken::new()).unwrap();
            assert_eq!(got.taken.len(), 1, "{f}");
            assert_eq!(got.taken[0].inside, inside);
        }
        std::fs::write(d.join("a.7z"), b"7z\xbc\xaf").unwrap();
        let e = unpack(&d.join("a.7z"), &d, ROOM, &CancellationToken::new()).unwrap_err();
        assert_eq!(e.kind, "unsupported");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
