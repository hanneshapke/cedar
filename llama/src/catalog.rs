//! The models Cedar downloads for llama.cpp, one per size of GPU memory. Each is pinned to a
//! commit of a Hugging Face repository and to the SHA-256 of every file.
//!
//! All of them read images as well as text: each comes with its vision projector (`mmproj`), which
//! llama-server loads beside the model, and cedar is told that the model takes images.
//!
//! They are what the website's install guide says Cedar runs (`CEDAR_MODELS` in
//! docs/landing/install.html): Gemma 4 12B for a 12 or 16 GB graphics card,
//! Gemma 4 26B-A4B from 20 GB, Qwen3.6 35B-A3B from 24 GB, Qwen3.5 122B-A10B where 128 GB allow
//! it. Keep the two in step. Mixture-of-experts models are preferred to dense ones of the same
//! size, as there: they answer several times faster.
//!
//! Beside them are the experimental models ([`EXPERIMENTAL`]): newer ones that have not been run
//! with Cedar for long, or whose support in llama.cpp is new. They are chosen only where the user
//! allows them (the setup page's "Allow experimental models", `cedar-llama --experimental`).

use serde::Serialize;

/// A file of a model: its path in the repository, and what it must be once downloaded.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct File {
    pub path: &'static str,
    /// Bytes.
    pub size: u64,
    /// Lowercase hexadecimal.
    pub sha256: &'static str,
}

impl File {
    /// The name it is saved under: the last part of its path.
    pub fn name(&self) -> &'static str {
        self.path.rsplit('/').next().unwrap_or(self.path)
    }
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Model {
    /// The name llama-server serves it under and cedar registers.
    pub id: &'static str,
    pub label: &'static str,
    /// The Hugging Face repository and its commit.
    pub repo: &'static str,
    pub commit: &'static str,
    /// The GGUF file, or the parts of one that is split, in order: llama-server is given the
    /// first and finds the others beside it.
    pub weights: &'static [File],
    /// The vision projector, which lets the model read images.
    pub mmproj: File,
    /// The bytes of the weights that llama.cpp leaves on disk and reads row by row as it needs
    /// them (`--lazy-mode auto`, its default, for a table of more than 4 GiB): downloaded, but
    /// never held in memory. None for most models.
    pub disk_only: u64,
    /// The least GPU memory, in MiB, that holds what of it is loaded and a context of
    /// [`CONTEXT`] tokens.
    pub min_budget_mb: u64,
    /// The most tokens of one reply. cedar gives up on a reply after 300 seconds, so this stays
    /// below its default of 16384, which only a fast GPU writes in that time.
    pub max_tokens: u32,
    /// The `reasoning_effort` values the model takes; none when its template has no such switch.
    pub reasoning_levels: &'static [&'static str],
    /// The sampling llama-server is started with, as arguments, where the model's makers ask for
    /// another than llama.cpp's own and its GGUF file does not carry it. None for most models.
    pub sampling: &'static [&'static str],
    pub license: &'static str,
    /// A small model: it answers, but misses steps in longer tasks, so where it is all that fits
    /// a hosted provider serves Cedar better and stays the recommended way.
    pub small: bool,
    /// Not one of the models Cedar is tested with: offered only where the user allows
    /// experimental models, and then with a word of what to expect.
    pub experimental: bool,
}

/// The context every model is run with. Cedar resends the whole conversation each turn, and its
/// documentation asks for at least this much.
pub const CONTEXT: u32 = 32768;

impl Model {
    /// Every file to download: the weights, then the vision projector.
    pub fn files(&self) -> impl Iterator<Item = &File> {
        self.weights.iter().chain(std::iter::once(&self.mmproj))
    }

    /// The size of the whole download, in bytes.
    pub fn size(&self) -> u64 {
        self.files().map(|f| f.size).sum()
    }

    pub fn url(&self, file: &File) -> String {
        format!(
            "https://huggingface.co/{}/resolve/{}/{}",
            self.repo, self.commit, file.path
        )
    }

    /// The page that describes the model and its license.
    pub fn page(&self) -> String {
        format!("https://huggingface.co/{}", self.repo)
    }
}

/// From the smallest to the largest. The thresholds sit a little under round sizes because cards
/// report slightly less than their nominal memory (a 24 GB card says 24564 MiB).
pub static MODELS: [Model; 4] = [
    Model {
        id: "gemma-4-12b",
        label: "Gemma 4 12B",
        repo: "ggml-org/gemma-4-12B-it-GGUF",
        commit: "501d13dba70e3c02b1b12c78fd9e6b08ad413960",
        // 4-bit: its 8-bit file is nearly 13 GB, which with the context is too much for a 16 GB
        // card and does not fit a 12 GB one at all.
        weights: &[File {
            path: "gemma-4-12B-it-Q4_0.gguf",
            size: 7_219_673_216,
            sha256: "3712b9bd32cae83a22f67ee7a4466d8d7a4f21646ac8a07d19bf9418e8767a70",
        }],
        mmproj: File {
            path: "mmproj-gemma-4-12B-it-Q8_0.gguf",
            size: 158_987_648,
            sha256: "6b1088334bda27d7f293dcf426c0efaf1f1f20b65415ea354b695dbed9a0d65d",
        },
        disk_only: 0,
        min_budget_mb: 11_500,
        max_tokens: 8192,
        reasoning_levels: &[],
        sampling: &[],
        license: "Apache-2.0",
        small: true,
        experimental: false,
    },
    Model {
        id: "gemma-4-26b-a4b",
        label: "Gemma 4 26B-A4B",
        repo: "ggml-org/gemma-4-26B-A4B-it-GGUF",
        commit: "1ca99aae748b4b01f609fa51eb23682ee5f00b85",
        weights: &[File {
            path: "gemma-4-26B-A4B-it-Q4_0.gguf",
            size: 14_618_145_824,
            sha256: "d208665ab1cd3a69f7a9a4bc59430e8448c8093d9b06334f566ac59d6d504a03",
        }],
        mmproj: File {
            path: "mmproj-gemma-4-26B-A4B-it-Q8_0.gguf",
            size: 806_408_320,
            sha256: "cc4e855736da450bf1e162d8cccfe0ad685727d0c9e04ef7dd8d884f3121039b",
        },
        disk_only: 0,
        min_budget_mb: 19_500,
        max_tokens: 8192,
        reasoning_levels: &[],
        sampling: &[],
        license: "Apache-2.0",
        small: false,
        experimental: false,
    },
    Model {
        id: "qwen3.6-35b-a3b",
        label: "Qwen3.6 35B-A3B",
        repo: "ggml-org/Qwen3.6-35B-A3B-GGUF",
        commit: "52f9f9b8052fb9c8b69bba4a95eda0f319ac3d2a",
        weights: &[File {
            path: "Qwen3.6-35B-A3B-Q4_K_M.gguf",
            size: 20_542_732_576,
            sha256: "f4ffe03c9139e6a905a5d346f77d9fabdd179367c3280dfd005d1e75ca5ed8c8",
        }],
        mmproj: File {
            path: "mmproj-Qwen3.6-35B-A3B-Q8_0.gguf",
            size: 614_194_304,
            sha256: "904cbf8c8e876220066ab3bf676c7efa40f3da372276fdaf8b01d2fb2a37a51d",
        },
        disk_only: 0,
        min_budget_mb: 23_500,
        max_tokens: 8192,
        reasoning_levels: &[],
        sampling: &[],
        license: "Apache-2.0",
        small: false,
        experimental: false,
    },
    Model {
        id: "qwen3.5-122b-a10b",
        label: "Qwen3.5 122B-A10B",
        // llama.cpp's own organization has no GGUF of this one; the website's guide points here too.
        repo: "unsloth/Qwen3.5-122B-A10B-GGUF",
        commit: "51eab4d59d53f573fb9206cb3ce613f1d0aa392b",
        weights: &[
            File {
                path: "Q4_K_M/Qwen3.5-122B-A10B-Q4_K_M-00001-of-00003.gguf",
                size: 10_943_552,
                sha256: "467c9bd92ea518539cf75bf5a5fbfbd35e9a0b40d766ccaa67bf120e12041df3",
            },
            File {
                path: "Q4_K_M/Qwen3.5-122B-A10B-Q4_K_M-00002-of-00003.gguf",
                size: 49_968_146_912,
                sha256: "90db14846413aebdac365b57206441437cac5f7e5037d94b325f0167f902e6e7",
            },
            File {
                path: "Q4_K_M/Qwen3.5-122B-A10B-Q4_K_M-00003-of-00003.gguf",
                size: 26_557_874_144,
                sha256: "e3c24b8ebec070bb4f69ea0aca25a16531da7440cd515529953e046882901f97",
            },
        ],
        mmproj: File {
            path: "mmproj-F16.gguf",
            size: 908_724_960,
            sha256: "691af71bd41d437ce4a1d989f589c4b492237d702b33819ed8f897f9fae6e725",
        },
        disk_only: 0,
        min_budget_mb: 81_000,
        max_tokens: 8192,
        reasoning_levels: &[],
        sampling: &[],
        license: "Apache-2.0",
        small: false,
        experimental: false,
    },
];

/// The experimental models, from the one that needs the least memory to the one that needs the
/// most. Where several fit, the first is the one chosen unless another is asked for by name.
pub static EXPERIMENTAL: [Model; 4] = [
    Model {
        id: "inkling-2-mini",
        label: "Inkling 2 Mini",
        repo: "ggml-org/Inkling-2-Mini-GGUF",
        commit: "e8a2cecf0e78914f07cc27b9be711a9b2c7561d9",
        // The 4-bit file: the experts of layers 0 to 19 at IQ4_NL, everything else at Q8_0.
        weights: &[File {
            path: "Inkling-2-Mini-IQ4_NL.gguf",
            size: 17_627_940_768,
            sha256: "cbdf3fa9dc50a4124977980f37da4f1fa764b0cfe800d275cd43d26ce2a81af4",
        }],
        mmproj: File {
            path: "mmproj-Inkling-2-Mini-Q8_0.gguf",
            size: 345_910_944,
            sha256: "233287272ec5ac39b4168677aba54a4c024f202410f5629fac1830e1059f8abb",
        },
        disk_only: 0,
        // Not measured, which is one reason it is experimental. It is a looped model: 12 of its 24
        // layers run three times for each token and every pass keeps a cache of its own. By its
        // configuration that is 8 caches of the whole context and 40 of a 1024-token window, some
        // 1.3 GB at CONTEXT, on top of 18 GB of files. This leaves about 2.5 GB beyond that, and
        // leaves out a 20 GB card, where it would be too close.
        min_budget_mb: 21_000,
        max_tokens: 8192,
        // Its template takes more (none, minimal, xhigh, max); these are the ones Cedar offers
        // elsewhere. It thinks at `high` when none is asked for.
        reasoning_levels: &["low", "medium", "high"],
        sampling: &[],
        license: "Apache-2.0",
        small: false,
        experimental: true,
    },
    Model {
        id: "muse-glimmer-1.5-30b",
        label: "Muse Glimmer 1.5 30B",
        // llama.cpp's own conversion, made after it learned the 1.5 projector (from b13556 on).
        // Meta's own 4-bit file is 3.5 GB smaller but names another tokenizer in its header.
        repo: "ggml-org/Muse-Glimmer-1.5-30B-GGUF",
        commit: "4d7120d7c9272fb8b6a99856c30d1a551dcbc2aa",
        // The token embeddings, the output and the attention weights at Q8_0, the rest at Q4_K.
        weights: &[File {
            path: "Muse-Glimmer-1.5-30B-Q4_K_M.gguf",
            size: 19_246_235_712,
            sha256: "46f1b94507d91fe7ffe943504e99e6c82dd763ba7cb380de85d9f6cbca16719a",
        }],
        // The projector of 1.5: the one of Muse Glimmer 1.0 places image patches differently.
        mmproj: File {
            path: "mmproj-Muse-Glimmer-1.5-30B-Q8_0.gguf",
            size: 2_055_298_080,
            sha256: "c4710bf65bd1434e801932207a8912944b0b00153c748949fd76b266f7e5eb48",
        },
        disk_only: 0,
        // Not measured, which is one reason it is experimental. Its files are 19.8 GiB, as much as
        // Qwen3.6 35B-A3B's, which runs in this much; by its configuration the caches at CONTEXT
        // are 0.5 GiB (13 of its 52 layers look at the whole context, the others at a window of
        // 2048 tokens; 1.6 GiB if llama.cpp keeps all of it for every layer). What its vision
        // encoder needs while it reads an image, of up to 4096 tokens, is not known. This leaves
        // out a 32 GB Mac. It is a dense model, the only one here: all of it works on every token,
        // so it writes several times slower than the others of its size, and on a Mac without a
        // Max or Ultra chip a long reply can run into cedar's 300 seconds.
        min_budget_mb: 23_500,
        max_tokens: 8192,
        // All its template takes. It thinks at `xhigh` when none is asked for.
        reasoning_levels: &["low", "medium", "high", "xhigh"],
        sampling: &[],
        license: "Apache-2.0",
        small: false,
        experimental: true,
    },
    Model {
        id: "qwen4-35b-a3b",
        label: "Qwen4 35B-A3B",
        repo: "ggml-org/Qwen4-35B-A3B-GGUF",
        commit: "06c1bf24df22f0045948928730f4ac8169a81f30",
        // The table of n-grams (below) is in the second file, at IQ4_NL.
        weights: &[
            File {
                path: "Qwen4-35B-A3B-Q4_K_M-00001-of-00003.gguf",
                size: 10_948_032,
                sha256: "3541f3a49fa532033534566924d059f408365636fb0bb7e43743e3a1868e972c",
            },
            File {
                path: "Qwen4-35B-A3B-Q4_K_M-00002-of-00003.gguf",
                size: 27_989_660_224,
                sha256: "5adee87dac6970b651dae0221d822f8ffbe99f3dbd49b9f654c750ae091a0634",
            },
            File {
                path: "Qwen4-35B-A3B-Q4_K_M-00003-of-00003.gguf",
                size: 4_897_230_240,
                sha256: "70d8ede707bb6c36bdd91c3d728b76378e61a991177cdcc7b65bee70dde5f5e7",
            },
        ],
        mmproj: File {
            path: "mmproj-Qwen4-35B-A3B-Q8_0.gguf",
            size: 614_194_208,
            sha256: "a9a7a9f782a7865bf7df063814d0c7914d4c726979c397f9bcad7bd8a79cc491",
        },
        // Beside its 35 billion parameters the model has a table of n-grams
        // (`per_layer_token_embd.weight`, 128 x 160,003,584 values): a third of the download,
        // which llama.cpp looks rows up in on disk and never loads.
        disk_only: 11_520_258_048,
        // Measured only on a CPU, where llama.cpp b12986 reports 20.4 GiB of weights loaded (the
        // table apart), 0.9 GiB of caches at CONTEXT and 1.2 GiB for the projector and its
        // working memory: 22.5 GiB. This leaves 1 GiB beyond that, 1.5 on a 24 GB card, and leaves
        // out a 32 GB Mac. It is experimental because nobody has run it on a GPU with Cedar,
        // and because llama.cpp has run this design for days, not months.
        min_budget_mb: 24_000,
        max_tokens: 8192,
        // All its template takes but `off`. It thinks at `high` when none is asked for.
        reasoning_levels: &["low", "high", "xhigh"],
        sampling: &[],
        license: "Apache-2.0",
        small: false,
        experimental: true,
    },
    Model {
        id: "nemochonk-nano",
        label: "NemoChonk Nano",
        // Mistral 5 Nano, in llama.cpp's own conversion. llama.cpp learned to run it on
        // 17 December 2026, three days before the release Cedar installs (b13559).
        repo: "ggml-org/NemoChonk-Nano-95B-A7B-Preview-GGUF",
        commit: "f3fb9c7ea5b4f026692ac12c81666e7692a6ed2b",
        // The experts at MXFP4, as Mistral publishes them.
        weights: &[File {
            path: "NemoChonk-Nano-95B-A7B-Preview-MXFP4.gguf",
            size: 53_382_640_032,
            sha256: "ddd9c24d20d8d7b0d7c0a0f20a57f547eb09296ad45817645e0c3a2baa1d6347",
        }],
        mmproj: File {
            path: "mmproj-NemoChonk-Nano-95B-A7B-Preview-Q8_0.gguf",
            size: 1_827_190_752,
            sha256: "8684b6ce25ab0206fb4fdcf61d491ad9ae9d685c5f0282b580aee67778061345",
        },
        disk_only: 0,
        // What llama.cpp b13559 works out for a CPU: 49.7 GiB of weights, 0.4 GiB of caches at
        // CONTEXT (only 8 of its 40 layers keep one that grows), 0.2 GiB of working memory and
        // 1.7 GiB for the projector: 52 GiB. This leaves 3.7 GiB beyond that, since a GPU's
        // working memory has not been measured. It is experimental because it is a preview,
        // nobody has run it on a GPU with Cedar's llama.cpp, and llama.cpp has run this design
        // for days.
        min_budget_mb: 57_000,
        max_tokens: 8192,
        // All its template takes: others are refused. It thinks at `high` when none is asked for.
        reasoning_levels: &["low", "high", "max"],
        // Mistral's. With llama.cpp's own (top-p 0.95) it is more likely to never stop writing.
        sampling: &[
            "--temp", "1.0", "--top-p", "1.0", "--top-k", "0", "--min-p", "0.005",
        ],
        license: "Mistral 5 Ecosystem Open-Weight",
        small: false,
        experimental: true,
    },
];

/// Whether the experimental models may be chosen, and which of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Experimental<'a> {
    /// Only the tested models.
    #[default]
    No,
    /// The first experimental model that fits.
    Any,
    /// The experimental model with this id if it fits, else as [`Experimental::Any`].
    Model(&'a str),
}

/// The largest tested model that fits in `budget_mb` MiB of GPU memory, if any does.
fn tested(budget_mb: u64) -> Option<&'static Model> {
    MODELS.iter().rev().find(|m| m.min_budget_mb <= budget_mb)
}

/// The experimental models there is a choice of with `budget_mb` MiB of GPU memory, in the order
/// of [`EXPERIMENTAL`]: those that fit, unless the tested model they would replace is more than
/// twice their size. A far larger model does the work better than a new one.
pub fn experimental_models(budget_mb: u64) -> Vec<&'static Model> {
    let tested = tested(budget_mb).map_or(0, Model::size);
    EXPERIMENTAL
        .iter()
        .filter(|m| m.min_budget_mb <= budget_mb && tested <= 2 * m.size())
        .collect()
}

/// The model for `budget_mb` MiB of GPU memory, if any fits: the largest tested one, or with
/// `experimental` one of [`experimental_models`] where there is one.
pub fn choose_model(budget_mb: u64, experimental: Experimental) -> Option<&'static Model> {
    let new = experimental_models(budget_mb);
    let new = match experimental {
        Experimental::No => None,
        Experimental::Any => new.first().copied(),
        Experimental::Model(id) => new.iter().find(|m| m.id == id).or(new.first()).copied(),
    };
    new.or_else(|| tested(budget_mb))
}

/// Every model Cedar can install: the tested ones, then the experimental ones.
pub fn all() -> impl Iterator<Item = &'static Model> {
    MODELS.iter().chain(&EXPERIMENTAL)
}

pub fn by_id(id: &str) -> Option<&'static Model> {
    all().find(|m| m.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn models_by_memory() {
        let id = |mb| choose_model(mb, Experimental::No).map(|m| m.id);
        assert_eq!(id(8_192), None);
        assert_eq!(id(11_264), None); // an 11 GB card
        assert_eq!(id(12_288), Some("gemma-4-12b")); // a 12 GB card
        assert_eq!(id(12_282), Some("gemma-4-12b")); // what a 3080 Ti reports
        assert_eq!(id(16_376), Some("gemma-4-12b")); // a 16 GB card
        assert_eq!(id(20_470), Some("gemma-4-26b-a4b")); // a 20 GB card
        assert_eq!(id(21_845), Some("gemma-4-26b-a4b")); // a 32 GB Mac
        assert_eq!(id(24_564), Some("qwen3.6-35b-a3b")); // a 24 GB card
        assert_eq!(id(24_576), Some("qwen3.6-35b-a3b")); // a 36 GB Mac
        assert_eq!(id(32_607), Some("qwen3.6-35b-a3b")); // a 32 GB card
        assert_eq!(id(49_140), Some("qwen3.6-35b-a3b"));
        assert_eq!(id(65_536), Some("qwen3.6-35b-a3b")); // a 96 GB Mac
        assert_eq!(id(87_381), Some("qwen3.5-122b-a10b")); // a 128 GB Mac
    }

    #[test]
    fn experimental_models_where_they_are_allowed() {
        let id = |mb| choose_model(mb, Experimental::Any).map(|m| m.id);
        // Too little for it: what is chosen without the option.
        assert_eq!(id(8_192), None);
        assert_eq!(id(12_288), Some("gemma-4-12b"));
        assert_eq!(id(20_470), Some("gemma-4-26b-a4b")); // a 20 GB card
        assert_eq!(id(21_845), Some("inkling-2-mini")); // a 32 GB Mac
        assert_eq!(id(24_564), Some("inkling-2-mini")); // a 24 GB card
        assert_eq!(id(65_536), Some("inkling-2-mini")); // a 96 GB Mac

        // Where a model several times their size fits, the small ones are not offered: a 128 GB
        // Mac has only the one that is nearly as large.
        assert_eq!(id(87_381), Some("nemochonk-nano"));

        // Several fit: the first unless another is named; a name that does not fit is not taken.
        let named = |mb, name| choose_model(mb, Experimental::Model(name)).map(|m| m.id);
        let ids = |mb| {
            experimental_models(mb)
                .iter()
                .map(|m| m.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            ids(24_564),
            ["inkling-2-mini", "muse-glimmer-1.5-30b", "qwen4-35b-a3b"]
        );
        assert_eq!(
            named(24_564, "muse-glimmer-1.5-30b"),
            Some("muse-glimmer-1.5-30b")
        );
        assert_eq!(named(24_564, "qwen4-35b-a3b"), Some("qwen4-35b-a3b"));
        assert_eq!(named(24_564, "inkling-2-mini"), Some("inkling-2-mini"));
        assert_eq!(named(24_564, "gemma-4-12b"), Some("inkling-2-mini"));
        assert_eq!(ids(21_200), ["inkling-2-mini"]);
        assert_eq!(ids(43_690).len(), 3); // a 64 GB Mac
        assert_eq!(
            ids(65_536), // a 96 GB Mac
            [
                "inkling-2-mini",
                "muse-glimmer-1.5-30b",
                "qwen4-35b-a3b",
                "nemochonk-nano"
            ]
        );
        assert_eq!(ids(87_381), ["nemochonk-nano"]);
        assert_eq!(named(65_536, "nemochonk-nano"), Some("nemochonk-nano"));
        assert_eq!(named(21_200, "qwen4-35b-a3b"), Some("inkling-2-mini"));
        // A 32 GB Mac: too little for the dense model's files and an image beside them.
        assert_eq!(
            named(21_845, "muse-glimmer-1.5-30b"),
            Some("inkling-2-mini")
        );
        assert_eq!(named(20_470, "qwen4-35b-a3b"), Some("gemma-4-26b-a4b"));
        assert!(EXPERIMENTAL.iter().all(|m| m.experimental && !m.small));
        assert!(MODELS.iter().all(|m| !m.experimental));
    }

    #[test]
    fn the_catalog_is_well_formed() {
        let hex64 =
            |s: &str| s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        for (i, m) in MODELS
            .iter()
            .enumerate()
            .chain(EXPERIMENTAL.iter().enumerate())
        {
            let list: &[Model] = if m.experimental {
                &EXPERIMENTAL
            } else {
                &MODELS
            };
            assert_eq!(by_id(m.id), Some(m));
            assert!(m
                .id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b)));
            assert!(m.commit.len() == 40 && m.commit.bytes().all(|b| b.is_ascii_hexdigit()));
            assert!(!m.weights.is_empty());
            let mut names = Vec::new();
            for file in m.files() {
                assert!(
                    hex64(file.sha256) && file.size > 0,
                    "{} {}",
                    m.id,
                    file.path
                );
                assert!(file.path.ends_with(".gguf") && !file.path.contains(".."));
                assert!(
                    m.url(file).starts_with("https://huggingface.co/")
                        && m.url(file).ends_with(file.path)
                );
                names.push(file.name());
            }
            // Every one reads images: a projector of its own, saved beside the weights.
            assert!(m.mmproj.name().starts_with("mmproj"), "{}", m.id);
            let count = names.len();
            names.sort();
            names.dedup();
            assert_eq!(
                names.len(),
                count,
                "{}: two files would be saved under one name",
                m.id
            );
            // What is loaded of it and some context fit in the memory the model asks for.
            assert!(m.disk_only < m.size());
            assert!(
                m.size() - m.disk_only + (2 << 30) <= m.min_budget_mb << 20,
                "{}",
                m.id
            );
            assert!(m.max_tokens < CONTEXT);
            // Pairs of a flag and its value.
            assert!(m.sampling.len() % 2 == 0);
            assert!(m.sampling.iter().step_by(2).all(|f| f.starts_with("--")));
            if i > 0 {
                assert!(
                    list[i - 1].min_budget_mb < m.min_budget_mb,
                    "sorted by memory"
                );
            }
            // Only the smallest of the tested ones is a small model.
            assert_eq!(m.small, i == 0 && !m.experimental, "{}", m.id);
        }
        // A split model's parts are in order, the first being the one llama-server is given.
        let split = by_id("qwen3.5-122b-a10b").unwrap();
        assert_eq!(split.weights.len(), 3);
        assert!(split.weights[0].name().ends_with("-00001-of-00003.gguf"));
        assert_eq!(split.size(), 77_445_689_568);
    }
}
