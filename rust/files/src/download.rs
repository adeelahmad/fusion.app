//! Files saved from the page: one as it is, several or a folder as a zip made while it's sent.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::sync::{Arc, Mutex};

use fusion_config::Result;
use fusion_reads::api::Reply;

use crate::roots::{Place, err, name_of};

/// What's written goes to whoever reads the answer; it stops when they do.
struct Sender(SyncSender<Vec<u8>>, Vec<u8>);

const CHUNK: usize = 256 * 1024;

impl Write for Sender {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.1.extend_from_slice(b);
        if self.1.len() >= CHUNK {
            self.flush()?;
        }
        Ok(b.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        if self.1.is_empty() {
            return Ok(());
        }
        self.0
            .send(std::mem::take(&mut self.1))
            .map_err(|_| std::io::Error::from(std::io::ErrorKind::BrokenPipe))
    }
}

fn attached(name: &str) -> Vec<(String, String)> {
    vec![(
        "Content-Disposition".into(),
        format!(
            "attachment; filename*=UTF-8''{}",
            fusion_reads::storage::quote(name)
        ),
    )]
}

pub fn file(path: PathBuf, name: &str) -> Reply {
    Reply::File {
        path,
        headers: attached(name),
    }
}

fn add<W: Write + std::io::Seek>(
    z: &mut zip::ZipWriter<W>,
    p: &Path,
    name: &str,
) -> std::io::Result<()> {
    let plain = zip::write::SimpleFileOptions::default()
        .large_file(true)
        .compression_method(zip::CompressionMethod::Stored);
    let meta = std::fs::symlink_metadata(p)?;
    if meta.is_dir() {
        z.add_directory(name, plain)?;
        let mut inside: Vec<_> = std::fs::read_dir(p)?.flatten().collect();
        inside.sort_by_key(std::fs::DirEntry::file_name);
        for e in inside {
            let n = e.file_name().to_string_lossy().into_owned();
            if !n.starts_with('.') {
                add(z, &e.path(), &format!("{name}/{n}"))?;
            }
        }
    } else if meta.is_file() {
        let mut f = std::fs::File::open(p)?;
        z.start_file(name, plain)?;
        std::io::copy(&mut f, z)?;
    }
    Ok(())
}

/// These files and folders: one file as it is, anything else as a zip.
pub fn many(places: Vec<Place>) -> Result<Reply> {
    let one = match places.as_slice() {
        [] => return Err(err("Say which files to download.")),
        [p] => Some(p.clone()),
        _ => None,
    };
    if let Some(p) = one.as_ref().filter(|p| !p.path.is_dir()) {
        return Ok(file(p.path.clone(), &name_of(&p.path)));
    }
    let name = one.map_or_else(
        || "Files".to_string(),
        |p| {
            if p.is_root() {
                p.root.name
            } else {
                name_of(&p.path)
            }
        },
    );
    let (tx, rx) = sync_channel(8);
    std::thread::Builder::new()
        .name("download".into())
        .spawn(move || {
            let mut z = zip::ZipWriter::new_stream(Sender(tx, Vec::with_capacity(CHUNK)));
            let mut used = std::collections::HashSet::new();
            for p in &places {
                let mut name = name_of(&p.path);
                let mut n = 1;
                while !used.insert(name.clone()) {
                    n += 1;
                    name = format!("{n} {}", name_of(&p.path));
                }
                if add(&mut z, &p.path, &name).is_err() {
                    return; // (left unfinished: the zip doesn't open, so nobody takes a part of it for all of it)
                }
            }
            if let Ok(mut s) = z.finish() {
                let _ = s.flush();
            }
        })
        .map_err(|e| err(e.to_string()))?;
    let mut headers = attached(&format!("{name}.zip"));
    headers.push(("Content-Type".into(), "application/zip".into()));
    Ok(Reply::Stream {
        headers,
        rx: Arc::new(Mutex::new(Some(rx))),
    })
}
