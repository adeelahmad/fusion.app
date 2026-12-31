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
- **Two traits, as guesses.** Three small heads of Fusion's own guess gender from a face or a voice and a feeling from a
  face; SenseVoice guesses the feeling in a voice. They ask before anything counts, and can be
  [switched off](user/to-review.md#gender-and-feelings). No model here guesses age, origin or anything else about a person. How often
  each is right is [below](#gender-and-feelings-how-often-theyre-right).

## Built-in models

<!-- models:start (rust/tools/models_doc.py writes this part) -->

85 models in the registry. Downloaded ones add up to about 11.1 GB if every step is used; most people only ever fetch a few of them.

### 🎙️ Speech, voices and sound

| Model | What Fusion uses it for | Size | When it is fetched | Licence |
|---|---|---|---|---|
| `silero-vad` | finding speech (voice activity) | in the binary | Built in, never downloaded | [MIT](https://github.com/snakers4/silero-vad/blob/master/LICENSE) |
| [`clap-audio`](https://huggingface.co/Xenova/clap-htsat-unfused/resolve/c28f2883575e590e04d3146ff0713c2448d691ba/onnx/audio_model_quantized.onnx) | what a sound is (dog barking, applause, rain, music...), for sound search and sound tags (CLAP's audio half, sound.embed) | 34 MB | First sound search or sound tags (`sound.embed`) | [Apache-2.0 (LAION's CLAP HTSAT unfused, Xenova's ONNX export, quantized)](https://huggingface.co/laion/clap-htsat-unfused) |
| [`clap-text`](https://huggingface.co/Xenova/clap-htsat-unfused/resolve/c28f2883575e590e04d3146ff0713c2448d691ba/onnx/text_model_quantized.onnx) | search words and sound tags as CLAP reads them (CLAP's text half) | 127 MB | First sound search | [Apache-2.0 (LAION's CLAP HTSAT unfused, Xenova's ONNX export, quantized)](https://huggingface.co/laion/clap-htsat-unfused) |
| [`clap-tokenizer`](https://huggingface.co/Xenova/clap-htsat-unfused/resolve/c28f2883575e590e04d3146ff0713c2448d691ba/tokenizer.json) | CLAP's word list | 2.1 MB | With CLAP | [Apache-2.0 (LAION's CLAP HTSAT unfused, Xenova's ONNX export, quantized)](https://huggingface.co/laion/clap-htsat-unfused) |
| [`whisper-large-v3`](https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-large-v3.bin) | transcription, the default (`model: large-v3`) | 3095 MB | First transcription, or the first use of the microphone, unless you set another `model` | [MIT (OpenAI's Whisper large-v3, whisper.cpp's conversion)](https://github.com/openai/whisper/blob/main/LICENSE) |
| [`whisper-turbo`](https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-large-v3-turbo.bin) | transcription, faster (`model: turbo`) | 1625 MB | The same, when `model` is `turbo` | [MIT (OpenAI's Whisper large-v3-turbo, whisper.cpp's conversion)](https://github.com/openai/whisper/blob/main/LICENSE) |
| [`whisper-light`](https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-base-q5_1.bin) | telling languages apart for `model: light`, what a new install picks without a graphics chip | 60 MB | The same, when `model` is `light` (new installs without a graphics card) | [MIT (OpenAI's Whisper base, whisper.cpp's conversion, 5-bit)](https://github.com/openai/whisper/blob/main/LICENSE) |
| [`whisper-light-others`](https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-large-v3-turbo-q5_0.bin) | transcription with `model: light` in the languages Parakeet doesn't know | 574 MB | The first speech in a language Parakeet doesn't know, when `model` is `light` | [MIT (OpenAI's Whisper large-v3-turbo, whisper.cpp's conversion, 5-bit)](https://github.com/openai/whisper/blob/main/LICENSE) |
| [`campplus-voxceleb`](https://huggingface.co/csukuangfj/speaker-embedding-models/resolve/a8055d6daef723a6a4ecf4de233708575bf4994f/wespeaker_en_voxceleb_CAM%2B%2B.onnx) | voiceprints (who is speaking) | 29 MB | `fusion setup models`, or the first transcription that names voices | [CC-BY-4.0 (WeSpeaker's model trained on VoxCeleb)](https://github.com/wenet-e2e/wespeaker/blob/master/docs/pretrained.md) |
| [`gtcrn`](https://github.com/k2-fsa/sherpa-onnx/releases/download/speech-enhancement-models/gtcrn_simple.onnx) | light noise removal | 536 KB | `fusion setup models`, or the first noise removal | [MIT](https://github.com/Xiaobin-Rong/gtcrn/blob/main/LICENSE) |
| [`sensevoice`](https://huggingface.co/csukuangfj/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17/resolve/2365baeacb507f821a0c8120fcee3d484dba7a07/model.int8.onnx) | line tags (language, events) and a second transcription | 239 MB | First transcription with line tags | [FunASR Model Licence 1.1 (use allowed, with attribution)](https://github.com/modelscope/FunASR/blob/main/MODEL_LICENSE) |
| [`sensevoice-tokens`](https://huggingface.co/csukuangfj/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17/resolve/2365baeacb507f821a0c8120fcee3d484dba7a07/tokens.txt) | SenseVoice's word list | 316 KB | With SenseVoice | [FunASR Model Licence 1.1 (use allowed, with attribution)](https://github.com/modelscope/FunASR/blob/main/MODEL_LICENSE) |
| `phonon-31m-en` | text read aloud in English by five more voices (text.speak) | pinned in its code | First time a step needs it | [Apache-2.0 (Gradium)](https://huggingface.co/litert-community/phonon-31m-en) |
| `kokoro-82m` | text read aloud in English, Chinese, Hindi and Japanese (text.speak, voice chat) | pinned in its code | First `text.speak`, or voice chat with Fusion's own voices | [Apache-2.0 (hexgrad's Kokoro)](https://huggingface.co/hexgrad/Kokoro-82M) |
| `pocket-tts` | text read aloud in French, German, Spanish, Italian, Portuguese, Dutch and English (text.speak, voice chat) | pinned in its code | First use of one of its voices in `text.speak` or voice chat | [CC BY 4.0 (Kyutai's Pocket TTS)](https://huggingface.co/kyutai/pocket-tts) |
| `mecab-ipadic` | how Japanese kanji are read, for Kokoro's Japanese voices (text.speak, voice chat) | pinned in its code | First use of a Japanese voice | [IPADIC's own licence (NAIST, permissive)](https://pypi.org/project/ipadic/) |
| `parakeet-tdt-0.6b-v3` | speech to text, 25 European languages (asr.parakeet) | pinned in its code | First `asr.parakeet` | [CC-BY-4.0 (NVIDIA)](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3) |
| `inavamos` | telling speech from music (classify) | pinned in its code | First speech-or-music check (`classify`) | [Pantagruel research licence: non-commercial research use only](https://huggingface.co/ina-foss/ssl-vad-music2vec/blob/main/LICENSE.md) |
| [`mp-yamnet`](https://huggingface.co/litert-community/MediaPipe-AudioClassifier-YAMNet/resolve/fcd63e19bd0a7a0d3d8c9c070af1898f7dd29675/yamnet.tflite) | what is heard, of 521 sounds (sound.classify) | 4.1 MB | First `sound.classify` | [Apache-2.0 (Google's YAMNet)](https://huggingface.co/litert-community/MediaPipe-AudioClassifier-YAMNet) |
| [`music-text`](https://huggingface.co/moonbox-dev/magenta-realtime-2-small-ONNX/resolve/78f339fa9ce29664e1586070bd1c2c87fdc1fb1e/int8/text_encoder.onnx) | reading what music is asked for (make.music) | 419 MB | First music made (`make.music`, or music under an episode or a video) | [CC-BY-4.0 (Google DeepMind's Magenta RealTime 2 small, Moonbox's ONNX export)](https://huggingface.co/google/magenta-realtime-2) |
| [`music-mapper`](https://huggingface.co/moonbox-dev/magenta-realtime-2-small-ONNX/resolve/78f339fa9ce29664e1586070bd1c2c87fdc1fb1e/int8/mapper.onnx) | from those words to how music sounds (make.music) | 86 MB | With the music model | [CC-BY-4.0 (Google DeepMind's Magenta RealTime 2 small, Moonbox's ONNX export)](https://huggingface.co/google/magenta-realtime-2) |
| [`music-style`](https://huggingface.co/moonbox-dev/magenta-realtime-2-small-ONNX/resolve/78f339fa9ce29664e1586070bd1c2c87fdc1fb1e/int8/pretrained_vector_quantizer.onnx) | that sound as the music model's style (make.music) | 72 MB | With the music model | [CC-BY-4.0 (Google DeepMind's Magenta RealTime 2 small, Moonbox's ONNX export)](https://huggingface.co/google/magenta-realtime-2) |
| [`music-pieces`](https://huggingface.co/moonbox-dev/magenta-realtime-2-small-ONNX/resolve/78f339fa9ce29664e1586070bd1c2c87fdc1fb1e/int8/spm.model) | the music model's word list | 517 KB | With the music model | [CC-BY-4.0 (Google DeepMind's Magenta RealTime 2 small, Moonbox's ONNX export)](https://huggingface.co/google/magenta-realtime-2) |
| [`music-temporal`](https://huggingface.co/moonbox-dev/magenta-realtime-2-small-ONNX/resolve/78f339fa9ce29664e1586070bd1c2c87fdc1fb1e/int8/temporal.onnx) | composing music, moment by moment (make.music) | 208 MB | With the music model | [CC-BY-4.0 (Google DeepMind's Magenta RealTime 2 small, Moonbox's ONNX export)](https://huggingface.co/google/magenta-realtime-2) |
| [`music-depth`](https://huggingface.co/moonbox-dev/magenta-realtime-2-small-ONNX/resolve/78f339fa9ce29664e1586070bd1c2c87fdc1fb1e/int8/depth.onnx) | each moment of the music in detail (make.music) | 37 MB | With the music model | [CC-BY-4.0 (Google DeepMind's Magenta RealTime 2 small, Moonbox's ONNX export)](https://huggingface.co/google/magenta-realtime-2) |
| [`music-decoder`](https://huggingface.co/moonbox-dev/magenta-realtime-2-small-ONNX/resolve/78f339fa9ce29664e1586070bd1c2c87fdc1fb1e/int8/codec.onnx) | the music as sound (make.music) | 214 MB | With the music model | [CC-BY-4.0 (Google DeepMind's Magenta RealTime 2 small, Moonbox's ONNX export)](https://huggingface.co/google/magenta-realtime-2) |

### 🙂 Faces

| Model | What Fusion uses it for | Size | When it is fetched | Licence |
|---|---|---|---|---|
| `yunet` | finding faces in pictures | in the binary | Built in, never downloaded | [MIT](https://github.com/opencv/opencv_zoo/blob/main/models/face_detection_yunet/LICENSE) |
| [`sface`](https://huggingface.co/opencv/face_recognition_sface/resolve/3d7082438a6e4551e840c9b2bb60b71e8da4b524/face_recognition_sface_2021dec.onnx) | recognising faces (only once face recognition is turned on) | 39 MB | Only once face recognition is turned on | [Apache-2.0](https://github.com/opencv/opencv_zoo/blob/main/models/face_recognition_sface/LICENSE) |
| [`gfpgan-1.4`](https://huggingface.co/facefusion/models-3.0.0/resolve/728b9659bd9691bf32cbf7f61af478d94b7ba81e/gfpgan_1.4.onnx) | restoring blurred or damaged faces in pictures (image.restore_faces, the default) | 340 MB | First `image.restore_faces` | [Apache-2.0 (GFPGAN v1.4 by Tencent ARC, FaceFusion's ONNX export; trained on FFHQ)](https://github.com/TencentARC/GFPGAN/blob/master/LICENSE) |
| [`codeformer`](https://huggingface.co/facefusion/models-3.0.0/resolve/728b9659bd9691bf32cbf7f61af478d94b7ba81e/codeformer.onnx) | restoring faces, only when picked in image.restore_faces (never the default) | 377 MB | Only when picked in `image.restore_faces` | [S-Lab License 1.0: non-commercial use only (CodeFormer by Shangchen Zhou et al.)](https://github.com/sczhou/CodeFormer/blob/master/LICENSE) |
| [`gaze`](https://github.com/yakhyo/gaze-estimation/releases/download/weights/mobileone_s0_gaze.onnx) | where a face is looking (gaze direction, image.gaze); never who the person is or anything about them | 5.0 MB | First `image.gaze` | [MIT code and weights (MobileGaze MobileOne-S0 by Yakhyokhuja Valikhujaev); trained on Gaze360, a dataset for research use: for personal, non-commercial use](https://github.com/yakhyo/gaze-estimation/blob/main/LICENSE) |
| [`mp-face`](https://huggingface.co/litert-community/MediaPipe-FaceLandmarker/resolve/cfb66f449dc5cb9f8dada3d52174d4cdae1c9ef1/face_landmarker.task) | faces as a mesh: 478 points, how the head is turned and, when asked, how far each part is moved (image.face_mesh) | 3.8 MB | First `image.face_mesh`, or `image.face_boxes` set to Near | [Apache-2.0 (Google's MediaPipe)](https://huggingface.co/litert-community/MediaPipe-FaceLandmarker) |
| [`mp-face-full`](https://huggingface.co/litert-community/MediaPipe-FaceDetector-BlazeFace-Full-Range/resolve/6bc74b6a14695b84caafcfb763b14ee633f02f60/blaze_face_full_range.tflite) | finding faces up to about five metres away (image.face_boxes) | 1.1 MB | First `image.face_boxes` or `image.face_mesh` | [Apache-2.0 (Google's MediaPipe)](https://huggingface.co/litert-community/MediaPipe-FaceDetector-BlazeFace-Full-Range) |
| [`mp-face-full-sparse`](https://huggingface.co/litert-community/MediaPipe-FaceDetector-BlazeFace-Full-Range-Sparse/resolve/06e2fd00dfe029e84b5bf1caa23e0c4c542e83e7/blaze_face_full_range_sparse.tflite) | finding faces up to about five metres away, smaller and quicker (image.face_boxes) | 677 KB | First `image.face_boxes` set to the quicker model | [Apache-2.0 (Google's MediaPipe)](https://huggingface.co/litert-community/MediaPipe-FaceDetector-BlazeFace-Full-Range-Sparse) |

### 🖼️ Pictures and video

| Model | What Fusion uses it for | Size | When it is fetched | Licence |
|---|---|---|---|---|
| [`clip-vision`](https://huggingface.co/Xenova/clip-vit-base-patch32/resolve/6b7c523703ae26e39be4b03774966f8571c7f523/onnx/vision_model_quantized.onnx) | what a picture shows, for search by words and its tags (CLIP's picture half) | 89 MB | First picture or video frame indexed (the `pictures` workflow) | [MIT (OpenAI's CLIP ViT-B/32, Xenova's ONNX export, quantized)](https://huggingface.co/openai/clip-vit-base-patch32) |
| [`siglip2-vision`](https://huggingface.co/onnx-community/siglip2-base-patch16-224-ONNX/resolve/dedd1e35000301332db9d8d769b3c0f9d5af72ad/onnx/vision_model_quantized.onnx) | a second look at what people are doing and where they are (SigLIP 2's picture half) | 95 MB | First picture that seems to show people doing something, or a kind of place | [Apache-2.0 (Google's SigLIP 2, onnx-community's ONNX export, quantized)](https://huggingface.co/google/siglip2-base-patch16-224) |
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
| [`mp-hands`](https://huggingface.co/litert-community/MediaPipe-GestureRecognizer/resolve/cdc67a52ca3c423d75bb32c5e636a94a2163cf73/gesture_recognizer.task) | hands in pictures: 21 points on each, left or right, and eight gestures (image.hands) | 8.4 MB | First `image.hands` or `image.whole_body` | [Apache-2.0 (Google's MediaPipe)](https://huggingface.co/litert-community/MediaPipe-GestureRecognizer) |
| [`mp-pose-lite`](https://huggingface.co/litert-community/MediaPipe-PoseLandmarker-Lite/resolve/105f65fd3484e46a25fe517a3722932d4392083c/pose_landmarker_lite.task) | bodies in 3D: 33 points on each and a cut-out, the quickest (image.pose3d) | 5.8 MB | First `image.pose3d` with the Lite model | [Apache-2.0 (Google's MediaPipe)](https://huggingface.co/litert-community/MediaPipe-PoseLandmarker-Lite) |
| [`mp-pose-full`](https://huggingface.co/litert-community/MediaPipe-PoseLandmarker-Full/resolve/e356612f3ba14ec42a14f14d0d7d0a14d450de59/pose_landmarker_full.task) | bodies in 3D: 33 points on each and a cut-out (image.pose3d) | 9.4 MB | First `image.pose3d` or `image.whole_body` | [Apache-2.0 (Google's MediaPipe)](https://huggingface.co/litert-community/MediaPipe-PoseLandmarker-Full) |
| [`mp-pose-heavy`](https://huggingface.co/litert-community/MediaPipe-PoseLandmarker-Heavy/resolve/8a9deee6a176119dbaf22006b4a1db71fd889d82/pose_landmarker_heavy.task) | bodies in 3D: 33 points on each and a cut-out, the most exact (image.pose3d) | 31 MB | First `image.pose3d` with the Heavy model | [Apache-2.0 (Google's MediaPipe)](https://huggingface.co/litert-community/MediaPipe-PoseLandmarker-Heavy) |
| [`mp-classes-lite0`](https://huggingface.co/litert-community/MediaPipe-ImageClassifier-EfficientNet-Lite0/resolve/a41ac2f251fb8f9e1f0d8cc12eea427d1c379cbc/efficientnet_lite0_float32.tflite) | what a picture shows, of 1,000 things (image.classify) | 19 MB | First `image.classify` | [Apache-2.0 (Google's EfficientNet-Lite)](https://huggingface.co/litert-community/MediaPipe-ImageClassifier-EfficientNet-Lite0) |
| [`mp-classes-lite2`](https://huggingface.co/litert-community/MediaPipe-ImageClassifier-EfficientNet-Lite2/resolve/12e1bd15b84d3c4d69066c85c5bca3fb7572c921/efficientnet_lite2_float32.tflite) | what a picture shows, of 1,000 things, better and slower (image.classify) | 24 MB | First `image.classify` with Lite2 | [Apache-2.0 (Google's EfficientNet-Lite)](https://huggingface.co/litert-community/MediaPipe-ImageClassifier-EfficientNet-Lite2) |
| [`mp-embed-small`](https://huggingface.co/litert-community/MediaPipe-ImageEmbedder-MobileNet-V3-Small/resolve/45a8f4237a3175e9d580be1e267b10681f323813/mobilenet_v3_small.tflite) | a picture as a vector for look-alikes (image.look) | 4.1 MB | First `image.look` | [Apache-2.0 (Google's MobileNetV3)](https://huggingface.co/litert-community/MediaPipe-ImageEmbedder-MobileNet-V3-Small) |
| [`mp-embed-large`](https://huggingface.co/litert-community/MediaPipe-ImageEmbedder-MobileNet-V3-Large/resolve/c9f46d7bfe7977c7fc0ecf5fe45679fac09f410e/mobilenet_v3_large.tflite) | a picture as a vector for look-alikes, better and slower (image.look) | 11 MB | First `image.look` with the large model | [Apache-2.0 (Google's MobileNetV3)](https://huggingface.co/litert-community/MediaPipe-ImageEmbedder-MobileNet-V3-Large) |
| [`mp-people`](https://huggingface.co/litert-community/MediaPipe-ImageSegmenter-Selfie-Square/resolve/051d3732aad8fd018433520029e00ade7463aaea/selfie_segmenter.tflite) | people cut out from what is behind them (image.cutout) | 250 KB | First `image.cutout` | [Apache-2.0 (Google's MediaPipe)](https://huggingface.co/litert-community/MediaPipe-ImageSegmenter-Selfie-Square) |
| [`mp-people-wide`](https://huggingface.co/litert-community/MediaPipe-ImageSegmenter-Selfie-Landscape/resolve/f04c07a5598479d0b03c796c0806329e9fab4082/selfie_segmenter_landscape.tflite) | people cut out from what is behind them, for wide pictures (image.cutout) | 250 KB | First `image.cutout` of people in a wide picture | [Apache-2.0 (Google's MediaPipe)](https://huggingface.co/litert-community/MediaPipe-ImageSegmenter-Selfie-Landscape) |
| [`mp-parts`](https://huggingface.co/litert-community/MediaPipe-ImageSegmenter-Selfie-Multiclass/resolve/c7b7e9e0f1e73c10a12114379077b5257e60c25c/selfie_multiclass_256x256.tflite) | hair, skin, clothes and accessories cut out (image.cutout) | 16 MB | First `image.cutout` of hair, skin and clothes | [Apache-2.0 (Google's MediaPipe)](https://huggingface.co/litert-community/MediaPipe-ImageSegmenter-Selfie-Multiclass) |
| [`mp-hair`](https://huggingface.co/litert-community/MediaPipe-ImageSegmenter-Hair/resolve/636ae705ff62db7fcdb8af27b19abb8ffc168f34/hair_segmenter.tflite) | hair cut out (image.cutout) | 782 KB | First `image.cutout` of hair | [Apache-2.0 (Google's MediaPipe)](https://huggingface.co/litert-community/MediaPipe-ImageSegmenter-Hair) |
| [`mp-things`](https://huggingface.co/litert-community/MediaPipe-ImageSegmenter-DeepLab-V3/resolve/739202fd92e4a822ba439afe91bdf69254227d94/deeplab_v3.tflite) | twenty everyday things cut out (image.cutout) | 2.8 MB | First `image.cutout` of everyday things | [Apache-2.0 (Google's DeepLab-V3)](https://huggingface.co/litert-community/MediaPipe-ImageSegmenter-DeepLab-V3) |
| [`mp-touch`](https://huggingface.co/litert-community/MediaPipe-InteractiveSegmenter-MagicTouch/resolve/61de3ef0dcf18e1ad21636bb206439dff5cf516d/interactive_segmentation.task) | the thing under a stroke cut out (image.touch) | 31 MB | First `image.touch`, or Cut out on a picture's page | [Apache-2.0 (Google's MagicTouch)](https://huggingface.co/litert-community/MediaPipe-InteractiveSegmenter-MagicTouch) |
| [`mp-tracker`](https://huggingface.co/litert-community/MediaPipe-MaskTracker-EdgeTAM/resolve/c9daf43c6af40a0670c414c0173218f5c67d0ab5/edgetam_S512_m2_fp16.task) | a cut-out followed through a video (objects.follow) | 37 MB | First `objects.follow`, or Follow things on Capture › Live at its finer size | [Apache-2.0 (Meta's EdgeTAM, converted by Google)](https://huggingface.co/litert-community/MediaPipe-MaskTracker-EdgeTAM) |
| [`mp-tracker-quick`](https://huggingface.co/litert-community/MediaPipe-MaskTracker-EdgeTAM/resolve/c9daf43c6af40a0670c414c0173218f5c67d0ab5/edgetam_S256_m2_fp16.task) | a cut-out followed in a live camera (Capture › Live) | 34 MB | First Follow things on Capture › Live | [Apache-2.0 (Meta's EdgeTAM, converted by Google)](https://huggingface.co/litert-community/MediaPipe-MaskTracker-EdgeTAM) |
| [`mp-rfdetr`](https://huggingface.co/litert-community/MediaPipe-ObjectDetector-RFDETR-Nano/resolve/c907722a2abbfa148c98cbef3844caeeefca7785/rfdetr_nano_gpu_384_q100_fp16.tflite) | everyday objects with their boxes, better on small and crowded things (image.detect) | 56 MB | First `image.detect` with RF-DETR | [Apache-2.0 (Roboflow's RF-DETR Nano, converted by Google)](https://huggingface.co/litert-community/MediaPipe-ObjectDetector-RFDETR-Nano) |
| [`mp-efficientdet`](https://huggingface.co/litert-community/MediaPipe-ObjectDetector-EfficientDet-Lite0/resolve/2c3b3e2fc45b9fddf8ef8ad03a63ca874458add6/efficientdet_lite0_float32.tflite) | everyday objects with their boxes, small and quick (image.detect) | 14 MB | First `image.detect` with EfficientDet | [Apache-2.0 (Google's EfficientDet-Lite)](https://huggingface.co/litert-community/MediaPipe-ObjectDetector-EfficientDet-Lite0) |

### 🔎 Text and search

| Model | What Fusion uses it for | Size | When it is fetched | Licence |
|---|---|---|---|---|
| `embeddinggemma-2` | search by meaning (local embeddings, the default) | pinned in its code | First time a step needs it | [Apache-2.0](https://ai.google.dev/gemma/docs/gemma_4_license) |
| `embeddinggemma-2-media` | pictures, videos and sounds by meaning (media.embed, search everything) | pinned in its code | First `media.embed`, or the first search with a picture | [Apache-2.0](https://ai.google.dev/gemma/docs/gemma_4_license) |
| `embeddinggemma-300m` | search by meaning, an extra index for texts only | pinned in its code | When you add an index with it | [Gemma Terms of Use (Google)](https://ai.google.dev/gemma/terms) |
| `minilm-multilingual` | search by meaning (local embeddings) | pinned in its code | First search by meaning, when no AI embeddings are set | [Apache-2.0](https://huggingface.co/Qdrant/paraphrase-multilingual-MiniLM-L12-v2-onnx-Q) |
| [`mp-sentiment`](https://huggingface.co/litert-community/MediaPipe-TextClassifier-MobileBERT/resolve/ed51b3985b8cfe3b16e0c70d0c706a0f04bc15d4/bert_classifier.tflite) | whether English text is positive or negative (text.sentiment, when picked) | 26 MB | First `text.sentiment` with MobileBERT | [Apache-2.0 (Google's MobileBERT)](https://huggingface.co/litert-community/MediaPipe-TextClassifier-MobileBERT) |
| [`mp-laya`](https://huggingface.co/litert-community/MediaPipe-DecisionMaker-Laya/resolve/415ff3eb5db8a0f75e6bfb1693e5f3153ad7adce/laya_s256.task) | a choice, a yes or no or a score about a text, in many languages (decide.choice, decide.yes_no, decide.score) | 678 MB | First `decide.choice`, `decide.yes_no` or `decide.score` on a text | [Apache-2.0 (Convai Innovations' Laya, converted by Google)](https://huggingface.co/litert-community/MediaPipe-DecisionMaker-Laya) |
| [`names-english`](https://huggingface.co/Xenova/bert-base-NER/resolve/8e892123e8b7c2c0c2bd1dcb598b7d244c4e53aa/onnx/model_quantized.onnx) | which words of an English text are names, and of what (the graph) | 109 MB | First English text or recording in the graph | [MIT (David Lim's bert-base-NER, Xenova's ONNX export, quantized)](https://huggingface.co/dslim/bert-base-NER) |
| [`names-english-words`](https://huggingface.co/Xenova/bert-base-NER/resolve/8e892123e8b7c2c0c2bd1dcb598b7d244c4e53aa/tokenizer.json) | the English names model's word list | 669 KB | With it | [MIT (David Lim's bert-base-NER, Xenova's ONNX export, quantized)](https://huggingface.co/dslim/bert-base-NER) |
| [`names-many`](https://huggingface.co/Xenova/distilbert-base-multilingual-cased-ner-hrl/resolve/c2a4dbf593c57f47004c5bc2d3770d311aee9c43/onnx/model_quantized.onnx) | which words of a German, French, Spanish, Italian, Portuguese, Dutch, Latvian, Turkish, Arabic or Chinese text are names (the graph) | 135 MB | First text or recording in another language in the graph | [AFL-3.0 (Davlan's multilingual NER, Xenova's ONNX export, quantized)](https://huggingface.co/Davlan/distilbert-base-multilingual-cased-ner-hrl) |
| [`names-many-words`](https://huggingface.co/Xenova/distilbert-base-multilingual-cased-ner-hrl/resolve/c2a4dbf593c57f47004c5bc2d3770d311aee9c43/tokenizer.json) | the other languages' names model's word list | 2.9 MB | With it | [AFL-3.0 (Davlan's multilingual NER, Xenova's ONNX export, quantized)](https://huggingface.co/Davlan/distilbert-base-multilingual-cased-ner-hrl) |
| [`mp-proofread`](https://huggingface.co/litert-community/MediaPipe-TextProofreader-200M/resolve/7f5d1124f2adc535113f671268eca8c5b65df77e/proofread_quant_200m.litertlm) | spelling and grammar put right, English (text.proofread) | 118 MB | First `text.proofread` | [Gemma Terms of Use (Google)](https://ai.google.dev/gemma/terms) |
| [`mp-summarise`](https://huggingface.co/litert-community/MediaPipe-TextSummarizer-200M/resolve/e59af6de5d4753422ce706280d0371fdc223b1ba/summarization_quant_200m_2modes.litertlm) | a text in one line or in key points (text.summarise) | 118 MB | First `text.summarise` | [Gemma Terms of Use (Google)](https://ai.google.dev/gemma/terms) |

### Other

| Model | What Fusion uses it for | Size | When it is fetched | Licence |
|---|---|---|---|---|
| `zonos3-mini` | text read aloud in Punjabi and Urdu, and in your own voice (text.speak, voice chat) | pinned in its code | First time a step needs it | [Apache-2.0 (Zyphra's ZONOS3-Mini and ZAC-1)](https://huggingface.co/Zyphra/ZONOS3-Mini) |

<!-- models:end -->

## Transcription (Whisper)

Transcripts come from [whisper.cpp](https://github.com/ggml-org/whisper.cpp), built into Fusion. The Whisper model
itself is yours to pick, because it is the biggest file and the one people most often change:

| Setting `model` | What it is | Size | Licence |
|---|---|---|---|
| `light` (new installs without a graphics card, or with less than 14 GB of memory) | Three small models: one tells the language, Parakeet writes down 25 European languages, Whisper large-v3-turbo in 5 bits hears the rest | 60 MB, then 672 MB or 574 MB when a language needs it | MIT, [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/) (Parakeet) |
| `large-v3` (the default elsewhere) | OpenAI Whisper large-v3, the most accurate | about 3.1 GB | [MIT](https://github.com/openai/whisper/blob/main/LICENSE) |
| `turbo` | Whisper large-v3-turbo: nearly as good, much faster | about 1.6 GB | MIT |
| `/path/to/ggml-model.bin` | Any whisper.cpp model file you have, including one Fusion trained for you | | |
| `hf:<user>/<repo>/<file>` | A model on Hugging Face, downloaded once into the cache | | |

Without a graphics card `large-v3` is slow: on a 4-core Linux computer it took about ten hours for an hour of speech
(measured in Dec 2026). `light` is for those computers. On the same four cores (2.1 GHz), with real recordings from
Google's FLEURS set, about a minute and a half in each European language and under a minute of Urdu:

| `light` on 4 cores, no graphics card | Time for a minute of sound | Words wrong | Memory at most |
|---|---|---|---|
| English | 13 seconds | 6% | 1.3 GB |
| Spanish | 11 seconds | 0% | 1.2 GB |
| Urdu (in Urdu script) | 73 seconds, or up to 110 in a short recording when Fusion finds out the language | 16%, spelling differences counted | 0.8 GB |

These are short samples of clear speech: expect more mistakes with noise or several people talking. Those times are for the words alone:
checking for speech and telling who speaks takes another 20 to 40 seconds for a recording this short. It told the European
languages from the others in all 32 sample recordings (English, Spanish, Urdu, Hindi). Spoken Urdu and Hindi are close:
set the language in Settings if one comes out in the other's script. An install made before `light` existed keeps the
model it has: choose `light` in Settings › Speech to text to switch.

`light`, `large-v3` and `turbo` download themselves the first time they are needed, checked by size and SHA-256 (a file of that
name in the folder that holds `runs/` is used instead when you have one). Set it in **Settings** (type *model* in *Find a setting*) or in the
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

## Text on pictures and scans

PaddleOCR's PP-OCRv6 small finder and reader (31 MB) find the lines and read Latin letters, on pages, screens, signs and
photos. They're downloaded the first time into `<home>/models/ocr` (`rust/vision/src/models.rs`). Each other script has a model of its own, downloaded the first time it's needed into `<home>/models/ocr-scripts`, pinned by revision, size and SHA-256 (`rust/vision/src/scripts.rs`).

| Model | For | Size | Licence |
|---|---|---|---|
| [PP-OCRv6 small](https://huggingface.co/PaddlePaddle/PP-OCRv6_small_rec_onnx) (PaddleOCR), a finder and a reader | Finding lines, and Latin letters | 31 MB | Apache-2.0 |
| [PP-OCRv5 mobile recognisers](https://huggingface.co/PaddlePaddle) (PaddleOCR) | Arabic script, Devanagari, Cyrillic, Greek, Korean, Thai, Tamil, Telugu, Chinese and Japanese | 8 to 17 MB each | Apache-2.0 |
| [Indic Tiny OCR](https://huggingface.co/sulabhkatiyar/indic-tiny-ocr) (Sulabh Katiyar, made from PP-OCRv5) | Punjabi in Gurmukhi | 22 MB | Apache-2.0 |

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

| Gemma 4 E2B (`google/gemma-4-E2B-it-qat-q4_0-gguf`, and what sees and hears from `onnx-community/gemma-4-E2B-it-ONNX`), only when you pick it | 3.4 GB, and 0.3 GB with the first picture or sound | The first answer after **Use Gemma 4**, or the first `media.ask` | Apache-2.0 (Google) |

- Pinned like every model here (revision, size, SHA-256), kept in Fusion's cache folder (`chat/`).
- **Gemma 4** is the larger choice: press **Use Gemma 4** in **Settings › AI**. It writes better, reads pictures and up
  to 30 seconds of sound, and needs about 5 GB of free memory. Workflows have it as **Ask Gemma** and in the decision nodes.
- It runs on candle (Metal on a Mac, else the CPU) behind a server only this computer can reach (127.0.0.1, a
  port picked at start, a key made for that run) that speaks the OpenAI chat API, tool calls included.
- It takes about 2.1 GB of memory while it's in use, 2.5 GB for a long question, and is let go when it hasn't been
  used for a while. On four cores it reads about 60 tokens a second and writes 8 to 14.
- It is small: fine for summaries, titles, tags and short answers; for Ask's longer research, or anything past
  8,000 tokens, set a larger model in **Settings › AI**. Picking any provider there (or setting a key) switches it
  off; picking `fusion` switches it back on. `FUSION_BUILTIN_AI=0` turns it off entirely.
- It makes no embeddings: meaning search keeps the built-in EmbeddingGemma 2.

- **Set up AI.** Wherever something needs a model and none is set (a summary, the graph's questions, a batch
  fix, *Better answer?*), a **Set up AI** button opens Settings › AI (`/settings?section=ai`) with the key field
  ready and a model already picked for the provider: `gpt-5-mini` (OpenAI), `claude-sonnet-5-5` (Anthropic),
  `openai/gpt-5-mini` (OpenRouter) or `qwen3:8b` (Ollama). Paste the key and click **Save**; change the model as
  you like. Picking another provider swaps in its model unless you typed one of your own.

  ![After Set up AI: Settings › AI with gpt-5-mini already picked for OpenAI, waiting for the key and Save](screenshots/brochure/setupaimodel.jpg)

- **More models.** **Settings › Search and chats › Models** adds more endpoints. Chats can then answer with several models, and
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

## Gender and feelings: how often they're right

Three small tables of weights ship inside Fusion (`rust/steps/assets`, 2 to 12 KB). Each reads a vector another model already
makes: CLIP's of a face, or the voiceprint's. A guess less sure than its line below is dropped, not asked about.

| Guess | Reads | Fitted on | Kept when | Right, when kept | Where it's weaker |
|---|---|---|---|---|---|
| Man's or woman's face | CLIP, the face straightened to 112 × 112 | FairFace, 13,900 faces (CC BY 4.0) | 80% sure or more: 83% of faces | 96.9% of 3,982 faces it hadn't seen | Black faces 93.9%, small children 87% to 92% |
| Man's or woman's voice | Voiceprint (CAM++) | FLEURS, 2,995 clips in 12 languages (CC BY 4.0), and CREMA-D, 364 clips of 91 actors (ODbL), cleaned as Fusion cleans sound | 80% sure or more: 86% of clips | 98.2%, each language and each actor tried without having been heard | German 77% (and unsure of half), Hindi 91%. Every other language 97% or more |
| How a face looks | CLIP, as above | CREMA-D, 2,339 clips of 91 actors (ODbL) | 60% sure or more: 17% of faces | 87%, on actors it hadn't seen | Actors' faces, not real life. It seldom says sad, angry or afraid |
| How a voice sounds | SenseVoice | Already part of Fusion | Whenever it names one | 16 of 18 on CREMA-D, out of 420 clips | It says nothing for most lines |

What a face or a voice looks and sounds like isn't who someone is or what they feel. The datasets call people men or women and
nothing else, so the guesses do too; answer **Something else** to say otherwise.

## Doing, places, names and signs: how often they're right

Each was measured on open files nobody tuned it on. "Right" is how many of the things Fusion says are so; "finds" is how much of
what's there it says. Where a model can't be sure, Fusion says nothing rather than guess.

| What | Measured on | Before | Now |
|---|---|---|---|
| What people are doing | 600 photos of 15 everyday activities | 74% right, finds 26% | **87% right**, finds 20% |
| Kind of place | 600 photos of 365 kinds of place | 66% right, finds 17% | **81% right**, finds 10% |
| Names in articles, English | Few-NERD, 2,000 sentences | 82% right, finds 86% | **91% right**, finds 84% |
| Names in messy posts, English | WNUT 2017 | 46% right, finds 64% | **74% right**, finds 54% |
| Names in German, Spanish, French | WikiANN | 46%, 93%, 95% right | **94%, 98%, 98% right**, finds 76%, 66%, 73% (91%, 78%, 77% before) |
| English words on street photos | TextOCR, 100 photos, words of 3 letters or more | 56% right, finds 59% | **88% right**, finds 76% |

- **What people are doing, and where:** CLIP and SigLIP 2 each look, and the two together have to be sure. An action is kept only where
  the object model sees a person. Most photos get neither. The labels these photos came with are strict (a cafe called a restaurant counts as
  wrong), so in use it's right a little more often.
- **Names:** rules pick out what may be a name, as before, and a small model reads the line and says whether it's one, and of what: a person, a place
  or an organization. One reads English; another reads Arabic, German, Spanish, French, Italian, Latvian, Dutch, Portuguese, Turkish and
  Chinese, and helps with languages neither was taught, such as Roman Urdu. Some of what counts as wrong in messy posts are names the
  people who made the test missed.
- **Signs:** see [Text on pictures and scans](#text-on-pictures-and-scans). On a photo, a word is kept only when the reader is sure of every letter.

**Look at older files** on To review looks again at what you had. Names are read again by themselves, once; those you confirmed or
corrected stay as they are.
