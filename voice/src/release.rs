//! What Cedar installs to write speech down and to speak, pinned: a release of sherpa-onnx (whose
//! programs run the models), the files of Parakeet TDT 0.6B v3 and those of Supertonic 3.
//! `assets.txt` (sherpa-onnx and Parakeet) and `tts-assets.txt` (Supertonic) name the address or
//! name, the size and the SHA-256 of every file, so what gets installed changes only with Cedar
//! itself (see `scripts/update-voice-manifest.sh`).
//!
//! sherpa-onnx comes from PyPI, as two wheels per kind of computer: `sherpa-onnx-bin` holds its
//! command-line programs, `sherpa-onnx-core` the libraries they load (ONNX Runtime among them).
//! A wheel is a zip archive; no Python is involved. The model is the 8-bit export of NVIDIA's
//! Parakeet TDT 0.6B v3 that the sherpa-onnx project keeps on Hugging Face, pinned to a commit;
//! Supertonic 3 likewise.

pub use cedar_llama::release::Asset;
use serde::Serialize;

/// What an install is for: each job has a program of sherpa-onnx, a model, and a folder of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Job {
    /// Speech to text, with Parakeet.
    Transcribe,
    /// Text to speech, with Supertonic.
    Speak,
}

impl Job {
    /// The name the model's folder carries on the disk.
    pub fn model_id(self) -> &'static str {
        match self {
            Self::Transcribe => MODEL_ID,
            Self::Speak => TTS_MODEL_ID,
        }
    }

    /// The files the program can't do without.
    pub fn model_files(self) -> &'static [&'static str] {
        match self {
            Self::Transcribe => &[ENCODER, DECODER, JOINER, TOKENS],
            Self::Speak => &[
                TTS_DURATION,
                TTS_TEXT_ENCODER,
                TTS_VECTOR_ESTIMATOR,
                TTS_VOCODER,
                TTS_CONFIG,
                TTS_INDEXER,
                TTS_VOICES,
            ],
        }
    }
}

/// A kind of computer sherpa-onnx is published for and Cedar installs it on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Platform {
    MacosArm64,
    MacosX64,
    LinuxX64,
    LinuxArm64,
    WindowsX64,
}

impl Platform {
    pub const ALL: [Platform; 5] = [
        Self::MacosArm64,
        Self::MacosX64,
        Self::LinuxX64,
        Self::LinuxArm64,
        Self::WindowsX64,
    ];

    /// The computer this program was built for, if sherpa-onnx is installed there.
    pub fn current() -> Option<Self> {
        Self::of(std::env::consts::OS, std::env::consts::ARCH)
    }

    /// From Rust's names for a system and a processor.
    pub fn of(os: &str, arch: &str) -> Option<Self> {
        match (os, arch) {
            ("macos", "aarch64") => Some(Self::MacosArm64),
            ("macos", "x86_64") => Some(Self::MacosX64),
            ("linux", "x86_64") => Some(Self::LinuxX64),
            ("linux", "aarch64") => Some(Self::LinuxArm64),
            ("windows", "x86_64") => Some(Self::WindowsX64),
            _ => None,
        }
    }

    /// The name its folder carries on the disk.
    pub fn id(self) -> &'static str {
        match self {
            Self::MacosArm64 => "macos-arm64",
            Self::MacosX64 => "macos-x64",
            Self::LinuxX64 => "linux-x64",
            Self::LinuxArm64 => "linux-arm64",
            Self::WindowsX64 => "windows-x64",
        }
    }

    /// The end of its wheels' file names, before `.whl`.
    fn wheel_tag(self) -> &'static str {
        match self {
            Self::MacosArm64 => "macosx_11_0_arm64",
            Self::MacosX64 => "macosx_10_15_x86_64",
            Self::LinuxX64 => "manylinux2014_x86_64",
            Self::LinuxArm64 => "manylinux2014_aarch64",
            Self::WindowsX64 => "win_amd64",
        }
    }

    fn windows(self) -> bool {
        self == Self::WindowsX64
    }

    /// The program that does a job, as it is named inside the wheel.
    pub fn exe(self, job: Job) -> &'static str {
        match (job, self.windows()) {
            (Job::Transcribe, false) => "sherpa-onnx-offline",
            (Job::Transcribe, true) => "sherpa-onnx-offline.exe",
            (Job::Speak, false) => "sherpa-onnx-offline-tts",
            (Job::Speak, true) => "sherpa-onnx-offline-tts.exe",
        }
    }

    /// Whether a file of the libraries' wheel is one the program loads.
    pub fn is_library(self, name: &str) -> bool {
        match self {
            Self::WindowsX64 => name.ends_with(".dll"),
            Self::MacosArm64 | Self::MacosX64 => name.ends_with(".dylib"),
            Self::LinuxX64 | Self::LinuxArm64 => name.ends_with(".so") || name.contains(".so."),
        }
    }

    /// The two wheels of release `version`: the programs', then the libraries'.
    pub fn wheels(self, version: &str) -> [String; 2] {
        ["bin", "core"].map(|part| {
            format!(
                "sherpa_onnx_{part}-{version}-py3-none-{}.whl",
                self.wheel_tag()
            )
        })
    }
}

/// The model Cedar installs: what it is called, and what its licence asks to be said.
pub const MODEL_ID: &str = "parakeet-tdt-0.6b-v3-int8";
pub const MODEL_LABEL: &str = "Parakeet TDT 0.6B v3";
pub const MODEL_LICENSE: &str = "CC-BY-4.0";
pub const MODEL_AUTHOR: &str = "NVIDIA";
/// The 25 European languages the model writes down; it finds out by itself which one is spoken.
pub const MODEL_LANGUAGES: [&str; 25] = [
    "bg", "hr", "cs", "da", "nl", "en", "et", "fi", "fr", "de", "el", "hu", "it", "lv", "lt", "mt",
    "pl", "pt", "ro", "sk", "sl", "es", "sv", "ru", "uk",
];

/// The files of the model, by what the program is told each is.
pub const ENCODER: &str = "encoder.int8.onnx";
pub const DECODER: &str = "decoder.int8.onnx";
pub const JOINER: &str = "joiner.int8.onnx";
pub const TOKENS: &str = "tokens.txt";

/// The model Cedar installs to speak. Its weights are under OpenRAIL-M, which allows commercial
/// use and forbids some harmful ones.
pub const TTS_MODEL_ID: &str = "supertonic-3-int8";
pub const TTS_MODEL_LABEL: &str = "Supertonic 3";
pub const TTS_MODEL_LICENSE: &str = "OpenRAIL-M";
pub const TTS_MODEL_AUTHOR: &str = "Supertone";
/// The languages the model speaks. It has to be told which one a text is in.
pub const TTS_LANGUAGES: [&str; 31] = [
    "ar", "bg", "cs", "da", "de", "el", "en", "es", "et", "fi", "fr", "hi", "hr", "hu", "id", "it",
    "ja", "ko", "lt", "lv", "nl", "pl", "pt", "ro", "ru", "sk", "sl", "sv", "tr", "uk", "vi",
];
/// The model's voices, five female and five male, in the order the program numbers them.
pub const TTS_VOICE_NAMES: [&str; 10] = ["F1", "F2", "F3", "F4", "F5", "M1", "M2", "M3", "M4", "M5"];
/// How each of [`TTS_VOICE_NAMES`] sounds, shortened from Supertone's own description of them
/// (docs/voices.md of github.com/supertone-inc/supertonic-py).
pub const TTS_VOICE_STYLES: [&str; 10] = [
    "calm, slightly low", "bright, cheerful", "clear, announcer-like", "crisp, confident", "kind, gentle",
    "lively, upbeat", "deep, serious", "polished, authoritative", "soft, friendly", "warm, soothing",
];

pub const TTS_DURATION: &str = "duration_predictor.int8.onnx";
pub const TTS_TEXT_ENCODER: &str = "text_encoder.int8.onnx";
pub const TTS_VECTOR_ESTIMATOR: &str = "vector_estimator.int8.onnx";
pub const TTS_VOCODER: &str = "vocoder.int8.onnx";
pub const TTS_CONFIG: &str = "tts.json";
pub const TTS_INDEXER: &str = "unicode_indexer.bin";
pub const TTS_VOICES: &str = "voice.bin";

/// The pinned release of sherpa-onnx and the pinned model for one job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub job: Job,
    /// The sherpa-onnx release, like `2.0.3`.
    pub runtime: String,
    wheels: Vec<Asset>,
    /// The model's Hugging Face repository and commit.
    pub repo: String,
    pub commit: String,
    model: Vec<Asset>,
}

fn sized(name: &str, size: &str, sha256: &str) -> Result<(u64, String), String> {
    let size: u64 = size
        .parse()
        .map_err(|_| format!("{name}: {size} is not a size"))?;
    let hex = sha256.len() == 64
        && sha256
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    if size == 0 || !hex {
        return Err(format!("{name}: an empty file or not a SHA-256"));
    }
    Ok((size, sha256.to_string()))
}

impl Manifest {
    /// What this version of Cedar installs to write speech down.
    pub fn pinned() -> Self {
        Self::parse(include_str!("../assets.txt")).expect("voice/assets.txt is checked by a test")
    }

    /// What this version of Cedar installs to speak: the same release of sherpa-onnx, with the
    /// model of `tts-assets.txt`.
    pub fn pinned_speaking() -> Self {
        let runtime: String = include_str!("../assets.txt")
            .lines()
            .take_while(|l| !l.starts_with("model "))
            .flat_map(|l| [l, "\n"])
            .collect();
        Self::parse_for(Job::Speak, &(runtime + include_str!("../tts-assets.txt")))
            .expect("voice/tts-assets.txt is checked by a test")
    }

    /// [`Manifest::parse_for`] writing speech down.
    pub fn parse(text: &str) -> Result<Self, String> {
        Self::parse_for(Job::Transcribe, text)
    }

    /// Reads `assets.txt`: `#` comments, a `runtime <version>` line followed by
    /// `<https address> <bytes> <sha256>` lines, and a `model <repository> <commit>` line
    /// followed by `<file> <bytes> <sha256>` lines.
    pub fn parse_for(job: Job, text: &str) -> Result<Self, String> {
        let mut runtime = None;
        let mut model = None;
        let mut wheels = Vec::new();
        let mut files = Vec::new();
        for line in text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
        {
            let parts: Vec<&str> = line.split_whitespace().collect();
            match parts[..] {
                ["runtime", version] => runtime = Some(version.to_string()),
                ["model", repo, commit] => model = Some((repo.to_string(), commit.to_string())),
                [first, size, sha256] if model.is_none() => {
                    let name = first.rsplit('/').next().unwrap_or(first);
                    if runtime.is_none() || !first.starts_with("https://") || !name.ends_with(".whl") {
                        return Err(format!("cannot read the line {line:?}"));
                    }
                    let (size, sha256) = sized(name, size, sha256)?;
                    wheels.push(Asset {
                        name: name.to_string(),
                        url: first.to_string(),
                        size,
                        sha256,
                    });
                }
                [name, size, sha256] => {
                    let (repo, commit) = model.as_ref().expect("checked by the arm above");
                    if name.contains(['/', '\\']) || name.starts_with('.') {
                        return Err(format!("{name} is not a file name"));
                    }
                    let (size, sha256) = sized(name, size, sha256)?;
                    files.push(Asset {
                        name: name.to_string(),
                        url: format!("https://huggingface.co/{repo}/resolve/{commit}/{name}"),
                        size,
                        sha256,
                    });
                }
                _ => return Err(format!("cannot read the line {line:?}")),
            }
        }
        let (repo, commit) = model.ok_or("no model line")?;
        for needed in job.model_files() {
            if !files.iter().any(|f| f.name == *needed) {
                return Err(format!("the model lacks {needed}"));
            }
        }
        Ok(Self {
            job,
            runtime: runtime.ok_or("no runtime line")?,
            wheels,
            repo,
            commit,
            model: files,
        })
    }

    /// The wheels for a kind of computer, the programs' first, or nothing if the manifest lacks
    /// one of them.
    pub fn wheels(&self, platform: Platform) -> Option<Vec<Asset>> {
        platform
            .wheels(&self.runtime)
            .iter()
            .map(|name| self.wheels.iter().find(|w| w.name == *name).cloned())
            .collect()
    }

    /// The files of the model.
    pub fn model(&self) -> &[Asset] {
        &self.model
    }

    /// The same files, fetched from another server with the path of each address kept. For
    /// tests, which serve stand-ins from a local port; the sizes and hashes still decide what is
    /// taken.
    #[doc(hidden)]
    pub fn redirect_for_tests(&mut self, base: &str) {
        for asset in self.wheels.iter_mut().chain(self.model.iter_mut()) {
            let path = asset.url.splitn(4, '/').nth(3).unwrap_or_default().to_string();
            asset.url = format!("{base}/{path}");
        }
    }

    /// Bytes to download for a kind of computer: its wheels and the model.
    pub fn download_size(&self, platform: Platform) -> Option<u64> {
        let wheels: u64 = self.wheels(platform)?.iter().map(|w| w.size).sum();
        Some(wheels + self.model.iter().map(|f| f.size).sum::<u64>())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platforms_by_system_and_processor() {
        assert_eq!(Platform::of("macos", "aarch64"), Some(Platform::MacosArm64));
        assert_eq!(Platform::of("macos", "x86_64"), Some(Platform::MacosX64));
        assert_eq!(Platform::of("linux", "x86_64"), Some(Platform::LinuxX64));
        assert_eq!(Platform::of("linux", "aarch64"), Some(Platform::LinuxArm64));
        assert_eq!(Platform::of("windows", "x86_64"), Some(Platform::WindowsX64));
        // Windows on Arm and anything else: Cedar installs nothing there.
        assert_eq!(Platform::of("windows", "aarch64"), None);
        assert_eq!(Platform::of("freebsd", "x86_64"), None);
    }

    #[test]
    fn file_names_are_upstreams() {
        assert_eq!(
            Platform::LinuxX64.wheels("2.0.3"),
            [
                "sherpa_onnx_bin-2.0.3-py3-none-manylinux2014_x86_64.whl",
                "sherpa_onnx_core-2.0.3-py3-none-manylinux2014_x86_64.whl"
            ]
        );
        assert_eq!(
            Platform::WindowsX64.wheels("2.0.3")[0],
            "sherpa_onnx_bin-2.0.3-py3-none-win_amd64.whl"
        );
        assert_eq!(Platform::WindowsX64.exe(Job::Transcribe), "sherpa-onnx-offline.exe");
        assert_eq!(Platform::MacosArm64.exe(Job::Transcribe), "sherpa-onnx-offline");
        assert_eq!(Platform::WindowsX64.exe(Job::Speak), "sherpa-onnx-offline-tts.exe");
        assert_eq!(Platform::LinuxX64.exe(Job::Speak), "sherpa-onnx-offline-tts");
        assert!(Platform::LinuxX64.is_library("libonnxruntime.so"));
        assert!(Platform::LinuxX64.is_library("libonnxruntime.so.1.23.2"));
        assert!(Platform::MacosArm64.is_library("libonnxruntime.dylib"));
        assert!(Platform::WindowsX64.is_library("onnxruntime.dll"));
        // The import libraries beside the DLLs are for building, not for running.
        assert!(!Platform::WindowsX64.is_library("sherpa-onnx-c-api.lib"));
        assert!(!Platform::LinuxX64.is_library("c-api.h"));
    }

    #[test]
    fn the_pinned_manifest_has_every_platform() {
        let manifest = Manifest::pinned();
        assert!(manifest.runtime.split('.').all(|n| n.parse::<u32>().is_ok()));
        let mut used = 0;
        for platform in Platform::ALL {
            let wheels = manifest
                .wheels(platform)
                .unwrap_or_else(|| panic!("{platform:?} lacks a wheel"));
            for wheel in &wheels {
                assert!(wheel.url.starts_with("https://files.pythonhosted.org/packages/"));
                assert!(wheel.url.ends_with(&wheel.name));
            }
            used += wheels.len();
        }
        // Nothing in the file is left over from a platform that is gone.
        assert_eq!(used, manifest.wheels.len());
        assert_eq!(manifest.commit.len(), 40);
        assert_eq!(manifest.model().len(), 4);
        for file in manifest.model() {
            assert_eq!(
                file.url,
                format!(
                    "https://huggingface.co/{}/resolve/{}/{}",
                    manifest.repo, manifest.commit, file.name
                )
            );
        }
        // About 700 MB: what the Settings page says before the download.
        let size = manifest.download_size(Platform::LinuxX64).unwrap();
        assert!((650_000_000..800_000_000).contains(&size), "{size}");
    }

    #[test]
    fn the_pinned_manifest_for_speaking() {
        let manifest = Manifest::pinned_speaking();
        // The same sherpa-onnx as for writing speech down.
        assert_eq!(manifest.runtime, Manifest::pinned().runtime);
        assert_eq!(manifest.job, Job::Speak);
        assert_eq!(manifest.commit.len(), 40);
        assert_eq!(manifest.model().len(), Job::Speak.model_files().len());
        for platform in Platform::ALL {
            assert_eq!(manifest.wheels(platform), Manifest::pinned().wheels(platform));
            // About 170 to 185 MB.
            let size = manifest.download_size(platform).unwrap();
            assert!((160_000_000..200_000_000).contains(&size), "{platform:?}: {size}");
        }
        // One model's files are not taken for the other's.
        assert!(Manifest::parse_for(Job::Speak, include_str!("../assets.txt")).is_err());
    }

    #[test]
    fn a_broken_manifest_is_refused() {
        let hash = "a".repeat(64);
        let wheel = format!(
            "https://files.pythonhosted.org/packages/a/b/sherpa_onnx_bin-1-py3-none-win_amd64.whl 12 {hash}"
        );
        let model = format!(
            "model owner/repo abc\n{ENCODER} 1 {hash}\n{DECODER} 1 {hash}\n{JOINER} 1 {hash}\n{TOKENS} 1 {hash}\n"
        );
        let good = format!("runtime 1\n{wheel}\n{model}");
        let manifest = Manifest::parse(&good).unwrap();
        assert_eq!(manifest.runtime, "1");
        // Only one of the two wheels is there.
        assert_eq!(manifest.wheels(Platform::WindowsX64), None);
        assert_eq!(manifest.model()[0].url, format!("https://huggingface.co/owner/repo/resolve/abc/{ENCODER}"));

        assert!(Manifest::parse(&format!("{wheel}\n{model}")).is_err(), "no runtime line");
        assert!(Manifest::parse(&format!("runtime 1\n{wheel}\n")).is_err(), "no model line");
        assert!(
            Manifest::parse(&format!("runtime 1\nmodel owner/repo abc\n{ENCODER} 1 {hash}\n")).is_err(),
            "a model without its other files"
        );
        assert!(
            Manifest::parse(&format!("runtime 1\nhttp://example.com/x.whl 12 {hash}\n{model}")).is_err(),
            "not https"
        );
        assert!(
            Manifest::parse(&format!("runtime 1\n{model}../evil 1 {hash}\n")).is_err(),
            "a path, not a file name"
        );
        assert!(
            Manifest::parse(&good.replace(&format!("12 {hash}"), "12 abc")).is_err(),
            "short hash"
        );
        assert!(
            Manifest::parse(&good.replace(&format!("12 {hash}"), &format!("0 {hash}"))).is_err(),
            "empty file"
        );
        assert!(Manifest::parse(&format!("{good}junk\n")).is_err());
    }
}
