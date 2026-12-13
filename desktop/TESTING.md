# Testing

Three kinds of tests, from fastest to slowest:

1. **Unit tests and doctests** in `desktop-core` (the engine). Nothing to download, no
   WebView needed. Run these all the time.
2. **The self-test**: `fusion-desktop --self-test` indexes and searches a sample with
   every store the build has, and prints a JSON report. CI runs it on every installed build.
3. **Feature tests**: the tests of one optional part, run with its cargo feature on. Some
   need a model, a server or a device, and skip with a note when it is missing.

## Every OS

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test -p desktop-core                  # unit tests and doctests, default features off
cargo test -p desktop-core --doc            # doctests only
cargo test --workspace                      # also the app crate (needs the WebView libraries below)
```

`make test` and `make lint` wrap these.

The React UI must be built before the app crate compiles (it embeds `ui-react/dist`):

```sh
cd ui-react
npm ci --include=dev
npx prettier --check src
npx eslint src
npm run build
```

## Self-test

```sh
cargo run -p fusion-desktop -- --self-test               # report on stdout
cargo run -p fusion-desktop -- --self-test report.json   # report in a file too
```

It exits non-zero when any store fails to find the right chunk.

## Feature tests

Turn on the cargo feature of the part you changed (the names are in `src-tauri/Cargo.toml`
and [AGENTS.md](AGENTS.md)):

```sh
cargo test -p desktop-core --features <cargo feature>
cargo clippy -p desktop-core --all-features -- -D warnings   # every optional part compiles
```


Tests that need something missing print `skipped: ...` and pass.

## Fuzzing

`fuzz/` is a [cargo-fuzz](https://rust-fuzz.github.io/book/cargo-fuzz.html) crate with one
target per parser of outside input: `wav`, `base64`, `config`, `text_ingest` (watch-folder
names and chunking), `dotenv`, `backup`.
It sits outside the workspace, so `cargo test` never builds it, and it needs nightly:

```sh
rustup toolchain install nightly
cargo install cargo-fuzz
make fuzz                                         # every target, FUZZ_SECONDS=60 each
make fuzz FUZZ_SECONDS=600                        # longer
cargo +nightly fuzz run wav -- -max_total_time=120   # one target
cargo +nightly fuzz list                          # the targets
```

A crash leaves its input in `fuzz/artifacts/<target>/`; replay it with
`cargo +nightly fuzz run <target> fuzz/artifacts/<target>/<file>`. Fix the parser and add the
input as a regression unit test next to it (see `audio.rs`, "short_fmt_chunk"). A new parser
of outside input gets a target in `fuzz/fuzz_targets/`, a `[[bin]]` in `fuzz/Cargo.toml` and
a size cap in `desktop_core::untrusted::limits` (docs/GUIDE.md, "Untrusted input").

## Linux

```sh
sudo apt install libwebkit2gtk-4.1-dev build-essential curl wget file libxdo-dev \
  libssl-dev libayatana-appindicator3-dev librsvg2-dev
```

`cargo test -p desktop-core` needs none of these; the app crate does. The self-test opens
no window.

## macOS

Install the Xcode command line tools (`xcode-select --install`). CI also links the clang
runtime when it builds the app (see `.github/workflows/ci.yml`); do the same if linking
fails with undefined clang runtime symbols:

```sh
export RUSTFLAGS="-C link-arg=$(xcrun clang --print-runtime-dir)/libclang_rt.osx.a"
```

## Windows

Install the Visual Studio Build Tools (C++ workload) and use the MSVC Rust toolchain.
WebView2 ships with Windows 10 and 11. Release builds have no console, so pass a file to
the self-test to see its report: `fusion-desktop.exe --self-test report.json`.

## Before a commit

`kitchen doctor` checks the toolchain and the generator markers. Then run the
[Every OS](#every-os) block, plus the feature tests of the parts you touched.
