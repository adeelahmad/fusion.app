"""What recordings sound like, to find part of one in another (a clip of it, several joined, the same talk in a
longer recording) - built for very large archives.

Prints are landmarks, the way Shazam finds songs (Wang 2003): the strongest points of a recording's spectrogram
(peaks standing 6 dB above their moment's spectrum, the highest within 128 ms and 125 Hz around them), taken in
threes - a peak and the next two near it - and hashed to 32 bits: the first peak's frequency, where the other two
are from it in frequency and time. A copy through MP3, AAC or Opus, cut anywhere, has the same peaks, so the same
hashes, at the same distances in time: tested on speech, ~30% of a recording's hashes come back in a copy of it
(10% through 16 kbps Opus) with about one stray match per thousand, and no two hashes of a recording alike. Only
one hash in 16 is kept, chosen by its value (both sides keep the same ones): ~6 a second of sound, 12 bytes each.

The index is built for size (a log-structured merge of immutable runs, the way search engines and LSM databases
keep billions of keys). Entries go to an append-only log; every million become an immutable run - its hashes
sorted, beside them who and when, and a Bloom filter (10 bits a hash, one cache line a lookup) - and runs of a size
are merged in fours (in the background, a slice of the hash space at a time, so memory stays small however big the
runs get), so a huge archive is a few dozen runs. A recording being looked up checks its hashes against each run's
filter first: new sound, which is most of it, is turned away there, and only what passes is searched for
(vectorised binary searches on memory-mapped arrays). Hits vote for (recording, offset); an offset with five or
more votes, close together, is a stretch of the same sound. Nothing but the index is kept: no full print to check
against, the votes are the check. Forgotten recordings' entries go when their run is next merged (or, when they're
a quarter of the index, every run is rewritten without them).

<catalogue>.prints/ beside the catalogue: index.db (which recordings, which runs), log.bin, runs/<name>/ (keys.u32,
posts.u64, bloom.u64: raw little-endian arrays). A cache: deleted, recordings are printed again (the next run, in its
background lane). Runs never change once written, so copying them elsewhere (replication) is copying files."""

import fcntl
import os
import secrets
import shutil
import sqlite3
import threading
import time
from pathlib import Path
from typing import Any, Dict, Iterable, List, Optional, Tuple

SR = 16000
N_FFT = 1024                # 64 ms
HOP = 128                   # 8 ms: a hash's time unit
FPS = SR / HOP
FMIN, FMAX = 250, 4000      # speech: where its peaks are
KT, KF = 16, 8              # a peak is the highest within 16 frames (128 ms) and 8 bins (125 Hz) around it
PROMINENCE = 6.0            # ... and this many dB above its moment's median
FLOOR_DB = -75.0            # ... and not quieter than this
FAN = 5                     # a peak pairs with the next FAN peaks near it: FAN - 1 triples
DT_MIN, DT_MAX = 2, 96      # frames between a peak and the ones it's taken with (16 ms - 768 ms)
DF_MAX = 62                 # bins (~970 Hz)
NEIGHBOURS = 32             # peaks looked ahead for those
KEEP = 16                   # one hash in KEEP is kept (by its value)
MIN_VOTES = 5               # hits at one offset before it's a match
MIN_DENSITY = 0.15          # ... and at least this many a second across the stretch
GAP = 8.0                   # seconds without a hit that end a stretch
MIN_SECONDS = 6.0           # shorter stretches aren't worth taking
FLUSH_AT = 1_000_000        # log entries that make a run
MERGE = 4                   # runs of a level merged together
MAX_RUN = 64_000_000        # entries a run grows to (merges stop there)
CHUNK = 4_000_000           # entries a merge holds in memory at once
VACUUM = 0.25               # forgotten share of the index that has every run rewritten
VACUUM_MIN = 100_000        # ... once it holds this many entries
BLOOM_BITS = 10             # per entry
LAYOUT = "landmarks-2"


def path_for(db: str) -> Path:
    p = Path(db).expanduser()
    return p.with_name(p.stem + ".prints")


# --------------------------------------------------------------------------- #
# Printing (in a worker process)
# --------------------------------------------------------------------------- #
def _maxfilter(a, k: int, axis: int):
    import numpy as np
    pad = [(0, 0)] * a.ndim
    pad[axis] = (k, k)
    b = np.pad(a, pad, constant_values=-np.inf)
    return np.lib.stride_tricks.sliding_window_view(b, 2 * k + 1, axis=axis).max(axis=-1)


def peaks(x, start_frame: int = 0):
    """Spectrogram peaks of 16 kHz samples: (frame, bin) arrays, frames from start_frame."""
    import numpy as np
    if len(x) < N_FFT:
        return np.zeros(0, np.int64), np.zeros(0, np.int64)
    win = np.hanning(N_FFT).astype(np.float32)
    v = np.lib.stride_tricks.sliding_window_view(x, N_FFT)[::HOP]
    spec = np.abs(np.fft.rfft(v * win, axis=1)) ** 2
    b0, b1 = int(FMIN * N_FFT / SR), int(FMAX * N_FFT / SR)
    level = 10 * np.log10(spec[:, b0:b1] / (N_FFT * N_FFT / 4) + 1e-12)
    top = _maxfilter(_maxfilter(level, KT, 0), KF, 1)
    med = np.median(level, axis=1, keepdims=True)
    t, f = np.nonzero((level == top) & (level > med + PROMINENCE) & (level > FLOOR_DB))
    return t.astype(np.int64) + start_frame, f.astype(np.int64)


def _mix(h):
    import numpy as np
    return (h.astype(np.uint64) * np.uint64(0x9E3779B1)) & np.uint64(0xFFFFFFFF)


def triples(t, f):
    """Peaks in threes -> (32-bit hashes, anchor frames), only the kept ones."""
    import numpy as np
    n = len(t)
    if n < 3:
        return np.zeros(0, np.uint32), np.zeros(0, np.uint32)
    order = np.lexsort((f, t))
    t, f = t[order], f[order]
    idx = np.arange(n)[:, None] + np.arange(1, NEIGHBOURS + 1)[None, :]
    valid = idx < n
    idx = np.minimum(idx, n - 1)
    dt = t[idx] - t[:, None]
    df = f[idx] - f[:, None]
    ok = valid & (dt >= DT_MIN) & (dt <= DT_MAX) & (np.abs(df) <= DF_MAX)
    rank = np.cumsum(ok, axis=1) * ok
    cols = []
    for r in range(1, FAN + 1):
        hit = rank == r
        has = hit.any(axis=1)
        cols.append(np.where(has, hit.argmax(axis=1), -1))
    hs, ts = [], []
    rows = np.arange(n)
    for r in range(FAN - 1):
        a, b = cols[r], cols[r + 1]
        sel = (a >= 0) & (b >= 0)
        if not sel.any():
            continue
        i = rows[sel]
        ja, jb = idx[i, a[sel]], idx[i, b[sel]]
        df2 = (f[ja] - f[i]) // 2 + 31
        df3 = (f[jb] - f[i]) // 2 + 31
        dt2 = (t[ja] - t[i]) // 2
        dt3 = (t[jb] - t[i]) // 2
        good = (df2 >= 0) & (df2 < 64) & (df3 >= 0) & (df3 < 64) & (dt2 < 64) & (dt3 < 64)
        h = ((f[i] & 0xFF) << 24) | (df2 << 18) | (df3 << 12) | (dt2 << 6) | dt3
        hs.append(h[good].astype(np.uint64))
        ts.append(t[i][good])
    if not hs:
        return np.zeros(0, np.uint32), np.zeros(0, np.uint32)
    h = np.concatenate(hs).astype(np.uint32)
    tt = np.concatenate(ts).astype(np.uint32)
    keep = (_mix(h) % np.uint64(KEEP)) == 0
    return h[keep], tt[keep]


def compute(wav: str) -> Dict[str, Any]:
    """The print of a 16 kHz WAV: {"h": hashes, "t": frames} (bytes, uint32) and its length in seconds. Read in
    blocks (a long recording isn't held whole)."""
    import numpy as np
    import soundfile as sf
    ts, fs = [], []
    block = HOP * 60000  # ~8 minutes
    over = N_FFT + 2 * KT * HOP  # context, so peaks near a block's edge see their neighbours
    with sf.SoundFile(wav) as w:
        if w.samplerate != SR:
            raise ValueError(f"{wav}: {w.samplerate} Hz, not {SR}")
        total = w.frames
        pos = 0
        while pos < total:
            lo = max(0, pos - over)
            w.seek(lo)
            x = w.read(min(total, pos + block + over) - lo, dtype="float32", always_2d=True)
            x = x.mean(axis=1) if x.shape[1] > 1 else x[:, 0]
            t, f = peaks(x, lo // HOP)
            keep = (t >= pos // HOP) & (t < (pos + block) // HOP)
            ts.append(t[keep])
            fs.append(f[keep])
            pos += block
    t = np.concatenate(ts) if ts else np.zeros(0, np.int64)
    f = np.concatenate(fs) if fs else np.zeros(0, np.int64)
    h, tt = triples(t, f)
    return {"h": h.astype("<u4").tobytes(), "t": tt.astype("<u4").tobytes(), "seconds": total / SR, "layout": LAYOUT}


def unpack(made: Dict[str, Any]):
    import numpy as np
    return np.frombuffer(made["h"], "<u4").astype(np.uint32), np.frombuffer(made["t"], "<u4").astype(np.uint32)


# --------------------------------------------------------------------------- #
# Bloom filters: 512-bit blocks, 6 bits a key, all of a key's bits in one block
# --------------------------------------------------------------------------- #
def _bloom_bits(keys, nblocks: int):
    import numpy as np
    with np.errstate(over="ignore"):
        a = keys.astype(np.uint64) * np.uint64(0x9E3779B97F4A7C15)
        a ^= a >> np.uint64(29)
        a = a * np.uint64(0xBF58476D1CE4E5B9)
        a ^= a >> np.uint64(32)
    block = (a % np.uint64(nblocks)).astype(np.int64)
    bits = [((a >> np.uint64(10 + 9 * j)) & np.uint64(511)).astype(np.int64) for j in range(6)]
    return block, bits


def bloom_words(n: int):
    import numpy as np
    return np.zeros(max(1, (n * BLOOM_BITS + 511) // 512) * 8, np.uint64)


def bloom_add(words, keys) -> None:
    import numpy as np
    if len(keys):
        block, bits = _bloom_bits(keys, len(words) // 8)
        for b in bits:
            np.bitwise_or.at(words, block * 8 + (b >> 6), np.left_shift(np.uint64(1), (b & 63).astype(np.uint64)))


def bloom_build(keys):
    words = bloom_words(len(keys))
    bloom_add(words, keys)
    return words


def bloom_maybe(words, keys):
    """True where a key may be in the run (False: it surely isn't)."""
    import numpy as np
    block, bits = _bloom_bits(keys, len(words) // 8)
    out = np.ones(len(keys), bool)
    for b in bits:
        w = np.asarray(words[block * 8 + (b >> 6)])
        out &= ((w >> (b & 63).astype(np.uint64)) & np.uint64(1)).astype(bool)
    return out


# --------------------------------------------------------------------------- #
# The index
# --------------------------------------------------------------------------- #
SCHEMA = """
CREATE TABLE IF NOT EXISTS docs (doc INTEGER PRIMARY KEY AUTOINCREMENT, media_id INTEGER NOT NULL UNIQUE,
  content_key TEXT, seconds REAL, entries INTEGER, made REAL);
CREATE TABLE IF NOT EXISTS runs (name TEXT PRIMARY KEY, level INTEGER NOT NULL, entries INTEGER NOT NULL,
  bytes INTEGER, made REAL);
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT);
"""
_ENTRY = [("h", "<u4"), ("d", "<u4"), ("t", "<u4")]
FILES = ("keys.u32", "posts.u64", "bloom.u64")


class Stopped(Exception):
    """The index was closed while a merge was under way (the merge is dropped, nothing lost)."""


class _Lock:
    """A lock file shared by every pytts process on the index: "write" (the log, flushing it) or "merge"."""

    def __init__(self, folder: Path, name: str, wait: bool = True):
        self.path, self.wait, self.got = folder / f"{name}.lock", wait, False

    def __enter__(self):
        self.f = open(self.path, "a")
        try:
            fcntl.flock(self.f, fcntl.LOCK_EX | (0 if self.wait else fcntl.LOCK_NB))
            self.got = True
        except BlockingIOError:
            self.got = False
        return self

    def __exit__(self, *exc):
        if self.got:
            fcntl.flock(self.f, fcntl.LOCK_UN)
        self.f.close()


class _RunWriter:
    """A new run written a sorted slice at a time: keys and posts appended, the Bloom filter sized for at most `most`
    entries."""

    def __init__(self, folder: Path, level: int, most: int, kind: str):
        self.name = f"{time.time_ns():x}-{os.getpid():x}-{secrets.token_hex(3)}"
        self.level, self.n, self.folder = level, 0, folder
        self.tmp = folder / "runs" / f"{self.name}.{kind}"
        shutil.rmtree(self.tmp, ignore_errors=True)
        self.tmp.mkdir(parents=True)
        self.keys = open(self.tmp / FILES[0], "wb")
        self.posts = open(self.tmp / FILES[1], "wb")
        self.bloom = bloom_words(most)

    def add(self, keys, posts) -> None:
        if len(keys):
            self.keys.write(keys.astype("<u4").tobytes())
            self.posts.write(posts.astype("<u8").tobytes())
            bloom_add(self.bloom, keys)
            self.n += len(keys)

    def finish(self) -> Optional[Tuple[str, int, int]]:
        """Its files in place: (name, entries, bytes), or None (nothing in it: no run)."""
        for f in (self.keys, self.posts):
            f.flush()
            os.fsync(f.fileno())
            f.close()
        if not self.n:
            shutil.rmtree(self.tmp, ignore_errors=True)
            return None
        (self.tmp / FILES[2]).write_bytes(self.bloom.astype("<u8").tobytes())
        size = sum((self.tmp / f).stat().st_size for f in FILES)
        os.replace(self.tmp, self.folder / "runs" / self.name)
        return self.name, self.n, size

    def drop(self) -> None:
        for f in (self.keys, self.posts):
            try:
                f.close()
            except OSError:
                pass
        shutil.rmtree(self.tmp, ignore_errors=True)


class Prints:
    """The landmark index of one catalogue, shared by every pytts process on it."""

    def __init__(self, folder: Path):
        self.dir = Path(folder)
        self.lock = threading.Lock()
        self.stopping = threading.Event()
        self.con: Optional[sqlite3.Connection] = None
        self._runs: Dict[str, Tuple[Any, Any, Any]] = {}   # name -> (keys, posts, bloom), memory-mapped
        self._log: Tuple[int, Any] = (-1, None)            # (bytes read, entries sorted by hash)

    # ------------------------------------------------------------------ files
    def _db(self) -> sqlite3.Connection:
        if self.con is None:
            self.dir.mkdir(parents=True, exist_ok=True)
            (self.dir / "runs").mkdir(exist_ok=True)
            old = self.dir.with_name(self.dir.name + ".db")  # 2.10's prints (another kind): no use now
            for p in (old, old.with_name(old.name + "-wal"), old.with_name(old.name + "-shm")):
                try:
                    p.unlink()
                except OSError:
                    pass
            con = sqlite3.connect(str(self.dir / "index.db"), timeout=60, check_same_thread=False)
            con.execute("PRAGMA journal_mode=WAL")
            con.execute("CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT)")
            row = con.execute("SELECT value FROM meta WHERE key = 'layout'").fetchone()
            if row and row[0] != LAYOUT:  # printed another way: from scratch
                with _Lock(self.dir, "write"), _Lock(self.dir, "merge"):
                    for t in ("docs", "runs"):
                        con.execute(f"DROP TABLE IF EXISTS {t}")
                    con.execute("DELETE FROM meta")
                    shutil.rmtree(self.dir / "runs", ignore_errors=True)
                    (self.dir / "runs").mkdir(exist_ok=True)
                    try:
                        (self.dir / "log.bin").unlink()
                    except OSError:
                        pass
            con.executescript(SCHEMA)
            con.execute("INSERT INTO meta(key, value) VALUES ('layout', ?) ON CONFLICT(key) DO UPDATE SET "
                        "value = excluded.value", (LAYOUT,))
            con.commit()
            self.con = con
        return self.con

    def close(self) -> None:
        self.stopping.set()
        with self.lock:
            if self.con is not None:
                self.con.close()
                self.con = None
            self._runs.clear()
            self._log = (-1, None)

    def _meta(self, key: str, default: str = "") -> str:
        row = self._db().execute("SELECT value FROM meta WHERE key = ?", (key,)).fetchone()
        return row[0] if row else default

    # ------------------------------------------------------------------ recordings
    def has(self, media_id: int) -> bool:
        with self.lock:
            return self._db().execute("SELECT 1 FROM docs WHERE media_id = ?", (media_id,)).fetchone() is not None

    def get(self, media_id: int) -> Optional[Dict[str, Any]]:
        with self.lock:
            row = self._db().execute("SELECT doc, content_key, seconds, entries, made FROM docs WHERE media_id = ?",
                                     (media_id,)).fetchone()
        return dict(zip(("doc", "content_key", "seconds", "entries", "made"), row)) if row else None

    def ids(self) -> List[int]:
        with self.lock:
            return [r[0] for r in self._db().execute("SELECT media_id FROM docs")]

    def count(self) -> int:
        with self.lock:
            return self._db().execute("SELECT COUNT(*) FROM docs").fetchone()[0]

    def _forget(self, db: sqlite3.Connection, ids: List[int]) -> None:
        dead = 0
        for i in range(0, len(ids), 500):
            part = ids[i:i + 500]
            q = ",".join("?" * len(part))
            dead += db.execute(f"SELECT COALESCE(SUM(entries), 0) FROM docs WHERE media_id IN ({q})", part).fetchone()[0]
            db.execute(f"DELETE FROM docs WHERE media_id IN ({q})", part)
        if dead:
            db.execute("INSERT INTO meta(key, value) VALUES ('dead', ?) ON CONFLICT(key) DO UPDATE SET "
                       "value = CAST(value AS INTEGER) + excluded.value", (dead,))

    def forget(self, media_ids: Iterable[int]) -> None:
        """No longer found (their entries go when their runs are next merged)."""
        ids = [int(i) for i in media_ids]
        if ids:
            with self.lock:
                db = self._db()
                self._forget(db, ids)
                db.commit()

    def save(self, media_id: int, content_key: Optional[str], made: Dict[str, Any]) -> int:
        """A recording's print in the index (one it had before is forgotten). Returns its entries. A full log
        becomes a run here; merging runs is compact()'s (due() says when)."""
        import numpy as np
        h, t = unpack(made)
        with self.lock:
            db = self._db()
            self._forget(db, [media_id])
            cur = db.execute("INSERT INTO docs(media_id, content_key, seconds, entries, made) VALUES (?, ?, ?, ?, ?)",
                             (media_id, content_key, float(made.get("seconds") or 0), len(h), time.time()))
            doc = int(cur.lastrowid)
            db.commit()
        if len(h):
            entries = np.empty(len(h), dtype=_ENTRY)
            entries["h"], entries["d"], entries["t"] = h, doc, t
            with _Lock(self.dir, "write"):
                with open(self.dir / "log.bin", "ab") as f:
                    f.write(entries.tobytes())
                    f.flush()
                    os.fsync(f.fileno())
                if (self.dir / "log.bin").stat().st_size >= FLUSH_AT * 12:
                    self._flush()
        return len(h)

    # ------------------------------------------------------------------ runs
    def _register(self, made: Optional[Tuple[str, int, int]], level: int, gone: Iterable[str] = ()) -> None:
        """A run written (made), the ones it replaces (gone) unlisted, in one step: readers see one or the other."""
        gone = list(gone)
        with self.lock:
            db = self._db()
            if made:
                db.execute("INSERT INTO runs(name, level, entries, bytes, made) VALUES (?, ?, ?, ?, ?)",
                           (made[0], level, made[1], made[2], time.time()))
            db.executemany("DELETE FROM runs WHERE name = ?", [(g,) for g in gone])
            db.commit()
            for g in gone:
                self._runs.pop(g, None)
        for g in gone:
            shutil.rmtree(self.dir / "runs" / g, ignore_errors=True)

    def _flush(self) -> None:
        """The log as a run (write lock held)."""
        import numpy as np
        path = self.dir / "log.bin"
        for p in (self.dir / "runs").glob("*.flush"):
            shutil.rmtree(p, ignore_errors=True)  # a flush that didn't finish
        try:
            raw = path.read_bytes()
        except OSError:
            return
        raw = raw[:len(raw) - len(raw) % 12]
        if raw:
            e = np.frombuffer(raw, dtype=_ENTRY)
            e = e[np.argsort(e["h"], kind="stable")]
            w = _RunWriter(self.dir, 0, len(e), "flush")
            try:
                w.add(e["h"], (e["d"].astype(np.uint64) << np.uint64(32)) | e["t"].astype(np.uint64))
                self._register(w.finish(), 0)
            except BaseException:
                w.drop()
                raise
        path.unlink()
        self._log = (-1, None)

    def _open(self, name: str):
        import numpy as np
        d = self.dir / "runs" / name
        return tuple(np.memmap(d / f, dtype=dt, mode="r") for f, dt in zip(FILES, ("<u4", "<u8", "<u8")))

    def _live(self):
        import numpy as np
        with self.lock:
            return np.unique(np.array([r[0] for r in self._db().execute("SELECT doc FROM docs")], np.uint32))

    def _rewrite(self, names: List[str], level: int) -> None:
        """Runs (sorted by hash) merged into one, forgotten recordings' entries left out: a slice of the hash
        space at a time (CHUNK entries), so memory stays small however large the runs."""
        import numpy as np
        runs = [self._open(n)[:2] for n in names]
        total = sum(len(k) for k, _ in runs)
        live = self._live()
        sample = np.sort(np.concatenate([np.asarray(k[::max(1, len(k) // 2048)]) for k, _ in runs]))
        cuts = np.unique(sample[np.linspace(0, len(sample) - 1, max(1, -(-total // CHUNK)) + 1)[1:-1].astype(int)]) \
            if len(sample) else np.zeros(0, np.uint32)
        edges = [0, *[int(c) for c in cuts], 1 << 32]
        w = _RunWriter(self.dir, level, total, "merge")
        try:
            for lo, hi in zip(edges, edges[1:]):
                if self.stopping.is_set():
                    raise Stopped()
                ks, ps = [], []
                for keys, posts in runs:
                    a = int(np.searchsorted(keys, lo, "left")) if lo else 0
                    b = int(np.searchsorted(keys, hi, "left")) if hi < (1 << 32) else len(keys)
                    if b <= a:
                        continue
                    k, p = np.asarray(keys[a:b]), np.asarray(posts[a:b])
                    keep = np.isin((p >> np.uint64(32)).astype(np.uint32), live, assume_unique=False)
                    ks.append(k[keep])
                    ps.append(p[keep])
                if ks:
                    k, p = np.concatenate(ks), np.concatenate(ps)
                    order = np.argsort(k, kind="stable")
                    w.add(k[order], p[order])
            made = w.finish()
        except BaseException:
            w.drop()
            raise
        del runs
        self._register(made, level, names)

    def due(self) -> bool:
        """Runs waiting to be merged (or forgotten entries to clear)."""
        return self._next() is not None

    def _next(self) -> Optional[Tuple[str, int, List[str]]]:
        with self.lock:
            db = self._db()
            rows = db.execute("SELECT name, level, entries FROM runs ORDER BY level, name").fetchall()
            dead = int(self._meta("dead", "0") or 0)
        by: Dict[int, List[Tuple[str, int]]] = {}
        for name, level, n in rows:
            by.setdefault(level, []).append((name, n))
        for level in sorted(by):
            group = by[level][:MERGE]
            if len(group) >= MERGE and sum(n for _, n in group) <= MAX_RUN:
                return "merge", level + 1, [g for g, _ in group]
        held = sum(n for _, _, n in rows)
        if dead and held >= VACUUM_MIN and dead >= VACUUM * held:
            return "vacuum", -1, [r[0] for r in rows]
        return None

    def compact(self, wait: bool = False) -> bool:
        """Merge runs as due (one process at a time: another merging already -> False, unless wait). Stops
        between slices when the index is closed."""
        self._db()
        with _Lock(self.dir, "merge", wait=wait) as lk:
            if not lk.got:
                return False
            for p in (self.dir / "runs").iterdir():  # a merge that didn't finish, or files no run lists
                if p.name.endswith(".merge"):
                    shutil.rmtree(p, ignore_errors=True)
            with self.lock:
                listed = {r[0] for r in self._db().execute("SELECT name FROM runs")}
            for p in (self.dir / "runs").iterdir():
                if p.is_dir() and "." not in p.name and p.name not in listed and time.time() - p.stat().st_mtime > 600:
                    shutil.rmtree(p, ignore_errors=True)
            while not self.stopping.is_set():
                step = self._next()
                if step is None:
                    break
                what, level, names = step
                if what == "merge":
                    self._rewrite(names, level)
                else:
                    with self.lock:
                        levels = dict(self._db().execute("SELECT name, level FROM runs"))
                    for name in names:
                        if self.stopping.is_set():
                            raise Stopped()
                        self._rewrite([name], levels.get(name, 0))
                    with self.lock:
                        db = self._db()
                        db.execute("DELETE FROM meta WHERE key = 'dead'")
                        db.commit()
            return True

    def flush(self) -> None:
        """What's in the log into a run now, and runs merged as due."""
        self._db()
        with _Lock(self.dir, "write"):
            self._flush()
        self.compact(wait=True)

    def _open_runs(self) -> List[Tuple[Any, Any, Any]]:
        with self.lock:  # (a merge in another thread changes the list, and this cache)
            names = [r[0] for r in self._db().execute("SELECT name FROM runs ORDER BY name")]
            out = []
            for name in names:
                got = self._runs.get(name)
                if got is None:
                    try:
                        got = self._open(name)
                    except (OSError, ValueError):
                        continue  # merged away just now
                    self._runs[name] = got
                out.append(got)
            for name in [r for r in self._runs if r not in names]:
                self._runs.pop(name, None)
        return out

    def _log_entries(self):
        import numpy as np
        path = self.dir / "log.bin"
        try:
            size = path.stat().st_size
        except OSError:
            return None
        size -= size % 12
        if self._log[0] != size:
            with open(path, "rb") as f:
                raw = f.read(size)
            e = np.frombuffer(raw, dtype=_ENTRY)
            self._log = (size, e[np.argsort(e["h"], kind="stable")])
        return self._log[1]

    # ------------------------------------------------------------------ finding
    def hits(self, h, t):
        """Every stored entry with one of these hashes: (docs, their frames, the query's frames)."""
        import numpy as np
        self._db()
        docs, theirs, ours, which = [], [], [], []

        def look(keys, posts, bloom):
            q = np.arange(len(h))
            if bloom is not None:
                q = q[bloom_maybe(bloom, h)]  # new sound turned away here
                if not len(q):
                    return
            lo = np.searchsorted(keys, h[q], "left")
            hi = np.searchsorted(keys, h[q], "right")
            n = hi - lo
            sel = n > 0
            if not sel.any():
                return
            q, lo, n = q[sel], lo[sel], n[sel]
            rep = np.repeat(np.arange(len(q)), n)
            pos = np.repeat(lo, n) + (np.arange(int(n.sum())) - np.repeat(np.cumsum(n) - n, n))
            p = np.asarray(posts[pos]).astype(np.uint64)
            docs.append((p >> np.uint64(32)).astype(np.int64))
            theirs.append((p & np.uint64(0xFFFFFFFF)).astype(np.int64))
            ours.append(t[q[rep]].astype(np.int64))
            which.append(h[q[rep]].astype(np.int64))
        for keys, posts, bloom in self._open_runs():
            look(keys, posts, bloom)
        log = self._log_entries()
        if log is not None and len(log):
            look(log["h"], (log["d"].astype(np.uint64) << np.uint64(32)) | log["t"].astype(np.uint64), None)
        if not docs:
            z = np.zeros(0, np.int64)
            return z, z, z
        d, a, b, w = (np.concatenate(x) for x in (docs, theirs, ours, which))
        if len(docs) > 1:  # an entry seen twice (in the log and in the run it was just flushed to) counts once
            order = np.lexsort((w, b, a, d))
            d, a, b, w = d[order], a[order], b[order], w[order]
            first = np.ones(len(d), bool)
            first[1:] = (d[1:] != d[:-1]) | (a[1:] != a[:-1]) | (b[1:] != b[:-1]) | (w[1:] != w[:-1])
            d, a, b = d[first], a[first], b[first]
        return d, a, b

    def stats(self) -> Dict[str, Any]:
        with self.lock:
            db = self._db()
            docs, entries, secs = db.execute("SELECT COUNT(*), COALESCE(SUM(entries), 0), COALESCE(SUM(seconds), 0) "
                                             "FROM docs").fetchone()
            runs, held, size = db.execute("SELECT COUNT(*), COALESCE(SUM(entries), 0), COALESCE(SUM(bytes), 0) "
                                          "FROM runs").fetchone()
            dead = int(self._meta("dead", "0") or 0)
        try:
            pending = (self.dir / "log.bin").stat().st_size // 12
        except OSError:
            pending = 0
        return {"recordings": docs, "hours": round(secs / 3600, 1), "entries": entries, "runs": runs,
                "in_runs": held, "pending": pending, "forgotten": dead, "bytes": size + pending * 12}


def find(prints: Prints, made: Dict[str, Any], exclude: Iterable[int] = ()) -> List[Tuple[int, float, float, float]]:
    """The stretches of a recording (its print, from compute) that are the same sound as part of a printed one:
    [(media_id, start, end, shift)] - [start, end) seconds here is [start + shift, end + shift) there - longest
    first, the ones overlapping a longer one left out."""
    import numpy as np
    h, t = unpack(made)
    if not len(h):
        return []
    docs, theirs, ours = prints.hits(h, t)
    if not len(docs):
        return []
    with prints.lock:
        rows = prints._db().execute(
            f"SELECT doc, media_id FROM docs WHERE doc IN ({','.join(str(int(d)) for d in np.unique(docs))})").fetchall()
    media = {int(d): int(m) for d, m in rows}
    skip = {int(x) for x in exclude}
    off = theirs - ours
    key = docs * (1 << 32) + (off + (1 << 31))
    uniq, counts = np.unique(key, return_counts=True)
    vote = dict(zip(uniq.tolist(), counts.tolist()))
    found: List[Tuple[int, float, float, float, int]] = []
    seen = set()
    for k in sorted(vote, key=lambda k: -vote[k]):
        total = vote[k] + vote.get(k - 1, 0) + vote.get(k + 1, 0)
        if total < MIN_VOTES:
            continue
        doc, o = divmod(k, 1 << 32)
        o -= 1 << 31
        if doc not in media or media[doc] in skip or any((doc, o + d) in seen for d in (-1, 0, 1)):
            continue
        seen.add((doc, o))
        sel = (docs == doc) & (np.abs(off - o) <= 1)
        times = np.sort(ours[sel])
        cut = np.nonzero(np.diff(times) > GAP * FPS)[0]  # stretches: hits no more than GAP apart
        for a, b in zip(np.r_[0, cut + 1], np.r_[cut + 1, len(times)]):
            n = int(b - a)
            start, end = times[a] / FPS, (times[b - 1] + DT_MAX) / FPS
            if n >= MIN_VOTES and end - start >= MIN_SECONDS and n / (end - start) >= MIN_DENSITY:
                found.append((media[doc], round(float(start), 3), round(float(end), 3), round(o / FPS, 4), n))
    found.sort(key=lambda m: (m[1] - m[2], -m[4]))  # longest first
    chosen: List[Tuple[int, float, float, float]] = []
    for m in found:
        if all(m[2] <= c[1] or m[1] >= c[2] for c in chosen):
            chosen.append(m[:4])
    return chosen
