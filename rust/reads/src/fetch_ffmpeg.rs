//! ffmpeg fetched on first use (SB part 3, ADR-032): when no ffmpeg is set, on PATH, in the usual folders or on
//! the login shell's PATH, Fusion downloads one pinned static build for this computer into
//! `<home>/tools/ffmpeg-<version>/`, checks its size and SHA-256 against the pins below, and uses it from then
//! on. Nothing is downloaded with `FUSION_FFMPEG_DOWNLOAD=0` (or `PYTTS_FFMPEG_DOWNLOAD=0`).
//!
//! The builds are the ffmpeg-static project's release `b6.1.1` on GitHub (FFmpeg 6.1.1; Linux from
//! johnvansickle.com, macOS from evermeet.cx and osxexperts.net, Windows from gyan.dev). They are GPL builds of
//! FFmpeg, run as a separate program and never linked into Fusion. The checksums were taken from the release
//! files on 2026-12-04.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use fusion_config::env::Env;
use sha2::{Digest, Sha256};

/// The FFmpeg version of the pinned builds (the folder's name carries it, so a new pin is a new folder).
pub const VERSION: &str = "6.1.1";
const BASE: &str = "https://github.com/eugeneware/ffmpeg-static/releases/download/b6.1.1/";

/// One pinned download: the platform (Rust's `std::env::consts` names), the release file, its size and SHA-256.
struct Pin {
    os: &'static str,
    arch: &'static str,
    file: &'static str,
    size: u64,
    sha256: &'static str,
}

const PINS: &[Pin] = &[
    Pin {
        os: "macos",
        arch: "aarch64",
        file: "ffmpeg-darwin-arm64.gz",
        size: 19_246_198,
        sha256: "8923876afa8db5585022d7860ec7e589af192f441c56793971276d450ed3bbfa",
    },
    Pin {
        os: "macos",
        arch: "x86_64",
        file: "ffmpeg-darwin-x64.gz",
        size: 25_296_431,
        sha256: "929b375c1182d956c51f7ac25e0b2b0411fb01f6f407aa15c9758efeb4242106",
    },
    Pin {
        os: "linux",
        arch: "aarch64",
        file: "ffmpeg-linux-arm64.gz",
        size: 25_568_691,
        sha256: "754a678672298bc68156adff58aa7385a592c2b30b1d0ae8750c45c915c4bac0",
    },
    Pin {
        os: "linux",
        arch: "x86_64",
        file: "ffmpeg-linux-x64.gz",
        size: 29_354_986,
        sha256: "bfe8a8fc511530457b528c48d77b5737527b504a3797a9bc4866aeca69c2dffa",
    },
    Pin {
        os: "windows",
        arch: "x86_64",
        file: "ffmpeg-win32-x64.gz",
        size: 29_581_307,
        sha256: "8883a3dffbd0a16cf4ef95206ea05283f78908dbfb118f73c83f4951dcc06d77",
    },
];

fn pin_for(os: &str, arch: &str) -> Option<&'static Pin> {
    PINS.iter().find(|p| p.os == os && p.arch == arch)
}

fn pin_here() -> Option<&'static Pin> {
    pin_for(std::env::consts::OS, std::env::consts::ARCH)
}

/// About how many megabytes the download for this computer is (None: there's no download for it).
pub fn download_mb() -> Option<u64> {
    pin_here().map(|p| p.size.div_ceil(1_000_000))
}

/// Whether Fusion may download ffmpeg: yes unless `FUSION_FFMPEG_DOWNLOAD` (or the `PYTTS_` name) says
/// 0, false, no or off.
pub fn allowed(env: &Env) -> bool {
    let off = ["0", "false", "no", "off"];
    fusion_config::brand::var_names("FFMPEG_DOWNLOAD")
        .iter()
        .filter_map(|name| env.non_empty(name))
        .all(|v| !off.contains(&v.trim().to_ascii_lowercase().as_str()))
}

fn home() -> PathBuf {
    PathBuf::from(fusion_config::brand::home(&Env::process()).to_string())
}

/// Where the downloaded ffmpeg lives under a home.
pub fn path_in(home: &Path) -> PathBuf {
    let name = if cfg!(windows) {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    };
    home.join("tools")
        .join(format!("ffmpeg-{VERSION}"))
        .join(name)
}

/// The ffmpeg downloaded earlier, if it's there (no network).
pub fn fetched() -> Option<String> {
    let p = path_in(&home());
    p.is_file().then(|| p.to_string_lossy().into_owned())
}

static FETCHING: Mutex<()> = Mutex::new(());

/// The downloaded ffmpeg, downloading it now if it isn't there yet. Err says, in plain words, why not.
pub fn fetch() -> Result<String, String> {
    fetch_into(&home(), pin_here(), BASE)
}

fn fetch_into(home: &Path, pin: Option<&Pin>, base: &str) -> Result<String, String> {
    let pin = pin.ok_or_else(|| {
        format!(
            "there's no ffmpeg download for {} on {}",
            std::env::consts::OS,
            std::env::consts::ARCH
        )
    })?;
    // One download at a time; whoever waited finds the file the first one made.
    let _one = FETCHING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let target = path_in(home);
    if target.is_file() {
        return Ok(target.to_string_lossy().into_owned());
    }
    let dir = target
        .parent()
        .ok_or_else(|| "the tools folder has no parent".to_string())?;
    std::fs::create_dir_all(dir).map_err(|e| format!("couldn't make {}: {e}", dir.display()))?;
    let tag = fastrand::u64(..);
    let gz = dir.join(format!(".ffmpeg-{tag:016x}.gz.part"));
    let bin = dir.join(format!(".ffmpeg-{tag:016x}.part"));
    let made = download(pin, base, &gz)
        .and_then(|()| unpack(&gz, &bin))
        .and_then(|()| ready_to_run(&bin))
        .and_then(|()| {
            std::fs::rename(&bin, &target).map_err(|e| format!("couldn't put it in place: {e}"))
        });
    let _ = std::fs::remove_file(&gz);
    if made.is_err() {
        let _ = std::fs::remove_file(&bin);
    }
    made.map(|()| target.to_string_lossy().into_owned())
}

/// Download the pinned file to `to`, checking its size and SHA-256 as it comes.
fn download(pin: &Pin, base: &str, to: &Path) -> Result<(), String> {
    let url = format!("{base}{}", pin.file);
    let mut body: Box<dyn Read> = if let Some(local) = url.strip_prefix("file://") {
        Box::new(std::fs::File::open(local).map_err(|e| format!("couldn't open {local}: {e}"))?)
    } else {
        // The computer's own certificate store, as model downloads use (company proxies that inspect TLS).
        let tls = ureq::tls::TlsConfig::builder()
            .root_certs(ureq::tls::RootCerts::PlatformVerifier)
            .build();
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .tls_config(tls)
            .timeout_connect(Some(Duration::from_secs(30)))
            .timeout_recv_body(Some(Duration::from_secs(600)))
            .build()
            .into();
        let resp = agent
            .get(&url)
            .call()
            .map_err(|e| format!("the download from {url} failed: {e}"))?;
        Box::new(
            resp.into_body()
                .into_with_config()
                .limit(pin.size + 1)
                .reader(),
        )
    };
    let mut out =
        std::fs::File::create(to).map_err(|e| format!("couldn't write {}: {e}", to.display()))?;
    let mut hash = Sha256::new();
    let mut got = 0u64;
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = body
            .read(&mut buf)
            .map_err(|e| format!("the download stopped: {e}"))?;
        if n == 0 {
            break;
        }
        got += n as u64;
        if got > pin.size {
            return Err(format!(
                "the download is bigger than the {} bytes expected",
                pin.size
            ));
        }
        hash.update(&buf[..n]);
        out.write_all(&buf[..n])
            .map_err(|e| format!("couldn't write {}: {e}", to.display()))?;
    }
    out.flush()
        .map_err(|e| format!("couldn't write {}: {e}", to.display()))?;
    if got != pin.size {
        return Err(format!(
            "the download is {got} bytes, not the {} expected",
            pin.size
        ));
    }
    let sum = hex(&hash.finalize());
    if sum != pin.sha256 {
        return Err(format!(
            "the download's SHA-256 is {sum}, not the pinned {}, so it wasn't used",
            pin.sha256
        ));
    }
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

fn unpack(gz: &Path, to: &Path) -> Result<(), String> {
    let input = std::fs::File::open(gz).map_err(|e| format!("couldn't read the download: {e}"))?;
    let mut out =
        std::fs::File::create(to).map_err(|e| format!("couldn't write {}: {e}", to.display()))?;
    std::io::copy(&mut flate2::read::GzDecoder::new(input), &mut out)
        .map_err(|e| format!("couldn't unpack the download: {e}"))?;
    out.flush()
        .map_err(|e| format!("couldn't write {}: {e}", to.display()))
}

/// Mark it runnable; on macOS also sign it ad hoc (Apple silicon runs only signed programs), best effort.
fn ready_to_run(bin: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(bin, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("couldn't mark it runnable: {e}"))?;
    }
    if cfg!(target_os = "macos") {
        let _ = std::process::Command::new("/usr/bin/codesign")
            .args(["--force", "--sign", "-"])
            .arg(bin)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gz(data: &[u8]) -> Vec<u8> {
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let _ = e.write_all(data);
        e.finish().unwrap_or_default()
    }

    fn scratch(name: &str) -> PathBuf {
        let base = std::env::var_os("TMPDIR").map_or_else(std::env::temp_dir, PathBuf::from);
        let d = base.join(format!("fetch-ffmpeg-{name}-{:x}", fastrand::u64(..)));
        let _ = std::fs::create_dir_all(&d);
        d
    }

    #[test]
    fn every_supported_computer_has_one_pin() {
        for (os, arch) in [
            ("macos", "aarch64"),
            ("macos", "x86_64"),
            ("linux", "aarch64"),
            ("linux", "x86_64"),
            ("windows", "x86_64"),
        ] {
            let pin = pin_for(os, arch);
            assert!(pin.is_some_and(|p| p.sha256.len() == 64), "{os} {arch}");
        }
        assert!(pin_for("freebsd", "x86_64").is_none());
    }

    #[test]
    fn a_matching_download_is_unpacked_and_used_and_a_wrong_one_is_refused() {
        let src = scratch("src");
        let payload = b"#!/bin/sh\necho not really ffmpeg\n";
        let packed = gz(payload);
        let _ = std::fs::write(src.join("good.gz"), &packed);
        let sum = hex(&Sha256::digest(&packed));
        let sum: &'static str = Box::leak(sum.into_boxed_str());
        let good = Pin {
            os: "",
            arch: "",
            file: "good.gz",
            size: packed.len() as u64,
            sha256: sum,
        };
        let base = format!("file://{}/", src.display());

        let home = scratch("home");
        let bad = Pin {
            sha256: "00",
            ..good
        };
        let refused = fetch_into(&home, Some(&bad), &base);
        assert!(
            refused.as_ref().is_err_and(|e| e.contains("SHA-256")),
            "{refused:?}"
        );
        assert!(!path_in(&home).exists());
        let leftovers = std::fs::read_dir(path_in(&home).parent().unwrap_or(&home))
            .map(|d| d.count())
            .unwrap_or(0);
        assert_eq!(leftovers, 0, "no partial files are left behind");

        let got = fetch_into(&home, Some(&good), &base);
        assert_eq!(got, Ok(path_in(&home).to_string_lossy().into_owned()));
        assert_eq!(
            std::fs::read(path_in(&home)).ok().as_deref(),
            Some(&payload[..])
        );
        // Already there: no download needed (the source is gone).
        let _ = std::fs::remove_dir_all(&src);
        assert!(fetch_into(&home, Some(&good), &base).is_ok());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn downloading_can_be_turned_off() {
        let mut env = Env::default();
        assert!(allowed(&env));
        for name in fusion_config::brand::var_names("FFMPEG_DOWNLOAD") {
            let mut e = Env::default();
            e.set(&name, "0");
            assert!(!allowed(&e), "{name}");
        }
        env.set("FUSION_FFMPEG_DOWNLOAD", "yes");
        assert!(allowed(&env));
    }

    /// The real download for this computer (about 20 to 30 MB; it is checked, not run):
    /// `cargo test --release fetch_ffmpeg -- --ignored`.
    #[test]
    #[ignore = "downloads from GitHub"]
    fn the_pinned_download_for_this_computer_checks_out() {
        let home = scratch("real");
        let got = fetch_into(&home, pin_here(), BASE);
        assert!(got.is_ok(), "{got:?}");
        let _ = std::fs::remove_dir_all(&home);
    }
}
