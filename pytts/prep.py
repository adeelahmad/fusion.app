"""What's done to a recording's sound before it's transcribed, as a set of options a watched folder keeps as its
default and Reprocess › Transcribe again takes for one run: the repairs (enhance, denoiser), the light noise filter,
how far quiet voices are lifted, how eagerly pauses are cut and how sure the speech finder must be. Presets fill
them in for the usual cases (quiet voices, whispers, a noisy room, as recorded). They reach a run as its flags."""

from typing import Any, Dict, List

# in the order a run's command line gets them
KEYS = ("prepare", "denoise", "enhance", "denoiser", "level", "silence", "vad", "vad_threshold")
CHOICES = {"denoise": ("light", "off"), "denoiser": ("gtcrn", "isolate"),
           "level": ("auto", "normal", "strong", "whisper", "off"), "silence": ("auto", "normal", "gentle", "off")}
PRESETS: Dict[str, Dict[str, Any]] = {
    "standard": {"prepare": True, "denoise": "light", "enhance": "off", "level": "auto", "silence": "auto", "vad": True,
                 "vad_threshold": 0.5},
    "quiet": {"enhance": "gtcrn", "level": "strong", "silence": "gentle", "vad_threshold": 0.4},
    "whispers": {"enhance": "gtcrn", "level": "whisper", "silence": "gentle", "vad_threshold": 0.3},
    "noisy": {"enhance": "auto", "level": "normal"},
    "as_recorded": {"prepare": False, "enhance": "off"},
}


def clean(prep: Any) -> Dict[str, Any]:
    """The options checked (ValueError says what's wrong): a preset's name and the values you set over it (the
    preset's own values are filled in by values(), so a folder keeps following its preset)."""
    if prep in (None, ""):
        return {}
    if not isinstance(prep, dict):
        raise ValueError("before transcribing: a set of options")
    out: Dict[str, Any] = {}
    preset = str(prep.get("preset") or "").strip().lower()
    if preset:
        if preset not in PRESETS and preset != "custom":
            raise ValueError(f"before transcribing: no preset called {preset} ({', '.join(PRESETS)}, custom)")
        out["preset"] = preset
    for k in KEYS:
        if k not in prep or prep[k] in (None, ""):
            continue
        v = prep[k]
        if k in ("prepare", "vad"):
            out[k] = bool(v)
        elif k == "vad_threshold":
            try:
                v = float(v)
            except (TypeError, ValueError):
                raise ValueError("speech detection: a number between 0.05 and 0.95") from None
            if not 0.05 <= v <= 0.95:
                raise ValueError("speech detection: a number between 0.05 and 0.95")
            out[k] = round(v, 3)
        elif k == "enhance":
            from . import audio as A
            spec = str(v).strip()
            if spec.lower() not in ("off", "auto"):
                A.parse_steps(spec)  # raises with what's wrong
            out[k] = spec
        else:
            v = str(v).strip().lower()
            if v not in CHOICES[k]:
                raise ValueError(f"{k}: one of {', '.join(CHOICES[k])}")
            out[k] = v
    return out


def values(prep: Any) -> Dict[str, Any]:
    """What a set of options comes to: its preset's values, with yours over them (checked)."""
    p = clean(prep)
    return {**PRESETS.get(p.get("preset", ""), {}), **{k: v for k, v in p.items() if k != "preset"}}


def flags(prep: Any) -> List[str]:
    """The run's flags for these options (none for an empty set: the settings' own then)."""
    try:
        p = values(prep)
    except ValueError:
        return []
    out: List[str] = []
    for k in KEYS:
        if k not in p:
            continue
        flag = "--" + k.replace("_", "-")
        v = p[k]
        if isinstance(v, bool):
            out.append(flag if v else "--no-" + k.replace("_", "-"))
        else:
            out += [flag, format(v, "g") if isinstance(v, float) else str(v)]
    return out
