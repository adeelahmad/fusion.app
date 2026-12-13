"""pytts.settings as the Rust port is held to it: rust-anything records these functions and diffs the port.

Each function calls the original and changes only what a recording cannot carry: settings reports a bad
setting with SystemExit, which ends a recording, so it comes out as SettingsExit with the same text;
Settings objects go in and come out as dicts of their fields, and Paths as strings; what a function
writes (config.yml, secrets.yml) is read back and returned with its answer; `*_with_env` set
environment variables for one call. Run under rust/tools/settings_env.sh, like the recording.
"""

import dataclasses
import os
import sys
from pathlib import Path
from typing import Any, Dict, List, Optional

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from pytts import settings as S  # noqa: E402


class SettingsExit(Exception):
    """settings raised SystemExit with this text."""


def _run(fn, *args):
    try:
        return fn(*args)
    except SystemExit as e:
        raise SettingsExit(str(e)) from None


def _fields(s: Any) -> Dict[str, Any]:
    return dataclasses.asdict(s)


class _Env:
    """Environment variables set for one call, then put back as they were."""

    def __init__(self, env: Dict[str, Any]):
        self.env = {str(k): str(v) for k, v in env.items()}
        self.saved: Dict[str, Optional[str]] = {}

    def __enter__(self):
        for k, v in self.env.items():
            self.saved[k] = os.environ.get(k)
            os.environ[k] = v

    def __exit__(self, *exc):
        for k, v in self.saved.items():
            if v is None:
                os.environ.pop(k, None)
            else:
                os.environ[k] = v


def load(flags: Dict[str, Any], config: Optional[str] = None) -> List[Any]:
    s, notes = _run(S.load, flags, config)
    return [_fields(s), notes]


def load_with_env(env: Dict[str, Any], flags: Dict[str, Any], config: Optional[str] = None) -> List[Any]:
    with _Env(env):
        return load(flags, config)


def coerce(name: str, value: Any) -> Any:
    return S._coerce(name, value)


def finalize(fields: Dict[str, Any]) -> Dict[str, Any]:
    return _fields(_run(S.finalize, S.Settings(**fields)))


def as_dict(fields: Dict[str, Any]) -> Dict[str, Any]:
    return S.as_dict(S.Settings(**fields))


def resolve_path(p: str, root: str) -> str:
    return S.resolve_path(p, Path(root))


def built_whisper(checkout: str) -> Optional[str]:
    found = S.built_whisper(Path(checkout))
    return None if found is None else str(found)


def find_whisper(setting: str, root: str) -> str:
    return S.find_whisper(setting, Path(root))


def detect_device() -> str:
    return S.detect_device()


def read_secrets() -> Dict[str, Any]:
    return S.read_secrets()


def write_secret(name: str, value: str) -> List[Any]:
    """What secrets.yml holds after, and its permissions."""
    S.write_secret(name, value)
    return [S.SECRETS_FILE.read_text(encoding="utf-8"), oct(S.SECRETS_FILE.stat().st_mode & 0o777)]


def set_config_values(values: Dict[str, Any]) -> List[str]:
    """The file written and what config.yml holds after."""
    path = _run(S.set_config_values, values)
    return [str(path), path.read_text(encoding="utf-8")]


def default_of(name: str) -> Any:
    return S.default_of(name)


def describe(providers: Optional[List[str]] = None) -> List[Dict[str, Any]]:
    return S.describe(providers)


def raw_values(config: Optional[str] = None) -> List[Dict[str, Any]]:
    values, source = S.raw_values(config)
    return [values, source]


def raw_values_with_env(env: Dict[str, Any], config: Optional[str] = None) -> List[Dict[str, Any]]:
    with _Env(env):
        return raw_values(config)


def check(values: Dict[str, Any], config: Optional[str] = None) -> None:
    S.check(values, config)


def editable() -> List[str]:
    return S.editable()


def read_config(path: str) -> Dict[str, Any]:
    """A YAML settings file as settings reads it (top level, or under pytts: / batch:)."""
    return _run(S._yaml, Path(path))
