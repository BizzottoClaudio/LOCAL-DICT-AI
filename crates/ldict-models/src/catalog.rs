/// The least powerful backend on which a model keeps up with dictation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    /// Any machine.
    Cpu,
    /// Metal or Vulkan. On a CPU a sentence takes several seconds.
    Gpu,
}

/// A model that can be downloaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Model {
    /// What the user types.
    pub id: &'static str,
    /// What the user reads.
    pub name: &'static str,
    /// Path of the file under the base address, with the commit pinned.
    pub url_path: &'static str,
    /// Name of the local file.
    pub file: &'static str,
    /// Size in bytes.
    pub size: u64,
    /// SHA-256 of the file, in lowercase hexadecimal.
    pub sha256: &'static str,
    /// SPDX identifier of the license of the weights.
    pub license: &'static str,
    /// Codes of the supported languages, as the model card lists them.
    pub languages: &'static [&'static str],
    /// The least powerful backend on which it is usable.
    pub min_backend: Backend,
}

/// The model with this id.
pub fn find(id: &str) -> Option<&'static Model> {
    CATALOG.iter().find(|model| model.id == id)
}

/// The id of the model to suggest to those who have not chosen one: it works on
/// any machine and detects the language on its own.
pub const SUGGESTED: &str = "parakeet-tdt-0.6b-v3";

/// Every known model, in one quantization each (Q8_0).
///
/// Sizes and hashes are those that Hugging Face declares at the pinned
/// commits; licenses and languages come from the model cards. The minimum
/// backend comes from `docs/spikes/02-runtime-windows.md`.
pub const CATALOG: &[Model] = &[
    Model {
        id: "parakeet-tdt-0.6b-v3",
        name: "Parakeet TDT 0.6b v3",
        url_path: concat!(
            "handy-computer/parakeet-tdt-0.6b-v3-gguf/resolve/",
            "d8d8c32cb2017c57e5307767343e97870f8a7f53/parakeet-tdt-0.6b-v3-Q8_0.gguf"
        ),
        file: "parakeet-tdt-0.6b-v3-Q8_0.gguf",
        size: 739_508_576,
        sha256: "5859f77944efcd8eafa23a6350731960b2b55b2203df51f319665c807d802cc7",
        license: "CC-BY-4.0",
        languages: &[
            "bg", "hr", "cs", "da", "nl", "en", "et", "fi", "fr", "de", "el", "hu", "it", "lv",
            "lt", "mt", "pl", "pt", "ro", "ru", "sk", "sl", "es", "sv", "uk",
        ],
        min_backend: Backend::Cpu,
    },
    Model {
        id: "whisper-small",
        name: "Whisper Small",
        url_path: concat!(
            "handy-computer/whisper-small-gguf/resolve/",
            "4afdc7942ecf1997f359deae48a63506b062eac4/whisper-small-Q8_0.gguf"
        ),
        file: "whisper-small-Q8_0.gguf",
        size: 269_751_136,
        sha256: "9b9c8811bbcc82a7766f0fb0925614bdacb0923b2cc630daeac17108b655b860",
        license: "Apache-2.0",
        languages: &[
            "af", "am", "ar", "as", "az", "ba", "be", "bg", "bn", "bo", "br", "bs", "ca", "cs",
            "cy", "da", "de", "el", "en", "es", "et", "eu", "fa", "fi", "fo", "fr", "gl", "gu",
            "haw", "ha", "he", "hi", "hr", "ht", "hu", "hy", "id", "is", "it", "ja", "jw", "ka",
            "kk", "km", "kn", "ko", "la", "lb", "ln", "lo", "lt", "lv", "mg", "mi", "mk", "ml",
            "mn", "mr", "ms", "mt", "my", "ne", "nl", "nn", "no", "oc", "pa", "pl", "ps", "pt",
            "ro", "ru", "sa", "sd", "si", "sk", "sl", "sn", "so", "sq", "sr", "su", "sv", "sw",
            "ta", "te", "tg", "th", "tk", "tl", "tr", "tt", "uk", "ur", "uz", "vi", "yi", "yo",
            "zh",
        ],
        min_backend: Backend::Cpu,
    },
    Model {
        id: "whisper-large-v3-turbo",
        name: "Whisper Large v3 Turbo",
        url_path: concat!(
            "handy-computer/whisper-large-v3-turbo-gguf/resolve/",
            "18ada752005f5fddef499256f9a458d0b37a203a/whisper-large-v3-turbo-Q8_0.gguf"
        ),
        file: "whisper-large-v3-turbo-Q8_0.gguf",
        size: 886_381_728,
        sha256: "257aa7ec9121c22c167d5e2c49e3e76b4ba0e6e27ebc13074eba0a80f8190220",
        license: "MIT",
        languages: &[
            "af", "am", "ar", "as", "az", "ba", "be", "bg", "bn", "bo", "br", "bs", "ca", "cs",
            "cy", "da", "de", "el", "en", "es", "et", "eu", "fa", "fi", "fo", "fr", "gl", "gu",
            "haw", "ha", "he", "hi", "hr", "ht", "hu", "hy", "id", "is", "it", "ja", "jw", "ka",
            "kk", "km", "kn", "ko", "la", "lb", "ln", "lo", "lt", "lv", "mg", "mi", "mk", "ml",
            "mn", "mr", "ms", "mt", "my", "ne", "nl", "nn", "no", "oc", "pa", "pl", "ps", "pt",
            "ro", "ru", "sa", "sd", "si", "sk", "sl", "sn", "so", "sq", "sr", "su", "sv", "sw",
            "ta", "te", "tg", "th", "tk", "tl", "tr", "tt", "uk", "ur", "uz", "vi", "yi", "yo",
            "yue", "zh",
        ],
        min_backend: Backend::Gpu,
    },
    Model {
        id: "qwen3-asr-1.7b",
        name: "Qwen3-ASR 1.7B",
        url_path: concat!(
            "handy-computer/Qwen3-ASR-1.7B-gguf/resolve/",
            "0e0a596e3959c3f3f2ab7d443a5b6f0f4a4bba6f/Qwen3-ASR-1.7B-Q8_0.gguf"
        ),
        file: "Qwen3-ASR-1.7B-Q8_0.gguf",
        size: 2_185_030_624,
        sha256: "9a0d81792dfea2d5f278b8a63deb3ea6e02139ce42c2301f32ea19c4f77526b7",
        license: "Apache-2.0",
        languages: &[
            "zh", "en", "yue", "ar", "de", "fr", "es", "pt", "id", "it", "ko", "ru", "th", "vi",
            "ja", "tr", "hi", "ms", "nl", "sv", "da", "fi", "pl", "cs", "fil", "fa", "el", "ro",
            "hu", "mk",
        ],
        min_backend: Backend::Gpu,
    },
];
