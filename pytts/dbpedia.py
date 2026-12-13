"""DBpedia for the knowledge graph: what a name is (a person, a place, an organisation, an occasion...), its DBpedia
resource, Wikidata id and its names in other scripts.

  Lookup     a name alone is sent (graph_dbpedia: names): the resources called that, with their classes
  Spotlight  a text is sent (graph_dbpedia: text): the names in it, linked - best pointed at your own Spotlight
  SPARQL     a resource's Wikidata id, its labels in other scripts, its abstract and picture

One request at a time with a gap between them, tried again after a 429 or a server error, and every answer kept
in a cache beside the catalogue (<catalogue>.dbpedia.db): a name is asked about once and is known offline after.
A local copy of DBpedia's labels (`pytts graph dbpedia-import labels.ttl.bz2 [types.ttl.bz2]`) answers lookups
with nothing sent at all."""

import bz2
import gzip
import hashlib
import json
import re
import sqlite3
import threading
import time
import unicodedata
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path
from typing import Any, Dict, Iterable, List, Optional, Sequence

USER_AGENT = "pytts-knowledge-graph (self-hosted archive; one request at a time, answers cached)"
# DBpedia ontology class -> the graph's type, most specific first
CLASS_TO_TYPE = (
    ("Person", "Person"), ("Deity", "Person"), ("FictionalCharacter", "Person"),
    ("Software", "Product"), ("Device", "Product"), ("Automobile", "Product"), ("Work", "Product"),
    ("Company", "Organization"), ("Band", "Organization"), ("SportsTeam", "Organization"),
    ("PoliticalParty", "Organization"), ("EducationalInstitution", "Organization"), ("Organisation", "Organization"),
    ("University", "Organization"), ("College", "Organization"), ("School", "Organization"), ("Bank", "Organization"),
    ("Airline", "Organization"), ("Newspaper", "Organization"), ("Hospital", "Location"),
    ("Country", "Location"), ("City", "Location"), ("Town", "Location"), ("Village", "Location"),
    ("State", "Location"), ("Province", "Location"), ("Region", "Location"), ("District", "Location"),
    ("AdministrativeRegion", "Location"), ("Island", "Location"), ("Mountain", "Location"), ("River", "Location"),
    ("Lake", "Location"), ("Airport", "Location"), ("Station", "Location"), ("Stadium", "Location"),
    ("Park", "Location"), ("Museum", "Location"), ("Mosque", "Location"), ("ReligiousBuilding", "Location"),
    ("Hotel", "Location"), ("Restaurant", "Location"), ("ShoppingMall", "Location"), ("Road", "Location"),
    ("Settlement", "Location"), ("PopulatedPlace", "Location"), ("Building", "Location"),
    ("Place", "Location"), ("Location", "Location"),
    ("Holiday", "Event"), ("Event", "Event"), ("SocietalEvent", "Event"),
    ("Food", "Concept"), ("Species", "Concept"), ("Disease", "Concept"), ("Language", "Concept"),
    ("EthnicGroup", "Concept"), ("Currency", "Concept"),
)
NON_LATIN = re.compile(r"[^\u0000-ɏḀ-ỿ\s\d\W]")


class LinkDown(RuntimeError):
    """DBpedia can't be reached now: try again later."""


def key(name: str) -> str:
    """A name folded for matching: NFKC, case and accents off, punctuation as spaces."""
    s = unicodedata.normalize("NFKC", name or "").casefold()
    s = "".join(c for c in unicodedata.normalize("NFD", s) if unicodedata.category(c) != "Mn")
    return re.sub(r"[\W_]+", " ", s).strip()


def classes_of(values: Iterable[str]) -> List[str]:
    """DBpedia ontology class names from type URIs, 'DBpedia:City' tags or names like 'Populated Place'."""
    out: List[str] = []
    for v in values or []:
        v = str(v).strip()
        if not v:
            continue
        if v.startswith("http://dbpedia.org/ontology/"):
            c = v.rsplit("/", 1)[1]
        elif v.startswith("DBpedia:"):
            c = v[8:]
        elif "/" in v or ":" in v:
            continue
        else:
            c = v.replace(" ", "")
        if c and c not in out:
            out.append(c)
    return out


def map_type(classes: Sequence[str]) -> Optional[str]:
    for cls, typ in CLASS_TO_TYPE:
        if cls in classes:
            return typ
    return None


def _strip_tags(s: str) -> str:
    return re.sub(r"<[^>]+>", "", s or "").strip()


def _first(v: Any) -> str:
    if isinstance(v, list):
        return str(v[0]) if v else ""
    return str(v or "")


class DBpedia:
    def __init__(self, cfg: Any, path: Optional[str] = None, gap: float = 0.5):
        self.cfg = cfg
        if path is None:
            db = Path(getattr(cfg, "db", "") or "pytts.db")
            path = str(db.parent / (db.stem + ".dbpedia.db"))
        self.path = path
        self.gap = gap
        self.backoff = 2.0          # seconds before the first retry (doubles, up to 30)
        self.tries = 4
        self.lock = threading.Lock()
        self.last = 0.0
        self.stats = {"requests": 0, "cached": 0, "failed": 0}
        Path(path).parent.mkdir(parents=True, exist_ok=True)
        self.db = sqlite3.connect(path, check_same_thread=False, timeout=30)
        self.db.execute("PRAGMA journal_mode=WAL")
        self.db.executescript(
            "CREATE TABLE IF NOT EXISTS answers (key TEXT PRIMARY KEY, kind TEXT, status INTEGER, body TEXT, "
            "fetched REAL);"
            "CREATE TABLE IF NOT EXISTS labels (key TEXT NOT NULL, label TEXT, uri TEXT NOT NULL, types TEXT, "
            "PRIMARY KEY (key, uri));")
        self.db.commit()

    @property
    def mode(self) -> str:
        return (getattr(self.cfg, "graph_dbpedia", "names") or "off").lower()

    def close(self) -> None:
        try:
            self.db.close()
        except sqlite3.Error:
            pass

    # ------------------------------------------------------------------ polite HTTP, cached
    def _ask(self, kind: str, url: str, params: Dict[str, Any], method: str = "GET",
             accept: str = "application/json") -> Optional[str]:
        """The answer's text (None: the service answered that it has nothing). Cached by the whole request."""
        ck = hashlib.sha256(json.dumps([kind, url, sorted(params.items())], ensure_ascii=False).encode()).hexdigest()[:40]
        with self.lock:
            row = self.db.execute("SELECT status, body FROM answers WHERE key = ?", (ck,)).fetchone()
        if row:
            self.stats["cached"] += 1
            return row[1] if 200 <= row[0] < 300 else None
        data = urllib.parse.urlencode(params).encode()
        status, text = 0, ""
        for attempt in range(self.tries):
            with self.lock:
                wait = self.last + self.gap - time.time()
                if wait > 0:
                    time.sleep(wait)
                self.last = time.time()
            self.stats["requests"] += 1
            req = urllib.request.Request(url + ("?" + data.decode() if method == "GET" else ""),
                                         data=data if method == "POST" else None, method=method,
                                         headers={"User-Agent": USER_AGENT, "Accept": accept,
                                                  **({"Content-Type": "application/x-www-form-urlencoded"}
                                                     if method == "POST" else {})})
            retry_after = 0.0
            try:
                with urllib.request.urlopen(req, timeout=30) as r:
                    status, text = r.status, r.read().decode("utf-8", "replace")
            except urllib.error.HTTPError as e:
                status, text = e.code, (e.read() or b"").decode("utf-8", "replace")
                try:
                    retry_after = float(e.headers.get("Retry-After") or 0)
                except ValueError:
                    retry_after = 0.0
            except (urllib.error.URLError, OSError, TimeoutError) as e:
                status, text = 0, str(e)
            if 200 <= status < 500 and status != 429:
                break
            self.stats["failed"] += 1
            if attempt + 1 >= self.tries:
                raise LinkDown(f"DBpedia ({urllib.parse.urlsplit(url).netloc}): "
                               f"{status or 'no answer'} {text[:160]}".strip())
            time.sleep(min(30.0, max(retry_after, self.backoff * 2 ** attempt)))
        with self.lock:  # a 4xx (other than 429) is an answer too: "nothing"
            self.db.execute("INSERT OR REPLACE INTO answers VALUES (?, ?, ?, ?, ?)", (ck, kind, status, text, time.time()))
            self.db.commit()
        return text if 200 <= status < 300 else None

    # ------------------------------------------------------------------ what a name is
    def lookup(self, name: str, max_results: int = 5) -> List[Dict[str, Any]]:
        """Resources called this: [{uri, label, classes, type, comment, refs}], the local copy first."""
        k = key(name)
        if not k:
            return []
        with self.lock:
            rows = self.db.execute("SELECT label, uri, types FROM labels WHERE key = ? LIMIT 20", (k,)).fetchall()
        if rows:
            out = []
            for label, uri, types in rows:
                cls = classes_of((types or "").split(","))
                out.append({"uri": uri, "label": label, "classes": cls, "type": map_type(cls), "comment": "",
                            "refs": 0, "local": True})
            return out
        url = getattr(self.cfg, "dbpedia_lookup_url", "") or "https://lookup.dbpedia.org/api/search"
        text = self._ask("lookup", url, {"query": name, "format": "JSON", "maxResults": max_results})
        if not text:
            return []
        try:
            docs = json.loads(text).get("docs") or []
        except ValueError:
            return []
        out = []
        for d in docs:
            uri = _first(d.get("resource"))
            if not uri:
                continue
            cls = classes_of(list(d.get("type") or []) + list(d.get("typeName") or []))
            try:
                refs = int(float(_first(d.get("refCount")) or 0))
            except ValueError:
                refs = 0
            out.append({"uri": uri, "label": _strip_tags(_first(d.get("label"))) or uri.rsplit("/", 1)[-1].replace("_", " "),
                        "redirects": [_strip_tags(x) for x in d.get("redirectlabel") or []],
                        "classes": cls, "type": map_type(cls), "comment": _strip_tags(_first(d.get("comment")))[:600],
                        "refs": refs})
        return out

    def best(self, name: str, hint: Optional[str] = None) -> Optional[Dict[str, Any]]:
        """The resource this name most likely is: called exactly that (or redirected from it), of a type that fits
        the hint, the most referred to. None when nothing fits."""
        k = key(name)
        fits = []
        for c in self.lookup(name):
            names = [c["label"]] + list(c.get("redirects") or [])
            if not any(key(n) == k for n in names):
                continue
            if hint and hint not in ("Other", "Concept") and c["type"] and c["type"] != hint:
                continue
            fits.append(c)
        if not fits:
            return None
        return max(fits, key=lambda c: (c["type"] is not None, c["refs"]))

    def spot(self, text: str, confidence: Optional[float] = None) -> List[Dict[str, Any]]:
        """The names in a text, linked: [{surface, offset, uri, classes, type, score, support}]."""
        if not (text or "").strip():
            return []
        url = getattr(self.cfg, "dbpedia_spotlight_url", "") or "https://api.dbpedia-spotlight.org/en/annotate"
        conf = getattr(self.cfg, "dbpedia_confidence", 0.5) if confidence is None else confidence
        body = self._ask("spot", url, {"text": text, "confidence": conf}, method="POST")
        if not body:
            return []
        try:
            res = json.loads(body).get("Resources") or []
        except ValueError:
            return []
        out = []
        for r in res if isinstance(res, list) else [res]:
            cls = classes_of((r.get("@types") or "").split(","))
            try:
                out.append({"surface": r.get("@surfaceForm") or "", "offset": int(r.get("@offset") or 0),
                            "uri": r.get("@URI") or "", "classes": cls, "type": map_type(cls),
                            "score": float(r.get("@similarityScore") or 0), "support": int(r.get("@support") or 0)})
            except (TypeError, ValueError):
                continue
        return [r for r in out if r["uri"] and r["surface"]]

    def _sparql(self, query: str) -> List[Dict[str, Any]]:
        url = getattr(self.cfg, "dbpedia_sparql_url", "") or "https://dbpedia.org/sparql"
        body = self._ask("sparql", url, {"query": query, "format": "application/sparql-results+json"},
                         accept="application/sparql-results+json")
        if not body:
            return []
        try:
            return json.loads(body).get("results", {}).get("bindings") or []
        except ValueError:
            return []

    def details(self, uris: Sequence[str]) -> Dict[str, Dict[str, Any]]:
        """Each resource's Wikidata id and its labels in other scripts (one query per 20)."""
        good = [u for u in dict.fromkeys(uris) if re.fullmatch(r"https?://dbpedia\.org/resource/[^<>\"\s{}|\\^`]+", u or "")]
        out: Dict[str, Dict[str, Any]] = {}
        for i in range(0, len(good), 20):
            batch = good[i:i + 20]
            q = ("SELECT ?s ?same ?label WHERE { VALUES ?s { " + " ".join(f"<{u}>" for u in batch) + " } "
                 "{ ?s owl:sameAs ?same FILTER(STRSTARTS(STR(?same), \"http://www.wikidata.org/entity/\")) } "
                 "UNION { ?s rdfs:label ?label } }")
            rows = self._sparql(q)
            for u in batch:
                mine = [b for b in rows if (b.get("s") or {}).get("value") == u]
                wd = next(((b["same"]["value"].rsplit("/", 1)[-1]) for b in mine if b.get("same")), None)
                labels = sorted({b["label"]["value"] for b in mine if b.get("label") and NON_LATIN.search(b["label"]["value"])})
                out[u] = {"wikidata": wd, "labels": labels}
        return out

    def about(self, uri: str) -> Dict[str, Any]:
        """For a resource's card: its English abstract and picture."""
        if not re.fullmatch(r"https?://dbpedia\.org/resource/[^<>\"\s{}|\\^`]+", uri or ""):
            return {}
        rows = self._sparql("SELECT ?abstract ?thumb WHERE { OPTIONAL { <" + uri + "> dbo:abstract ?abstract "
                            "FILTER(LANG(?abstract) = 'en') } OPTIONAL { <" + uri + "> dbo:thumbnail ?thumb } } LIMIT 1")
        if not rows:
            return {}
        b = rows[0]
        return {"abstract": ((b.get("abstract") or {}).get("value") or "")[:1200],
                "thumbnail": (b.get("thumb") or {}).get("value") or ""}

    # ------------------------------------------------------------------ a local copy
    def import_labels(self, labels: str, types: Optional[str] = None, progress=None) -> int:
        """DBpedia's labels (N-Triples / Turtle lines: <uri> rdfs:label "name"@en .), optionally its instance types,
        or a TSV (uri, label, classes), .bz2/.gz too: lookups answer from them with nothing sent."""
        def opened(path: str):
            if path.endswith(".bz2"):
                return bz2.open(path, "rt", encoding="utf-8", errors="replace")
            if path.endswith(".gz"):
                return gzip.open(path, "rt", encoding="utf-8", errors="replace")
            return open(path, "rt", encoding="utf-8", errors="replace")
        kinds: Dict[str, List[str]] = {}
        if types:
            rx = re.compile(r'^<([^>]+)>\s+<http://www\.w3\.org/1999/02/22-rdf-syntax-ns#type>\s+<http://dbpedia\.org/ontology/([^>]+)>')
            with opened(types) as f:
                for line in f:
                    m = rx.match(line)
                    if m:
                        kinds.setdefault(m.group(1), []).append(m.group(2))
        lab = re.compile(r'^<([^>]+)>\s+<http://www\.w3\.org/2000/01/rdf-schema#label>\s+"((?:[^"\\]|\\.)*)"')
        n, batch = 0, []
        with opened(labels) as f:
            for line in f:
                m = lab.match(line)
                if m:
                    uri, label = m.group(1), json.loads('"' + m.group(2) + '"') if "\\" in m.group(2) else m.group(2)
                    cls = kinds.get(uri, [])
                elif "\t" in line and not line.startswith("<"):
                    parts = line.rstrip("\n").split("\t")
                    if len(parts) < 2:
                        continue
                    uri, label = parts[0], parts[1]
                    cls = classes_of((parts[2] if len(parts) > 2 else "").split(","))
                else:
                    continue
                k = key(label)
                if not k or "/resource/" not in uri:
                    continue
                batch.append((k, label, uri, ",".join(cls)))
                if len(batch) >= 5000:
                    n += self._put(batch)
                    batch = []
                    if progress:
                        progress(n)
        n += self._put(batch)
        return n

    def _put(self, rows: List[tuple]) -> int:
        if not rows:
            return 0
        with self.lock:
            self.db.executemany("INSERT OR REPLACE INTO labels VALUES (?, ?, ?, ?)", rows)
            self.db.commit()
        return len(rows)

    def counts(self) -> Dict[str, Any]:
        with self.lock:
            answers = self.db.execute("SELECT COUNT(*) FROM answers").fetchone()[0]
            labels = self.db.execute("SELECT COUNT(*) FROM labels").fetchone()[0]
        return {"cached_answers": answers, "local_labels": labels, **self.stats, "mode": self.mode, "path": self.path}
