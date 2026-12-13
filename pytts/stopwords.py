"""Stop words: the little words left out of word clouds, of the words a search must find, and of the names the
knowledge graph picks out - English and Roman Urdu built in, yours added (stopwords_add, and the older
wordcloud_stopwords), built-in ones you want counted after all taken back (stopwords_keep), and where they apply
(stopwords_use: search, clouds, graph). Settings > Stop words edits them; a word in a cloud can be left out there."""

import re
from typing import Any, Dict, FrozenSet, Iterable, List

from .words import STOP_EN, STOP_UR, STOPWORDS, norm

USES = ("search", "clouds", "graph")
_state: Dict[str, Any] = {"add": frozenset(), "keep": frozenset(), "use": frozenset(USES)}


def _split(text: Any) -> List[str]:
    if isinstance(text, (list, tuple, set, frozenset)):
        items: Iterable[str] = [str(x) for x in text]
    else:
        items = re.split(r"[\s,;]+", str(text or ""))
    seen, out = set(), []
    for w in items:
        w = norm(w.strip().strip("'\""))
        if w and w not in seen:
            seen.add(w)
            out.append(w)
    return out


def configure(cfg: Any) -> None:
    """Take the lists from the settings (at start and whenever the settings change)."""
    _state["add"] = frozenset(_split(getattr(cfg, "stopwords_add", "")) + _split(getattr(cfg, "wordcloud_stopwords", "")))
    _state["keep"] = frozenset(_split(getattr(cfg, "stopwords_keep", "")))
    use = _split(getattr(cfg, "stopwords_use", ",".join(USES)))
    _state["use"] = frozenset(u for u in use if u in USES)


def words(use: str = "clouds") -> FrozenSet[str]:
    """The stop words for one use (empty when they're switched off for it)."""
    if use not in _state["use"]:
        return frozenset()
    return (STOPWORDS | _state["add"]) - _state["keep"]


def is_stop(word: str, use: str = "clouds") -> bool:
    w = norm(word)
    stop = words(use)
    return w in stop or w.split("'")[0] in stop


def view(cfg: Any) -> Dict[str, Any]:
    configure(cfg)
    return {"english": sorted(STOP_EN), "roman_urdu": sorted(STOP_UR), "add": sorted(_state["add"]),
            "keep": sorted(_state["keep"]), "use": [u for u in USES if u in _state["use"]], "uses": list(USES)}


def changes(cfg: Any, add: Any = None, keep: Any = None, use: Any = None, leave_out: Any = None,
            count: Any = None) -> Dict[str, str]:
    """The settings to save for an edit: whole lists (add, keep, use) or single words (leave_out: one more stop
    word; count: a stop word to count after all)."""
    cur_add = _split(getattr(cfg, "stopwords_add", "")) + _split(getattr(cfg, "wordcloud_stopwords", ""))
    cur_keep = _split(getattr(cfg, "stopwords_keep", ""))
    new_add = _split(add) if add is not None else cur_add
    new_keep = _split(keep) if keep is not None else cur_keep
    for w in _split(leave_out or ""):
        if w in new_keep:
            new_keep.remove(w)
        if w not in STOPWORDS and w not in new_add:
            new_add.append(w)
    for w in _split(count or ""):
        if w in new_add:
            new_add.remove(w)
        if w in STOPWORDS and w not in new_keep:
            new_keep.append(w)
    out = {"stopwords_add": ", ".join(new_add), "stopwords_keep": ", ".join(new_keep), "wordcloud_stopwords": ""}
    if use is not None:
        out["stopwords_use"] = ", ".join(u for u in _split(use) if u in USES)
    return out


def drop_from_query(words_: List[str]) -> List[str]:
    """A search's plain words without its stop words, when that leaves something to look for."""
    stop = words("search")
    if not stop or len(words_) < 2:
        return words_
    kept = [w for w in words_ if norm(w) not in stop]
    return kept or words_
