# App replay

Build: `python3 -I /home/claude/pytts/rust/tools/replay_build.py /home/claude/pytts/rust/app/target/release/pytts`

Passed: 812/813

Fallback rate: 0.0% (0/813 cases answered by the original)

## Distinct differences

| Cases | Id | Where | Kind |
| ---: | --- | --- | --- |
| 1 | `96e05542` | `body $.lavasr.path` | value |

## Failing cases

### 0040-repair-tools

Arguments: `GET /api/repair/tools`

at body $.lavasr.path, char 0: expected "⟨⟩", got "⟨b⟩uilt in"

body:

```diff
- {"cathar": {"path": "", "install": "cargo install cathar-cli (Rust: https://rustup.rs)", "about": "restore, enhance and level, in pure Rust (denoise, de-hum, de-clip, de-click, de-reverb, voice isolation, bandwidth extension, loudness)"}, "audiomaister": {"path": "", "install": "pip install git+https://github.com/peterwilli/audio-maister.git (AGPL-3.0)", "about": "VoiceFixer-based restoration of noisy, distorted, low-volume speech"}, "cleantake": {"path": "", "install": "the CleanTake app or CLI (github.com/pavangupta352/cleantake)", "about": "repairs a bad interval from another microphone that recorded the same moment"}, "lavasr": {"path": "", "install": "pip install git+https://github.com/ysharma3501/LavaSR.git", "about": "restores speech bandwidth (pytts' restoration model)"}, "isolate": {"path": "built in", "install": "", "about": "separates the voice from music and noise (pytts' isolation model)"}, "ffmpeg": {"path": "/usr/local/bin/ffmpeg", "install": "ffmpeg", "about": "filters every step falls back to"}, "custom": []}
+ {"cathar": {"path": "", "install": "cargo install cathar-cli (Rust: https://rustup.rs)", "about": "restore, enhance and level, in pure Rust (denoise, de-hum, de-clip, de-click, de-reverb, voice isolation, bandwidth extension, loudness)"}, "audiomaister": {"path": "", "install": "pip install git+https://github.com/peterwilli/audio-maister.git (AGPL-3.0)", "about": "VoiceFixer-based restoration of noisy, distorted, low-volume speech"}, "cleantake": {"path": "", "install": "the CleanTake app or CLI (github.com/pavangupta352/cleantake)", "about": "repairs a bad interval from another microphone that recorded the same moment"}, "lavasr": {"path": "built in", "install": "", "about": "restores speech bandwidth (pytts' restoration model)"}, "isolate": {"path": "built in", "install": "", "about": "separates the voice from music and noise (pytts' isolation model)"}, "ffmpeg": {"path": "/usr/local/bin/ffmpeg", "install": "ffmpeg", "about": "filters every step falls back to"}, "custom": []}
```
