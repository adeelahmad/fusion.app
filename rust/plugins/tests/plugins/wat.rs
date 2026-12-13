//! Small WASI commands in the WebAssembly text format, and plugin folders made from them.

use std::path::{Path, PathBuf};

/// A WASI command whose `_start` is `body`, with `$write(fd, ptr, len)`, `$drain` (stdin read to its
/// end), `$open(dir_fd, path_ptr, path_len, oflags, rights) -> errno` (the file's fd at 40; the folders are
/// fd 3 `/work`, 4 `/plugin`, 5 `/input`) and `proc_exit`; `data` is
/// put at the offsets given (keep them at 200 and up).
pub fn module(body: &str, data: &[(u32, &str)]) -> Vec<u8> {
    let data: String = data
        .iter()
        .map(|(at, s)| {
            let esc: String = s
                .bytes()
                .map(|b| match b {
                    b'"' | b'\\' => format!("\\{}", b as char),
                    32..=126 => (b as char).to_string(),
                    _ => format!("\\{b:02x}"),
                })
                .collect();
            format!("(data (i32.const {at}) \"{esc}\")\n")
        })
        .collect();
    let text = format!(
        r#"(module
  (import "wasi_snapshot_preview1" "fd_write" (func $fd_write (param i32 i32 i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "fd_read" (func $fd_read (param i32 i32 i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "proc_exit" (func $proc_exit (param i32)))
  (import "wasi_snapshot_preview1" "path_open"
    (func $path_open (param i32 i32 i32 i32 i32 i64 i64 i32 i32) (result i32)))
  (import "fusion" "http" (func $http (param i32 i32) (result i32)))
  (import "fusion" "http_read" (func $http_read (param i32 i32) (result i32)))
  (memory (export "memory") 2)
  (func $write (param $fd i32) (param $p i32) (param $l i32)
    (i32.store (i32.const 0) (local.get $p))
    (i32.store (i32.const 4) (local.get $l))
    (drop (call $fd_write (local.get $fd) (i32.const 0) (i32.const 1) (i32.const 8))))
  (func $drain
    (loop $l
      (i32.store (i32.const 16) (i32.const 70000))
      (i32.store (i32.const 20) (i32.const 60000))
      (drop (call $fd_read (i32.const 0) (i32.const 16) (i32.const 1) (i32.const 24)))
      (br_if $l (i32.load (i32.const 24)))))
  (func $open (param $fd i32) (param $p i32) (param $l i32) (param $oflags i32) (param $rights i64) (result i32)
    (call $path_open (local.get $fd) (i32.const 0) (local.get $p) (local.get $l) (local.get $oflags)
      (local.get $rights) (i64.const 0) (i32.const 0) (i32.const 40)))
  (func (export "_start") {body})
  {data})"#
    );
    wat::parse_str(&text).unwrap_or_else(|e| panic!("{e}\n{text}"))
}

/// A module that reads its job, says `progress 0.5`, and answers `reply`.
pub fn answering(reply: &str) -> Vec<u8> {
    let body = format!(
        "(call $drain) (call $write (i32.const 2) (i32.const 200) (i32.const 13)) \
         (call $write (i32.const 1) (i32.const 300) (i32.const {}))",
        reply.len()
    );
    module(&body, &[(200, "progress 0.5\n"), (300, reply)])
}

/// A plugin folder in `root/<id>` with `plugin.yml` and each module.
pub fn folder(root: &Path, id: &str, yml: &str, modules: &[(&str, Vec<u8>)]) -> PathBuf {
    let d = root.join(id);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("plugin.yml"), yml).unwrap();
    for (name, bytes) in modules {
        std::fs::write(d.join(name), bytes).unwrap();
    }
    d
}

/// A fresh folder for a test.
pub fn scratch(name: &str) -> PathBuf {
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("fusion-plugins-tests")
        .join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}
