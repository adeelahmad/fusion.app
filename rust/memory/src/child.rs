//! The OS's own limit on a program Fusion started, where the OS has one that works: RLIMIT_DATA on Linux
//! (since 4.7 it counts the heap and private anonymous mappings, not the address space a runtime reserves),
//! a Job Object with a per-process memory limit on Windows. macOS enforces neither RLIMIT_AS nor RLIMIT_DATA
//! on mmap, so there nothing is set and the budget's accounting (the process tree's memory) holds it.

/// Limit the running process `pid` to `bytes`: Ok(true) when the OS took it, Ok(false) when this OS has
/// no limit that works (or `bytes` is 0).
#[cfg(target_os = "linux")]
pub fn limit_pid(pid: u32, bytes: u64) -> Result<bool, String> {
    if bytes == 0 {
        return Ok(false);
    }
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return Err(format!("no process {pid}"));
    };
    let want = libc::rlimit {
        rlim_cur: bytes as libc::rlim_t,
        rlim_max: bytes as libc::rlim_t,
    };
    let mut old = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: prlimit reads `want` and writes `old`, both live, properly aligned rlimit values on this stack.
    let r = unsafe { libc::prlimit(pid, libc::RLIMIT_DATA, &want, &mut old) };
    if r == 0 {
        Ok(true)
    } else {
        Err(format!(
            "couldn't limit process {pid}'s memory: {}",
            std::io::Error::last_os_error()
        ))
    }
}

#[cfg(windows)]
pub fn limit_pid(pid: u32, bytes: u64) -> Result<bool, String> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_PROCESS_MEMORY,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE,
    };
    if bytes == 0 {
        return Ok(false);
    }
    let last = || std::io::Error::last_os_error().to_string();
    // SAFETY: plain Win32 calls on handles this function opens and closes itself; the limit structure is a
    // zeroed plain-data struct that lives on this stack for the call that reads it.
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return Err(format!("couldn't make a job object: {}", last()));
        }
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_PROCESS_MEMORY;
        info.ProcessMemoryLimit = usize::try_from(bytes).unwrap_or(usize::MAX);
        let set = SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&raw const info).cast(),
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        if set == 0 {
            let e = last();
            CloseHandle(job);
            return Err(format!("couldn't set the job's memory limit: {e}"));
        }
        let process = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid);
        if process.is_null() {
            let e = last();
            CloseHandle(job);
            return Err(format!("couldn't open process {pid}: {e}"));
        }
        let assigned = AssignProcessToJobObject(job, process);
        let e = last();
        CloseHandle(process);
        // the job lives on while the process is in it (no kill-on-close: closing this handle ends nothing)
        CloseHandle(job);
        if assigned == 0 {
            return Err(format!("couldn't put process {pid} in a job: {e}"));
        }
        Ok(true)
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
pub fn limit_pid(_pid: u32, _bytes: u64) -> Result<bool, String> {
    Ok(false)
}
