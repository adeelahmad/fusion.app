# libsqlite3-sys, with a SQLite that can lock its files

rusqlite's `libsqlite3-sys` 0.40.0 as published (MIT, `LICENSE`), with one change in `build.rs` and `Cargo.toml`: the
`bundled` feature builds [SQLite3 Multiple Ciphers](https://github.com/utelle/SQLite3MultipleCiphers) 2.8.0 (MIT), from the
crate `sqlite3mc-src`, in place of plain SQLite. Both are SQLite 3.54.1. Without a key it behaves as plain SQLite and
reads and writes the same files. ADR-150 says why.

Every `rust/*` workspace with SQLite in it takes this one:

```toml
[patch.crates-io]
libsqlite3-sys = { path = "../sqlite" }
```

Open databases through `fusion-db` (`rust/db`), which knows the key, never with `Connection::open`.

To update: take the `libsqlite3-sys` that the new rusqlite asks for, and the `sqlite3mc-src` built on the same SQLite version;
make the same change to `build.rs`. `sqlite3/` holds only the bindings.
