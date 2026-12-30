#[cfg(unix)]
use zeroize::Zeroize;
use zeroize::Zeroizing;

/// Where a [`crate::Secret`]'s bytes are.
pub enum Held {
    /// Pages of their own; `locked`: kept out of swap.
    #[cfg(unix)]
    Pages {
        pages: memmap2::MmapMut,
        len: usize,
        locked: bool,
    },
    /// Where there are none to be had: wiped after use all the same.
    Plain(Zeroizing<Vec<u8>>),
}

impl Held {
    pub fn new(bytes: &[u8]) -> Held {
        #[cfg(unix)]
        if let Ok(mut pages) = memmap2::MmapMut::map_anon(bytes.len().max(1)) {
            let locked = pages.lock().is_ok();
            #[cfg(target_os = "linux")]
            let _ = pages.advise(memmap2::Advice::DontDump);
            pages[..bytes.len()].copy_from_slice(bytes);
            return Held::Pages {
                pages,
                len: bytes.len(),
                locked,
            };
        }
        Held::Plain(Zeroizing::new(bytes.to_vec()))
    }

    pub fn bytes(&self) -> &[u8] {
        match self {
            #[cfg(unix)]
            Held::Pages { pages, len, .. } => &pages[..*len],
            Held::Plain(b) => b,
        }
    }

    pub fn is_locked(&self) -> bool {
        match self {
            #[cfg(unix)]
            Held::Pages { locked, .. } => *locked,
            Held::Plain(_) => false,
        }
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Held::Pages { pages, .. } = self {
            pages.zeroize();
        }
    }
}
