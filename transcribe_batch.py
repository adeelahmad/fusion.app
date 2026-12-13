#!/usr/bin/env python3
"""Compatibility entry point: the old `transcribe_batch.py [flags] [paths]` now runs pytts with the
same flags (plus pytts's own: --only-urdu, --existing, --enhance, --diarize, --json, ...)."""
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from pytts.cli import main  # noqa: E402

sys.exit(main(["run", *sys.argv[1:]]))
