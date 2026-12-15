# The models Fusion uses

Fusion runs its own models on your computer. Nothing here sends your data anywhere: a model is a file that is
fetched once, checked, and then run locally. AI chat models (for summaries, Ask, workflows and making data) start
the same way, with Fusion's own small model; once you set one up in **Settings › AI** they can be local (Ollama, LM
Studio) or a remote provider you pick.

- **Pinned.** Every downloaded model is fetched from a fixed revision and checked against its size and SHA-256
  before it is used. A file that doesn't match is refused.
- **Fetched when needed.** Nothing large downloads at install. A model comes down the first time a step needs it
  (the "When it is fetched" column), into Fusion's cache folder.
- **Listed by Fusion itself.** `fusion doctor` prints every model with its licence, and `fusion setup models`
  fetches the voice and noise models ahead of time.
- **Licences.** Most are MIT, Apache-2.0, BSD or CC-BY. Two are for non-commercial use only: CodeFormer (only used
  when you pick it in *Restore faces*; GFPGAN is the default) and the speech-or-music model (`inavamos`). Check them
  before using Fusion's output commercially.
- **No traits.** No model here guesses emotion, age, gender or anything else about a person from their face or
  voice. Gaze says where a face is looking, never who it is.

## Built-in models

<!-- models:start (rust/tools/models_doc.py writes this part) -->

33 models in the registry. Downloaded ones add up to about 2.1 GB if every step is used; most people only ever fetch a few of them.

### 🎙️ Speech, voices and sound

| Model | What Fusion uses it for | Size | When it is fetched | Licence |
|---|---|---|---|---|
| `silero-vad` | finding speech (voice activity) | in the binary | Built in, never downloaded | [MIT](https://github.com/snakers4/silero-vad/blob/master/LICENSE) |
| [`clap-audio`](https://huggingface.co/Xenova/clap-htsat-unfused/resolve/c28f2883575e590e04d3146ff0713c2448d691ba/onnx/audio_model_quantized.onnx) | what a sound is (dog barking, applause, rain, music...), for sound search and sound tags (CLAP's audio half, sound.embed) | 34 MB | First sound search or sound tags (`sound.embed`) | [Apache-2.0 (LAION's CLAP HTSAT unfused, Xenova's ONNX export, quantized)](https://huggingface.co/laion/clap-htsat-unfused) |
| [`clap-text`](https://huggingface.co/Xenova/clap-htsat-unfused/resolve/c28f2883575e590e04d3146ff0713c2448d691ba/onnx/text_model_quantized.onnx) | search words and sound tags as CLAP reads them (CLAP's text half) | 127 MB | First sound search | [Apache-2.0 (LAION's CLAP HTSAT unfused, Xenova's ONNX export, quantized)](https://huggingface.co/laion/clap-htsat-unfused) |
| [`clap-tokenizer`](https://huggingface.co/Xenova/clap-htsat-unfused/resolve/c28f2883575e590e04d3146ff0713c2448d691ba/tokenizer.json) | CLAP's word list | 2.1 MB | With CLAP | [Apache-2.0 (LAION's CLAP HTSAT unfused, Xenova's ONNX export, quantized)](https://huggingface.co/laion/clap-htsat-unfused) |
| [`campplus-voxceleb`](https://huggingface.co/csukuangfj/speaker-embedding-models/resolve/a8055d6daef723a6a4ecf4de233708575bf4994f/wespeaker_en_voxceleb_CAM%2B%2B.onnx) | voiceprints (who is speaking) | 29 MB | `fusion setup models`, or the first transcription that names voices | [CC-BY-4.0 (WeSpeaker's model trained on VoxCeleb)](https://github.com/wenet-e2e/wespeaker/blob/master/docs/pretrained.md) |
| [`gtcrn`](https://github.com/k2-fsa/sherpa-onnx/releases/download/speech-enhancement-models/gtcrn_simple.onnx) | light noise removal | 536 KB | `fusion setup models`, or the first noise removal | [MIT](https://github.com/Xiaobin-Rong/gtcrn/blob/main/LICENSE) |
| [`sensevoice`](https://huggingface.co/csukuangfj/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17/resolve/2365baeacb507f821a0c8120fcee3d484dba7a07/model.int8.onnx) | line tags (language, events) and a second transcription | 239 MB | First transcription with line tags | [FunASR Model Licence 1.1 (use allowed, with attribution)](https://github.com/modelscope/FunASR/blob/main/MODEL_LICENSE) |
| [`sensevoice-tokens`](https://huggingface.co/csukuangfj/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17/resolve/2365baeacb507f821a0c8120fcee3d484dba7a07/tokens.txt) | SenseVoice's word list | 316 KB | With SenseVoice | [FunASR Model Licence 1.1 (use allowed, with attribution)](https://github.com/modelscope/FunASR/blob/main/MODEL_LICENSE) |
| `inavamos` | telling speech from music (classify) | pinned in its code | First speech-or-music check (`classify`) | [Pantagruel research licence: non-commercial research use only](https://huggingface.co/ina-foss/ssl-vad-music2vec/blob/main/LICENSE.md) |

### 🙂 Faces

| Model | What Fusion uses it for | Size | When it is fetched | Licence |
|---|---|---|---|---|
| `yunet` | finding faces in pictures | in the binary | Built in, never downloaded | [MIT](https://github.com/opencv/opencv_zoo/blob/main/models/face_detection_yunet/LICENSE) |
| [`sface`](https://huggingface.co/opencv/face_recognition_sface/resolve/3d7082438a6e4551e840c9b2bb60b71e8da4b524/face_recognition_sface_2021dec.onnx) | recognising faces (only once face recognition is turned on) | 39 MB | Only once face recognition is turned on | [Apache-2.0](https://github.com/opencv/opencv_zoo/blob/main/models/face_recognition_sface/LICENSE) |
| [`gfpgan-1.4`](https://huggingface.co/facefusion/models-3.0.0/resolve/728b9659bd9691bf32cbf7f61af478d94b7ba81e/gfpgan_1.4.onnx) | restoring blurred or damaged faces in pictures (image.restore_faces, the default) | 340 MB | First `image.restore_faces` | [Apache-2.0 (GFPGAN v1.4 by Tencent ARC, FaceFusion's ONNX export; trained on FFHQ)](https://github.com/TencentARC/GFPGAN/blob/master/LICENSE) |
| [`codeformer`](https://huggingface.co/facefusion/models-3.0.0/resolve/728b9659bd9691bf32cbf7f61af478d94b7ba81e/codeformer.onnx) | restoring faces, only when picked in image.restore_faces (never the default) | 377 MB | Only when picked in `image.restore_faces` | [S-Lab License 1.0: non-commercial use only (CodeFormer by Shangchen Zhou et al.)](https://github.com/sczhou/CodeFormer/blob/master/LICENSE) |
| [`gaze`](https://github.com/yakhyo/gaze-estimation/releases/download/weights/mobileone_s0_gaze.onnx) | where a face is looking (gaze direction, image.gaze); never who the person is or anything about them | 5.0 MB | First `image.gaze` | [MIT code and weights (MobileGaze MobileOne-S0 by Yakhyokhuja Valikhujaev); trained on Gaze360, a dataset for research use: for personal, non-commercial use](https://github.com/yakhyo/gaze-estimation/blob/main/LICENSE) |

### 🖼️ Pictures and video

| Model | What Fusion uses it for | Size | When it is fetched | Licence |
|---|---|---|---|---|
| [`clip-vision`](https://huggingface.co/Xenova/clip-vit-base-patch32/resolve/6b7c523703ae26e39be4b03774966f8571c7f523/onnx/vision_model_quantized.onnx) | what a picture shows, for search by words and its tags (CLIP's picture half) | 89 MB | First picture or video frame indexed (the `pictures` workflow) | [MIT (OpenAI's CLIP ViT-B/32, Xenova's ONNX export, quantized)](https://huggingface.co/openai/clip-vit-base-patch32) |
| [`clip-text`](https://huggingface.co/Xenova/clip-vit-base-patch32/resolve/6b7c523703ae26e39be4b03774966f8571c7f523/onnx/text_model_quantized.onnx) | search words and tags as CLIP reads them (CLIP's text half) | 65 MB | First picture search by words | [MIT (OpenAI's CLIP ViT-B/32, Xenova's ONNX export, quantized)](https://huggingface.co/openai/clip-vit-base-patch32) |
| [`clip-tokenizer`](https://huggingface.co/Xenova/clip-vit-base-patch32/resolve/6b7c523703ae26e39be4b03774966f8571c7f523/tokenizer.json) | CLIP's word list | 2.2 MB | With CLIP | [MIT (OpenAI's CLIP ViT-B/32, Xenova's ONNX export, quantized)](https://huggingface.co/openai/clip-vit-base-patch32) |
| [`real-esrgan-x2`](https://huggingface.co/facefusion/models-3.0.0/resolve/728b9659bd9691bf32cbf7f61af478d94b7ba81e/real_esrgan_x2.onnx) | making pictures and video frames twice as large and sharper (image.upscale) | 70 MB | First `image.upscale` at 2× | [BSD-3-Clause (Real-ESRGAN x2plus by Xintao Wang et al., FaceFusion's ONNX export)](https://github.com/xinntao/Real-ESRGAN/blob/master/LICENSE) |
| [`real-esrgan-x4`](https://huggingface.co/facefusion/models-3.0.0/resolve/728b9659bd9691bf32cbf7f61af478d94b7ba81e/real_esrgan_x4.onnx) | making pictures and video frames four times as large and sharper (image.upscale) | 70 MB | First `image.upscale` at 4× | [BSD-3-Clause (Real-ESRGAN x4plus by Xintao Wang et al., FaceFusion's ONNX export)](https://github.com/xinntao/Real-ESRGAN/blob/master/LICENSE) |
| [`yolox`](https://huggingface.co/opencv/object_detection_yolox/resolve/78c368f74ce73ee28fc7a1be418a598c71b58b52/object_detection_yolox_2022nov.onnx) | everyday objects in pictures (people, cars, cups, laptops...: COCO's 80 kinds) | 36 MB | First `image.detect` | [Apache-2.0 (Megvii's YOLOX-S, OpenCV's model zoo export)](https://github.com/opencv/opencv_zoo/blob/main/models/object_detection_yolox/LICENSE) |
| [`owlv2`](https://huggingface.co/Xenova/owlv2-base-patch16-ensemble/resolve/3e255bc9bf304b3358a8c1945c0a9514eefe7f10/onnx/model_quantized.onnx) | finding what you name in a picture (OWLv2, open vocabulary) | 155 MB | First `image.find` (find what you name) | [Apache-2.0 (Google's OWLv2 base/16 ensemble, Xenova's ONNX export, quantized)](https://huggingface.co/google/owlv2-base-patch16-ensemble) |
| [`owlv2-tokenizer`](https://huggingface.co/Xenova/owlv2-base-patch16-ensemble/resolve/3e255bc9bf304b3358a8c1945c0a9514eefe7f10/tokenizer.json) | OWLv2's word list | 2.2 MB | With OWLv2 | [Apache-2.0 (Google's OWLv2 base/16 ensemble, Xenova's ONNX export, quantized)](https://huggingface.co/google/owlv2-base-patch16-ensemble) |
| [`florence-vision`](https://huggingface.co/onnx-community/Florence-2-base-ft/resolve/e88a44eaf3791a35eae0c5a47b3dbcd36e67eb6f/onnx/vision_encoder_quantized.onnx) | the picture side of Florence-2 (detailed captions, text and finding what you name) | 94 MB | First detailed caption, text or find with Florence-2 | [MIT (Microsoft's Florence-2 base, fine-tuned; onnx-community's ONNX export, quantized)](https://huggingface.co/microsoft/Florence-2-base-ft) |
| [`florence-embed`](https://huggingface.co/onnx-community/Florence-2-base-ft/resolve/e88a44eaf3791a35eae0c5a47b3dbcd36e67eb6f/onnx/embed_tokens_quantized.onnx) | Florence-2's word vectors | 39 MB | With Florence-2 | [MIT (Microsoft's Florence-2 base, fine-tuned; onnx-community's ONNX export, quantized)](https://huggingface.co/microsoft/Florence-2-base-ft) |
| [`florence-encoder`](https://huggingface.co/onnx-community/Florence-2-base-ft/resolve/e88a44eaf3791a35eae0c5a47b3dbcd36e67eb6f/onnx/encoder_model_quantized.onnx) | Florence-2's encoder | 44 MB | With Florence-2 | [MIT (Microsoft's Florence-2 base, fine-tuned; onnx-community's ONNX export, quantized)](https://huggingface.co/microsoft/Florence-2-base-ft) |
| [`florence-decoder`](https://huggingface.co/onnx-community/Florence-2-base-ft/resolve/e88a44eaf3791a35eae0c5a47b3dbcd36e67eb6f/onnx/decoder_model_quantized.onnx) | Florence-2's decoder (writes the words) | 98 MB | With Florence-2 | [MIT (Microsoft's Florence-2 base, fine-tuned; onnx-community's ONNX export, quantized)](https://huggingface.co/microsoft/Florence-2-base-ft) |
| [`florence-tokenizer`](https://huggingface.co/onnx-community/Florence-2-base-ft/resolve/e88a44eaf3791a35eae0c5a47b3dbcd36e67eb6f/tokenizer.json) | Florence-2's word list | 2.3 MB | With Florence-2 | [MIT (Microsoft's Florence-2 base, fine-tuned; onnx-community's ONNX export, quantized)](https://huggingface.co/microsoft/Florence-2-base-ft) |
| [`nsfw-vit`](https://huggingface.co/AdamCodd/vit-base-nsfw-detector/resolve/8587de998f441aac03fdd57a85d2e4cb808c7d64/onnx/model_quantized.onnx) | whether a picture shows nudity (to flag it or keep it out of a dataset) | 89 MB | First `image.moderate` | [Apache-2.0 (AdamCodd's ViT NSFW detector, quantized ONNX)](https://huggingface.co/AdamCodd/vit-base-nsfw-detector) |
| [`vitpose`](https://huggingface.co/onnx-community/vitpose-base-simple/resolve/bbebbddd612af2728539103dd5b903a4f5a2da4c/onnx/model_quantized.onnx) | body pose: 17 points (shoulders, elbows, knees...) on each person found in a picture (image.pose) | 87 MB | First `image.pose` | [Apache-2.0 (ViTPose base by Yufei Xu et al., onnx-community's ONNX export, quantized; trained on COCO)](https://huggingface.co/usyd-community/vitpose-base-simple) |
| [`slimsam-encoder`](https://huggingface.co/Xenova/slimsam-77-uniform/resolve/5850ab45f587c112167512ffef949107115e26a0/onnx/vision_encoder_quantized.onnx) | the picture side of Segment Anything (SlimSAM): cut-outs of what is in a picture (image.masks) | 8.9 MB | First `image.masks` (cut-outs) | [Apache-2.0 (SlimSAM-77 by Zigeng Chen et al., pruned from Meta's Segment Anything; Xenova's ONNX export, quantized)](https://huggingface.co/Zigeng/SlimSAM-uniform-77) |
| [`slimsam-decoder`](https://huggingface.co/Xenova/slimsam-77-uniform/resolve/5850ab45f587c112167512ffef949107115e26a0/onnx/prompt_encoder_mask_decoder_quantized.onnx) | Segment Anything's mask decoder (SlimSAM): turns a point on a thing into its outline | 4.9 MB | With SlimSAM | [Apache-2.0 (SlimSAM-77 by Zigeng Chen et al., pruned from Meta's Segment Anything; Xenova's ONNX export, quantized)](https://huggingface.co/Zigeng/SlimSAM-uniform-77) |

### 🔎 Text and search

| Model | What Fusion uses it for | Size | When it is fetched | Licence |
|---|---|---|---|---|
| `minilm-multilingual` | search by meaning (local embeddings) | pinned in its code | First search by meaning, when no AI embeddings are set | [Apache-2.0](https://huggingface.co/Qdrant/paraphrase-multilingual-MiniLM-L12-v2-onnx-Q) |

### Other

| Model | What Fusion uses it for | Size | When it is fetched | Licence |
|---|---|---|---|---|
| `embeddinggemma-2` | search by meaning (local embeddings, the default) | pinned in its code | First time a step needs it | [Apache-2.0](https://ai.google.dev/gemma/docs/gemma_4_license) |

<!-- models:end -->

## Transcription (Whisper)

Transcripts come from [whisper.cpp](https://github.com/ggml-org/whisper.cpp), built into Fusion. The Whisper model
itself is yours to pick, because it is the biggest file and the one people most often change:

| Setting `model` | What it is | Size | Licence |
|---|---|---|---|
| `large-v3` (the default) | OpenAI Whisper large-v3, the most accurate | about 3.1 GB | [MIT](https://github.com/openai/whisper/blob/main/LICENSE) |
| `turbo` | Whisper large-v3-turbo: nearly as good, much faster | about 1.6 GB | MIT |
| `/path/to/ggml-model.bin` | Any whisper.cpp model file you have, including one Fusion trained for you | | |
| `hf:<user>/<repo>/<file>` | A model on Hugging Face, downloaded once into the cache | | |

`large-v3` and `turbo` are looked for in the folder that holds `runs/`. Set it in **Settings** (type *model* in *Find a setting*) or in the
config file. When Fusion trains a Whisper model on your own recordings (see below), it can switch the
setting to the new one and keep the old one to go back to.

**Who is speaking.** Speaker turns and voiceprints come from CAM++ (`campplus-voxceleb` above), clustered by Fusion.
pyannote is not in this build. **Line tags** (language, laughter, music) come from SenseVoice, as before.

## Other built-in models

| Model | What Fusion uses it for | Size | When it is fetched | Licence |
|---|---|---|---|---|
| BLIP large (q4k, `lmz/candle-blip`) | Short captions for pictures (`image.describe`) | 271 MB | First caption | BSD-3-Clause (Salesforce) |
| Roman Urdu translator (`hasyarshad/roman-urdu-translator`) | Urdu and Roman Urdu to English and back | your copy | Only when `translator_dir` points at it | MIT |

## Page layout (docling.rs)

The page layout nodes (`doc.layout` and the three that read it, ADR-130) run docling's models through docling.rs,
downloaded the first time from [docling.rs's `models-v1` release](https://github.com/docling-project/docling.rs/releases/tag/models-v1)
into `<home>/models/docling`, each pinned by size and SHA-256 (`rust/layout/src/models.rs`).

| Model | For | Size | Licence |
|---|---|---|---|
| docling layout heron (RT-DETRv2), int8 | regions on a page: headings, text, tables, pictures, forms, check boxes | 69 MB | Apache-2.0 |
| TableFormer (encoder fp16, decoder with KV cache, boxes) | a table's rows and columns (only with *Tables: model*) | 210 MB | CDLA-Permissive-2.0 AND Apache-2.0 |
| PP-OCRv6 detection and recognition, text-line orientation | scanned pages and regions with no text (not with *Scanned pages: off*) | 32 MB | Apache-2.0 |

## AI chat models (Settings › AI)

Summaries, Ask, the AI steps in workflows, *Make data* and *Better answer?* use the model you set in **Settings ›
AI**: OpenAI, Azure, Anthropic, OpenRouter, Ollama, LM Studio, or any OpenAI-compatible server (custom base URL).
Transcripts are sent to that provider when you use it, so pick a local one to keep everything on your computer.

![Settings › AI › Provider, with fusion (Fusion’s own model, on this computer) at the top of the list](screenshots/brochure/ownmodel.jpg)

**Fusion's own model (provider `fusion`).** With nothing set up there, AI features still work: they use a small
chat model Fusion runs itself, on your computer, with nothing to install.

| Model | Size | When it is fetched | Licence |
|---|---|---|---|
| Qwen2.5-1.5B-Instruct (q4_k_m, `Qwen/Qwen2.5-1.5B-Instruct-GGUF`, and its tokenizer) | 1.1 GB | The first AI answer (that answer waits; Fusion retries by itself) | Apache-2.0 (Qwen) |

- Pinned like every model here (revision, size, SHA-256), kept in Fusion's cache folder (`chat/`).
- It runs on candle (Metal on a Mac, else the CPU) behind a server only this computer can reach (127.0.0.1, a
  port picked at start, a key made for that run) that speaks the OpenAI chat API, tool calls included.
- It is small: fine for summaries, titles, tags and short answers; for Ask's longer research, or anything past
  8,000 tokens, set a larger model in **Settings › AI**. Picking any provider there (or setting a key) switches it
  off; picking `fusion` switches it back on. `FUSION_BUILTIN_AI=0` turns it off entirely.
- It makes no embeddings: meaning search keeps the built-in EmbeddingGemma 2.

- **Set up AI.** Wherever something needs a model and none is set (a summary, the graph's questions, a batch
  fix, *Better answer?*), a **Set up AI** button opens Settings › AI (`/settings?section=ai`) with the key field
  ready and a model already picked for the provider: `gpt-5-mini` (OpenAI), `claude-sonnet-5-5` (Anthropic),
  `openai/gpt-5-mini` (OpenRouter) or `qwen3:8b` (Ollama). Paste the key and click **Save**; change the model as
  you like. Picking another provider swaps in its model unless you typed one of your own.

  ![Better answer? with no model yet: the Set up AI button beside the message](screenshots/brochure/setupai.jpg)

  ![After Set up AI: Settings › AI with gpt-5-mini already picked for OpenAI, waiting for the key and Save](screenshots/brochure/setupaimodel.jpg)

- **More models.** **Settings › Ask › Models** adds more endpoints. Ask can then answer with several models, and
  *Better answer?* and the Playground can compare them.
- **Embeddings.** Collection indexes use your AI provider's embeddings when it has them, else the local
  EmbeddingGemma 2 above (`embed_provider: auto`). Each model keeps its own index; see [Search by meaning](search-by-meaning.md).
- **Spend.** Every call is priced and counted in **AI spend**, and held to your budgets ([AI budgets](user/ai-budgets.md)).

## Comparing models: the arena

You don't have to take anyone's word for which model is best for your data. Fusion lets you compare them on your own
questions, blind, and keeps score. See [The arena](user/arena.md).

- **Playground**: one prompt to up to three models side by side.
- **Better answer?**: models answer questions grounded in your own topics; you pick the best and the worst without
  seeing which model wrote which. Each pick also becomes a training row (SFT and DPO).
- **Leaderboard**: the models ranked by your blind picks (Elo, wins, losses, win rate).
- **Benchmarks**: an eval loop with expert labels and a calibrated judge ([Benchmarks](user/benchmarks.md)).

## Models you train

Fusion's point is to turn what you know into models you own. Each of these starts from a small open model and is
trained on your own data, on your computer or on a GPU you rent:

| What you train | Starts from | Where | Docs |
|---|---|---|---|
| Faces, voices and pictures that match the way you judge them | The built-in face, voice and picture models above, plus a small adapter | Your computer | [Same or not?](user/same-or-not.md), [Learning](user/learning.md) |
| Search by meaning that knows your words | The embedding model in use (EmbeddingGemma 2 by default) | Your computer | [Search by meaning](search-by-meaning.md) |
| Whisper on your own voice and accent | Whisper tiny to large-v3-turbo (LoRA) | Rented GPU (RunPod, AWS, Lambda, Azure) | [Speech dataset](user/speech-dataset.md), [Remote training](user/remote-training.md) |
| A chat model that answers like you | Any OpenAI-compatible fine-tune endpoint | The provider you pick | [Fine-tuning and evals](user/fine-tuning-and-evals.md) |

Every trained model is measured against the one in use on held-out examples before Fusion offers to switch, and you
can always switch back.
