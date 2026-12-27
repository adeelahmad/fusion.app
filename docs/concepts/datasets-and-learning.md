# Datasets and learning

**Your corrections and chosen examples become versioned datasets, and those datasets train small models you own.**

**What.** A **dataset** is a set of examples that teach a model to do what you do: something someone asks, and a good
answer (or two faces and whether they are one person). **Learning** is training a small model or adapter on a
finished dataset version, scoring it on examples it never saw, and switching to it only when it is better.

**Where.** **Data** in the top bar: **Datasets**, **Topics**, **Make data**, **Better answer?**, **Learning** and
**Benchmarks**; **Teach › Same or not?** for face, voice and picture answers. Code: `rust/datasets` (datasets,
versions, masking, export) and `rust/tune` (training, evals, the learning loop; ADR-103).

**Why.** This is the knowledge transfer in "from humans to AI". What you know shows up as corrections: a fixed
transcript line, a face that isn't them, an answer you kept. Kept as data, those corrections can teach a model.

**How.** Examples come in, you keep or throw them out, you finish a version (it never changes after that), and a
version is exported or trained on. Training is scored on held-out examples, and the better model is switched in.

```mermaid
flowchart LR
  corr[Your corrections] --> draft[Draft version]
  made[Made or imported examples] --> draft
  draft -->|Keep or throw out| draft
  draft -->|Finish| frozen[Finished version]
  frozen --> exp[Export JSON Lines]
  frozen --> train[Train an adapter]
  train --> score[Score on held-out]
  score -->|better| use[Switch it in]
  score -->|worse| keep[Keep what is in use]
```

*A finished version is fixed by its digest, so you always know exactly what a model learnt from.*

## Datasets

| Idea | What it means | Status |
|---|---|---|
| Example (row) | Someone asks, Fusion should answer; or a pair and a judgement | ✅ |
| Draft | The newest version, still being made: keep, throw out, fix | ✅ |
| Finished version | Frozen: never changes; its digest names exactly its kept examples. To change it, start a new version | ✅ |
| Splits | Train, validation and test, split by group with a fixed seed, so the same conversation never lands in two | ✅ |
| Masking | Names, email addresses, phone and card numbers and other personal details replaced with pseudonyms; the same name gets the same pseudonym everywhere | ✅ |
| Export | JSON Lines of a finished version (Parquet is 💡 planned) | ✅ |
| OpenRefine and Label Studio | Open a version in either, started for you in a sandbox; changes come back as a new draft, masked again | ⚙️ |

Masking lives in `rust/datasets/src/mask.rs`. Masks keep no copy of the original text.

### Where examples come from

| From | Page | Status |
|---|---|---|
| Your own recordings (work and tech Q&A in your voice) | **Teach › Datasets**, the built-in dataset workflows | ✅ |
| A model writes examples, you keep the good ones | **Datasets › Make more** | ✅ |
| Written by you, or a JSON Lines file | **Datasets › Make more** | ✅ |
| Topics in your library, grounded in passages you checked | **Teach › Topics** | ✅ |
| Documents (questions, conversations, eval questions) | **Teach › Make examples** | ⚙️ |
| Picking the better of two model answers | **Teach › Better answer?** | ⚙️ |
| Transcript lines you ticked and checked | Search, then **Fine-tune › Speech** | ⚙️ |
| Same or not? answers about faces, voices and pictures | **Teach › Same or not?** | ⚙️ |

## Training models you own

| What learns | Trained where | Status |
|---|---|---|
| Embeddings (search by meaning) | Inside Fusion, on the CPU; before and after scores, one-click switch and back | ✅ |
| Face, voice and picture matching | Inside Fusion, on the CPU, in seconds (the Learning page) | ⚙️ |
| Whisper (your accent, your words) | A LoRA in a sandbox VM on the CPU (slow), or a GPU machine or rented GPU | ⚙️ Experimental |
| A chat model | An OpenAI-compatible fine-tuning service, through a plugin built with `make plugins` | ⚙️ Experimental |

**Evals** check a fine-tune: carve an eval set from a finished version's held-out rows (never one whose question is in
training), ask the base and the tuned model every question, and compare. See
[Fine-tuning and evals](../user/fine-tuning-and-evals.md).

## The learning loop

The **Learning** page runs one loop each for **Faces**, **Voices** and **Pictures**. Every turn does five things:

1. **Corrections**: your answers on Same or not?.
2. **A dataset version**: the answers frozen as a new version of `same-faces`, `same-voices` or `same-pictures`.
3. **Training**: a small adapter, on this computer, on the CPU. Nothing leaves the computer.
4. **Scoring**: the new adapter, the model in use and the base model, on answers none was trained on.
5. **Switching**: only if the new one is better by at least your margin; by default Fusion asks first. **Roll back**
   puts back the one before.

A loop can run by itself (off by default) once enough new corrections are in, within a daily budget of trainings. In
the demo, **Try it on invented faces** shows a full turn. Status: ⚙️ built and tested automatically, not yet used for
real.

!!! info "What is not joined up yet"
    💡 The whole loop running by itself for every model (capture, understand, connect, your corrections, a dataset
    version, a trained adapter, held-out scoring, switching, repeat) is the next milestone. Every stage exists today;
    speech (Whisper) and meaning (embeddings) still learn from their own pages.

!!! video "Video coming: Make a dataset and fine-tune (2 min)"
    Shows: keeping and throwing out examples, masked names, Finish, Export JSON Lines, then a turn on the Learning
    page with the held-out scores and Use it.

## See also

- [Datasets](../user/datasets.md), [Topics](../user/topics.md), [Make data](../user/make-data.md).
- [Learning](../user/learning.md) and [Same or not?](../user/same-or-not.md).
- [Fine-tuning and evals](../user/fine-tuning-and-evals.md) and [training on a rented GPU](../user/remote-training.md).
- [People are the hub](people.md): where face and voice answers come from.
