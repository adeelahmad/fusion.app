//! What the Unix code gets from nix and `std::os::unix`, done the Windows way (this module is built on
//! Windows only), as CPython's os, socket, shutil and psutil do it there: processes ended, the host name
//! and free space through sysinfo; a file's volume, index and links through winapi-util (what
//! `os.stat` reads with GetFileInformationByHandle); FILETIMEs as `st_*time_ns`.

use std::path::{Path, PathBuf};

/// `Popen.terminate()` / `Popen.kill()` and psutil's `terminate()` / `kill()` on Windows, which are one
/// thing there: TerminateProcess (sysinfo asks `taskkill /F` for it). True when the process is gone or
/// was ended.
pub fn kill(pid: u32) -> bool {
    let Ok(mut system) = sysinfo::System::new() else {
        return false;
    };
    let pid = sysinfo::Pid::from_u32(pid);
    system.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[pid]), true);
    system.process(pid).is_none_or(sysinfo::Process::kill)
}

/// `socket.gethostname()` on Windows: the computer's DNS host name (GetComputerNameExW with
/// ComputerNamePhysicalDnsHostname, as CPython asks for it).
pub fn hostname() -> Option<String> {
    sysinfo::System::host_name().ok()
}

/// `shutil.disk_usage(path).free` on Windows: the free bytes of the volume holding path (the disk
/// whose mount point is the longest that path starts with: a drive, or a volume mounted in a folder).
pub fn disk_free(path: &Path) -> Option<u64> {
    on_disk(path, sysinfo::Disk::available_space)
}

/// The size of the volume holding path.
pub fn disk_total(path: &Path) -> Option<u64> {
    on_disk(path, sysinfo::Disk::total_space)
}

fn on_disk(path: &Path, what: fn(&sysinfo::Disk) -> u64) -> Option<u64> {
    let full = with_slash(&plain(&std::path::absolute(path).ok()?));
    let disks = sysinfo::Disks::new_with_refreshed_list().ok()?;
    disks
        .iter()
        .map(|d| (with_slash(d.mount_point()), d))
        .filter(|(m, _)| full.starts_with(m.as_str()))
        .max_by_key(|(m, _)| m.len())
        .map(|(_, d)| what(d))
}

/// A path's text, lower case (Windows' names ignore case) and ending with one `\`, so a prefix of it
/// is a whole folder.
fn with_slash(p: &Path) -> String {
    let mut t = p.to_string_lossy().to_lowercase();
    if !t.ends_with('\\') {
        t.push('\\');
    }
    t
}

/// `os.path.realpath`'s form of a path std gives in the extended form: `\\?\C:\x` as `C:\x`,
/// `\\?\UNC\server\share` as `\\server\share` (any other form is kept).
pub fn plain(p: &Path) -> PathBuf {
    let t = p.to_string_lossy();
    if let Some(rest) = t.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    match t.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => p.to_path_buf(),
    }
}

/// What `os.stat` (follow) or `os.lstat` reads with GetFileInformationByHandle on Windows: the volume's
/// serial number (`st_dev`), the file's index on it (`st_ino`) and its hard links (`st_nlink`).
pub fn file_ids(path: &Path, follow: bool) -> std::io::Result<(u64, u64, u64)> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_READ_ATTRIBUTES: u32 = 0x0080;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000; // (a folder opens too)
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000; // (the link itself, not where it points)
    let flags = if follow {
        FILE_FLAG_BACKUP_SEMANTICS
    } else {
        FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT
    };
    let f = std::fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(flags)
        .open(path)?;
    let info = winapi_util::file::information(&f)?;
    Ok((
        info.volume_serial_number(),
        info.file_index(),
        info.number_of_links(),
    ))
}

/// The system's words for an error code as CPython shows a WinError: FormatMessage's text (which std
/// reads) without std's " (os error N)" and the final full stop.
pub fn error_text(code: i32) -> String {
    let text = std::io::Error::from_raw_os_error(code).to_string();
    let text = text
        .strip_suffix(&format!(" (os error {code})"))
        .unwrap_or(&text);
    text.trim_end_matches(|c: char| c == '.' || c.is_whitespace())
        .to_string()
}

/// A FILETIME (100 ns steps since 1601) as nanoseconds since 1970: CPython's `st_*time_ns`.
pub fn filetime_ns(ft: u64) -> i128 {
    (i128::from(ft) - 116_444_736_000_000_000) * 100
}

/// `os.stat(p).st_mtime_ns` on Windows (the last write).
pub fn mtime_ns(m: &std::fs::Metadata) -> i128 {
    use std::os::windows::fs::MetadataExt;
    filetime_ns(m.last_write_time())
}
