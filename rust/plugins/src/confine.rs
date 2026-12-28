//! The box a plugin's programs run in (ADR-162): the operating system's own limits, put on before the program
//! starts.
//!
//! - It reads the system's folders, the plugin's folder and the files its item names; nothing else of yours: not
//!   your home folder, not Fusion's.
//! - It writes only its work folder, which is also its HOME and its TMPDIR.
//! - It reaches the network only when its plugin declares hosts (`permissions.network`). The system can't hold a
//!   program to those hosts, so the switch says "any site" when it does. One that only asks for Fusion's own API
//!   reaches that and nothing else.
//! - Linux: Landlock (files; TCP) and seccomp (no sockets but the ones above), on a thread of its own that then
//!   starts the program. macOS: the system's `sandbox-exec`. No box lets it talk to the desktop, the clipboard or
//!   the keychain. Windows has none yet: the program runs as you, and
//!   the page says so ([`available`]).
//!
//! A plugin allowed before this keeps running as it did, until you turn its box on; one allowed now starts in it.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLock};

use fusion_flow::contract::Job;
use serde_json::Value;

/// The plugins whose programs run in the box (shared, so a change takes effect at once).
pub type Confined = Arc<RwLock<BTreeSet<String>>>;

pub fn is_on(c: &Confined, plugin: &str) -> bool {
    c.read()
        .unwrap_or_else(PoisonError::into_inner)
        .contains(plugin)
}

/// What a run may reach over the network.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Reach {
    #[default]
    Nothing,
    /// Fusion's own API on this computer, at this port.
    Fusion(u16),
    Anything,
}

/// What one run may touch.
#[derive(Clone, Debug, Default)]
pub struct Policy {
    pub read: Vec<PathBuf>,
    pub write: PathBuf,
    pub network: Reach,
}

/// The port of `http://127.0.0.1:8767/as-plugin`.
fn port_of(url: &str) -> Option<u16> {
    let (_, after) = url.rsplit_once(':')?;
    after.split('/').next()?.parse().ok()
}

/// How a plugin's programs are kept: whether they are, and what they may reach.
#[derive(Clone, Debug, Default)]
pub struct Kept {
    plugin: String,
    dir: PathBuf,
    on: Confined,
    hosts: bool,
}

impl Kept {
    pub fn new(p: &crate::folder::Plugin, on: Confined) -> Kept {
        Kept {
            plugin: p.id.clone(),
            dir: p.dir.clone(),
            on,
            hosts: !p.permissions.network.is_empty(),
        }
    }

    /// The program started: in the box when the plugin's is on, else as the owner. `cmd` makes the command, its
    /// folder, environment and pipes set.
    pub fn start(
        &self,
        argv: &[String],
        cmd: impl FnOnce(&str) -> tokio::process::Command,
        job: &Job,
    ) -> std::io::Result<tokio::process::Child> {
        let Some((program, args)) = argv.split_first() else {
            return Err(std::io::ErrorKind::NotFound.into());
        };
        if !is_on(&self.on, &self.plugin) {
            return cmd(program).args(args).spawn();
        }
        let reach = match (self.hosts, &job.server) {
            (true, _) => Reach::Anything,
            (false, Some(s)) => port_of(&s.url).map_or(Reach::Nothing, Reach::Fusion),
            (false, None) => Reach::Nothing,
        };
        spawn(program, args, cmd, policy(job, &self.dir, reach))
    }
}

/// How the programs can be held here, in words; None: not at all.
pub fn available() -> Option<&'static str> {
    if cfg!(target_os = "macos") {
        Path::new(SANDBOX_EXEC)
            .is_file()
            .then_some("macOS’s own sandbox")
    } else if cfg!(target_os = "linux") {
        linux_has_it().then_some("Linux’s own sandbox")
    } else {
        None
    }
}

const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

#[cfg(target_os = "linux")]
fn linux_has_it() -> bool {
    static HAS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *HAS.get_or_init(|| {
        // tried for real, on a thread that ends right after
        std::thread::spawn(|| linux::enter(&Policy::default()).is_ok())
            .join()
            .unwrap_or(false)
    })
}

#[cfg(not(target_os = "linux"))]
fn linux_has_it() -> bool {
    false
}

/// The files a job names: its item's file, and any path that is there among its inputs.
fn named(job: &Job) -> Vec<PathBuf> {
    fn walk(v: &Value, out: &mut Vec<PathBuf>) {
        if out.len() >= 256 {
            return;
        }
        match v {
            Value::String(s)
                if s.len() < 4096 && Path::new(s).is_absolute() && Path::new(s).exists() =>
            {
                out.push(PathBuf::from(s));
            }
            Value::Array(a) => a.iter().for_each(|v| walk(v, out)),
            Value::Object(o) => o.values().for_each(|v| walk(v, out)),
            _ => {}
        }
    }
    let mut out: Vec<PathBuf> = job.resource.path.iter().map(PathBuf::from).collect();
    if let Ok(v) = serde_json::to_value(&job.inputs) {
        walk(&v, &mut out);
    }
    out
}

/// What this job's program may touch; `dir` is the plugin's folder.
pub fn policy(job: &Job, dir: &Path, network: Reach) -> Policy {
    let mut read = named(job);
    read.push(dir.to_path_buf());
    Policy {
        read,
        write: PathBuf::from(&job.work),
        network,
    }
}

/// Where the program is, and the folders beside it that tools kept in a home folder need (`~/.pyenv/shims`,
/// `~/.cargo/bin`): the PATH's own folders, and the program's real one with its neighbours.
fn tools(program: &str) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| {
            std::env::split_paths(&p)
                .filter(|d| d.is_absolute())
                .collect()
        })
        .unwrap_or_default();
    if let Some(real) = crate::folder::find_program(program).and_then(|p| p.canonicalize().ok())
        && let Some(bin) = real.parent()
    {
        let up = bin.parent().filter(|_| bin.ends_with("bin"));
        // (never a home folder itself: `~/bin/tool` gives `~/bin`)
        let home = std::env::var_os("HOME").map(PathBuf::from);
        match up.filter(|u| home.as_deref() != Some(*u) && u.components().count() > 1) {
            Some(u) => out.push(u.to_path_buf()),
            None => out.push(bin.to_path_buf()),
        }
    }
    out
}

/// The program started inside `policy`. Its HOME and TMPDIR are folders of its work folder. Err when the box can't
/// be put on: nothing is started then.
pub fn spawn(
    program: &str,
    args: &[String],
    make: impl FnOnce(&str) -> tokio::process::Command,
    policy: Policy,
) -> std::io::Result<tokio::process::Child> {
    if crate::folder::find_program(program).is_none() {
        return Err(std::io::ErrorKind::NotFound.into());
    }
    let home = policy.write.join(".home");
    let tmp = policy.write.join(".tmp");
    std::fs::create_dir_all(&home)?;
    std::fs::create_dir_all(&tmp)?;
    let mut policy = policy;
    policy.write = policy.write.canonicalize()?;
    policy.read.extend(tools(program));
    policy.read = policy
        .read
        .iter()
        .filter_map(|p| p.canonicalize().ok())
        .collect();
    let dress = |cmd: &mut tokio::process::Command| {
        cmd.env("HOME", &home).env("TMPDIR", &tmp);
    };
    if cfg!(target_os = "macos") {
        let mut cmd = make(SANDBOX_EXEC);
        cmd.arg("-p").arg(profile(&policy)).arg(program).args(args);
        dress(&mut cmd);
        return cmd.spawn();
    }
    let mut cmd = make(program);
    cmd.args(args);
    dress(&mut cmd);
    start(cmd, policy)
}

/// (Linux's limits belong to a thread and what it starts: a new thread takes them on, starts the program, and ends.)
#[cfg(target_os = "linux")]
fn start(
    mut cmd: tokio::process::Command,
    policy: Policy,
) -> std::io::Result<tokio::process::Child> {
    let here = tokio::runtime::Handle::current();
    std::thread::Builder::new()
        .name("fusion-plugin-box".into())
        .spawn(move || {
            let _in = here.enter();
            linux::enter(&policy).map_err(std::io::Error::other)?;
            cmd.spawn()
        })?
        .join()
        .map_err(|_| std::io::Error::other("the program's box stopped"))?
}

#[cfg(not(target_os = "linux"))]
fn start(_cmd: tokio::process::Command, _policy: Policy) -> std::io::Result<tokio::process::Child> {
    Err(std::io::Error::other(
        "this system can't keep a program in a sandbox yet",
    ))
}

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::BTreeMap;
    use std::path::Path;

    use landlock::{
        ABI, Access, AccessFs, AccessNet, CompatLevel, Compatible, NetPort, PathBeneath, PathFd,
        Ruleset, RulesetAttr, RulesetCreatedAttr, RulesetStatus, Scope,
    };
    use seccompiler::{
        BpfProgram, SeccompAction, SeccompCmpArgLen, SeccompCmpOp, SeccompCondition, SeccompFilter,
        SeccompRule, TargetArch,
    };

    use super::{Policy, Reach};

    /// The system's own folders: programs, libraries, settings, and what a name is looked up with. Not `/home`,
    /// `/root`, `/tmp`, `/var` or other disks.
    const SYSTEM: [&str; 18] = [
        "/bin",
        "/sbin",
        "/lib",
        "/lib32",
        "/lib64",
        "/libx32",
        "/usr",
        "/etc",
        "/opt",
        "/nix",
        "/gnu",
        "/snap",
        "/proc",
        "/sys",
        "/dev",
        "/run/systemd/resolve",
        "/run/current-system",
        "/run/opengl-driver",
    ];

    /// Whether this Linux can hold TCP to a port.
    fn ports_held() -> bool {
        Ruleset::default()
            .set_compatibility(CompatLevel::HardRequirement)
            .handle_access(AccessNet::from_all(ABI::V4))
            .and_then(|r| r.create())
            .is_ok()
    }

    /// Puts the limits on this thread, for good.
    pub fn enter(policy: &Policy) -> Result<(), String> {
        let abi = ABI::V6;
        // (where TCP can't be held to a port, it gets none)
        let reach = match policy.network {
            Reach::Fusion(_) if !ports_held() => Reach::Nothing,
            r => r,
        };
        let (all, look) = (AccessFs::from_all(abi), AccessFs::from_read(abi));
        let mut rules = Ruleset::default()
            .set_compatibility(CompatLevel::BestEffort)
            .handle_access(all)
            .and_then(|r| r.scope(Scope::from_all(abi)))
            .map_err(|e| e.to_string())?;
        if reach != Reach::Anything {
            rules = rules
                .handle_access(AccessNet::from_all(abi))
                .map_err(|e| e.to_string())?;
        }
        let mut rules = rules.create().map_err(|e| e.to_string())?;
        let mut give = |p: &Path, access| -> Result<(), String> {
            // (one that can't be opened can't be read either)
            let Ok(fd) = PathFd::new(p) else {
                return Ok(());
            };
            // a file takes only a file's rights
            let access = if p.is_dir() {
                access
            } else {
                access & AccessFs::from_file(abi)
            };
            (&mut rules)
                .add_rule(PathBeneath::new(fd, access))
                .map(|_| ())
                .map_err(|e| format!("{}: {e}", p.display()))
        };
        for p in SYSTEM {
            give(Path::new(p), look)?;
        }
        for p in &policy.read {
            give(p, look)?;
        }
        for p in ["/dev/null", "/dev/zero", "/dev/full", "/dev/tty"] {
            give(Path::new(p), all)?;
        }
        if !policy.write.as_os_str().is_empty() {
            give(&policy.write, all)?;
        }
        if let Reach::Fusion(port) = reach {
            (&mut rules)
                .add_rule(NetPort::new(port, AccessNet::ConnectTcp))
                .map_err(|e| e.to_string())?;
        }
        let on = rules.restrict_self().map_err(|e| e.to_string())?;
        if on.ruleset == RulesetStatus::NotEnforced {
            return Err("this Linux has no Landlock, which keeps a program in its folders".into());
        }
        sockets(reach)
    }

    /// The sockets it can't have: never one of this computer's own (the desktop, the keyring, other programs), nor
    /// `io_uring`, which opens sockets past these rules; internet ones by its reach, and only TCP to Fusion.
    fn sockets(reach: Reach) -> Result<(), String> {
        const TYPE: u64 = 0xf;
        let err = |e: seccompiler::BackendError| format!("seccomp: {e}");
        let arch: TargetArch = std::env::consts::ARCH.try_into().map_err(err)?;
        let is = |arg: u8, op: SeccompCmpOp, v: i32| {
            SeccompCondition::new(arg, SeccompCmpArgLen::Dword, op, v as u64).map_err(err)
        };
        let family = |f: i32| is(0, SeccompCmpOp::Eq, f);
        let rule = |c: Vec<SeccompCondition>| SeccompRule::new(c).map_err(err);
        let mut no = vec![rule(vec![family(libc::AF_UNIX)?])?];
        for f in [libc::AF_INET, libc::AF_INET6] {
            match reach {
                Reach::Nothing => no.push(rule(vec![family(f)?])?),
                Reach::Fusion(_) => {
                    for t in [
                        libc::SOCK_DGRAM,
                        libc::SOCK_RAW,
                        libc::SOCK_SEQPACKET,
                        libc::SOCK_DCCP,
                    ] {
                        no.push(rule(vec![
                            family(f)?,
                            is(1, SeccompCmpOp::MaskedEq(TYPE), t)?,
                        ])?);
                    }
                }
                Reach::Anything => {}
            }
        }
        let mut rules =
            BTreeMap::from([(libc::SYS_socket, no), (libc::SYS_io_uring_setup, vec![])]);
        if cfg!(target_arch = "x86_64") {
            // (the same calls by their x32 numbers)
            let x32: Vec<_> = rules
                .iter()
                .map(|(n, r)| (n | 0x4000_0000, r.clone()))
                .collect();
            rules.extend(x32);
        }
        let filter: BpfProgram = SeccompFilter::new(
            rules,
            SeccompAction::Allow,
            SeccompAction::Errno(libc::EACCES as u32),
            arch,
        )
        .and_then(TryInto::try_into)
        .map_err(err)?;
        seccompiler::apply_filter(&filter).map_err(|e| format!("seccomp: {e}"))
    }
}

/// The macOS sandbox's profile for a policy (the last rule that matches wins).
fn profile(p: &Policy) -> String {
    let q = |p: &Path| {
        let s = p
            .to_string_lossy()
            .replace('\\', "\\\\")
            .replace('"', "\\\"");
        format!("\"{s}\"")
    };
    let mut out = String::from("(version 1)\n(allow default)\n(deny file-write*)\n");
    // people's files: home folders, other disks, other programs' temporary files
    out.push_str(
        "(deny file-read-data (subpath \"/Users\") (subpath \"/Volumes\") (subpath \"/private/tmp\") (subpath \"/private/var/folders\"))\n",
    );
    // (and wherever the home folder and Fusion's own are)
    let fusion = fusion_config::brand::home(&fusion_config::Env::process()).to_string();
    for h in [
        std::env::var_os("HOME").map(PathBuf::from),
        Some(PathBuf::from(fusion)),
    ]
    .into_iter()
    .flatten()
    {
        let h = h.canonicalize().unwrap_or(h);
        out.push_str(&format!("(deny file-read-data (subpath {}))\n", q(&h)));
    }
    for r in &p.read {
        let what = if r.is_dir() { "subpath" } else { "literal" };
        out.push_str(&format!("(allow file-read* ({what} {}))\n", q(r)));
    }
    out.push_str(&format!(
        "(allow file-read* file-write* (subpath {}))\n",
        q(&p.write)
    ));
    out.push_str("(allow file-write-data (literal \"/dev/null\") (literal \"/dev/zero\") (literal \"/dev/tty\") (literal \"/dev/dtracehelper\"))\n");
    // the system services a plain program needs, and no others: not the Keychain, the clipboard, other apps, or
    // whatever would start a program outside this box
    out.push_str(
        "(deny job-creation)\n(deny appleevent-send)\n(deny mach-lookup)\n(allow mach-lookup",
    );
    for name in [
        "com.apple.system.logger",
        "com.apple.logd",
        "com.apple.system.notification_center",
        "com.apple.system.opendirectoryd.libinfo",
        "com.apple.system.opendirectoryd.membership",
        "com.apple.system.DirectoryService.libinfo_v1",
        "com.apple.cfprefsd.agent",
        "com.apple.cfprefsd.daemon",
        "com.apple.dnssd.service",
        "com.apple.trustd",
        "com.apple.trustd.agent",
        "com.apple.SystemConfiguration.configd",
        "com.apple.SystemConfiguration.DNSConfiguration",
    ] {
        out.push_str(&format!(" (global-name \"{name}\")"));
    }
    out.push_str(")\n");
    match p.network {
        Reach::Anything => {}
        Reach::Nothing => out.push_str("(deny network*)\n"),
        Reach::Fusion(port) => out.push_str(&format!(
            "(deny network*)\n(allow network-outbound (remote ip \"localhost:{port}\"))\n"
        )),
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_macs_profile() {
        let p = profile(&Policy {
            read: vec![PathBuf::from("/x \"y")],
            write: PathBuf::from("/w"),
            network: Reach::Nothing,
        });
        assert!(
            p.contains("(allow file-read* (literal \"/x \\\"y\"))"),
            "{p}"
        );
        assert!(
            p.contains("(allow file-read* file-write* (subpath \"/w\"))"),
            "{p}"
        );
        assert!(p.contains("(deny network*)"), "{p}");
        // what the program may read comes after what's refused: the last rule wins
        assert!(p.find("(deny file-read-data") < p.find("(allow file-read* (literal"));
        let open = profile(&Policy {
            network: Reach::Anything,
            ..Policy::default()
        });
        assert!(!open.contains("(deny network*)"));
        let fusion = profile(&Policy {
            network: Reach::Fusion(8767),
            ..Policy::default()
        });
        assert!(
            fusion.contains("(remote ip \"localhost:8767\")"),
            "{fusion}"
        );
    }

    /// What `sh -c <script>` in the box prints, with its work folder in `at`.
    #[cfg(unix)]
    async fn in_the_box(at: &Path, script: &str, network: Reach) -> Result<String, String> {
        let policy = Policy {
            read: vec![at.join("given.txt")],
            write: at.join("work"),
            network,
        };
        let make = |p: &str| {
            let mut c = tokio::process::Command::new(p);
            c.stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .current_dir(at.join("work"));
            c
        };
        let args = ["-c".to_string(), script.to_string()];
        let child = spawn("sh", &args, make, policy).map_err(|e| e.to_string())?;
        let out = child.wait_with_output().await.map_err(|e| e.to_string())?;
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_program_keeps_to_its_folders() -> Result<(), String> {
        if available().is_none() {
            eprintln!("this system has no sandbox for programs: not tried");
            return Ok(());
        }
        let io = |e: std::io::Error| e.to_string();
        // (a folder of the home folder, so nothing in it is the system's)
        let home = std::env::var("HOME").map_err(|e| e.to_string())?;
        let at = PathBuf::from(home).join(format!(".fusion-box-test-{}", std::process::id()));
        std::fs::create_dir_all(at.join("work")).map_err(io)?;
        std::fs::write(at.join("given.txt"), "given").map_err(io)?;
        std::fs::write(at.join("secret.txt"), "secret").map_err(io)?;
        let at = at.canonicalize().map_err(io)?;
        let d = at.display();
        let got = in_the_box(
            &at,
            &format!(
                "cat {d}/given.txt; cat {d}/secret.txt; ls {d}; echo no > {d}/out.txt; echo yes > made.txt; \
                 cat made.txt; echo home > ~/x && cat ~/x"
            ),
            Reach::Nothing,
        )
        .await;
        let wrote_out = at.join("out.txt").exists();
        let made = std::fs::read_to_string(at.join("work/made.txt")).unwrap_or_default();

        // the network: a port of this computer, reached only when it may be
        let l = std::net::TcpListener::bind("127.0.0.1:0").map_err(io)?;
        let port = l.local_addr().map_err(io)?.port();
        let other = std::net::TcpListener::bind("127.0.0.1:0").map_err(io)?;
        let far = other.local_addr().map_err(io)?.port();
        let has_bash = crate::folder::find_program("bash").is_some();
        let dial = |p: u16| {
            format!("bash -c '(exec 3<>/dev/tcp/127.0.0.1/{p}) 2>/dev/null && echo in || echo out'")
        };
        let mut nets = Vec::new();
        for (p, r) in [
            (port, Reach::Nothing),
            (port, Reach::Fusion(port)),
            (far, Reach::Fusion(port)),
            (far, Reach::Anything),
        ] {
            nets.push(in_the_box(&at, &dial(p), r).await);
        }
        std::fs::remove_dir_all(&at).map_err(io)?;

        assert_eq!(got?, "givenyes\nhome\n");
        assert!(!wrote_out);
        assert_eq!(made, "yes\n");
        if has_bash {
            let nets: Vec<String> = nets.into_iter().collect::<Result<_, _>>()?;
            assert_eq!(nets, ["out\n", "in\n", "out\n", "in\n"]);
        }
        Ok(())
    }
}
