//! Keys and passwords in memory. What a process holds for as long as it runs is a [`Secret`]: in a page of its own that
//! the system doesn't write to swap (nor, on Linux, to a crash file), wiped before it's given back. What is only passing
//! through (a passphrase typed, a key on its way to a cipher) is a [`Zeroizing`]. A program calls [`no_dumps`] first
//! thing, so a crash leaves no copy of its memory on the disk.
//!
//! None of this keeps out a program that already runs as this person and may read other programs' memory: while Fusion
//! is open, its key is in there.

use std::fmt;
use std::sync::Arc;

pub use zeroize::{Zeroize, Zeroizing};

mod held;

/// Bytes only this process should ever see. A clone is the same bytes, not another copy of them.
#[derive(Clone)]
pub struct Secret(Arc<held::Held>);

impl Secret {
    pub fn new(bytes: &[u8]) -> Secret {
        Secret(Arc::new(held::Held::new(bytes)))
    }

    pub fn bytes(&self) -> &[u8] {
        self.0.bytes()
    }

    /// Whether the system promised to keep them out of swap (it may have no room for more).
    pub fn is_locked(&self) -> bool {
        self.0.is_locked()
    }
}

impl From<Zeroizing<Vec<u8>>> for Secret {
    fn from(v: Zeroizing<Vec<u8>>) -> Secret {
        Secret::new(&v)
    }
}

impl From<Zeroizing<String>> for Secret {
    fn from(v: Zeroizing<String>) -> Secret {
        Secret::new(v.as_bytes())
    }
}

/// How long it is, and nothing else: a log line with one in it tells nobody anything.
impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Secret({} bytes)", self.bytes().len())
    }
}

/// Bytes as hex, in text that's wiped after use.
pub fn hex(b: &[u8]) -> Zeroizing<String> {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    // (made at its full length at once: a text that grows leaves its shorter self behind)
    let mut s = Zeroizing::new(String::with_capacity(b.len() * 2));
    for x in b {
        s.push(char::from(DIGITS[usize::from(x >> 4)]));
        s.push(char::from(DIGITS[usize::from(x & 15)]));
    }
    s
}

/// From here on, a crash of this process or of a program it starts writes no copy of its memory to the disk.
pub fn no_dumps() {
    #[cfg(unix)]
    {
        use nix::sys::resource::{Resource, setrlimit};
        let _ = setrlimit(Resource::RLIMIT_CORE, 0, 0);
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Diagnostics::Debug::{
            GetErrorMode, SEM_NOGPFAULTERRORBOX, SetErrorMode,
        };
        use windows_sys::Win32::System::ErrorReporting::{
            WER_FAULT_REPORTING_FLAG_NOHEAP, WerSetFlags,
        };
        // SAFETY: both take and give plain numbers, and change only how this process's crashes are reported.
        unsafe {
            SetErrorMode(GetErrorMode() | SEM_NOGPFAULTERRORBOX);
            let _ = WerSetFlags(WER_FAULT_REPORTING_FLAG_NOHEAP);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holds_what_it_was_given_and_tells_nobody() {
        for n in [0usize, 1, 32, 5000, 70_000] {
            let b: Vec<u8> = (0..n).map(|i| (i % 251) as u8).collect();
            let s = Secret::new(&b);
            assert_eq!(s.clone().bytes(), b);
            assert_eq!(format!("{s:?}"), format!("Secret({n} bytes)"));
        }
        assert_eq!(hex(&[0, 0x9f, 255]).as_str(), "009fff");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn it_stays_out_of_swap_and_crash_files() {
        let s = Secret::new(&[7; 32]);
        assert!(s.is_locked());
        let at = s.bytes().as_ptr() as usize;
        let maps = std::fs::read_to_string("/proc/self/smaps").expect("this process's memory");
        let mut mine = false;
        let flags = maps.lines().find_map(|l| {
            let range = l.split(' ').next().and_then(|r| r.split_once('-'));
            if let Some((a, b)) = range
                && let (Ok(a), Ok(b)) = (usize::from_str_radix(a, 16), usize::from_str_radix(b, 16))
            {
                mine = (a..b).contains(&at);
            }
            l.strip_prefix("VmFlags:").filter(|_| mine)
        });
        let flags = flags.expect("its page");
        assert!(flags.contains(" lo") && flags.contains(" dd"), "{flags}");
    }

    #[cfg(unix)]
    #[test]
    fn a_crash_leaves_nothing() {
        use nix::sys::resource::{Resource, getrlimit};
        no_dumps();
        assert_eq!(getrlimit(Resource::RLIMIT_CORE).expect("the limit"), (0, 0));
    }
}
