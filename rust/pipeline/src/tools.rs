//! The batch's subprocesses (pipeline.py's `run_tool` / `ffmpeg`): each in a process group of its
//! own (a Ctrl-C at the terminal is for pytts, which decides what happens to them), stderr read line
//! by line as it comes (whisper-cli's progress), every run logged, a failure raised with the tool's
//! last meaningful lines.

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::Path;
use std::process::Stdio;
use std::rc::Rc;
use std::time::Instant;

use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};

/// A tool that exited non-zero: the message has its last lines; `stderr` keeps everything it said.
#[derive(Debug, Clone)]
pub struct ToolError {
    pub message: String,
    pub stderr: String,
}

impl std::fmt::Display for ToolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// The children running now (their pids), so a second Ctrl-C can kill them all.
#[derive(Default)]
pub struct Children(RefCell<HashSet<u32>>);

impl Children {
    /// Kills every child (and its process group) at once.
    pub fn kill_all(&self) {
        for pid in self.0.borrow().iter() {
            kill(*pid);
        }
    }
}

#[cfg(unix)]
fn kill(pid: u32) {
    use nix::sys::signal::{Signal, killpg};
    use nix::unistd::Pid;
    if let Ok(pid) = i32::try_from(pid) {
        let _ = killpg(Pid::from_raw(pid), Signal::SIGKILL);
    }
}

#[cfg(windows)]
fn kill(pid: u32) {
    let _ = std::process::Command::new("taskkill")
        .args(["/F", "/T", "/PID", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Runs a tool, streaming its stderr lines to `on_line`. Returns (stdout, stderr), lossily decoded.
pub async fn run_tool(
    children: &Rc<Children>,
    cmd: &[String],
    mut on_line: Option<&mut dyn FnMut(&str)>,
) -> Result<(String, String), ToolError> {
    let started = Instant::now();
    let fail = |e: std::io::Error| ToolError {
        message: format!(
            "{}: {e}",
            Path::new(cmd.first().map_or("", String::as_str))
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
        ),
        stderr: String::new(),
    };
    let (bin, args) = cmd.split_first().ok_or_else(|| ToolError {
        message: "no command".into(),
        stderr: String::new(),
    })?;
    let mut c = tokio::process::Command::new(bin);
    c.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    c.process_group(0);
    let mut child = c.spawn().map_err(fail)?;
    let pid = child.id();
    if let Some(pid) = pid {
        children.0.borrow_mut().insert(pid);
    }
    let mut stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let read_out = async {
        let mut buf = Vec::new();
        if let Some(out) = stdout.as_mut() {
            let _ = out.read_to_end(&mut buf).await;
        }
        buf
    };
    let mut err_text = String::new();
    let pump_err = async {
        if let Some(err) = stderr {
            let mut reader = BufReader::new(err);
            let mut line = Vec::new();
            loop {
                line.clear();
                match reader.read_until(b'\n', &mut line).await {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        let s = String::from_utf8_lossy(&line).into_owned();
                        if let Some(f) = on_line.as_mut() {
                            f(&s);
                        }
                        err_text.push_str(&s);
                    }
                }
            }
        }
    };
    let (out, ()) = tokio::join!(read_out, pump_err);
    let status = child.wait().await;
    if let Some(pid) = pid {
        children.0.borrow_mut().remove(&pid);
    }
    let status = status.map_err(fail)?;
    let code = exit_code(&status);
    fusion_reads::logs::ran(cmd, started.elapsed().as_secs_f64(), Some(code), &err_text);
    if code != 0 {
        let lines: Vec<&str> = pycompat::splitlines(&err_text)
            .into_iter()
            .filter(|l| !pycompat::strip(l).is_empty() && !l.contains("_print_timings"))
            .collect();
        let last = &lines[lines.len().saturating_sub(2)..];
        let name = Path::new(bin)
            .file_name()
            .map_or_else(|| bin.clone(), |n| n.to_string_lossy().into_owned());
        return Err(ToolError {
            message: format!("{name} exit {code}: {}", last.join(" | ")),
            stderr: err_text,
        });
    }
    Ok((String::from_utf8_lossy(&out).into_owned(), err_text))
}

/// The exit status as Python's `returncode`: the code, or minus the signal that ended it.
fn exit_code(status: &std::process::ExitStatus) -> i32 {
    if let Some(code) = status.code() {
        return code;
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = status.signal() {
            return -sig;
        }
    }
    -1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local<F: std::future::Future>(f: F) -> F::Output {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        tokio::task::LocalSet::new().block_on(&rt, f)
    }

    #[cfg(unix)]
    #[test]
    fn lines_as_they_come_and_the_last_two_on_failure() {
        local(async {
            let kids = Rc::new(Children::default());
            let mut seen = Vec::new();
            let mut on = |l: &str| seen.push(l.trim_end().to_string());
            let cmd: Vec<String> = [
                "sh",
                "-c",
                "echo out; echo a >&2; echo b >&2; echo 'x _print_timings' >&2; echo c >&2; exit 3",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect();
            let err = run_tool(&kids, &cmd, Some(&mut on)).await.unwrap_err();
            assert_eq!(err.message, "sh exit 3: b | c");
            assert_eq!(seen, vec!["a", "b", "x _print_timings", "c"]);
            let ok: Vec<String> = ["sh", "-c", "printf 'hi'"]
                .iter()
                .map(|s| s.to_string())
                .collect();
            assert_eq!(run_tool(&kids, &ok, None).await.unwrap().0, "hi");
            assert!(kids.0.borrow().is_empty());
        });
    }
}
