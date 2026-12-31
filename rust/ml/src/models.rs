//! The models Fusion uses on its own (SB): one entry each, with where it comes from, its size and SHA-256 when it is
//! downloaded, and its licence. A model downloaded here is pinned: a fixed revision or release, checked against the
//! size and SHA-256 below before it is put in place (`get`). A model file the user picks (a whisper model of
//! their own, the translator folder) isn't listed: its licence is the user's choice.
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
        id: "siglip2-vision",
        what: "a second look at what people are doing and where they are (SigLIP 2's picture half)",
        file: "siglip2-base-patch16-224-vision_quantized.onnx",
        source: Source::Download {
            url: "https://huggingface.co/onnx-community/siglip2-base-patch16-224-ONNX/resolve/dedd1e35000301332db9d8d769b3c0f9d5af72ad/onnx/vision_model_quantized.onnx",
            size: 94_553_333,
            sha256: "5f2b401c1a4fc095702a5d45348e17ad46c4f87064085365b43c6e8eaa5c0070",
        },
        licence: "Apache-2.0 (Google's SigLIP 2, onnx-community's ONNX export, quantized)",
        licence_url: "https://huggingface.co/google/siglip2-base-patch16-224",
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
        id: "whisper-large-v3",
        what: "transcription, the default (`model: large-v3`)",
        file: "ggml-large-v3.bin",
        source: Source::Download {
            url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-large-v3.bin",
            size: 3_095_033_483,
            sha256: "64d182b440b98d5203c4f9bd541544d84c605196c4f7b845dfa11fb23594d1e2",
        },
        licence: "MIT (OpenAI's Whisper large-v3, whisper.cpp's conversion)",
        licence_url: "https://github.com/openai/whisper/blob/main/LICENSE",
    },
    Model {
        id: "whisper-turbo",
        what: "transcription, faster (`model: turbo`)",
        file: "ggml-large-v3-turbo.bin",
        source: Source::Download {
            url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-large-v3-turbo.bin",
            size: 1_624_555_275,
            sha256: "1fc70f774d38eb169993ac391eea357ef47c88757ef72ee5943879b7e8e2bc69",
        },
        licence: "MIT (OpenAI's Whisper large-v3-turbo, whisper.cpp's conversion)",
        licence_url: "https://github.com/openai/whisper/blob/main/LICENSE",
    },
    Model {
        id: "whisper-light",
        what: "telling languages apart for `model: light`, what a new install picks without a graphics chip",
        file: "light.bin",
        source: Source::Download {
            url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-base-q5_1.bin",
            size: 59_707_625,
            sha256: "422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898",
        },
        licence: "MIT (OpenAI's Whisper base, whisper.cpp's conversion, 5-bit)",
        licence_url: "https://github.com/openai/whisper/blob/main/LICENSE",
    },
    Model {
        id: "whisper-light-others",
        what: "transcription with `model: light` in the languages Parakeet doesn't know",
        file: "ggml-large-v3-turbo-q5_0.bin",
        source: Source::Download {
            url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-large-v3-turbo-q5_0.bin",
            size: 574_041_195,
            sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
        },
        licence: "MIT (OpenAI's Whisper large-v3-turbo, whisper.cpp's conversion, 5-bit)",
        licence_url: "https://github.com/openai/whisper/blob/main/LICENSE",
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
        id: "embeddinggemma-2-media",
        what: "pictures, videos and sounds by meaning (media.embed, search everything)",
        file: "embeddinggemma-2-ONNX, the parts that see and hear",
        source: Source::Elsewhere {
            pinned_in: "fusion-ml gemma (commit, size and SHA-256 per file)",
        },
        licence: "Apache-2.0",
        licence_url: "https://ai.google.dev/gemma/docs/gemma_4_license",
    },
    Model {
        id: "embeddinggemma-300m",
        what: "search by meaning, an extra index for texts only",
        file: "embeddinggemma-300m-ONNX (8-bit)",
        source: Source::Elsewhere {
            pinned_in: "fusion-ml textembed (commit, size and SHA-256 per file)",
        },
        licence: "Gemma Terms of Use (Google)",
        licence_url: "https://ai.google.dev/gemma/terms",
    },
    Model {
        id: "phonon-31m-en",
        what: "text read aloud in English by five more voices (text.speak)",
        file: "phonon_int8.litertlm (8-bit, 87 MB, the parts a voice needs)",
        source: Source::Elsewhere {
            pinned_in: "fusion-ml pocket (commit, place, size and SHA-256 per part)",
        },
        licence: "Apache-2.0 (Gradium)",
        licence_url: "https://huggingface.co/litert-community/phonon-31m-en",
    },
    Model {
        id: "kokoro-82m",
        what: "text read aloud in English, Chinese, Hindi and Japanese (text.speak, voice chat)",
        file: "kokoro-int8-multi-lang-v1_0 (8-bit, 157 MB)",
        source: Source::Elsewhere {
            pinned_in: "fusion-ml speech (commit, size and SHA-256 per file)",
        },
        licence: "Apache-2.0 (hexgrad's Kokoro)",
        licence_url: "https://huggingface.co/hexgrad/Kokoro-82M",
    },
    Model {
        id: "pocket-tts",
        what: "text read aloud in French, German, Spanish, Italian, Portuguese, Dutch and English (text.speak, voice chat)",
        file: "parts of pocket_tts_int8.litertlm (8-bit, about 125 MB for a language)",
        source: Source::Elsewhere {
            pinned_in: "fusion-ml pocket (commit, byte range and SHA-256 per part)",
        },
        licence: "CC BY 4.0 (Kyutai's Pocket TTS)",
        licence_url: "https://huggingface.co/kyutai/pocket-tts",
    },
    Model {
        id: "zonos3-mini",
        what: "text read aloud in Punjabi and Urdu, and in your own voice (text.speak, voice chat)",
        file: "gguf/backbone-ptq.gguf and zac-keep2.gguf (4 and 8-bit, 1.1 GB); spk-encoder.gguf (45 MB) for your own voice",
        source: Source::Elsewhere {
            pinned_in: "fusion-ml zonos (revision, size and SHA-256 per file)",
        },
        licence: "Apache-2.0 (Zyphra's ZONOS3-Mini and ZAC-1)",
        licence_url: "https://huggingface.co/Zyphra/ZONOS3-Mini",
    },
    Model {
        id: "mecab-ipadic",
        what: "how Japanese kanji are read, for Kokoro's Japanese voices (text.speak, voice chat)",
        file: "ipadic-1.0.0.tar.gz (13 MB)",
        source: Source::Elsewhere {
            pinned_in: "fusion-ml japanese (size and SHA-256)",
        },
        licence: "IPADIC's own licence (NAIST, permissive)",
        licence_url: "https://pypi.org/project/ipadic/",
    },
    Model {
        id: "parakeet-tdt-0.6b-v3",
        what: "speech to text, 25 European languages (asr.parakeet)",
        file: "sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8 (8-bit, 670 MB)",
        source: Source::Elsewhere {
            pinned_in: "fusion-ml parakeet (commit, size and SHA-256 per file)",
        },
        licence: "CC-BY-4.0 (NVIDIA)",
        licence_url: "https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3",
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
    // Google's MediaPipe models (ADR-135), as .tflite files and bundles turned into ONNX in memory
    Model {
        id: "mp-hands",
        what: "hands in pictures: 21 points on each, left or right, and eight gestures (image.hands)",
        file: "gesture_recognizer.task",
        source: Source::Download {
            url: "https://huggingface.co/litert-community/MediaPipe-GestureRecognizer/resolve/cdc67a52ca3c423d75bb32c5e636a94a2163cf73/gesture_recognizer.task",
            size: 8_373_440,
            sha256: "97952348cf6a6a4915c2ea1496b4b37ebabc50cbbf80571435643c455f2b0482",
        },
        licence: "Apache-2.0 (Google's MediaPipe)",
        licence_url: "https://huggingface.co/litert-community/MediaPipe-GestureRecognizer",
    },
    Model {
        id: "mp-face",
        what: "faces as a mesh: 478 points, how the head is turned and, when asked, how far each part is moved (image.face_mesh)",
        file: "face_landmarker.task",
        source: Source::Download {
            url: "https://huggingface.co/litert-community/MediaPipe-FaceLandmarker/resolve/cfb66f449dc5cb9f8dada3d52174d4cdae1c9ef1/face_landmarker.task",
            size: 3_758_596,
            sha256: "64184e229b263107bc2b804c6625db1341ff2bb731874b0bcc2fe6544e0bc9ff",
        },
        licence: "Apache-2.0 (Google's MediaPipe)",
        licence_url: "https://huggingface.co/litert-community/MediaPipe-FaceLandmarker",
    },
    Model {
        id: "mp-face-full",
        what: "finding faces up to about five metres away (image.face_boxes)",
        file: "blaze_face_full_range.tflite",
        source: Source::Download {
            url: "https://huggingface.co/litert-community/MediaPipe-FaceDetector-BlazeFace-Full-Range/resolve/6bc74b6a14695b84caafcfb763b14ee633f02f60/blaze_face_full_range.tflite",
            size: 1_083_786,
            sha256: "3698b18f063835bc609069ef052228fbe86d9c9a6dc8dcb7c7c2d69aed2b181b",
        },
        licence: "Apache-2.0 (Google's MediaPipe)",
        licence_url: "https://huggingface.co/litert-community/MediaPipe-FaceDetector-BlazeFace-Full-Range",
    },
    Model {
        id: "mp-face-full-sparse",
        what: "finding faces up to about five metres away, smaller and quicker (image.face_boxes)",
        file: "blaze_face_full_range_sparse.tflite",
        source: Source::Download {
            url: "https://huggingface.co/litert-community/MediaPipe-FaceDetector-BlazeFace-Full-Range-Sparse/resolve/06e2fd00dfe029e84b5bf1caa23e0c4c542e83e7/blaze_face_full_range_sparse.tflite",
            size: 676_746,
            sha256: "2c3728e6da56f21e21a320433396fb06d40d9088f2247c05e5635a688d45dfe1",
        },
        licence: "Apache-2.0 (Google's MediaPipe)",
        licence_url: "https://huggingface.co/litert-community/MediaPipe-FaceDetector-BlazeFace-Full-Range-Sparse",
    },
    Model {
        id: "mp-pose-lite",
        what: "bodies in 3D: 33 points on each and a cut-out, the quickest (image.pose3d)",
        file: "pose_landmarker_lite.task",
        source: Source::Download {
            url: "https://huggingface.co/litert-community/MediaPipe-PoseLandmarker-Lite/resolve/105f65fd3484e46a25fe517a3722932d4392083c/pose_landmarker_lite.task",
            size: 5_777_746,
            sha256: "59929e1d1ee95287735ddd833b19cf4ac46d29bc7afddbbf6753c459690d574a",
        },
        licence: "Apache-2.0 (Google's MediaPipe)",
        licence_url: "https://huggingface.co/litert-community/MediaPipe-PoseLandmarker-Lite",
    },
    Model {
        id: "mp-pose-full",
        what: "bodies in 3D: 33 points on each and a cut-out (image.pose3d)",
        file: "pose_landmarker_full.task",
        source: Source::Download {
            url: "https://huggingface.co/litert-community/MediaPipe-PoseLandmarker-Full/resolve/e356612f3ba14ec42a14f14d0d7d0a14d450de59/pose_landmarker_full.task",
            size: 9_398_198,
            sha256: "4eaa5eb7a98365221087693fcc286334cf0858e2eb6e15b506aa4a7ecdcec4ad",
        },
        licence: "Apache-2.0 (Google's MediaPipe)",
        licence_url: "https://huggingface.co/litert-community/MediaPipe-PoseLandmarker-Full",
    },
    Model {
        id: "mp-pose-heavy",
        what: "bodies in 3D: 33 points on each and a cut-out, the most exact (image.pose3d)",
        file: "pose_landmarker_heavy.task",
        source: Source::Download {
            url: "https://huggingface.co/litert-community/MediaPipe-PoseLandmarker-Heavy/resolve/8a9deee6a176119dbaf22006b4a1db71fd889d82/pose_landmarker_heavy.task",
            size: 30_664_242,
            sha256: "64437af838a65d18e5ba7a0d39b465540069bc8aae8308de3e318aad31fcbc7b",
        },
        licence: "Apache-2.0 (Google's MediaPipe)",
        licence_url: "https://huggingface.co/litert-community/MediaPipe-PoseLandmarker-Heavy",
    },
    Model {
        id: "mp-classes-lite0",
        what: "what a picture shows, of 1,000 things (image.classify)",
        file: "efficientnet_lite0_float32.tflite",
        source: Source::Download {
            url: "https://huggingface.co/litert-community/MediaPipe-ImageClassifier-EfficientNet-Lite0/resolve/a41ac2f251fb8f9e1f0d8cc12eea427d1c379cbc/efficientnet_lite0_float32.tflite",
            size: 18_582_189,
            sha256: "6c7ab0a6e5dcbf38a8c33b960996a55a3b4300b36a018c4545801de3a3c8bde0",
        },
        licence: "Apache-2.0 (Google's EfficientNet-Lite)",
        licence_url: "https://huggingface.co/litert-community/MediaPipe-ImageClassifier-EfficientNet-Lite0",
    },
    Model {
        id: "mp-classes-lite2",
        what: "what a picture shows, of 1,000 things, better and slower (image.classify)",
        file: "efficientnet_lite2_float32.tflite",
        source: Source::Download {
            url: "https://huggingface.co/litert-community/MediaPipe-ImageClassifier-EfficientNet-Lite2/resolve/12e1bd15b84d3c4d69066c85c5bca3fb7572c921/efficientnet_lite2_float32.tflite",
            size: 24_325_765,
            sha256: "94b6c84a5d6de20f932558de213b50e0338dcc06ab83d8d64b12128a476b4b83",
        },
        licence: "Apache-2.0 (Google's EfficientNet-Lite)",
        licence_url: "https://huggingface.co/litert-community/MediaPipe-ImageClassifier-EfficientNet-Lite2",
    },
    Model {
        id: "mp-embed-small",
        what: "a picture as a vector for look-alikes (image.look)",
        file: "mobilenet_v3_small.tflite",
        source: Source::Download {
            url: "https://huggingface.co/litert-community/MediaPipe-ImageEmbedder-MobileNet-V3-Small/resolve/45a8f4237a3175e9d580be1e267b10681f323813/mobilenet_v3_small.tflite",
            size: 4_117_670,
            sha256: "bbbb4c51a55a53905af1daec995ca1aae355046f8839bb8c9f5ce9271394bc40",
        },
        licence: "Apache-2.0 (Google's MobileNetV3)",
        licence_url: "https://huggingface.co/litert-community/MediaPipe-ImageEmbedder-MobileNet-V3-Small",
    },
    Model {
        id: "mp-embed-large",
        what: "a picture as a vector for look-alikes, better and slower (image.look)",
        file: "mobilenet_v3_large.tflite",
        source: Source::Download {
            url: "https://huggingface.co/litert-community/MediaPipe-ImageEmbedder-MobileNet-V3-Large/resolve/c9f46d7bfe7977c7fc0ecf5fe45679fac09f410e/mobilenet_v3_large.tflite",
            size: 10_889_458,
            sha256: "11af3c560dfeed7737cb4c03c23bf52a8403020784192d4dea0b74862a12828d",
        },
        licence: "Apache-2.0 (Google's MobileNetV3)",
        licence_url: "https://huggingface.co/litert-community/MediaPipe-ImageEmbedder-MobileNet-V3-Large",
    },
    Model {
        id: "mp-people",
        what: "people cut out from what is behind them (image.cutout)",
        file: "selfie_segmenter.tflite",
        source: Source::Download {
            url: "https://huggingface.co/litert-community/MediaPipe-ImageSegmenter-Selfie-Square/resolve/051d3732aad8fd018433520029e00ade7463aaea/selfie_segmenter.tflite",
            size: 249_537,
            sha256: "191ac9529ae506ee0beefa6b2c945a172dab9d07d1e802a290a4e4038226658b",
        },
        licence: "Apache-2.0 (Google's MediaPipe)",
        licence_url: "https://huggingface.co/litert-community/MediaPipe-ImageSegmenter-Selfie-Square",
    },
    Model {
        id: "mp-people-wide",
        what: "people cut out from what is behind them, for wide pictures (image.cutout)",
        file: "selfie_segmenter_landscape.tflite",
        source: Source::Download {
            url: "https://huggingface.co/litert-community/MediaPipe-ImageSegmenter-Selfie-Landscape/resolve/f04c07a5598479d0b03c796c0806329e9fab4082/selfie_segmenter_landscape.tflite",
            size: 250_177,
            sha256: "490e9ea734313e0de10fa0cd9e3c6133e36ea4db2b7a49bde9ef019f72796b8e",
        },
        licence: "Apache-2.0 (Google's MediaPipe)",
        licence_url: "https://huggingface.co/litert-community/MediaPipe-ImageSegmenter-Selfie-Landscape",
    },
    Model {
        id: "mp-parts",
        what: "hair, skin, clothes and accessories cut out (image.cutout)",
        file: "selfie_multiclass_256x256.tflite",
        source: Source::Download {
            url: "https://huggingface.co/litert-community/MediaPipe-ImageSegmenter-Selfie-Multiclass/resolve/c7b7e9e0f1e73c10a12114379077b5257e60c25c/selfie_multiclass_256x256.tflite",
            size: 16_371_837,
            sha256: "c6748b1253a99067ef71f7e26ca71096cd449baefa8f101900ea23016507e0e0",
        },
        licence: "Apache-2.0 (Google's MediaPipe)",
        licence_url: "https://huggingface.co/litert-community/MediaPipe-ImageSegmenter-Selfie-Multiclass",
    },
    Model {
        id: "mp-hair",
        what: "hair cut out (image.cutout)",
        file: "hair_segmenter.tflite",
        source: Source::Download {
            url: "https://huggingface.co/litert-community/MediaPipe-ImageSegmenter-Hair/resolve/636ae705ff62db7fcdb8af27b19abb8ffc168f34/hair_segmenter.tflite",
            size: 781_618,
            sha256: "2628cf3ce5f695f604cbea2841e00befcaa3624bf80caf3664bef2656d59bf84",
        },
        licence: "Apache-2.0 (Google's MediaPipe)",
        licence_url: "https://huggingface.co/litert-community/MediaPipe-ImageSegmenter-Hair",
    },
    Model {
        id: "mp-things",
        what: "twenty everyday things cut out (image.cutout)",
        file: "deeplab_v3.tflite",
        source: Source::Download {
            url: "https://huggingface.co/litert-community/MediaPipe-ImageSegmenter-DeepLab-V3/resolve/739202fd92e4a822ba439afe91bdf69254227d94/deeplab_v3.tflite",
            size: 2_780_176,
            sha256: "ff36e24d40547fe9e645e2f4e8745d1876d6e38b332d39a82f0bf0f5d1d561b3",
        },
        licence: "Apache-2.0 (Google's DeepLab-V3)",
        licence_url: "https://huggingface.co/litert-community/MediaPipe-ImageSegmenter-DeepLab-V3",
    },
    Model {
        id: "mp-touch",
        what: "the thing under a stroke cut out (image.touch)",
        file: "interactive_segmentation.task",
        source: Source::Download {
            url: "https://huggingface.co/litert-community/MediaPipe-InteractiveSegmenter-MagicTouch/resolve/61de3ef0dcf18e1ad21636bb206439dff5cf516d/interactive_segmentation.task",
            size: 30_525_312,
            sha256: "38431bc66b883404e8397f74c3579404315b9b52b04a46c6346fe906a7309b03",
        },
        licence: "Apache-2.0 (Google's MagicTouch)",
        licence_url: "https://huggingface.co/litert-community/MediaPipe-InteractiveSegmenter-MagicTouch",
    },
    Model {
        id: "mp-tracker",
        what: "a cut-out followed through a video (objects.follow)",
        file: "edgetam_S512_m2_fp16.task",
        source: Source::Download {
            url: "https://huggingface.co/litert-community/MediaPipe-MaskTracker-EdgeTAM/resolve/c9daf43c6af40a0670c414c0173218f5c67d0ab5/edgetam_S512_m2_fp16.task",
            size: 36_718_439,
            sha256: "7db57811cc546e85f6437bf84f99b32ed9d01da563e202fd9148124246aa8c5e",
        },
        licence: "Apache-2.0 (Meta's EdgeTAM, converted by Google)",
        licence_url: "https://huggingface.co/litert-community/MediaPipe-MaskTracker-EdgeTAM",
    },
    Model {
        id: "mp-tracker-quick",
        what: "a cut-out followed in a live camera (Capture › Live)",
        file: "edgetam_S256_m2_fp16.task",
        source: Source::Download {
            url: "https://huggingface.co/litert-community/MediaPipe-MaskTracker-EdgeTAM/resolve/c9daf43c6af40a0670c414c0173218f5c67d0ab5/edgetam_S256_m2_fp16.task",
            size: 34_475_303,
            sha256: "96d3b494082c7a36940cab7bbd49f0a65b02969489bdf65b35bd0efcd0a8ed6a",
        },
        licence: "Apache-2.0 (Meta's EdgeTAM, converted by Google)",
        licence_url: "https://huggingface.co/litert-community/MediaPipe-MaskTracker-EdgeTAM",
    },
    Model {
        id: "mp-rfdetr",
        what: "everyday objects with their boxes, better on small and crowded things (image.detect)",
        file: "rfdetr_nano_gpu_384_q100_fp16.tflite",
        source: Source::Download {
            url: "https://huggingface.co/litert-community/MediaPipe-ObjectDetector-RFDETR-Nano/resolve/c907722a2abbfa148c98cbef3844caeeefca7785/rfdetr_nano_gpu_384_q100_fp16.tflite",
            size: 56_158_806,
            sha256: "ffe5ae3296c2e287ac6e9699ecd6857e5815980af33f4421c46b6e24d7cffccb",
        },
        licence: "Apache-2.0 (Roboflow's RF-DETR Nano, converted by Google)",
        licence_url: "https://huggingface.co/litert-community/MediaPipe-ObjectDetector-RFDETR-Nano",
    },
    Model {
        id: "mp-efficientdet",
        what: "everyday objects with their boxes, small and quick (image.detect)",
        file: "efficientdet_lite0_float32.tflite",
        source: Source::Download {
            url: "https://huggingface.co/litert-community/MediaPipe-ObjectDetector-EfficientDet-Lite0/resolve/2c3b3e2fc45b9fddf8ef8ad03a63ca874458add6/efficientdet_lite0_float32.tflite",
            size: 13_836_895,
            sha256: "40338edf5ec70d43e318b0a716a84d4564cd1802759a7a07170c7e43796dbf58",
        },
        licence: "Apache-2.0 (Google's EfficientDet-Lite)",
        licence_url: "https://huggingface.co/litert-community/MediaPipe-ObjectDetector-EfficientDet-Lite0",
    },
    Model {
        id: "mp-yamnet",
        what: "what is heard, of 521 sounds (sound.classify)",
        file: "yamnet.tflite",
        source: Source::Download {
            url: "https://huggingface.co/litert-community/MediaPipe-AudioClassifier-YAMNet/resolve/fcd63e19bd0a7a0d3d8c9c070af1898f7dd29675/yamnet.tflite",
            size: 4_126_810,
            sha256: "4d8b4a53282dc83ef04e3e7dbc4fbc98082e34e44ed798e16c3a0cdd4c584faf",
        },
        licence: "Apache-2.0 (Google's YAMNet)",
        licence_url: "https://huggingface.co/litert-community/MediaPipe-AudioClassifier-YAMNet",
    },
    Model {
        id: "mp-sentiment",
        what: "whether English text is positive or negative (text.sentiment, when picked)",
        file: "bert_classifier.tflite",
        source: Source::Download {
            url: "https://huggingface.co/litert-community/MediaPipe-TextClassifier-MobileBERT/resolve/ed51b3985b8cfe3b16e0c70d0c706a0f04bc15d4/bert_classifier.tflite",
            size: 25_707_538,
            sha256: "9b45012ab143d88d61e10ea501d6c8763f7202b86fa987711519d89bfa2a88b1",
        },
        licence: "Apache-2.0 (Google's MobileBERT)",
        licence_url: "https://huggingface.co/litert-community/MediaPipe-TextClassifier-MobileBERT",
    },
    Model {
        id: "mp-sentiment-words",
        what: "whether English text is positive or negative, the smallest way (text.sentiment, when picked)",
        file: "average_word_classifier.tflite",
        source: Source::Download {
            url: "https://huggingface.co/litert-community/MediaPipe-TextClassifier-AverageWord/resolve/22c1175ba45ca7185c2e7f9484c6e705bb3f9230/average_word_classifier.tflite",
            size: 775_706,
            sha256: "13bf6f7f35964f1e85d6cc762ee7b1952009b532b233baa5bdb4bf7441097f34",
        },
        licence: "Apache-2.0 (Google's MediaPipe)",
        licence_url: "https://huggingface.co/litert-community/MediaPipe-TextClassifier-AverageWord",
    },
    Model {
        id: "mp-laya",
        what: "a choice, a yes or no or a score about a text, in many languages (decide.choice, decide.yes_no, decide.score)",
        file: "laya_s256.task",
        source: Source::Download {
            url: "https://huggingface.co/litert-community/MediaPipe-DecisionMaker-Laya/resolve/415ff3eb5db8a0f75e6bfb1693e5f3153ad7adce/laya_s256.task",
            size: 678_477_844,
            sha256: "8cb730b89ef99cb5c98cdbc7936de79deab77623ce25dc0031eec9e25c64c24e",
        },
        licence: "Apache-2.0 (Convai Innovations' Laya, converted by Google)",
        licence_url: "https://huggingface.co/litert-community/MediaPipe-DecisionMaker-Laya",
    },
    Model {
        id: "names-english",
        what: "which words of an English text are names, and of what (the graph)",
        file: "bert-base-ner-int8.onnx",
        source: Source::Download {
            url: "https://huggingface.co/Xenova/bert-base-NER/resolve/8e892123e8b7c2c0c2bd1dcb598b7d244c4e53aa/onnx/model_quantized.onnx",
            size: 108_952_255,
            sha256: "caaee70a5518ec7f9e46e5308fcc9263a8c227703a9ce46cf61c69a552349648",
        },
        licence: "MIT (David Lim's bert-base-NER, Xenova's ONNX export, quantized)",
        licence_url: "https://huggingface.co/dslim/bert-base-NER",
    },
    Model {
        id: "names-english-words",
        what: "the English names model's word list",
        file: "bert-base-ner-tokenizer.json",
        source: Source::Download {
            url: "https://huggingface.co/Xenova/bert-base-NER/resolve/8e892123e8b7c2c0c2bd1dcb598b7d244c4e53aa/tokenizer.json",
            size: 668_923,
            sha256: "343989712a36cd8b253efeaf8baf6a08b9d2583f78e395e83832e8ee9f8d8ee1",
        },
        licence: "MIT (David Lim's bert-base-NER, Xenova's ONNX export, quantized)",
        licence_url: "https://huggingface.co/dslim/bert-base-NER",
    },
    Model {
        id: "names-many",
        what: "which words of a German, French, Spanish, Italian, Portuguese, Dutch, Latvian, Turkish, Arabic or Chinese text are names (the graph)",
        file: "distilbert-ner-hrl-int8.onnx",
        source: Source::Download {
            url: "https://huggingface.co/Xenova/distilbert-base-multilingual-cased-ner-hrl/resolve/c2a4dbf593c57f47004c5bc2d3770d311aee9c43/onnx/model_quantized.onnx",
            size: 135_359_829,
            sha256: "24a0b98f4dd4cd92842f5a541272f86f760225a64a29928eddef14bdb2edb986",
        },
        licence: "AFL-3.0 (Davlan's multilingual NER, Xenova's ONNX export, quantized)",
        licence_url: "https://huggingface.co/Davlan/distilbert-base-multilingual-cased-ner-hrl",
    },
    Model {
        id: "names-many-words",
        what: "the other languages' names model's word list",
        file: "distilbert-ner-hrl-tokenizer.json",
        source: Source::Download {
            url: "https://huggingface.co/Xenova/distilbert-base-multilingual-cased-ner-hrl/resolve/c2a4dbf593c57f47004c5bc2d3770d311aee9c43/tokenizer.json",
            size: 2_919_362,
            sha256: "bf1b59b7b11c95f194f51708d918eea378e09d05f84c0e1656dc5180e8117088",
        },
        licence: "AFL-3.0 (Davlan's multilingual NER, Xenova's ONNX export, quantized)",
        licence_url: "https://huggingface.co/Davlan/distilbert-base-multilingual-cased-ner-hrl",
    },
    Model {
        id: "mp-gliner-decide",
        what: "a choice, a yes or no or a score about an English text, quicker than Laya (decide.choice, decide.yes_no, decide.score)",
        file: "gliner_s256.task",
        source: Source::Download {
            url: "https://huggingface.co/litert-community/MediaPipe-DecisionMaker-GLiNER2.5-Decide/resolve/3856ebbda2d1b06ec1afff5c06bb5863ab8cbe3a/gliner_s256.task",
            size: 981_216_352,
            sha256: "18e8eb07a06e3833c4ebb4b0a32c76bff0e1197acba0e4c1658b121d01c92674",
        },
        licence: "Apache-2.0 (Fastino's GLiNER2.5-Decide, converted by Google)",
        licence_url: "https://huggingface.co/litert-community/MediaPipe-DecisionMaker-GLiNER2.5-Decide",
    },
    Model {
        id: "mp-proofread",
        what: "spelling and grammar put right, English (text.proofread)",
        file: "proofread_quant_200m.litertlm",
        source: Source::Download {
            url: "https://huggingface.co/litert-community/MediaPipe-TextProofreader-200M/resolve/7f5d1124f2adc535113f671268eca8c5b65df77e/proofread_quant_200m.litertlm",
            size: 117_587_968,
            sha256: "2caa317d5a6f951af6e437edce3bb3a9fdedc85a7a8c2a8fcaec96318d7708cc",
        },
        licence: "Gemma Terms of Use (Google)",
        licence_url: "https://ai.google.dev/gemma/terms",
    },
    Model {
        id: "mp-summarise",
        what: "a text in one line or in key points (text.summarise)",
        file: "summarization_quant_200m_2modes.litertlm",
        source: Source::Download {
            url: "https://huggingface.co/litert-community/MediaPipe-TextSummarizer-200M/resolve/e59af6de5d4753422ce706280d0371fdc223b1ba/summarization_quant_200m_2modes.litertlm",
            size: 117_587_968,
            sha256: "8b2d4ef09236adb9ead3127325526ba1aa5a59feb7c5de2d3f5958f27479de59",
        },
        licence: "Gemma Terms of Use (Google)",
        licence_url: "https://ai.google.dev/gemma/terms",
    },
    Model {
        id: "music-text",
        what: "reading what music is asked for (make.music)",
        file: "music-text_encoder.onnx",
        source: Source::Download {
            url: "https://huggingface.co/moonbox-dev/magenta-realtime-2-small-ONNX/resolve/78f339fa9ce29664e1586070bd1c2c87fdc1fb1e/int8/text_encoder.onnx",
            size: 419_422_080,
            sha256: "9c79116eaa91b960cda5c18e232ee39d5f08b81dce3cdeaed385c714763ecf38",
        },
        licence: "CC-BY-4.0 (Google DeepMind's Magenta RealTime 2 small, Moonbox's ONNX export)",
        licence_url: "https://huggingface.co/google/magenta-realtime-2",
    },
    Model {
        id: "music-mapper",
        what: "from those words to how music sounds (make.music)",
        file: "music-mapper.onnx",
        source: Source::Download {
            url: "https://huggingface.co/moonbox-dev/magenta-realtime-2-small-ONNX/resolve/78f339fa9ce29664e1586070bd1c2c87fdc1fb1e/int8/mapper.onnx",
            size: 86_195_358,
            sha256: "4886045a57486f3832de030e41df7730128b90490ec1ae3e9f599493492caba4",
        },
        licence: "CC-BY-4.0 (Google DeepMind's Magenta RealTime 2 small, Moonbox's ONNX export)",
        licence_url: "https://huggingface.co/google/magenta-realtime-2",
    },
    Model {
        id: "music-style",
        what: "that sound as the music model's style (make.music)",
        file: "music-pretrained_vector_quantizer.onnx",
        source: Source::Download {
            url: "https://huggingface.co/moonbox-dev/magenta-realtime-2-small-ONNX/resolve/78f339fa9ce29664e1586070bd1c2c87fdc1fb1e/int8/pretrained_vector_quantizer.onnx",
            size: 72_418_090,
            sha256: "5063e3009b51c38d57786880c2dbf1ce26fbf3ce3116b960ff3b97a9e0feb824",
        },
        licence: "CC-BY-4.0 (Google DeepMind's Magenta RealTime 2 small, Moonbox's ONNX export)",
        licence_url: "https://huggingface.co/google/magenta-realtime-2",
    },
    Model {
        id: "music-pieces",
        what: "the music model's word list",
        file: "music-spm.model",
        source: Source::Download {
            url: "https://huggingface.co/moonbox-dev/magenta-realtime-2-small-ONNX/resolve/78f339fa9ce29664e1586070bd1c2c87fdc1fb1e/int8/spm.model",
            size: 517_448,
            sha256: "ff325a99b61ba5726cf6437cde6eefbb633dbaa363a684f7a97ed99b55202cca",
        },
        licence: "CC-BY-4.0 (Google DeepMind's Magenta RealTime 2 small, Moonbox's ONNX export)",
        licence_url: "https://huggingface.co/google/magenta-realtime-2",
    },
    Model {
        id: "music-temporal",
        what: "composing music, moment by moment (make.music)",
        file: "music-temporal.onnx",
        source: Source::Download {
            url: "https://huggingface.co/moonbox-dev/magenta-realtime-2-small-ONNX/resolve/78f339fa9ce29664e1586070bd1c2c87fdc1fb1e/int8/temporal.onnx",
            size: 208_185_579,
            sha256: "0d6c565d13f76b11f49825848443fd7cbee2e81df8eec9ae6f3d75b716807a74",
        },
        licence: "CC-BY-4.0 (Google DeepMind's Magenta RealTime 2 small, Moonbox's ONNX export)",
        licence_url: "https://huggingface.co/google/magenta-realtime-2",
    },
    Model {
        id: "music-depth",
        what: "each moment of the music in detail (make.music)",
        file: "music-depth.onnx",
        source: Source::Download {
            url: "https://huggingface.co/moonbox-dev/magenta-realtime-2-small-ONNX/resolve/78f339fa9ce29664e1586070bd1c2c87fdc1fb1e/int8/depth.onnx",
            size: 37_293_209,
            sha256: "2fd81f64d503a084a0a6355bcf13732867165d9436a8277c27a11296a1a5115a",
        },
        licence: "CC-BY-4.0 (Google DeepMind's Magenta RealTime 2 small, Moonbox's ONNX export)",
        licence_url: "https://huggingface.co/google/magenta-realtime-2",
    },
    Model {
        id: "music-decoder",
        what: "the music as sound (make.music)",
        file: "music-codec.onnx",
        source: Source::Download {
            url: "https://huggingface.co/moonbox-dev/magenta-realtime-2-small-ONNX/resolve/78f339fa9ce29664e1586070bd1c2c87fdc1fb1e/int8/codec.onnx",
            size: 213_666_349,
            sha256: "9ff6a5e07cf7c0a8bb5f86c40e0445866fd6a43f1b7a4f2b4d5915cf0a2b5ad3",
        },
        licence: "CC-BY-4.0 (Google DeepMind's Magenta RealTime 2 small, Moonbox's ONNX export)",
        licence_url: "https://huggingface.co/google/magenta-realtime-2",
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
