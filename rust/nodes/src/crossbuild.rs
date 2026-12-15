//! A Fusion for a node of another platform (a Linux GPU box set up from a Mac): this binary can't be
//! copied there, so the node gets either a build for its platform that's already here (the CI artifact
//! dropped in `<home>/node-builds/`), or one built on the node itself from the source this binary was
//! built from. Building there is the only way a CUDA build exists at all (nvcc runs on Linux), and it
//! needs nothing installed by hand when the node can install its build tools: Rust goes into the
//! install folder (no root), and the C tools come from the system's package manager when sudo needs no
//! password. Otherwise the node set-up stops and says which one line to run there.

use std::path::{Path, PathBuf};

use fusion_config::{PyError, Result};

/// The checkout this binary was built from (where `make` ran): its source is what a node builds.
pub fn source_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Whether the source this binary was built from is still here, so a node can build Fusion from it.
/// An installed release (built on a CI runner) never has it.
pub fn has_source() -> bool {
    source_root().join("rust/app/Cargo.toml").is_file()
}

/// What the node's error says when a build needs a newer C library than the node has (`GLIBC_2.43'
/// not found`), as a plain reason; `None` for any other failure.
pub fn too_new(err: &str) -> Option<String> {
    let at = err.find("GLIBC_")?;
    let v: String = err[at + 6..]
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    (!v.is_empty()).then(|| format!("it needs a newer Linux (glibc {v} or later)"))
}

/// The name CI gives a platform's build (`fusion-$RUNNER_OS-$RUNNER_ARCH.tar.gz`): the file to drop in
/// `<home>/node-builds/` for nodes of that platform.
pub fn artifact_name(os: &str, arch: &str) -> String {
    let os = match os {
        "macos" => "macOS",
        _ => "Linux",
    };
    let arch = match arch {
        "aarch64" => "ARM64",
        _ => "X64",
    };
    format!("fusion-{os}-{arch}.tar.gz")
}

/// A build for `os`/`arch` kept here, if one is.
pub fn prebuilt(home: &Path, os: &str, arch: &str) -> Option<PathBuf> {
    let p = home.join("node-builds").join(artifact_name(os, arch));
    p.is_file().then_some(p)
}

/// What a node needs to build Fusion: the Rust sources (every crate, their models and data), the
/// Python reference's prompts the binary embeds, cargo's settings and the built web app. Build outputs,
/// node_modules and tool state stay behind.
const SENT: [&str; 4] = ["rust", "pytts", ".cargo", "web/dist"];
const SKIPPED: [&str; 7] = [
    "target",
    "node_modules",
    ".git",
    ".rust-anything",
    ".aladdin",
    "__pycache__",
    ".venv",
];

/// The source at `root` as a gzipped tar, for `tar xzf -` on the node.
pub fn source_bundle(root: &Path) -> Result<Vec<u8>> {
    let fail = |e: std::io::Error| PyError::new("OSError", e.to_string());
    if !root.join("rust/app/Cargo.toml").is_file() {
        // reached only when the caller didn't check has_source() first
        return Err(PyError::new(
            "RuntimeError",
            format!(
                "the source this Fusion was built from isn't at {} any more, so it can't be built there",
                root.display()
            ),
        ));
    }
    let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut tar = tar::Builder::new(gz);
    tar.follow_symlinks(false);
    for top in SENT {
        let p = root.join(top);
        if p.exists() {
            add_tree(&mut tar, &p, top).map_err(fail)?;
        }
    }
    tar.into_inner().and_then(|gz| gz.finish()).map_err(fail)
}

fn add_tree<W: std::io::Write>(
    tar: &mut tar::Builder<W>,
    path: &Path,
    name: &str,
) -> std::io::Result<()> {
    let meta = std::fs::symlink_metadata(path)?;
    if meta.is_dir() {
        let mut entries: Vec<_> = std::fs::read_dir(path)?.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let file = e.file_name().to_string_lossy().to_string();
            if SKIPPED.contains(&file.as_str()) || file == ".DS_Store" {
                continue;
            }
            add_tree(tar, &e.path(), &format!("{name}/{file}"))?;
        }
        Ok(())
    } else if meta.is_file() || meta.file_type().is_symlink() {
        tar.append_path_with_name(path, name)
    } else {
        Ok(())
    }
}

/// The line the build script prints when it's done: `FUSION_BUILT cuda` or `FUSION_BUILT cpu`.
pub const BUILT: &str = "FUSION_BUILT";
/// The line it prints when the node lacks build tools it couldn't install: what to run there.
pub const NEEDS: &str = "FUSION_NEEDS";
/// The line it prints when the build failed: the first real error from its log, and where the log is.
pub const WHY: &str = "FUSION_WHY";
/// The line it prints when the CUDA build failed and it went on to build for the CPU: why.
pub const CUDA_FAILED: &str = "FUSION_CUDA_FAILED";
/// The CMake a node whose own is too old gets (Kitware's build, pinned by SHA-256).
pub const CMAKE_VERSION: &str = "3.31.10";
const CMAKE_X64: &str = "3cb3dd247b6a1de2d0f4b20c6fd4326c9024e894cebc9dc8699758887e566ca7";
const CMAKE_ARM64: &str = "a343c6294f770742904e6a6792e0956b5ff8212abfb63cac99237de2e210fa0f";

/// The shell script that builds Fusion in `<target>/build` from the source unpacked in
/// `<target>/build/src` and installs it into `<target>/bin` as a node's bundle is laid out (fusion, the
/// pytts link, the libraries beside it). `device` cpu builds without CUDA; anything else builds with
/// it when the CUDA compiler is there, and falls back to the CPU when that build fails.
pub fn build_script(target: &str, device: &str) -> String {
    let want_cuda = if device == "cpu" || device == "mps" {
        "0"
    } else {
        "1"
    };
    format!(
        r#"set -e
T="{target}"; B="$T/build"
export CARGO_HOME="$B/cargo" RUSTUP_HOME="$B/rustup" CARGO_TARGET_DIR="$B/target"
export PATH="$CARGO_HOME/bin:/usr/local/cuda/bin:$PATH"
missing=""
command -v cc >/dev/null || missing="$missing build-essential"
command -v c++ >/dev/null || missing="$missing g++"
command -v cmake >/dev/null || missing="$missing cmake"
command -v clang >/dev/null || missing="$missing clang"
(ldconfig -p 2>/dev/null | grep -q libclang) || ls /usr/lib/llvm-*/lib/libclang*.so* >/dev/null 2>&1 || missing="$missing libclang-dev"
command -v curl >/dev/null || missing="$missing curl"
command -v bzip2 >/dev/null || missing="$missing bzip2"
pm=""; command -v apt-get >/dev/null && pm="apt-get"; [ -z "$pm" ] && command -v dnf >/dev/null && pm="dnf"
if [ -n "$missing" ]; then
  echo "Installing the build tools Fusion needs there:$missing"
  if [ "$pm" = apt-get ] && sudo -n true 2>/dev/null; then
    sudo -n env DEBIAN_FRONTEND=noninteractive apt-get update -q && \
      sudo -n env DEBIAN_FRONTEND=noninteractive apt-get install -y -q build-essential cmake clang libclang-dev curl bzip2 pkg-config
  elif [ "$pm" = dnf ] && sudo -n true 2>/dev/null; then
    sudo -n dnf install -y gcc gcc-c++ make cmake clang clang-devel curl bzip2 pkgconf
  else
    if [ "$pm" = dnf ]; then
      echo "{NEEDS} sudo dnf install -y gcc gcc-c++ make cmake clang clang-devel curl bzip2 pkgconf"
    else
      echo "{NEEDS} sudo apt-get install -y build-essential cmake clang libclang-dev curl bzip2 pkg-config"
    fi
    exit 3
  fi
fi
# whisper.cpp's CUDA part needs CMake 3.18 (Ubuntu 20.04 has 3.16): an older or broken cmake gets Kitware's
# CMake {CMAKE_VERSION}, checked against its pinned SHA-256, kept in $B/cmake (only for building Fusion)
cmake_ok() {{ v=$("$1" --version 2>/dev/null | head -n 1 | sed 's/[^0-9.]*//'); [ -n "$v" ] && [ "$(printf '%s\n3.18\n' "$v" | sort -t. -k1,1n -k2,2n | head -n 1)" = 3.18 ]; }}
if ! cmake_ok "$(command -v cmake || echo cmake)"; then
  case "$(uname -m)" in
    x86_64|amd64) ca=linux-x86_64; cs={CMAKE_X64} ;;
    aarch64|arm64) ca=linux-aarch64; cs={CMAKE_ARM64} ;;
    *) ca=""; cs="" ;;
  esac
  C="$B/cmake/cmake-{CMAKE_VERSION}-$ca/bin/cmake"
  if [ -n "$ca" ] && ! cmake_ok "$C"; then
    echo "The cmake there is older than 3.18 (or doesn't run): downloading CMake {CMAKE_VERSION} into $B/cmake"
    mkdir -p "$B/cmake"
    curl -fsSL --retry 3 -o "$B/cmake/dl.tar.gz" "https://github.com/Kitware/CMake/releases/download/v{CMAKE_VERSION}/cmake-{CMAKE_VERSION}-$ca.tar.gz"
    got=$(sha256sum "$B/cmake/dl.tar.gz" | cut -d' ' -f1)
    if [ "$got" != "$cs" ]; then rm -f "$B/cmake/dl.tar.gz"; echo "{WHY} the CMake download's checksum is wrong, so it wasn't used"; exit 5; fi
    tar xzf "$B/cmake/dl.tar.gz" -C "$B/cmake" && rm -f "$B/cmake/dl.tar.gz"
  fi
  if cmake_ok "$C"; then
    export PATH="$(dirname "$C"):$PATH" CMAKE="$C" FUSION_CMAKE="$C"
  else
    echo "{WHY} Fusion needs CMake 3.18 or newer there, and none could be found or downloaded. Install one (sudo apt-get install cmake on Ubuntu 22.04 or newer), then Set it up again"
    exit 5
  fi
fi
if [ ! -x "$CARGO_HOME/bin/cargo" ]; then
  echo "Installing Rust into $B (only for building Fusion)"
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y -q --profile minimal --no-modify-path --default-toolchain stable
fi
rustup update stable -q >/dev/null 2>&1 || true
cd "$B/src"
# the first real error in a build's log (CMake's, the compiler's, cargo's), on one line
why() {{ grep -m 1 -A 2 -E 'CMake Error|nvcc fatal|^error(\[|:)|error: linking|Killed signal' "$1" | tr -s ' \t\n' ' ' | cut -c 1-400; }}
# cargo's output goes to the log and to the screen; its exit code comes back through a file
build() {{ log="$1"; shift; rm -f "$B/rc"; {{ cargo build --release --locked --manifest-path rust/app/Cargo.toml "$@" 2>&1; echo $? > "$B/rc"; }} | tee "$log"; [ "$(cat "$B/rc" 2>/dev/null)" = 0 ]; }}
kind=cpu
if [ "{want_cuda}" = 1 ] && command -v nvidia-smi >/dev/null 2>&1; then
  # nvcc is often installed but not on PATH (/usr/local/cuda-12.x/bin, /opt/cuda/bin)
  if ! command -v nvcc >/dev/null 2>&1; then
    for d in $(ls -d /usr/local/cuda-*/bin 2>/dev/null | sort -rV) /opt/cuda/bin; do
      [ -x "$d/nvcc" ] && {{ export PATH="$d:$PATH"; break; }}
    done
  fi
  if command -v nvcc >/dev/null 2>&1; then
    NVCC=$(command -v nvcc)
    export CUDACXX="$NVCC" CUDAToolkit_ROOT="$(dirname "$(dirname "$NVCC")")"
    # only this GPU's architecture: a far quicker build, and none that this nvcc doesn't know
    cap=$(nvidia-smi --query-gpu=compute_cap --format=csv,noheader 2>/dev/null | head -n 1 | tr -d ' .')
    if [ -n "$cap" ] && nvcc --list-gpu-arch 2>/dev/null | grep -qx "compute_$cap"; then
      export CMAKE_CUDA_ARCHITECTURES="$cap"
    fi
    # can nvcc build with this system's C++ compiler? (CUDA rejects a gcc newer than it knows)
    mkdir -p "$B/cuda-check"
    printf '__global__ void k(float *x) {{ x[0] = 1.0f; }}\nint main() {{ return 0; }}\n' > "$B/cuda-check/t.cu"
    cuda_ok=1
    if ! nvcc -c "$B/cuda-check/t.cu" -o "$B/cuda-check/t.o" > "$B/cuda-check/log" 2>&1; then
      if nvcc -allow-unsupported-compiler -c "$B/cuda-check/t.cu" -o "$B/cuda-check/t.o" >/dev/null 2>&1; then
        echo "nvcc doesn't officially support this C++ compiler: building with -allow-unsupported-compiler"
        export CMAKE_CUDA_FLAGS="-Xcompiler=-fPIC -allow-unsupported-compiler"
      else
        cuda_ok=0
        echo "{CUDA_FAILED} nvcc can't compile here: $(head -n 2 "$B/cuda-check/log" | tr '\n' ' ' | cut -c 1-300)"
      fi
    fi
    if [ "$cuda_ok" = 1 ]; then
      echo "Building Fusion with CUDA (the first build takes 10 to 30 minutes)"
      if build "$B/build-cuda.log" --features cuda; then
        kind=cuda
      else
        echo "{CUDA_FAILED} $(why "$B/build-cuda.log") (whole log: $B/build-cuda.log)"
        echo "The CUDA build failed: building for the CPU instead"
      fi
    fi
  else
    echo "There's an NVIDIA GPU but no CUDA toolkit (nvcc), so this build uses the CPU. Install the CUDA toolkit there and Update the node to use the GPU."
  fi
fi
if [ "$kind" = cpu ]; then
  unset CUDACXX CUDAToolkit_ROOT CMAKE_CUDA_ARCHITECTURES CMAKE_CUDA_FLAGS
  echo "Building Fusion (the first build takes 10 to 30 minutes)"
  if ! build "$B/build.log"; then
    echo "{WHY} $(why "$B/build.log") (whole log: $B/build.log)"
    exit 6
  fi
fi
mkdir -p "$T/bin"
R="$CARGO_TARGET_DIR/release"
cp -f "$R/fusion" "$T/bin/fusion.new" && mv -f "$T/bin/fusion.new" "$T/bin/fusion"
for f in "$R"/libsherpa-onnx-c-api.* "$R"/libonnxruntime*; do [ -e "$f" ] && cp -fP "$f" "$T/bin/"; done
ln -sfn fusion "$T/bin/pytts"
echo "{BUILT} $kind"
"#
    )
}

/// What the build script said it built ("cuda" or "cpu"), or why it couldn't.
pub fn built_kind(out: &str) -> Option<String> {
    out.lines()
        .rev()
        .find_map(|l| l.trim().strip_prefix(BUILT))
        .map(|k| k.trim().to_string())
}

/// The text after the last `marker` line in a build's output (WHY or CUDA_FAILED), if there is one.
pub fn said(out: &str, marker: &str) -> Option<String> {
    let (_, rest) = out.rsplit_once(marker)?;
    let w = rest.lines().next().unwrap_or_default().trim();
    (!w.is_empty()).then(|| w.to_string())
}

/// The command the build script asks to be run on the node, when it stopped for want of tools.
pub fn needs(out: &str) -> Option<String> {
    let (_, rest) = out.split_once(NEEDS)?;
    let cmd = rest.split(['\n', '/']).next().unwrap_or_default().trim();
    (!cmd.is_empty()).then(|| cmd.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ci_names() {
        assert_eq!(artifact_name("linux", "x86_64"), "fusion-Linux-X64.tar.gz");
        assert_eq!(
            artifact_name("linux", "aarch64"),
            "fusion-Linux-ARM64.tar.gz"
        );
        assert_eq!(
            artifact_name("macos", "aarch64"),
            "fusion-macOS-ARM64.tar.gz"
        );
    }

    #[test]
    fn build_failures_say_why() {
        let out = "Compiling x\nFUSION_CUDA_FAILED CMake Error at ggml/src/ggml-cuda/CMakeLists.txt:1 \
                   (cmake_minimum_required): CMake 3.18 or higher is required.\nFUSION_BUILT cpu\n";
        assert_eq!(
            said(out, CUDA_FAILED).as_deref(),
            Some(
                "CMake Error at ggml/src/ggml-cuda/CMakeLists.txt:1 (cmake_minimum_required): CMake 3.18 or higher is required."
            )
        );
        assert_eq!(built_kind(out).as_deref(), Some("cpu"));
        let e = "sh exited 6: a / b / FUSION_WHY error: linking with `cc` failed (whole log: /root/Fusion/build/build.log)";
        assert_eq!(
            said(e, WHY).as_deref(),
            Some("error: linking with `cc` failed (whole log: /root/Fusion/build/build.log)")
        );
        assert_eq!(said("nothing", WHY), None);
        assert_eq!(said("FUSION_WHY \n", WHY), None);
    }

    #[test]
    fn the_build_script_gets_cmake_and_cuda_right() {
        let sc = build_script("/root/Fusion", "auto");
        assert!(sc.contains(&format!("cmake-{CMAKE_VERSION}-$ca.tar.gz")));
        assert!(sc.contains(CMAKE_X64) && sc.contains(CMAKE_ARM64));
        assert!(sc.contains("CMAKE_CUDA_ARCHITECTURES=\"$cap\""));
        assert!(sc.contains("--features cuda"));
        assert!(!sc.contains("{{") && !sc.contains("}}"));
        assert!(!build_script("/root/Fusion", "cpu").contains("[ \"1\" = 1 ]"));
    }

    #[test]
    fn script_answers() {
        assert_eq!(
            built_kind("Compiling x\nFUSION_BUILT cuda\n").as_deref(),
            Some("cuda")
        );
        assert_eq!(built_kind("error: could not compile"), None);
        assert_eq!(
            needs("Installing...\nFUSION_NEEDS sudo apt-get install -y cmake\n").as_deref(),
            Some("sudo apt-get install -y cmake")
        );
        assert_eq!(
            needs("sh exited 3: Installing the build tools / FUSION_NEEDS sudo apt-get install -y cmake").as_deref(),
            Some("sudo apt-get install -y cmake")
        );
        let cpu = build_script("$HOME/pytts", "cpu");
        assert!(cpu.contains(r#"[ "0" = 1 ]"#));
        assert!(build_script("$HOME/pytts", "auto").contains(r#"[ "1" = 1 ]"#));
        assert!(cpu.contains(r#"T="$HOME/pytts""#));
    }

    #[test]
    fn the_source_goes_without_build_outputs() {
        let tmp = std::env::temp_dir().join(format!("fusion_src_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        for f in [
            "rust/app/Cargo.toml",
            "rust/app/src/main.rs",
            "rust/app/target/release/fusion",
            "web/dist/index.html",
            "web/node_modules/x.js",
            "web/src/App.tsx",
            "pytts/prompts/qa.yml",
        ] {
            let p = tmp.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, b"x").unwrap();
        }
        let gz = source_bundle(&tmp).unwrap();
        let mut names: Vec<String> = tar::Archive::new(flate2::read::GzDecoder::new(&gz[..]))
            .entries()
            .unwrap()
            .map(|e| e.unwrap().path().unwrap().to_string_lossy().to_string())
            .collect();
        names.sort();
        assert_eq!(
            names,
            [
                "pytts/prompts/qa.yml",
                "rust/app/Cargo.toml",
                "rust/app/src/main.rs",
                "web/dist/index.html"
            ]
        );
        assert!(source_bundle(&tmp.join("nowhere")).is_err());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn a_build_for_a_newer_linux_says_so() {
        assert_eq!(
            too_new("./fusion: /lib/x86_64-linux-gnu/libm.so.6: version `GLIBC_2.43' not found (required by ./fusion)")
                .as_deref(),
            Some("it needs a newer Linux (glibc 2.43 or later)")
        );
        assert_eq!(too_new("Illegal instruction"), None);
        assert_eq!(too_new("GLIBC_ x"), None);
    }
}
