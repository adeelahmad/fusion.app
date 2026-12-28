//! Letting memory go: the models nobody has used for a while, the caches that hold a model without a place in the
//! budget, and the pages the allocator keeps for itself afterwards.

use std::sync::{Mutex, PoisonError};
use std::time::Duration;

/// Asked to let its model go if nobody has used it for this long; true when it did.
pub type LetGo = fn(Duration) -> bool;

static ALSO: Mutex<Vec<(&'static str, LetGo)>> = Mutex::new(Vec::new());

/// A cache that holds a model but takes no place in the budget: asked to let it go when idle models are.
pub fn also(what: &'static str, let_go: LetGo) {
    let mut all = ALSO.lock().unwrap_or_else(PoisonError::into_inner);
    if !all.iter().any(|(w, _)| *w == what) {
        all.push((what, let_go));
    }
}

/// Every model unused for `unused` let go, those in the budget and those not; their names.
pub fn let_go(unused: Duration) -> Vec<String> {
    let mut gone = crate::global().unload_idle(Some(unused));
    let all = ALSO.lock().unwrap_or_else(PoisonError::into_inner).clone();
    gone.extend(
        all.iter()
            .filter(|(_, f)| f(unused))
            .map(|(what, _)| (*what).to_string()),
    );
    gone
}

/// Hand the memory the allocator kept after a model went back to the computer (it keeps it for the next time
/// otherwise, and the process looks as large as before).
pub fn give_back() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: malloc_trim only releases free memory at the top of glibc's heaps; it takes no pointer and may be
    // called from any thread.
    unsafe {
        libc::malloc_trim(0);
    }
    #[cfg(target_vendor = "apple")]
    {
        unsafe extern "C" {
            fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize) -> usize;
        }
        // SAFETY: a null zone means every zone, and a goal of 0 as much as can be; only free memory is released.
        unsafe {
            malloc_zone_pressure_relief(std::ptr::null_mut(), 0);
        }
    }
}

/// What this process and the programs under it take of the computer's memory, as the system's own monitor shows it.
/// On a Mac that counts the graphics memory a model holds, which the resident size leaves out.
pub fn footprint() -> u64 {
    crate::sum_tree(|pid, resident| physical(pid).unwrap_or(0).max(resident))
}

#[cfg(target_os = "macos")]
fn physical(pid: u32) -> Option<u64> {
    let pid = i32::try_from(pid).ok()?;
    let mut info = std::mem::MaybeUninit::<libc::rusage_info_v2>::zeroed();
    // SAFETY: `info` is a zeroed rusage_info_v2, the struct RUSAGE_INFO_V2 fills in, and lives through the call.
    let code = unsafe {
        libc::proc_pid_rusage(
            pid,
            libc::RUSAGE_INFO_V2,
            info.as_mut_ptr().cast::<libc::rusage_info_t>(),
        )
    };
    if code != 0 {
        return None;
    }
    // SAFETY: every field is a plain number, valid when zeroed, and the call above filled them in.
    Some(unsafe { info.assume_init() }.ri_phys_footprint)
}

#[cfg(not(target_os = "macos"))]
fn physical(_pid: u32) -> Option<u64> {
    None
}
