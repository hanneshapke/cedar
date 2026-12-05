//! Running llama.cpp's `llama-server` as Cedar's model server, shared by the desktop app and the
//! Linux command: what GPU a machine has ([`gpu`]), which pinned llama.cpp build suits it
//! ([`release`]), which model fits its memory ([`catalog`]), and how the server is started
//! ([`server`]). Those four only read and decide; [`install`] downloads and unpacks what they chose.

pub mod catalog;
pub mod gpu;
pub mod install;
pub mod probe;
pub mod release;
pub mod server;

use serde::Serialize;

/// What Cedar would install on a machine: the GPU it chose, the llama.cpp build for it, and the
/// model that fits.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Plan {
    pub gpu: gpu::Gpu,
    pub build: release::Build,
    pub model: &'static catalog::Model,
}

/// The least memory, in MiB, of a machine whose GPU shares it: a little under 32 GB.
const MIN_UNIFIED_MB: u64 = 31_000;

/// The plan for a machine, or nothing when no GPU on it can run a model from the catalog (the
/// caller then offers only the model servers the user sets up themselves). With several GPUs the
/// one with the most memory is used; they are not added up. `experimental`: whether the user
/// allows the catalog's experimental models, and which; one of those is then chosen where it fits.
pub fn plan(
    os: release::Os,
    arch: release::Arch,
    gpus: &[gpu::Gpu],
    experimental: catalog::Experimental,
) -> Option<Plan> {
    let gpu = gpus.iter().max_by_key(|g| g.budget_mb())?;
    // A Mac shares its memory with the model, and macOS, Docker and Cedar need theirs: below
    // 32 GB a model that works well for Cedar leaves them too little (the website asks for 32 GB
    // too, and says of smaller Macs that a hosted provider does much better).
    if gpu.unified && gpu.memory_mb < MIN_UNIFIED_MB {
        return None;
    }
    let build = release::choose_build(os, arch, gpu)?;
    let model = catalog::choose_model(gpu.budget_mb(), experimental)?;
    Some(Plan {
        gpu: gpu.clone(),
        build,
        model,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use catalog::Experimental::{Any, Model, No};
    use gpu::{Gpu, Vendor};
    use release::{Arch, Build, Os};

    #[test]
    fn the_largest_gpu_decides() {
        let small = Gpu::dedicated(Vendor::Intel, "Intel(R) UHD Graphics 770", 1024);
        let big = Gpu {
            driver: Some((560, 94)),
            ..Gpu::dedicated(Vendor::Nvidia, "NVIDIA GeForce RTX 4090", 24564)
        };
        let plan = plan(Os::Windows, Arch::X64, &[small.clone(), big.clone()], No).unwrap();
        assert_eq!(plan.gpu, big);
        assert_eq!(plan.build, Build::WinCuda);
        assert_eq!(plan.model.id, "qwen3.6-35b-a3b");
        // A 12 GB card gets the small model, with CUDA all the same.
        let twelve = Gpu {
            driver: Some((560, 94)),
            ..Gpu::dedicated(Vendor::Nvidia, "NVIDIA GeForce RTX 3060", 12288)
        };
        let plan = super::plan(Os::Windows, Arch::X64, &[twelve], No).unwrap();
        assert_eq!(
            (plan.model.id, plan.model.small, plan.build),
            ("gemma-4-12b", true, Build::WinCuda)
        );
        // The integrated one alone is not enough for any model.
        assert_eq!(super::plan(Os::Windows, Arch::X64, &[small], No), None);
        assert_eq!(super::plan(Os::Windows, Arch::X64, &[], No), None);
    }

    #[test]
    fn macs_by_memory() {
        let mac = |gb: u64| plan(Os::Macos, Arch::Arm64, &[Gpu::apple(gb << 30)], No);
        assert_eq!(mac(16), None);
        // Two thirds of 24 GB would hold a small model, but leave the system too little.
        assert_eq!(mac(24), None);
        assert_eq!(mac(32).unwrap().model.id, "gemma-4-26b-a4b");
        assert_eq!(mac(36).unwrap().model.id, "qwen3.6-35b-a3b");
        assert_eq!(mac(48).unwrap().model.id, "qwen3.6-35b-a3b");
        assert_eq!(mac(64).unwrap().model.id, "qwen3.6-35b-a3b");
        assert_eq!(mac(96).unwrap().model.id, "qwen3.6-35b-a3b");
        assert_eq!(mac(128).unwrap().model.id, "qwen3.5-122b-a10b");
        assert_eq!(mac(32).unwrap().build, Build::MacosMetal);
        // An Intel Mac has no build with Metal.
        assert_eq!(
            plan(Os::Macos, Arch::X64, &[Gpu::apple(64 << 30)], No),
            None
        );
    }

    #[test]
    fn experimental_models_when_allowed() {
        let mac = |gb: u64| plan(Os::Macos, Arch::Arm64, &[Gpu::apple(gb << 30)], Any);
        // A Mac too small for any model stays without one.
        assert_eq!(mac(24), None);
        assert_eq!(mac(32).unwrap().model.id, "inkling-2-mini");
        assert_eq!(mac(64).unwrap().model.id, "inkling-2-mini");
        assert_eq!(mac(128).unwrap().model.id, "qwen3.5-122b-a10b");
        let gpus = [Gpu::apple(64 << 30)];
        let named = plan(Os::Macos, Arch::Arm64, &gpus, Model("qwen4-35b-a3b"));
        assert_eq!(named.unwrap().model.id, "qwen4-35b-a3b");
    }
}
