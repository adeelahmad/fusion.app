"""Stand-in registry: no MODELS table, so pytts falls back to resolve() (no download in tests)."""
REPO_ID = "inworld/voice-isolator"
MODE_MODELS = {"offline": "voice-isolator-v1"}


def resolve(name_or_path, mode="offline"):
    return "stub-weights"
