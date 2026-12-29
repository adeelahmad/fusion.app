//! Making folders, renaming and moving. A move changes the disk and the catalogue together: the rows change in a
//! transaction, the file is renamed inside it, then the transaction is kept. What a stop leaves half done is undone at
//! the next start ([`finish`]), from a note of the move written first.

use std::path::{MAIN_SEPARATOR, Path, PathBuf};

use fusion_catalogue::store::Db;
use fusion_catalogue::{Store, clock};
use fusion_config::Result;
use fusion_reads::db;
use fusion_reads::outputs::{output_base, outputs};
use fusion_reads::py::{int, s};
use pycompat::Py;
use serde_json::{Value, json};

use crate::roots::{Place, Roots, err, name_of, os};
use crate::schema;

/// Begins the name of a copy on its way to another disk.
const PART: &str = ".fusion-part-";

/// One rename.
#[derive(Debug, Clone)]
pub(crate) struct Step {
    pub from: PathBuf,
    pub to: PathBuf,
    pub dir: bool,
    /// Whether the catalogue's rows go with it.
    pub rows: bool,
}

pub(crate) fn hex() -> Result<String> {
    let mut raw = [0u8; 8];
    getrandom::fill(&mut raw).map_err(|e| err(e.to_string()))?;
    Ok(raw.iter().map(|b| format!("{b:02x}")).collect())
}

/// A name a person typed, as a file's or folder's: refused with the reason rather than changed behind their back.
pub fn good_name(name: &str) -> Result<String> {
    let n = name.trim();
    if n.is_empty() {
        return Err(err("Give it a name."));
    }
    if let Some(c) = n
        .chars()
        .find(|c| c.is_control() || "/\\<>:\"|?*".contains(*c))
    {
        return Err(err(if c.is_control() {
            "A name can't have line breaks in it.".to_string()
        } else {
            format!("A name can't have {c} in it.")
        }));
    }
    if n.starts_with('.') {
        return Err(err(
            "A name that begins with a dot is hidden. Leave the dot out.",
        ));
    }
    if n.ends_with('.') {
        return Err(err("A name can't end with a dot."));
    }
    let stem = n.split('.').next().unwrap_or_default().to_ascii_uppercase();
    let numbered = |p: &str| {
        stem.len() == 4 && stem.starts_with(p) && stem.ends_with(|c: char| c.is_ascii_digit())
    };
    if ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str()) || numbered("COM") || numbered("LPT") {
        return Err(err(format!(
            "Windows keeps the name {stem} for itself. Choose another."
        )));
    }
    if n.len() > 200 {
        return Err(err("That name is too long."));
    }
    Ok(n.to_string())
}

/// `name` in `dir`, or `name (2)` and so on when something there has it.
pub fn free(dir: &Path, name: &str) -> PathBuf {
    let (stem, ext) = match name.rsplit_once('.') {
        Some((a, e)) if !a.is_empty() && e.len() <= 12 => (a, format!(".{e}")),
        _ => (name, String::new()),
    };
    let mut to = dir.join(name);
    let mut n = 1;
    while std::fs::symlink_metadata(&to).is_ok() {
        n += 1;
        to = dir.join(format!("{stem} ({n}){ext}"));
    }
    to
}

/// The transcripts beside a recording, which go where it goes.
pub(crate) fn beside(p: &Path) -> Vec<PathBuf> {
    outputs(p)
        .into_iter()
        .map(|(_, o)| o)
        .filter(|o| o.is_file())
        .collect()
}

/// The rename of a file or folder, and of the transcripts beside a file.
pub(crate) fn steps(from: &Path, to: &Path) -> Vec<Step> {
    let dir = from.is_dir();
    let mut out = vec![Step {
        from: from.into(),
        to: to.into(),
        dir,
        rows: true,
    }];
    if !dir {
        let (was, now) = (output_base(from), output_base(to));
        for o in beside(from) {
            let rest = name_of(&o)[was.len()..].to_string();
            out.push(Step {
                from: o,
                to: to.with_file_name(format!("{now}{rest}")),
                dir: false,
                rows: false,
            });
        }
    }
    out
}

/// `path = from`, or below it. The arguments: `from`, then (for a folder) its length and itself again.
pub(crate) fn under(col: &str, from: &Path, dir: bool) -> (String, Vec<Py>) {
    let f = from.to_string_lossy();
    if dir {
        let pre = format!("{f}{MAIN_SEPARATOR}");
        (
            format!("substr({col}, 1, ?) = ?"),
            vec![int(pre.chars().count() as i64), s(pre)],
        )
    } else {
        (format!("{col} = ?"), vec![s(f)])
    }
}

pub(crate) fn rows_at(
    d: &Db,
    table: &str,
    cols: &str,
    from: &Path,
    dir: bool,
) -> Result<Vec<pycompat::Dict>> {
    let (w, args) = under("path", from, dir);
    d.dicts(&format!("SELECT {cols} FROM {table} WHERE {w}"), &args)
}

/// Refuses while a file there is being read or transcribed: its results would be written where it was.
pub(crate) fn not_busy(st: &Store, from: &Path, dir: bool) -> Result<()> {
    let (w, args) = under("path", from, dir);
    if let Some(r) = db::one(
        st,
        &format!("SELECT path FROM processing WHERE {w} LIMIT 1"),
        &args,
    )? {
        let name = name_of(Path::new(&db::at(&r, "path").to_str()));
        return Err(err(format!(
            "{name} is being transcribed now. Try again when that's done."
        )));
    }
    Ok(())
}

fn with(mut a: Vec<Py>, b: &[Py]) -> Vec<Py> {
    a.extend_from_slice(b);
    a
}

/// The catalogue's rows of what was at `from` say `to`.
fn point(d: &mut Db, step: &Step) -> Result<()> {
    let (from, to, dir) = (&step.from, &step.to, step.dir);
    let (f, t) = (from.to_string_lossy(), to.to_string_lossy());
    let len = int(f.chars().count() as i64 + 1); // (where what follows `from` begins)
    // a file that was here once and went away behind Fusion's back may still have its row: it makes way
    let (w, args) = under("path", to, dir);
    d.execute(
        &format!("UPDATE media SET path = path || '.gone-' || id WHERE {w}"),
        &args,
    )?;
    d.execute(
        &format!("UPDATE resources SET path = path || '.gone-' || id, state = 'gone' WHERE {w}"),
        &args,
    )?;
    let (w, args) = under("path", from, dir);
    // the transcripts' paths, inside JSON: written with the letters as they are, or as \u escapes
    let plain = |x: &str| {
        Value::String(x.to_string())
            .to_string()
            .trim_end_matches('"')
            .to_string()
    };
    let ascii = |x: &str| db::dumps(&s(x)).trim_end_matches('"').to_string();
    let (a, b) = if dir {
        (
            format!("{f}{MAIN_SEPARATOR}"),
            format!("{t}{MAIN_SEPARATOR}"),
        )
    } else {
        (
            from.with_file_name(output_base(from))
                .to_string_lossy()
                .into_owned(),
            to.with_file_name(output_base(to))
                .to_string_lossy()
                .into_owned(),
        )
    };
    let mut pairs = vec![(plain(&a), plain(&b))];
    if ascii(&a) != plain(&a) {
        pairs.push((ascii(&a), ascii(&b)));
    }
    for (x, y) in pairs {
        d.execute(
            &format!(
                "UPDATE results SET outputs = replace(outputs, ?, ?) WHERE outputs IS NOT NULL AND media_id IN \
                 (SELECT id FROM media WHERE {w})"
            ),
            &with(vec![s(x), s(y)], &args),
        )?;
    }
    if dir {
        d.execute(
            &format!(
                "UPDATE media SET dir = ? || substr(dir, ?), path = ? || substr(path, ?) WHERE {w}"
            ),
            &with(vec![s(&*t), len.clone(), s(&*t), len.clone()], &args),
        )?;
        d.execute(
            &format!("UPDATE resources SET path = ? || substr(path, ?) WHERE {w}"),
            &with(vec![s(&*t), len.clone()], &args),
        )?;
        d.execute(
            "UPDATE files_versions SET path = ? || substr(path, ?) WHERE substr(path, 1, ?) = ?",
            &with(vec![s(&*t), len.clone()], &args),
        )?;
        let mut also = args.clone();
        also.push(s(&*f));
        let w = "substr(path, 1, ?) = ? OR path = ?";
        d.execute(
            &format!("UPDATE OR REPLACE files_folders SET path = ? || substr(path, ?) WHERE {w}"),
            &with(vec![s(&*t), len], &also),
        )?;
    } else {
        let name = name_of(to);
        let ext = fusion_reads::sources::ext_of(&name);
        d.execute(
            // (`ext` as it was written: with its dot or without)
            "UPDATE media SET path = ?, dir = ?, name = ?, \
             ext = CASE WHEN ext LIKE '.%' THEN '.' || ? ELSE ? END WHERE path = ?",
            &[
                s(&*t),
                s(to.parent().unwrap_or(to).to_string_lossy()),
                s(&name),
                s(&ext),
                s(&ext),
                s(&*f),
            ],
        )?;
        d.execute(
            "UPDATE resources SET path = ?, name = ?, ext = CASE WHEN ext LIKE '.%' THEN '.' || ? ELSE ? END WHERE path = ?",
            &[s(&*t), s(&name), s(&ext), s(&ext), s(&*f)],
        )?;
        d.execute(
            "UPDATE files_versions SET path = ? WHERE path = ?",
            &[s(&*t), s(&*f)],
        )?;
    }
    Ok(())
}

fn copy_all(from: &Path, to: &Path) -> std::io::Result<()> {
    let meta = std::fs::symlink_metadata(from)?;
    if meta.is_dir() {
        std::fs::create_dir(to)?;
        for e in std::fs::read_dir(from)? {
            let e = e?;
            copy_all(&e.path(), &to.join(e.file_name()))?;
        }
        return Ok(());
    }
    if meta.file_type().is_symlink() {
        return Err(std::io::Error::other(format!(
            "{} is a link, which can't go to another disk",
            name_of(from)
        )));
    }
    if std::fs::copy(from, to)? != meta.len() {
        return Err(std::io::Error::other(format!(
            "{} changed while it was copied",
            name_of(from)
        )));
    }
    let f = std::fs::File::options().write(true).open(to)?;
    if let Ok(t) = meta.modified() {
        f.set_modified(t)?;
    }
    f.sync_all()
}

/// Whether a rename from one folder to the other can work.
fn one_disk(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        match (std::fs::metadata(a), std::fs::metadata(b)) {
            (Ok(x), Ok(y)) => x.dev() == y.dev(),
            _ => true,
        }
    }
    #[cfg(not(unix))]
    {
        let disk = |p: &Path| {
            std::fs::canonicalize(p)
                .ok()
                .and_then(|p| p.components().next().map(|c| c.as_os_str().to_os_string()))
        };
        disk(a) == disk(b)
    }
}

fn remove(p: &Path) -> std::io::Result<()> {
    if p.is_dir() {
        std::fs::remove_dir_all(p)
    } else {
        std::fs::remove_file(p)
    }
}

/// Renames back what was renamed, the last first.
fn undo(steps: &[(PathBuf, PathBuf)]) {
    for (from, to) in steps.iter().rev() {
        let there = |p: &Path| std::fs::symlink_metadata(p).is_ok();
        if there(to) && !there(from) {
            let _ = std::fs::rename(to, from);
        }
        if name_of(from).starts_with(PART) {
            let _ = remove(from); // (a copy of ours: the original never left)
        }
    }
}

/// The renames and `also`, all or nothing. A file going to another disk is copied there first, and its original
/// deleted once everything else is done.
pub(crate) fn carry(
    st: &Store,
    steps: &[Step],
    also: impl FnOnce(&mut Db) -> Result<()>,
) -> Result<()> {
    schema::ensure(st)?;
    let id = hex()?;
    let mut real: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut leave: Vec<PathBuf> = Vec::new();
    let drop_parts = |real: &[(PathBuf, PathBuf)]| {
        for (p, _) in real.iter().filter(|(p, _)| name_of(p).starts_with(PART)) {
            let _ = remove(p);
        }
    };
    for (n, x) in steps.iter().enumerate() {
        let (a, b) = (
            x.from.parent().unwrap_or(&x.from),
            x.to.parent().unwrap_or(&x.to),
        );
        if one_disk(a, b) {
            real.push((x.from.clone(), x.to.clone()));
            continue;
        }
        let part = b.join(format!("{PART}{id}-{n}"));
        real.push((part.clone(), x.to.clone()));
        if let Err(e) = copy_all(&x.from, &part) {
            drop_parts(&real);
            return Err(os(&e, &name_of(&x.from)));
        }
        leave.push(x.from.clone());
    }
    let note: Vec<Value> = real
        .iter()
        .map(|(a, b)| json!([a.to_string_lossy(), b.to_string_lossy()]))
        .collect();
    let noted = db::exec(
        st,
        "INSERT INTO files_moving(id, steps, at) VALUES (?, ?, ?)",
        &[
            s(&id),
            s(Value::from(note).to_string()),
            Py::Float(clock::time()),
        ],
    )
    .and_then(|_| db::commit(st));
    if let Err(e) = noted {
        drop_parts(&real);
        return Err(e);
    }
    let went = st.with(|d| {
        let done = (|| {
            for x in steps.iter().filter(|x| x.rows) {
                point(d, x)?;
            }
            also(d)?;
            d.execute("DELETE FROM files_moving WHERE id = ?", &[s(&id)])?;
            for (from, to) in &real {
                // (a rename on Unix writes over what's there: looked at right before, with the catalogue held)
                let same_but_case =
                    from.to_string_lossy().to_lowercase() == to.to_string_lossy().to_lowercase();
                if !same_but_case && std::fs::symlink_metadata(to).is_ok() {
                    return Err(err(format!(
                        "There's already something called {} there.",
                        name_of(to)
                    )));
                }
                std::fs::rename(from, to).map_err(|e| os(&e, &name_of(to)))?;
            }
            d.commit()
        })();
        if done.is_err() {
            let _ = d.rollback();
            undo(&real);
        }
        done
    });
    if let Err(e) = went {
        let _ = db::exec(st, "DELETE FROM files_moving WHERE id = ?", &[s(&id)])
            .and_then(|_| db::commit(st));
        return Err(e);
    }
    for p in leave {
        remove(&p).map_err(|e| {
            err(format!(
                "{} is in its new place, but the old one couldn't be deleted: {e}",
                name_of(&p)
            ))
        })?;
    }
    Ok(())
}

/// Told of each file or folder that was given another place or name, once it has it: what keeps something of its own
/// about a file (the notes' titles) follows. It can't stop the move.
pub type Moved = fn(&Store, &Path, &Path);
static MOVED: std::sync::RwLock<Vec<Moved>> = std::sync::RwLock::new(Vec::new());

pub fn on_move(f: Moved) {
    MOVED.write().unwrap_or_else(|e| e.into_inner()).push(f);
}

pub(crate) fn moved(st: &Store, from: &Path, to: &Path) {
    for f in MOVED.read().unwrap_or_else(|e| e.into_inner()).clone() {
        f(st, from, to);
    }
}

/// Undoes moves a stop left half done. How many.
pub fn finish(st: &Store) -> Result<usize> {
    if !schema::here(st)? {
        return Ok(0);
    }
    let rows = db::all(st, "SELECT id, steps FROM files_moving", &[])?;
    for r in &rows {
        let steps: Vec<(PathBuf, PathBuf)> =
            serde_json::from_str::<Vec<(String, String)>>(&db::at(r, "steps").to_str())
                .unwrap_or_default()
                .into_iter()
                .map(|(a, b)| (a.into(), b.into()))
                .collect();
        undo(&steps);
        db::exec(
            st,
            "DELETE FROM files_moving WHERE id = ?",
            &[db::at(r, "id").clone()],
        )?;
        db::commit(st)?;
    }
    Ok(rows.len())
}

/// A new folder. Where it is.
pub fn new_folder(roots: &Roots, inside: &str, name: &str) -> Result<PathBuf> {
    let to = roots.folder(inside)?;
    let name = good_name(name)?;
    let p = to.path.join(&name);
    std::fs::create_dir(&p).map_err(|e| match e.kind() {
        std::io::ErrorKind::AlreadyExists => {
            err(format!("There's already something called {name} there."))
        }
        _ => os(&e, &name),
    })?;
    Ok(p)
}

/// The folders of a dropped folder, made below `inside` as they're needed.
pub fn folders_for(roots: &Roots, inside: &str, below: &str) -> Result<PathBuf> {
    let mut at = roots.folder(inside)?;
    for part in below.split('/').filter(|p| !p.is_empty()) {
        let next = at.path.join(good_name(part)?);
        match std::fs::create_dir(&next) {
            Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(os(&e, part)),
            _ => at = roots.folder(&next.to_string_lossy())?,
        }
    }
    Ok(at.path)
}

/// A new name for a file or folder. Where it is now.
pub fn rename(st: &Store, roots: &Roots, path: &str, name: &str) -> Result<PathBuf> {
    let p = roots.movable(path)?;
    let dir = p.path.is_dir();
    let mut name = good_name(name)?;
    let was = name_of(&p.path);
    let ext = fusion_reads::sources::ext_of(&was);
    if !dir && !ext.is_empty() && fusion_reads::sources::ext_of(&name).is_empty() {
        name = good_name(&format!("{name}.{ext}"))?; // (without its ending nothing would open it)
    }
    let to = p.path.with_file_name(&name);
    if to == p.path {
        return Ok(to);
    }
    let there = std::fs::read_dir(p.path.parent().unwrap_or(&p.path))
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| e.file_name().to_string_lossy() == name);
    let only_case = was.to_lowercase() == name.to_lowercase();
    if there || (!only_case && std::fs::symlink_metadata(&to).is_ok()) {
        return Err(err(format!(
            "There's already something called {name} there."
        )));
    }
    not_busy(st, &p.path, dir)?;
    carry(st, &steps(&p.path, &to), |_| Ok(()))?;
    moved(st, &p.path, &to);
    Ok(to)
}

/// Puts a file or folder in another folder (`name (2)` when its name is taken there). Where it is now.
pub fn move_to(st: &Store, roots: &Roots, path: &str, to: &Place) -> Result<PathBuf> {
    let p = roots.movable(path)?;
    let dir = p.path.is_dir();
    let name = name_of(&p.path);
    if p.path.parent() == Some(to.path.as_path()) {
        return Ok(p.path);
    }
    if dir && to.path.starts_with(&p.path) {
        return Err(err(format!("{name} can't go inside itself.")));
    }
    not_busy(st, &p.path, dir)?;
    let dest = free(&to.path, &name);
    let root = s(to.root.path.to_string_lossy());
    let at = dest.clone();
    carry(st, &steps(&p.path, &dest), move |d| {
        let (w, args) = under("path", &at, dir);
        d.execute(
            &format!("UPDATE resources SET watch_path = ? WHERE watch_path IS NOT NULL AND {w}"),
            &with(vec![root], &args),
        )?;
        Ok(())
    })?;
    moved(st, &p.path, &dest);
    Ok(dest)
}
