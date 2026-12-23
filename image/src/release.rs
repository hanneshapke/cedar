//! What Cedar installs to make pictures, pinned: a release of stable-diffusion.cpp (the program
//! that runs the model) and the three files of Z-Image Turbo. `assets.txt` names the address,
//! the size and the SHA-256 of every file, so what gets installed changes only with Cedar itself
//! (see `scripts/update-image-manifest.sh`).
//!
//! stable-diffusion.cpp publishes a zip archive per kind of computer with every commit; Cedar
//! takes the ones that draw on a GPU, because a picture takes many minutes on a processor
//! alone: Metal on Apple Silicon, Vulkan on Linux and Windows (NVIDIA, AMD and Intel cards
//! alike). The model is Alibaba's Z-Image Turbo, as three files: the picture model itself,
//! quantized to four bits by the stable-diffusion.cpp project; the Qwen3 4B language model that
//! reads the description; and the autoencoder that turns the result into pixels. All three are
//! under the Apache 2.0 licence and are downloaded from Hugging Face at a pinned commit.

pub use cedar_llama::release::Asset;
use serde::Serialize;

/// A kind of computer stable-diffusion.cpp is published for and Cedar installs it on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Platform {
    MacosArm64,
    LinuxX64,
    WindowsX64,
}

impl Platform {
    pub const ALL: [Platform; 3] = [Self::MacosArm64, Self::LinuxX64, Self::WindowsX64];

    /// The computer this program was built for, if stable-diffusion.cpp is installed there.
    pub fn current() -> Option<Self> {
        Self::of(std::env::consts::OS, std::env::consts::ARCH)
    }

    /// From Rust's names for a system and a processor.
    pub fn of(os: &str, arch: &str) -> Option<Self> {
        match (os, arch) {
            ("macos", "aarch64") => Some(Self::MacosArm64),
            ("linux", "x86_64") => Some(Self::LinuxX64),
            ("windows", "x86_64") => Some(Self::WindowsX64),
            _ => None,
        }
    }

    /// The name its folder carries on the disk.
    pub fn id(self) -> &'static str {
        match self {
            Self::MacosArm64 => "macos-arm64",
            Self::LinuxX64 => "linux-x64-vulkan",
            Self::WindowsX64 => "windows-x64-vulkan",
        }
    }

    /// Whether an archive of a release is this computer's. The names carry the version of the
    /// system they were built on (`…-bin-Darwin-macOS-26.7.2-arm64.zip`), which changes from
    /// release to release, so the parts that stay are looked for.
    pub fn is_archive(self, name: &str) -> bool {
        let has = |part: &str| name.contains(part);
        name.ends_with(".zip")
            && match self {
                Self::MacosArm64 => has("-bin-Darwin-") && name.ends_with("-arm64.zip"),
                Self::LinuxX64 => has("-bin-Linux-") && name.ends_with("-x86_64-vulkan.zip"),
                Self::WindowsX64 => name.ends_with("-bin-win-vulkan-x64.zip"),
            }
    }

    /// The program that makes one picture, as it is named inside the archive.
    pub fn exe(self) -> &'static str {
        match self {
            Self::WindowsX64 => "sd-cli.exe",
            _ => "sd-cli",
        }
    }

    /// The library the program loads, which an archive must hold beside it.
    pub fn library(self) -> &'static str {
        match self {
            Self::MacosArm64 => "libstable-diffusion.dylib",
            Self::LinuxX64 => "libstable-diffusion.so",
            Self::WindowsX64 => "stable-diffusion.dll",
        }
    }
}

/// The C library the Linux archive is built against (Ubuntu 26.04's). On an older system the
/// program does not start, so Cedar does not offer to install it there.
pub const LINUX_GLIBC: (u32, u32) = (2, 43);

/// Reads `getconf GNU_LIBC_VERSION` (`glibc 2.39`).
pub fn parse_glibc(out: &str) -> Option<(u32, u32)> {
    let version = out.trim().strip_prefix("glibc ")?;
    let (major, minor) = version.split_once('.')?;
    let minor = minor.split('.').next()?;
    Some((major.parse().ok()?, minor.parse().ok()?))
}

/// The model Cedar installs: what it is called, and who made it.
pub const MODEL_ID: &str = "z-image-turbo-q4";
pub const MODEL_LABEL: &str = "Z-Image Turbo";
pub const MODEL_AUTHOR: &str = "Alibaba (Tongyi-MAI)";
pub const MODEL_LICENSE: &str = "Apache-2.0";
/// The steps the model was distilled to, and the guidance that goes with them.
pub const STEPS: u32 = 8;
pub const CFG_SCALE: &str = "1.0";

/// The least memory a graphics card needs, in MiB: the picture model's 3.9 GB and its working
/// memory at a megapixel. The language model and the autoencoder take turns with it.
pub const MIN_GPU_MB: u64 = 6_000;
/// The least memory a Mac needs, whose GPU shares it with everything else, in MiB.
pub const MIN_UNIFIED_MB: u64 = 16_000;

/// What the program is told a file of the model is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// The picture model (`--diffusion-model`).
    Diffusion,
    /// The autoencoder (`--vae`).
    Vae,
    /// The language model that reads the description (`--llm`).
    Llm,
}

impl Part {
    pub const ALL: [Part; 3] = [Self::Diffusion, Self::Vae, Self::Llm];

    fn of(word: &str) -> Option<Self> {
        match word {
            "diffusion" => Some(Self::Diffusion),
            "vae" => Some(Self::Vae),
            "llm" => Some(Self::Llm),
            _ => None,
        }
    }

    pub fn flag(self) -> &'static str {
        match self {
            Self::Diffusion => "--diffusion-model",
            Self::Vae => "--vae",
            Self::Llm => "--llm",
        }
    }
}

/// The pinned release of stable-diffusion.cpp and the pinned model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    /// The stable-diffusion.cpp release, like `master-1202-825c96f`.
    pub runtime: String,
    archives: Vec<Asset>,
    model: Vec<(Part, Asset)>,
}

fn sized(name: &str, size: &str, sha256: &str) -> Result<(u64, String), String> {
    let size: u64 = size.parse().map_err(|_| format!("{name}: {size} is not a size"))?;
    let hex = sha256.len() == 64 && sha256.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    if size == 0 || !hex {
        return Err(format!("{name}: an empty file or not a SHA-256"));
    }
    Ok((size, sha256.to_string()))
}

impl Manifest {
    /// What this version of Cedar installs.
    pub fn pinned() -> Self {
        Self::parse(include_str!("../assets.txt")).expect("image/assets.txt is checked by a test")
    }

    /// Reads `assets.txt`: `#` comments, a `runtime <release>` line, `<https address> <bytes>
    /// <sha256>` lines for its archives, and a `<part> <repository> <commit> <path> <bytes>
    /// <sha256>` line for each of the model's three files.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut runtime = None;
        let mut archives = Vec::new();
        let mut model: Vec<(Part, Asset)> = Vec::new();
        for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            let parts: Vec<&str> = line.split_whitespace().collect();
            match parts[..] {
                ["runtime", version] => runtime = Some(version.to_string()),
                [url, size, sha256] => {
                    let name = url.rsplit('/').next().unwrap_or(url);
                    if runtime.is_none() || !url.starts_with("https://") || !name.ends_with(".zip") {
                        return Err(format!("cannot read the line {line:?}"));
                    }
                    let (size, sha256) = sized(name, size, sha256)?;
                    archives.push(Asset { name: name.to_string(), url: url.to_string(), size, sha256 });
                }
                [part, repo, commit, path, size, sha256] => {
                    let part = Part::of(part).ok_or_else(|| format!("cannot read the line {line:?}"))?;
                    let name = path.rsplit('/').next().unwrap_or(path);
                    let odd = |s: &str| s.is_empty() || s.contains("..") || s.starts_with(['/', '.']) || s.contains('\\');
                    if odd(path) || odd(repo) || odd(name) || !commit.bytes().all(|b| b.is_ascii_hexdigit()) {
                        return Err(format!("{path} of {repo} is not a file of a repository"));
                    }
                    if model.iter().any(|(p, a)| *p == part || a.name == name) {
                        return Err(format!("{name} is named twice"));
                    }
                    let (size, sha256) = sized(name, size, sha256)?;
                    let url = format!("https://huggingface.co/{repo}/resolve/{commit}/{path}");
                    model.push((part, Asset { name: name.to_string(), url, size, sha256 }));
                }
                _ => return Err(format!("cannot read the line {line:?}")),
            }
        }
        for needed in Part::ALL {
            if !model.iter().any(|(p, _)| *p == needed) {
                return Err(format!("the model lacks its {needed:?} file"));
            }
        }
        Ok(Self { runtime: runtime.ok_or("no runtime line")?, archives, model })
    }

    /// The archive for a kind of computer, or nothing if the manifest lacks it.
    pub fn archive(&self, platform: Platform) -> Option<&Asset> {
        self.archives.iter().find(|a| platform.is_archive(&a.name))
    }

    /// The files of the model, with what each is.
    pub fn model(&self) -> &[(Part, Asset)] {
        &self.model
    }

    /// Bytes a first install downloads on a kind of computer.
    pub fn download_size(&self, platform: Platform) -> Option<u64> {
        let model: u64 = self.model.iter().map(|(_, a)| a.size).sum();
        Some(self.archive(platform)?.size + model)
    }

    /// The same files, fetched from another server with the path of each address kept. For
    /// tests, which serve stand-ins from a local port; the sizes and hashes still decide what is
    /// taken.
    #[doc(hidden)]
    pub fn redirect_for_tests(&mut self, base: &str) {
        for asset in self.archives.iter_mut().chain(self.model.iter_mut().map(|(_, a)| a)) {
            let path = asset.url.splitn(4, '/').nth(3).unwrap_or_default().to_string();
            asset.url = format!("{base}/{path}");
        }
    }

    /// Replaces a file's size and hash (tests, whose stand-ins are small).
    #[doc(hidden)]
    pub fn repin_for_tests(&mut self, name: &str, size: u64, sha256: &str) {
        for asset in self.archives.iter_mut().chain(self.model.iter_mut().map(|(_, a)| a)) {
            if asset.name == name {
                asset.size = size;
                asset.sha256 = sha256.to_string();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pinned_manifest_has_every_computer_and_the_whole_model() {
        let manifest = Manifest::pinned();
        assert!(manifest.runtime.starts_with("master-"), "{}", manifest.runtime);
        for platform in Platform::ALL {
            let archive = manifest.archive(platform).unwrap_or_else(|| panic!("no archive for {platform:?}"));
            assert!(archive.url.starts_with("https://github.com/leejet/stable-diffusion.cpp/releases/download/"), "{}", archive.url);
            assert!(archive.url.contains(&manifest.runtime));
            // One archive each: no other computer's is taken for it.
            assert_eq!(Platform::ALL.iter().filter(|p| p.is_archive(&archive.name)).count(), 1, "{}", archive.name);
            assert!(manifest.download_size(platform).unwrap() > 6_000_000_000);
        }
        let parts: Vec<Part> = manifest.model().iter().map(|(p, _)| *p).collect();
        assert_eq!(parts, Part::ALL);
        for (_, file) in manifest.model() {
            assert!(file.url.starts_with("https://huggingface.co/") && file.url.contains("/resolve/"), "{}", file.url);
            assert!(!file.name.contains('/'));
        }
        assert_eq!(manifest.model()[1].1.name, "ae.safetensors");
    }

    #[test]
    fn archives_are_told_apart_by_what_stays_in_their_names() {
        let names = [
            ("sd-master-825c96f-bin-Darwin-macOS-26.7.2-arm64.zip", Some(Platform::MacosArm64)),
            ("sd-master-0000000-bin-Darwin-macOS-27.0-arm64.zip", Some(Platform::MacosArm64)),
            ("sd-master-825c96f-bin-Linux-Ubuntu-26.04-x86_64-vulkan.zip", Some(Platform::LinuxX64)),
            ("sd-master-825c96f-bin-Linux-Ubuntu-26.04-x86_64.zip", None),
            ("sd-master-825c96f-bin-Linux-Ubuntu-24.04-x86_64-rocm-10.1.0.zip", None),
            ("sd-master-825c96f-bin-win-vulkan-x64.zip", Some(Platform::WindowsX64)),
            ("sd-master-825c96f-bin-win-cuda12-x64.zip", None),
            ("cudart-sd-bin-win-cu12-x64.zip", None),
        ];
        for (name, platform) in names {
            assert_eq!(Platform::ALL.into_iter().find(|p| p.is_archive(name)), platform, "{name}");
        }
        assert_eq!(Platform::of("linux", "aarch64"), None);
        assert_eq!(Platform::of("macos", "x86_64"), None);
    }

    #[test]
    fn a_manifest_that_is_not_one_is_refused() {
        let good = include_str!("../assets.txt");
        assert!(Manifest::parse(good).is_ok());
        let without = |word: &str| good.lines().filter(|l| !l.starts_with(word)).collect::<Vec<_>>().join("\n");
        assert_eq!(Manifest::parse(&without("runtime")).unwrap_err().split(' ').next(), Some("cannot"));
        assert!(Manifest::parse(&without("vae")).unwrap_err().contains("lacks its Vae"));
        for bad in [
            "runtime x\nhttp://example.com/a.zip 5 0000000000000000000000000000000000000000000000000000000000000000",
            "runtime x\nhttps://example.com/a.zip 0 0000000000000000000000000000000000000000000000000000000000000000",
            "runtime x\nhttps://example.com/a.zip 5 xyz",
            "runtime x\nllm a/b abc ../etc/passwd 5 0000000000000000000000000000000000000000000000000000000000000000",
            "runtime x\nllm a/b zzz f.gguf 5 0000000000000000000000000000000000000000000000000000000000000000",
            "runtime x\nwhat a/b abc f.gguf 5 0000000000000000000000000000000000000000000000000000000000000000",
        ] {
            assert!(Manifest::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_c_library_of_a_linux() {
        assert_eq!(parse_glibc("glibc 2.39\n"), Some((2, 39)));
        assert_eq!(parse_glibc("glibc 2.43.1"), Some((2, 43)));
        assert_eq!(parse_glibc("musl 1.2"), None);
        assert!(parse_glibc("glibc 2.39").unwrap() < LINUX_GLIBC);
    }
}
