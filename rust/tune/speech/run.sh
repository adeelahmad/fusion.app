#!/bin/sh
# Fusion's speech trainer in its VM: the pinned Python packages into /venv (kept between runs, so the second run
# needs no download), then train.py. /job is the run's folder, /base the owner's model as safetensors (read only).
set -eu
cd /job
if [ ! -x /venv/bin/python ]; then python3 -m venv /venv; fi
export PIP_CACHE_DIR=/cache/pip HF_HOME=/cache/hf PIP_DISABLE_PIP_VERSION_CHECK=1
echo '{"phase": "installing"}' >> /job/out/progress.jsonl
/venv/bin/pip install -q --index-url https://download.pytorch.org/whl/cpu torch==2.15.0
/venv/bin/pip install -q -r requirements.txt
exec /venv/bin/python train.py --job /job --base /base
