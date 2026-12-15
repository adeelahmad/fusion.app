//! The models Fusion uses on its own (SB): one entry each, with where it comes from, its size and SHA-256 when it is
//! downloaded, and its licence. A model downloaded here is pinned: a fixed revision or release, checked against the
//! size and SHA-256 below before it is put in place (`get`). A model file the user picks (the whisper model, the
//! translator folder) isn't listed: its licence is the user's choice.
//!
//! A model already on disk from before the pins (downloaded from a repository's main branch) is kept as it is, so
//! nothing the owner has is downloaded again or changed.

use std::path::{Path, PathBuf};

use crate::Result;

/// How a model reaches the computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Built into the binary.
    Inside,
    /// Downloaded on first use from this pinned URL, checked against `size` and `sha256`.
    Download {
        url: &'static str,
        size: u64,
        sha256: &'static str,
    },
    /// Downloaded on first use by its own code, which pins it (`pinned_in` says where).
    Elsewhere { pinned_in: &'static str },
}

/// One model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Model {
    /// A short name, stable (doctor and the docs use it).
    pub id: &'static str,
    /// What Fusion uses it for, in plain words.
    pub what: &'static str,
    /// The file name it is kept under.
    pub file: &'static str,
    pub source: Source,
    /// The licence, in plain words (SPDX id where there is one).
    pub licence: &'static str,
    pub licence_url: &'static str,
}

const HF_CAMPP: &str = "https://huggingface.co/csukuangfj/speaker-embedding-models/resolve/a8055d6daef723a6a4ecf4de233708575bf4994f/wespeaker_en_voxceleb_CAM%2B%2B.onnx";

/// FaceFusion's ONNX exports of the picture restorers and upscalers, at one revision.
const FF_REAL_ESRGAN_X2: &str = "https://huggingface.co/facefusion/models-3.0.0/resolve/728b9659bd9691bf32cbf7f61af478d94b7ba81e/real_esrgan_x2.onnx";
const FF_REAL_ESRGAN_X4: &str = "https://huggingface.co/facefusion/models-3.0.0/resolve/728b9659bd9691bf32cbf7f61af478d94b7ba81e/real_esrgan_x4.onnx";
const FF_GFPGAN: &str = "https://huggingface.co/facefusion/models-3.0.0/resolve/728b9659bd9691bf32cbf7f61af478d94b7ba81e/gfpgan_1.4.onnx";
const FF_CODEFORMER: &str = "https://huggingface.co/facefusion/models-3.0.0/resolve/728b9659bd9691bf32cbf7f61af478d94b7ba81e/codeformer.onnx";

/// Every model Fusion uses on its own.
pub const MODELS: &[Model] = &[
    Model {
        id: "silero-vad",
        what: "finding speech (voice activity)",
        file: "silero_vad.onnx",
        source: Source::Inside,
        licence: "MIT",
        licence_url: "https://github.com/snakers4/silero-vad/blob/master/LICENSE",
    },
    Model {
        id: "yunet",
        what: "finding faces in pictures",
        file: "face_detection_yunet_2026may.onnx",
        source: Source::Inside,
        licence: "MIT",
        licence_url: "https://github.com/opencv/opencv_zoo/blob/main/models/face_detection_yunet/LICENSE",
    },
    Model {
        id: "sface",
        what: "recognising faces (only once face recognition is turned on)",
        file: "face_recognition_sface_2021dec.onnx",
        source: Source::Download {
            url: "https://huggingface.co/opencv/face_recognition_sface/resolve/3d7082438a6e4551e840c9b2bb60b71e8da4b524/face_recognition_sface_2021dec.onnx",
            size: 38_696_353,
            sha256: "0ba9fbfa01b5270c96627c4ef784da859931e02f04419c829e83484087c34e79",
        },
        licence: "Apache-2.0",
        licence_url: "https://github.com/opencv/opencv_zoo/blob/main/models/face_recognition_sface/LICENSE",
    },
    Model {
        id: "clip-vision",
        what: "what a picture shows, for search by words and its tags (CLIP's picture half)",
        file: "clip-vision_model_quantized.onnx",
        source: Source::Download {
            url: "https://huggingface.co/Xenova/clip-vit-base-patch32/resolve/6b7c523703ae26e39be4b03774966f8571c7f523/onnx/vision_model_quantized.onnx",
            size: 89_117_001,
            sha256: "583fd1110a514667812fee7d684952aaf82a99b959760c8d7dca7e0ab9839299",
        },
        licence: "MIT (OpenAI's CLIP ViT-B/32, Xenova's ONNX export, quantized)",
        licence_url: "https://huggingface.co/openai/clip-vit-base-patch32",
    },
    Model {
        id: "clip-text",
        what: "search words and tags as CLIP reads them (CLIP's text half)",
        file: "clip-text_model_quantized.onnx",
        source: Source::Download {
            url: "https://huggingface.co/Xenova/clip-vit-base-patch32/resolve/6b7c523703ae26e39be4b03774966f8571c7f523/onnx/text_model_quantized.onnx",
            size: 64_504_507,
            sha256: "73baab855d406190da9faa498cfedf65f15cf309f4cc7385b7b032e6d08e5c3a",
        },
        licence: "MIT (OpenAI's CLIP ViT-B/32, Xenova's ONNX export, quantized)",
        licence_url: "https://huggingface.co/openai/clip-vit-base-patch32",
    },
    Model {
        id: "clip-tokenizer",
        what: "CLIP's word list",
        file: "clip-tokenizer.json",
        source: Source::Download {
            url: "https://huggingface.co/Xenova/clip-vit-base-patch32/resolve/6b7c523703ae26e39be4b03774966f8571c7f523/tokenizer.json",
            size: 2_224_119,
            sha256: "f7f3b7af117d467b58374797691a6438d3e6b9e9cef800dfd5dced7f697a90cd",
        },
        licence: "MIT (OpenAI's CLIP ViT-B/32, Xenova's ONNX export, quantized)",
        licence_url: "https://huggingface.co/openai/clip-vit-base-patch32",
    },
    Model {
        id: "real-esrgan-x2",
        what: "making pictures and video frames twice as large and sharper (image.upscale)",
        file: "real_esrgan_x2.onnx",
        source: Source::Download {
            url: FF_REAL_ESRGAN_X2,
            size: 69_552_244,
            sha256: "5be2d62ab3b0357986efb20a19638334c0e7a2a055ccbc52c77063da0482b3bb",
        },
        licence: "BSD-3-Clause (Real-ESRGAN x2plus by Xintao Wang et al., FaceFusion's ONNX export)",
        licence_url: "https://github.com/xinntao/Real-ESRGAN/blob/master/LICENSE",
    },
    Model {
        id: "real-esrgan-x4",
        what: "making pictures and video frames four times as large and sharper (image.upscale)",
        file: "real_esrgan_x4.onnx",
        source: Source::Download {
            url: FF_REAL_ESRGAN_X4,
            size: 69_539_503,
            sha256: "afa7fa42eed0315a3d7b2a54e79e4e44a672d3c0889c2828c4f84c9ab91edb0b",
        },
        licence: "BSD-3-Clause (Real-ESRGAN x4plus by Xintao Wang et al., FaceFusion's ONNX export)",
        licence_url: "https://github.com/xinntao/Real-ESRGAN/blob/master/LICENSE",
    },
    Model {
        id: "gfpgan-1.4",
        what: "restoring blurred or damaged faces in pictures (image.restore_faces, the default)",
        file: "gfpgan_1.4.onnx",
        source: Source::Download {
            url: FF_GFPGAN,
            size: 340_299_087,
            sha256: "accc4757b26bdb89b32b4d3500d4f79c9dff97c1dd7c7104bf9dcb95e3311385",
        },
        licence: "Apache-2.0 (GFPGAN v1.4 by Tencent ARC, FaceFusion's ONNX export; trained on FFHQ)",
        licence_url: "https://github.com/TencentARC/GFPGAN/blob/master/LICENSE",
    },
    Model {
        id: "codeformer",
        what: "restoring faces, only when picked in image.restore_faces (never the default)",
        file: "codeformer.onnx",
        source: Source::Download {
            url: FF_CODEFORMER,
            size: 376_951_650,
            sha256: "21710e7ab61c82683576c428e9c1b6fe1ed419586b7b39e394c3449c294b550f",
        },
        licence: "S-Lab License 1.0: non-commercial use only (CodeFormer by Shangchen Zhou et al.)",
        licence_url: "https://github.com/sczhou/CodeFormer/blob/master/LICENSE",
    },
    Model {
        id: "yolox",
        what: "everyday objects in pictures (people, cars, cups, laptops...: COCO's 80 kinds)",
        file: "object_detection_yolox_2022nov.onnx",
        source: Source::Download {
            url: "https://huggingface.co/opencv/object_detection_yolox/resolve/78c368f74ce73ee28fc7a1be418a598c71b58b52/object_detection_yolox_2022nov.onnx",
            size: 35_858_002,
            sha256: "c5c2d13e59ae883e6af3b45daea64af4833a4951c92d116ec270d9ddbe998063",
        },
        licence: "Apache-2.0 (Megvii's YOLOX-S, OpenCV's model zoo export)",
        licence_url: "https://github.com/opencv/opencv_zoo/blob/main/models/object_detection_yolox/LICENSE",
    },
    Model {
        id: "owlv2",
        what: "finding what you name in a picture (OWLv2, open vocabulary)",
        file: "owlv2-base-patch16-ensemble_quantized.onnx",
        source: Source::Download {
            url: "https://huggingface.co/Xenova/owlv2-base-patch16-ensemble/resolve/3e255bc9bf304b3358a8c1945c0a9514eefe7f10/onnx/model_quantized.onnx",
            size: 155_312_754,
            sha256: "af8d6a041e4114b06eafabb03047350c7b8f136670a3f8afc7e73c5a74c2b24b",
        },
        licence: "Apache-2.0 (Google's OWLv2 base/16 ensemble, Xenova's ONNX export, quantized)",
        licence_url: "https://huggingface.co/google/owlv2-base-patch16-ensemble",
    },
    Model {
        id: "owlv2-tokenizer",
        what: "OWLv2's word list",
        file: "owlv2-tokenizer.json",
        source: Source::Download {
            url: "https://huggingface.co/Xenova/owlv2-base-patch16-ensemble/resolve/3e255bc9bf304b3358a8c1945c0a9514eefe7f10/tokenizer.json",
            size: 2_224_254,
            sha256: "bbce3185c27ac4daf41ea2dfc864785bdcd1a42815e7646324af20edd671a578",
        },
        licence: "Apache-2.0 (Google's OWLv2 base/16 ensemble, Xenova's ONNX export, quantized)",
        licence_url: "https://huggingface.co/google/owlv2-base-patch16-ensemble",
    },
    Model {
        id: "florence-vision",
        what: "the picture side of Florence-2 (detailed captions, text and finding what you name)",
        file: "florence-2-base-ft-vision_encoder_quantized.onnx",
        source: Source::Download {
            url: "https://huggingface.co/onnx-community/Florence-2-base-ft/resolve/e88a44eaf3791a35eae0c5a47b3dbcd36e67eb6f/onnx/vision_encoder_quantized.onnx",
            size: 93_746_540,
            sha256: "3b79d54f23f666f731549db23cb070c35a979ce19cbd9720e90e67a78dc9768c",
        },
        licence: "MIT (Microsoft's Florence-2 base, fine-tuned; onnx-community's ONNX export, quantized)",
        licence_url: "https://huggingface.co/microsoft/Florence-2-base-ft",
    },
    Model {
        id: "florence-embed",
        what: "Florence-2's word vectors",
        file: "florence-2-base-ft-embed_tokens_quantized.onnx",
        source: Source::Download {
            url: "https://huggingface.co/onnx-community/Florence-2-base-ft/resolve/e88a44eaf3791a35eae0c5a47b3dbcd36e67eb6f/onnx/embed_tokens_quantized.onnx",
            size: 39_390_433,
            sha256: "6b2258db1c8ee9b160576ccde3cd3814d83a2edaed0dd1c6ca9ff3c38fa62214",
        },
        licence: "MIT (Microsoft's Florence-2 base, fine-tuned; onnx-community's ONNX export, quantized)",
        licence_url: "https://huggingface.co/microsoft/Florence-2-base-ft",
    },
    Model {
        id: "florence-encoder",
        what: "Florence-2's encoder",
        file: "florence-2-base-ft-encoder_model_quantized.onnx",
        source: Source::Download {
            url: "https://huggingface.co/onnx-community/Florence-2-base-ft/resolve/e88a44eaf3791a35eae0c5a47b3dbcd36e67eb6f/onnx/encoder_model_quantized.onnx",
            size: 43_651_493,
            sha256: "f4ad7a68f1fb875d3bcf735ea14a7021b7ba7e83baf7cf10289881b4ed6d9b85",
        },
        licence: "MIT (Microsoft's Florence-2 base, fine-tuned; onnx-community's ONNX export, quantized)",
        licence_url: "https://huggingface.co/microsoft/Florence-2-base-ft",
    },
    Model {
        id: "florence-decoder",
        what: "Florence-2's decoder (writes the words)",
        file: "florence-2-base-ft-decoder_model_quantized.onnx",
        source: Source::Download {
            url: "https://huggingface.co/onnx-community/Florence-2-base-ft/resolve/e88a44eaf3791a35eae0c5a47b3dbcd36e67eb6f/onnx/decoder_model_quantized.onnx",
            size: 97_760_937,
            sha256: "c529b26bafce2ee76f886f3a0e374bb646b07a6d8b7640fd8a50d7a48843dd67",
        },
        licence: "MIT (Microsoft's Florence-2 base, fine-tuned; onnx-community's ONNX export, quantized)",
        licence_url: "https://huggingface.co/microsoft/Florence-2-base-ft",
    },
    Model {
        id: "florence-tokenizer",
        what: "Florence-2's word list",
        file: "florence-2-base-ft-tokenizer.json",
        source: Source::Download {
            url: "https://huggingface.co/onnx-community/Florence-2-base-ft/resolve/e88a44eaf3791a35eae0c5a47b3dbcd36e67eb6f/tokenizer.json",
            size: 2_297_961,
            sha256: "d69dcdb2323e124ac4f800cb9863ddccea0d7bb11e16125e8df3bd60f2f8aeac",
        },
        licence: "MIT (Microsoft's Florence-2 base, fine-tuned; onnx-community's ONNX export, quantized)",
        licence_url: "https://huggingface.co/microsoft/Florence-2-base-ft",
    },
    Model {
        id: "nsfw-vit",
        what: "whether a picture shows nudity (to flag it or keep it out of a dataset)",
        file: "vit-base-nsfw-detector_quantized.onnx",
        source: Source::Download {
            url: "https://huggingface.co/AdamCodd/vit-base-nsfw-detector/resolve/8587de998f441aac03fdd57a85d2e4cb808c7d64/onnx/model_quantized.onnx",
            size: 88_500_985,
            sha256: "432763a6899ebc418c55f784b98f90565e5fc694c778d2ffcb0294b12f6a7404",
        },
        licence: "Apache-2.0 (AdamCodd's ViT NSFW detector, quantized ONNX)",
        licence_url: "https://huggingface.co/AdamCodd/vit-base-nsfw-detector",
    },
    Model {
        id: "vitpose",
        what: "body pose: 17 points (shoulders, elbows, knees...) on each person found in a picture (image.pose)",
        file: "vitpose-base-simple_quantized.onnx",
        source: Source::Download {
            url: "https://huggingface.co/onnx-community/vitpose-base-simple/resolve/bbebbddd612af2728539103dd5b903a4f5a2da4c/onnx/model_quantized.onnx",
            size: 87_479_939,
            sha256: "688e70371392881176137988f3fec3e0e8da80a24ea5a82f6be3c77254db6df3",
        },
        licence: "Apache-2.0 (ViTPose base by Yufei Xu et al., onnx-community's ONNX export, quantized; trained on COCO)",
        licence_url: "https://huggingface.co/usyd-community/vitpose-base-simple",
    },
    Model {
        id: "gaze",
        what: "where a face is looking (gaze direction, image.gaze); never who the person is or anything about them",
        file: "mobileone_s0_gaze.onnx",
        source: Source::Download {
            url: "https://github.com/yakhyo/gaze-estimation/releases/download/weights/mobileone_s0_gaze.onnx",
            size: 4_974_521,
            sha256: "8b4fdc4e3da44733c9a82e7776b411e4a39f94e8e285aee0fc85a548a55f7d9f",
        },
        licence: "MIT code and weights (MobileGaze MobileOne-S0 by Yakhyokhuja Valikhujaev); trained on Gaze360, a \
                  dataset for research use: for personal, non-commercial use",
        licence_url: "https://github.com/yakhyo/gaze-estimation/blob/main/LICENSE",
    },
    Model {
        id: "slimsam-encoder",
        what: "the picture side of Segment Anything (SlimSAM): cut-outs of what is in a picture (image.masks)",
        file: "slimsam-77-uniform-vision_encoder_quantized.onnx",
        source: Source::Download {
            url: "https://huggingface.co/Xenova/slimsam-77-uniform/resolve/5850ab45f587c112167512ffef949107115e26a0/onnx/vision_encoder_quantized.onnx",
            size: 8_882_165,
            sha256: "cce23c7b2e5d4f330932738fb67ba518e04b0d99ccdd1cccd22a7da4e01f2971",
        },
        licence: "Apache-2.0 (SlimSAM-77 by Zigeng Chen et al., pruned from Meta's Segment Anything; Xenova's ONNX \
                  export, quantized)",
        licence_url: "https://huggingface.co/Zigeng/SlimSAM-uniform-77",
    },
    Model {
        id: "slimsam-decoder",
        what: "Segment Anything's mask decoder (SlimSAM): turns a point on a thing into its outline",
        file: "slimsam-77-uniform-prompt_encoder_mask_decoder_quantized.onnx",
        source: Source::Download {
            url: "https://huggingface.co/Xenova/slimsam-77-uniform/resolve/5850ab45f587c112167512ffef949107115e26a0/onnx/prompt_encoder_mask_decoder_quantized.onnx",
            size: 4_903_810,
            sha256: "cb90b279f549d2cab7fd6e20c38522438c65d84bdcca3d2a764cff7d857fdce2",
        },
        licence: "Apache-2.0 (SlimSAM-77 by Zigeng Chen et al., pruned from Meta's Segment Anything; Xenova's ONNX \
                  export, quantized)",
        licence_url: "https://huggingface.co/Zigeng/SlimSAM-uniform-77",
    },
    Model {
        id: "clap-audio",
        what: "what a sound is (dog barking, applause, rain, music...), for sound search and sound tags (CLAP's audio \
               half, sound.embed)",
        file: "clap-htsat-unfused-audio_model_quantized.onnx",
        source: Source::Download {
            url: "https://huggingface.co/Xenova/clap-htsat-unfused/resolve/c28f2883575e590e04d3146ff0713c2448d691ba/onnx/audio_model_quantized.onnx",
            size: 34_301_667,
            sha256: "3fcff2c8824e7bcb83a983f2a49edab3b60cbcf4872ac70efee517355173bd1f",
        },
        licence: "Apache-2.0 (LAION's CLAP HTSAT unfused, Xenova's ONNX export, quantized)",
        licence_url: "https://huggingface.co/laion/clap-htsat-unfused",
    },
    Model {
        id: "clap-text",
        what: "search words and sound tags as CLAP reads them (CLAP's text half)",
        file: "clap-htsat-unfused-text_model_quantized.onnx",
        source: Source::Download {
            url: "https://huggingface.co/Xenova/clap-htsat-unfused/resolve/c28f2883575e590e04d3146ff0713c2448d691ba/onnx/text_model_quantized.onnx",
            size: 126_603_263,
            sha256: "1a3df8b197e249816e08415fd040434c44762b2eea7eb7bf8a48a0f0bf3c14e5",
        },
        licence: "Apache-2.0 (LAION's CLAP HTSAT unfused, Xenova's ONNX export, quantized)",
        licence_url: "https://huggingface.co/laion/clap-htsat-unfused",
    },
    Model {
        id: "clap-tokenizer",
        what: "CLAP's word list",
        file: "clap-htsat-unfused-tokenizer.json",
        source: Source::Download {
            url: "https://huggingface.co/Xenova/clap-htsat-unfused/resolve/c28f2883575e590e04d3146ff0713c2448d691ba/tokenizer.json",
            size: 2_108_774,
            sha256: "dc239041d98de27ffc3975473a1a23e3db4c937b23c138c38bbc66588bd247e5",
        },
        licence: "Apache-2.0 (LAION's CLAP HTSAT unfused, Xenova's ONNX export, quantized)",
        licence_url: "https://huggingface.co/laion/clap-htsat-unfused",
    },
    Model {
        id: "campplus-voxceleb",
        what: "voiceprints (who is speaking)",
        file: "wespeaker_en_voxceleb_CAM++.onnx",
        source: Source::Download {
            url: HF_CAMPP,
            size: 29_281_636,
            sha256: "7acd352a0372de23ce49379b02864833b7f3f501b4ea25248fc977389f08e5fc",
        },
        licence: "CC-BY-4.0 (WeSpeaker's model trained on VoxCeleb)",
        licence_url: "https://github.com/wenet-e2e/wespeaker/blob/master/docs/pretrained.md",
    },
    Model {
        id: "gtcrn",
        what: "light noise removal",
        file: "gtcrn_simple.onnx",
        source: Source::Download {
            url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/speech-enhancement-models/gtcrn_simple.onnx",
            size: 535_638,
            sha256: "e77603ac0c23dac3227dd2d7135b3a585cbee2679048aecfa886657d3ae1b534",
        },
        licence: "MIT",
        licence_url: "https://github.com/Xiaobin-Rong/gtcrn/blob/main/LICENSE",
    },
    Model {
        id: "sensevoice",
        what: "line tags (language, events) and a second transcription",
        file: "model.int8.onnx",
        source: Source::Download {
            url: "https://huggingface.co/csukuangfj/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17/resolve/2365baeacb507f821a0c8120fcee3d484dba7a07/model.int8.onnx",
            size: 239_233_841,
            sha256: "c71f0ce00bec95b07744e116345e33d8cbbe08cef896382cf907bf4b51a2cd51",
        },
        licence: "FunASR Model Licence 1.1 (use allowed, with attribution)",
        licence_url: "https://github.com/modelscope/FunASR/blob/main/MODEL_LICENSE",
    },
    Model {
        id: "sensevoice-tokens",
        what: "SenseVoice's word list",
        file: "tokens.txt",
        source: Source::Download {
            url: "https://huggingface.co/csukuangfj/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17/resolve/2365baeacb507f821a0c8120fcee3d484dba7a07/tokens.txt",
            size: 315_894,
            sha256: "f449eb28dc567533d7fa59be34e2abca8784f771850c78a47fb731a31429a1dc",
        },
        licence: "FunASR Model Licence 1.1 (use allowed, with attribution)",
        licence_url: "https://github.com/modelscope/FunASR/blob/main/MODEL_LICENSE",
    },
    Model {
        id: "embeddinggemma-2",
        what: "search by meaning (local embeddings, the default)",
        file: "embeddinggemma-2-ONNX onnx/model_quantized.onnx (8-bit, 314 MB)",
        source: Source::Elsewhere {
            pinned_in: "fusion-ml textembed (commit, size and SHA-256 per file)",
        },
        licence: "Apache-2.0",
        licence_url: "https://ai.google.dev/gemma/docs/gemma_4_license",
    },
    Model {
        id: "minilm-multilingual",
        what: "search by meaning (local embeddings)",
        file: "paraphrase-multilingual-MiniLM-L12-v2-onnx-Q",
        source: Source::Elsewhere {
            pinned_in: "fusion-ml textembed (Hugging Face cache, Python fastembed's layout)",
        },
        licence: "Apache-2.0",
        licence_url: "https://huggingface.co/Qdrant/paraphrase-multilingual-MiniLM-L12-v2-onnx-Q",
    },
    Model {
        id: "inavamos",
        what: "telling speech from music (classify)",
        file: "ssl-vad-music2vec, ssl-music-detection-music2vec",
        source: Source::Elsewhere {
            pinned_in: "fusion-candle-models inavamos (revision and SHA-256 per file)",
        },
        licence: "Pantagruel research licence: non-commercial research use only",
        licence_url: "https://huggingface.co/ina-foss/ssl-vad-music2vec/blob/main/LICENSE.md",
    },
];

/// The model called `id`.
pub fn model(id: &str) -> Option<&'static Model> {
    MODELS.iter().find(|m| m.id == id)
}

/// A downloaded model at `dest`: kept when it's already there (at least `min_bytes` long, as before the pins),
/// else downloaded from its pinned URL and checked. Err for a model that isn't downloaded here.
pub fn get(id: &str, dest: &Path, min_bytes: u64, log: &dyn Fn(&str)) -> Result<PathBuf> {
    let Some(Model {
        source: Source::Download { url, size, sha256 },
        ..
    }) = model(id)
    else {
        return Err(crate::MlError(format!(
            "{id} isn't a model Fusion downloads"
        )));
    };
    if dest
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() >= min_bytes)
    {
        return Ok(dest.to_path_buf());
    }
    crate::fetch::fetch_checked(url, dest, Some((*size, sha256)), log)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_model_has_a_licence_and_every_download_is_pinned() {
        let mut ids = std::collections::BTreeSet::new();
        for m in MODELS {
            assert!(ids.insert(m.id), "{} twice", m.id);
            assert!(
                !m.licence.is_empty() && m.licence_url.starts_with("https://"),
                "{}",
                m.id
            );
            if let Source::Download { url, size, sha256 } = m.source {
                assert!(url.starts_with("https://"), "{}", m.id);
                assert!(!url.contains("/resolve/main/"), "{} follows a branch", m.id);
                assert!(size > 0 && sha256.len() == 64, "{}", m.id);
                assert!(sha256.bytes().all(|b| b.is_ascii_hexdigit()), "{}", m.id);
            }
        }
    }

    #[test]
    fn a_model_already_there_is_kept_and_an_unknown_one_is_refused() {
        let base = std::env::var_os("TMPDIR").map_or_else(std::env::temp_dir, PathBuf::from);
        let dir = base.join(format!("models-{:x}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let f = dir.join("gtcrn_simple.onnx");
        let _ = std::fs::write(&f, vec![0u8; 2000]);
        assert_eq!(get("gtcrn", &f, 1000, &|_| {}).ok(), Some(f.clone()));
        assert!(get("silero-vad", &f, 1, &|_| {}).is_err());
        assert!(get("nope", &f, 1, &|_| {}).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
