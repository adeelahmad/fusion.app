//! Windows' ways for what watch.py does to a run's process group with signals on Unix (built on Windows
//! only): psutil's suspend() and resume() of the run and its descendants (NtSuspendProcess and
//! NtResumeProcess, which psutil calls), and Ctrl-Break to the group the run leads
//! (`Popen.send_signal(CTRL_BREAK_EVENT)`, for a run started with CREATE_NEW_PROCESS_GROUP).

use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate};

/// psutil's `[top] + top.children(recursive=True)`: the process and its descendants, parents first (a
/// child counts only when it started after its parent, as psutil checks, so a reused pid doesn't
/// bring in a stranger). Empty when the process is gone.
pub fn tree(pid: u32) -> Vec<u32> {
    let Ok(mut sys) = sysinfo::System::new() else {
        return Vec::new();
    };
    sys.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
    let procs = sys.processes();
    let top = Pid::from_u32(pid);
    if !procs.contains_key(&top) {
        return Vec::new();
    }
    let mut found = vec![top];
    let mut i = 0;
    while i < found.len() {
        let parent = found[i];
        let born = procs.get(&parent).map_or(0, sysinfo::Process::start_time);
        let children: Vec<Pid> = procs
            .iter()
            .filter(|&(pid, p)| {
                p.parent() == Some(parent) && p.start_time() >= born && !found.contains(pid)
            })
            .map(|(pid, _)| *pid)
            .collect();
        found.extend(children);
        i += 1;
    }
    found.into_iter().map(Pid::as_u32).collect()
}

/// psutil's `Process(pid).suspend()` (`resume()` when `resume`) on Windows: NtSuspendProcess
/// (NtResumeProcess) on a handle opened for it. False when that can't be done (gone, not this user's).
#[expect(
    unsafe_code,
    reason = "suspending a whole process is only in ntdll's C API (psutil calls the same)"
)]
pub fn suspend(pid: u32, resume: bool) -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SUSPEND_RESUME};
    // SAFETY: OpenProcess takes no pointers; it returns a handle, or null when it fails (checked).
    let handle = unsafe { OpenProcess(PROCESS_SUSPEND_RESUME, 0, pid) };
    if handle.is_null() {
        return false;
    }
    // SAFETY: `handle` is a process handle opened above with PROCESS_SUSPEND_RESUME, the right these
    // calls need, and it stays open until CloseHandle below.
    let status = unsafe {
        if resume {
            ntapi::ntpsapi::NtResumeProcess(handle.cast())
        } else {
            ntapi::ntpsapi::NtSuspendProcess(handle.cast())
        }
    };
    // SAFETY: `handle` was opened above and is closed once, here.
    unsafe { CloseHandle(handle) };
    status >= 0 // NT_SUCCESS
}

/// `os.kill(pid, CTRL_BREAK_EVENT)`: Ctrl-Break to the process group `pid` leads, which takes it as
/// a Ctrl-C (pytts's runs stop gracefully on it). False when Windows refuses (no console in common).
#[expect(
    unsafe_code,
    reason = "sending a console control event is only in kernel32's C API"
)]
pub fn ctrl_break(pid: u32) -> bool {
    use windows_sys::Win32::System::Console::{CTRL_BREAK_EVENT, GenerateConsoleCtrlEvent};
    // SAFETY: GenerateConsoleCtrlEvent takes two integers and no pointers.
    unsafe { GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, pid) != 0 }
}
