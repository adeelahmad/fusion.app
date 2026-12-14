"""Fusion's speech-model trainer: a LoRA adapter on whisper, learnt from the lines the owner corrected.

Fusion runs this in a microsandbox VM (pinned image, pinned packages, network only to PyPI, PyTorch's wheels and
Hugging Face for the tokenizer), or the owner runs it on any computer with a GPU from the bundle Fusion writes:

    python train.py --job <folder>            # the folder Fusion wrote: job.json, data/, base/ (or --base)

It reads the model Fusion handed over (base/model.safetensors: the owner's own whisper.cpp model, as it is), the
clips and corrected words (data/<split>/metadata.jsonl), trains LoRA on the decoder (the encoder frozen and run
once per clip, so a CPU can do it) or on both, keeps the adapter with the lowest validation loss, and writes
out/adapter (PEFT's adapter_model.safetensors and adapter_config.json), out/progress.jsonl and out/result.json.
Fusion merges the adapter back into the whisper.cpp model and measures the word error rate before and after.

With FUSION_CHECKPOINT_DIR set (a folder that outlives the machine, such as a RunPod network volume under a spot
pod), the training state is kept there after every epoch, and a run started again on another machine resumes from
the last finished epoch instead of starting over.
"""

import argparse
import json
import math
import os
import random
import shutil
import sys
import time
import wave
from pathlib import Path

import numpy as np
import torch
from safetensors.torch import load_file
from transformers import WhisperConfig, WhisperForConditionalGeneration, WhisperProcessor
from transformers.modeling_outputs import BaseModelOutput
from peft import LoraConfig, get_peft_model, get_peft_model_state_dict, set_peft_model_state_dict

FORMAT = "fusion-speech-job/1"


def log(out, **row):
    row["at"] = round(time.time(), 3)
    with open(out / "progress.jsonl", "a", encoding="utf-8") as f:
        f.write(json.dumps(row) + "\n")
    print(json.dumps(row), flush=True)


def read_wav(path):
    with wave.open(str(path), "rb") as w:
        if w.getsampwidth() != 2 or w.getnchannels() != 1 or w.getframerate() != 16000:
            raise ValueError(f"{path}: not 16 kHz mono 16-bit")
        return np.frombuffer(w.readframes(w.getnframes()), dtype="<i2").astype(np.float32) / 32768.0


def read_split(data, split):
    p = data / split / "metadata.jsonl"
    if not p.exists():
        return []
    rows = []
    for line in p.read_text(encoding="utf-8").splitlines():
        if line.strip():
            r = json.loads(line)
            rows.append((data / split / r["file_name"], r["text"]))
    return rows


def pick_device(want):
    if want and want != "auto":
        return torch.device(want)
    if torch.cuda.is_available():
        return torch.device("cuda")
    if getattr(torch.backends, "mps", None) and torch.backends.mps.is_available():
        return torch.device("mps")
    return torch.device("cpu")


def load_model(base, about):
    repo = about["processor_repo"]
    config = WhisperConfig.from_pretrained(repo)
    for k, v in about["config"].items():
        setattr(config, k, v)
    model = WhisperForConditionalGeneration(config)
    state = load_file(str(base / "model.safetensors"))
    state = {k: v.float() for k, v in state.items()}
    # the output layer is the token embedding (tied), which whisper.cpp's file doesn't repeat
    state["proj_out.weight"] = state["model.decoder.embed_tokens.weight"]
    missing, unexpected = model.load_state_dict(state, strict=False)
    if unexpected or [m for m in missing if m != "proj_out.weight"]:
        raise SystemExit(f"the model Fusion handed over doesn't fit {repo}: missing {missing}, unexpected {unexpected}")
    model.tie_weights()
    return model, WhisperProcessor.from_pretrained(repo)


def prefix_ids(tok, language):
    ids = [tok.convert_tokens_to_ids("<|startoftranscript|>")]
    if language and language != "auto":
        lid = tok.convert_tokens_to_ids(f"<|{language}|>")
        if lid is None or lid == tok.unk_token_id:
            raise SystemExit(f"whisper has no language {language!r}")
        ids.append(lid)
    ids += [tok.convert_tokens_to_ids("<|transcribe|>"), tok.convert_tokens_to_ids("<|notimestamps|>")]
    return ids


def targets(which, n_enc, n_dec):
    parts = r"(self_attn\.(q_proj|k_proj|v_proj|out_proj)|encoder_attn\.(q_proj|k_proj|v_proj|out_proj)|fc1|fc2)"
    sides = "decoder" if which == "decoder" else "(encoder|decoder)"
    return rf".*model\.{sides}\.layers\.\d+\.{parts}"


def load_checkpoint(ck):
    """The training state kept after the last finished epoch, or None (none kept, or unreadable)."""
    if ck is None or not (ck / "resume.pt").is_file():
        return None
    try:
        return torch.load(str(ck / "resume.pt"), map_location="cpu", weights_only=False)
    except Exception as e:  # a half-written or foreign file: start over rather than fail
        print(f"the checkpoint in {ck} can't be read ({e}); starting over", file=sys.stderr)
        return None


def save_checkpoint(ck, state):
    """Written whole, then moved into place: a machine taken back mid-write leaves the last one."""
    ck.mkdir(parents=True, exist_ok=True)
    torch.save(state, str(ck / "resume.pt.part"))
    os.replace(str(ck / "resume.pt.part"), str(ck / "resume.pt"))


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--job", required=True)
    ap.add_argument("--base", help="the folder with model.safetensors and fusion-base.json (default: job.json's)")
    ap.add_argument("--device", default=None, help="auto | cpu | cuda | mps")
    a = ap.parse_args()
    job_dir = Path(a.job).resolve()
    job = json.loads((job_dir / "job.json").read_text(encoding="utf-8"))
    if job.get("format") != FORMAT:
        raise SystemExit(f"{job_dir}/job.json isn't a Fusion speech job ({FORMAT})")
    base = Path(a.base or job["base"])
    if not base.is_absolute():
        base = job_dir / base
    data = job_dir / job.get("data", "data")
    out = job_dir / job.get("out", "out")
    out.mkdir(parents=True, exist_ok=True)
    (out / "progress.jsonl").write_text("", encoding="utf-8")
    seed = int(job.get("seed", 1))
    random.seed(seed)
    np.random.seed(seed)
    torch.manual_seed(seed)
    threads = int(job.get("threads") or 0) or os.cpu_count() or 1
    torch.set_num_threads(threads)
    device = pick_device(a.device or job.get("device"))
    started = time.time()

    about = json.loads((base / "fusion-base.json").read_text(encoding="utf-8"))
    log(out, phase="loading", base=about.get("processor_repo"), device=str(device))
    model, processor = load_model(base, about)
    tok = processor.tokenizer
    fe = processor.feature_extractor
    eot = tok.convert_tokens_to_ids("<|endoftext|>")
    prefix = prefix_ids(tok, job.get("language", "auto"))
    # the decoder starts from <|startoftranscript|> (the model's decoder_start_token_id): labels are the rest
    model.config.decoder_start_token_id = prefix[0]

    lora = job.get("lora", {})
    which = lora.get("targets", "decoder")
    cfg = LoraConfig(
        r=int(lora.get("r", 16)),
        lora_alpha=int(lora.get("alpha", 32)),
        lora_dropout=float(lora.get("dropout", 0.05)),
        target_modules=targets(which, about["config"]["encoder_layers"], about["config"]["decoder_layers"]),
        bias="none",
    )
    model = get_peft_model(model, cfg)
    model.to(device)
    trainable = sum(p.numel() for p in model.parameters() if p.requires_grad)
    log(out, phase="adapter", targets=which, rank=cfg.r, trainable=trainable)

    def examples(split):
        rows = []
        for clip, text in read_split(data, split):
            audio = read_wav(clip)
            feats = fe(audio, sampling_rate=16000, return_tensors="np").input_features[0]
            words = tok.encode(" " + text.strip(), add_special_tokens=False)
            ids = (prefix[1:] + words + [eot])[: about["config"]["max_target_positions"] - 1]
            rows.append((feats.astype(np.float16), ids))
        return rows

    train = examples("train")
    val = examples("validation")
    if not train:
        raise SystemExit("no clips to train on (data/train/metadata.jsonl is empty)")
    log(out, phase="data", train=len(train), validation=len(val))

    frozen = which == "decoder"
    enc = model.get_base_model().model.encoder

    def encode(feats):
        x = torch.from_numpy(np.stack(feats)).to(device=device, dtype=torch.float32)
        with torch.no_grad():
            return enc(x).last_hidden_state

    # the encoder frozen: its output for each clip computed once, kept as f16 on disk
    cache = {}
    if frozen:
        for name, rows in (("train", train), ("validation", val)):
            if not rows:
                continue
            path = out / f"encoded-{name}.f16"
            shape = (len(rows), about["config"]["max_source_positions"], about["config"]["d_model"])
            mm = np.lib.format.open_memmap(str(path), mode="w+", dtype=np.float16, shape=shape)
            for i in range(0, len(rows), 8):
                mm[i : i + 8] = encode([r[0] for r in rows[i : i + 8]]).to("cpu", torch.float16).numpy()
                log(out, phase="encoding", split=name, done=min(i + 8, len(rows)), of=len(rows))
            mm.flush()
            cache[name] = mm

    def batch_loss(rows, split, idx):
        n = max(len(rows[i][1]) for i in idx)
        labels = torch.full((len(idx), n), -100, dtype=torch.long)
        for j, i in enumerate(idx):
            ids = rows[i][1]
            labels[j, : len(ids)] = torch.tensor(ids)
        labels = labels.to(device)
        if frozen:
            h = torch.from_numpy(np.asarray(cache[split][idx])).to(device=device, dtype=torch.float32)
            o = model(encoder_outputs=BaseModelOutput(last_hidden_state=h), labels=labels)
        else:
            x = torch.from_numpy(np.stack([rows[i][0] for i in idx])).to(device=device, dtype=torch.float32)
            o = model(input_features=x, labels=labels)
        return o.loss

    def validate():
        if not val:
            return None
        model.eval()
        total, count = 0.0, 0
        with torch.no_grad():
            for i in range(0, len(val), 8):
                idx = list(range(i, min(i + 8, len(val))))
                total += batch_loss(val, "validation", idx).item() * len(idx)
                count += len(idx)
        model.train()
        return total / max(count, 1)

    bs = max(1, int(job.get("batch", 8)))
    epochs = max(1, int(job.get("epochs", 3)))
    per_epoch = math.ceil(len(train) / bs)
    steps = per_epoch * epochs
    if int(job.get("max_steps", 0) or 0) > 0:
        steps = min(steps, int(job["max_steps"]))
    params = [p for p in model.parameters() if p.requires_grad]
    opt = torch.optim.AdamW(params, lr=float(job.get("lr", 1e-3)), weight_decay=0.01)
    warm = max(1, steps // 10)
    sched = torch.optim.lr_scheduler.LambdaLR(
        opt, lambda s: min(1.0, (s + 1) / warm) * max(0.0, (steps - s) / max(1, steps - warm))
    )

    ck = Path(os.environ["FUSION_CHECKPOINT_DIR"]) if os.environ.get("FUSION_CHECKPOINT_DIR") else None
    state = load_checkpoint(ck)
    if state is not None:
        # a run taken back (a spot machine) and started again: on from the last finished epoch
        set_peft_model_state_dict(model, state["adapter"])
        opt.load_state_dict(state["opt"])
        sched.load_state_dict(state["sched"])
        random.setstate(state["random"])
        np.random.set_state(state["numpy"])
        torch.set_rng_state(state["torch"])
        before, best, step, losses, first = state["before"], tuple(state["best"]), state["step"], state["losses"], state["epoch"] + 1
        if (ck / "best-adapter").is_dir():
            shutil.copytree(ck / "best-adapter", out / "adapter", dirs_exist_ok=True)
        log(out, phase="resumed", epoch=state["epoch"], step=step)
    else:
        before = validate()
        log(out, phase="validation", epoch=0, val_loss=before)
        best = (before if before is not None else float("inf"), 0)
        model.save_pretrained(str(out / "adapter"))
        step = 0
        losses = []
        first = 1
    model.train()
    for epoch in range(first, epochs + 1):
        order = list(range(len(train)))
        random.shuffle(order)
        for i in range(0, len(order), bs):
            if step >= steps:
                break
            loss = batch_loss(train, "train", sorted(order[i : i + bs]))
            loss.backward()
            torch.nn.utils.clip_grad_norm_(params, 1.0)
            opt.step()
            sched.step()
            opt.zero_grad()
            step += 1
            losses.append(loss.item())
            log(out, phase="training", step=step, of=steps, epoch=epoch, loss=round(loss.item(), 5))
        v = validate()
        log(out, phase="validation", epoch=epoch, val_loss=v)
        # the adapter with the lowest validation loss is kept (the last, with no validation clips)
        if v is None or v < best[0]:
            best = (v if v is not None else float("inf"), epoch)
            model.save_pretrained(str(out / "adapter"))
            if ck is not None:
                model.save_pretrained(str(ck / "best-adapter"))
        if ck is not None:
            save_checkpoint(ck, {
                "epoch": epoch, "step": step, "losses": losses, "before": before, "best": list(best),
                "adapter": get_peft_model_state_dict(model), "opt": opt.state_dict(), "sched": sched.state_dict(),
                "random": random.getstate(), "numpy": np.random.get_state(), "torch": torch.get_rng_state(),
            })
        if step >= steps:
            break
    cache.clear()
    for p in out.glob("encoded-*.f16"):
        p.unlink(missing_ok=True)
    import peft
    import transformers

    result = {
        "format": "fusion-speech-result/1",
        "best_epoch": best[1],
        "val_loss_before": before,
        "val_loss": None if best[0] == float("inf") else best[0],
        "train_loss_last": float(np.mean(losses[-max(1, per_epoch):])) if losses else None,
        "steps": step,
        "train": len(train),
        "validation": len(val),
        "targets": which,
        "rank": cfg.r,
        "device": str(device),
        "seconds": round(time.time() - started, 1),
        "versions": {"torch": torch.__version__, "transformers": transformers.__version__, "peft": peft.__version__},
    }
    (out / "result.json").write_text(json.dumps(result, indent=2), encoding="utf-8")
    log(out, phase="done", **{k: result[k] for k in ("best_epoch", "val_loss", "steps", "seconds")})


if __name__ == "__main__":
    sys.exit(main())
