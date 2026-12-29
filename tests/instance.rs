//! Two cedars on one Docker: each cleans up only what is its own. A stand-in for `docker` lists
//! what a file says there is and notes how it is called, so this needs no daemon.
#![cfg(unix)]

mod common;

use cedar::config::{BrowserConfig, SandboxConfig};
use cedar::instance::Instance;
use cedar::sandbox::{DockerSandboxFactory, SandboxFactory};
use cedar::store::Store;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use uuid::Uuid;

fn docker(dir: &Path) -> String {
    let (path, d) = (dir.join("docker"), dir.display());
    let script = format!(
        "#!/bin/sh\necho \"$*\" >> '{d}/calls'\ncase \"$1 $2 $*\" in\n\
         'volume ls '*cedar.workspace*) cat '{d}/volumes';;\n\
         'ps -a '*) cat '{d}/containers';;\n\
         'ps -q '*) echo paused-mine; echo paused-theirs;;\nesac\nexit 0\n"
    );
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path.to_string_lossy().into_owned()
}

#[tokio::test]
async fn a_second_cedar_on_the_same_docker_leaves_the_first_ones_things_alone() {
    let dir = tempfile::tempdir().unwrap();
    let docker = docker(dir.path());
    let cfg = common::test_config(&[("DOCKER_BIN", &docker)]);
    let sandbox: SandboxConfig = cfg.sandbox.clone();
    let browser: BrowserConfig = cfg.browser.clone();
    let store = Store::connect("sqlite::memory:").await.unwrap();
    let path = dir.path().join("second.db");
    let owner = Instance::of_database(Some(&path)).with_store(store);
    let id = owner.id().unwrap().to_string();
    let factory = DockerSandboxFactory::new(sandbox).with_owner(owner.clone());

    let [mine, theirs, older] = [(); 3].map(|()| Uuid::now_v7());
    std::fs::write(
        dir.path().join("volumes"),
        format!("cedar-ws-{mine}\t{id}\t{mine}\ncedar-ws-{theirs}\tfirst\t{theirs}\ncedar-ws-{older}\t\t{older}\n"),
    )
    .unwrap();
    std::fs::write(
        dir.path().join("containers"),
        format!("paused-mine\t{id}\t{mine}\npaused-theirs\tfirst\t{theirs}\nolder\t\t{older}\n"),
    )
    .unwrap();

    // What a start removes when it isn't live: only its own.
    assert_eq!(factory.list_workspaces().await.unwrap(), [mine]);
    assert_eq!(factory.cleanup_orphans().await.unwrap(), 1);
    use cedar::browser::BrowserFactory;
    let browsers = cedar::browser::DockerBrowserFactory::new(browser).with_owner(owner);
    assert_eq!(browsers.cleanup_orphans().await.unwrap(), 1);
    let calls = std::fs::read_to_string(dir.path().join("calls")).unwrap();
    let changes: Vec<&str> = calls.lines().filter(|c| !c.starts_with("ps") && !c.starts_with("volume ls")).collect();
    assert_eq!(changes, ["unpause paused-mine", "rm -f paused-mine", "rm -f paused-mine"]);

    // What it makes says whose it is.
    factory.create(Uuid::now_v7(), Uuid::now_v7()).await.unwrap();
    let calls = std::fs::read_to_string(dir.path().join("calls")).unwrap();
    for made in ["volume create", "run"] {
        let call = calls.lines().rfind(|c| c.starts_with(made)).unwrap();
        assert!(call.starts_with(&format!("{made} --label cedar.instance={id} ")), "{call}");
    }

    // Without a server (no owner), everything of cedar's is found, as before.
    let anyone = DockerSandboxFactory::new(cfg.sandbox.clone());
    assert_eq!(anyone.list_workspaces().await.unwrap().len(), 3);
}
