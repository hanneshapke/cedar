//! Workspaces with encryption on (see `sandbox::seal`), against a real Docker daemon:
//!
//!     docker build -t cedar-sandbox sandbox/
//!     cargo test --test sealed_workspaces -- --ignored
//!
//! Set CEDAR_TEST_SANDBOX_IMAGE to use a different image. Turning encryption on or off goes
//! through every workspace on the daemon, so the tests here take turns.

use cedar::config::SandboxConfig;
use cedar::instance::Instance;
use cedar::policy::Policy;
use cedar::sandbox::seal::{self, Backing};
use cedar::sandbox::{leftovers, DockerSandboxFactory, Seal, SandboxFactory};
use cedar_vault::{KdfParams, Vault};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

/// Held by each test: they would see each other's workspaces.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const SECOND: Duration = Duration::from_secs(1);
const SECRET: &str = "topsecret-berlin-forecast";

fn config() -> SandboxConfig {
    SandboxConfig {
        openshell_bin: "openshell".into(),
        openshell_workspace: "default".into(),
        docker_bin: "docker".into(),
        image: std::env::var("CEDAR_TEST_SANDBOX_IMAGE").unwrap_or_else(|_| "cedar-sandbox:latest".into()),
        policy: Policy::offline(),
        openshell_policy: Policy::offline(),
        network: "none".into(),
        memory: "256m".into(),
        cpus: "1".into(),
        tools_dir: None,
        tools_network: "none".into(),
    }
}

/// A seal under a fresh key file, its sealed workspaces in `dir`.
fn seal(dir: &std::path::Path) -> Arc<Seal> {
    let keys = dir.join("cedar.db.keys");
    let (_, master, _) = Vault::create(&keys, "a long enough password", None, KdfParams::for_tests()).unwrap();
    Arc::new(Seal::new(master.db_key(cedar_vault::WORKSPACES), Seal::dir_beside(&keys), "64m".into()).unwrap())
}

fn sealed_file(dir: &std::path::Path, ws: Uuid) -> std::path::PathBuf {
    dir.join("workspaces").join(format!("{ws}.sealed"))
}

/// How many entries the volume shows to a container of its own.
fn entries(ws: Uuid) -> usize {
    let out = Command::new("docker")
        .args(["run", "--rm", "-v", &format!("cedar-ws-{ws}:/w"), &config().image, "sh", "-c", "ls -A /w | wc -l"])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim().parse().unwrap()
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn a_sealed_workspace_lives_in_memory_and_comes_back_from_its_seal() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let factory = DockerSandboxFactory::new(config()).with_seal(seal(dir.path()));
    let ws = Uuid::now_v7();

    let sb = factory.create(Uuid::now_v7(), ws).await.unwrap();
    sb.exec(&format!("mkdir -p notes && echo {SECRET} > notes/today.txt"), 10 * SECOND, 1000).await.unwrap();
    assert_eq!(seal::backing("docker", ws).await.unwrap(), Backing::Memory);

    // The end of the run: sealed, and nothing of the files readable in the sealed file.
    factory.seal_workspace(ws).await.unwrap();
    let sealed = std::fs::read(sealed_file(dir.path(), ws)).unwrap();
    assert!(!sealed.windows(SECRET.len()).any(|w| w == SECRET.as_bytes()));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(sealed_file(dir.path(), ws)).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    // The sandbox goes (a restart, a lock): so do the plain files.
    sb.destroy().await;
    assert_eq!(entries(ws), 0);
    // Sealing now, with nothing holding the files, keeps the last seal instead of an empty one.
    factory.seal_workspace(ws).await.unwrap();
    assert_eq!(std::fs::read(sealed_file(dir.path(), ws)).unwrap(), sealed);

    // The files API restores them for the look, and they are gone again after it.
    let listing = factory.list_workspace_files(ws).await.unwrap();
    assert_eq!(listing.files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["notes/today.txt"]);
    let read = factory.read_workspace_file(ws, "notes/today.txt", 100).await.unwrap().unwrap();
    assert_eq!(read.bytes, format!("{SECRET}\n").as_bytes());
    assert!(factory.read_workspace_file(ws, "missing.txt", 100).await.unwrap().is_none());
    assert_eq!(entries(ws), 0);

    // The next run finds them where they were.
    let sb = factory.create(Uuid::now_v7(), ws).await.unwrap();
    let out = sb.exec("cat notes/today.txt && echo more >> notes/today.txt", 10 * SECOND, 1000).await.unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), format!("{SECRET}\n"));
    // While it holds them, the files API reads the live files, not the seal.
    let read = factory.read_workspace_file(ws, "notes/today.txt", 100).await.unwrap().unwrap();
    assert_eq!(read.bytes, format!("{SECRET}\nmore\n").as_bytes());
    factory.seal_workspace(ws).await.unwrap();
    sb.destroy().await;

    // Removing the workspace removes its seal.
    factory.remove_workspace(ws).await.unwrap();
    assert!(!sealed_file(dir.path(), ws).exists());
    assert_eq!(seal::backing("docker", ws).await.unwrap(), Backing::Missing);
    assert!(!factory.list_workspaces().await.unwrap().contains(&ws));
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn a_damaged_seal_stops_the_run_instead_of_starting_empty() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let factory = DockerSandboxFactory::new(config()).with_seal(seal(dir.path()));
    let ws = Uuid::now_v7();
    let sb = factory.create(Uuid::now_v7(), ws).await.unwrap();
    sb.exec(&format!("echo {SECRET} > a.txt"), 10 * SECOND, 1000).await.unwrap();
    factory.seal_workspace(ws).await.unwrap();
    sb.destroy().await;

    let path = sealed_file(dir.path(), ws);
    let mut bytes = std::fs::read(&path).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    std::fs::write(&path, &bytes).unwrap();
    assert!(factory.create(Uuid::now_v7(), ws).await.is_err());
    assert!(factory.read_workspace_file(ws, "a.txt", 100).await.is_err());
    // The damaged seal is still there, for whoever looks into it: nothing sealed over it.
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    factory.remove_workspace(ws).await.unwrap();
}

/// What a crash leaves: the kept sandbox (paused), and a container of the files API.
#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn leftover_containers_go_with_the_plain_files_they_hold() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let factory = DockerSandboxFactory::new(config()).with_seal(seal(dir.path()));
    let (kept, looked_at) = (Uuid::now_v7(), Uuid::now_v7());
    let mut sandboxes = Vec::new();
    for ws in [kept, looked_at] {
        let sb = factory.create(Uuid::now_v7(), ws).await.unwrap();
        sb.exec(&format!("echo {SECRET} > a.txt"), 10 * SECOND, 1000).await.unwrap();
        factory.seal_workspace(ws).await.unwrap();
        sandboxes.push(sb);
    }
    sandboxes[0].pause().await;
    let volume = format!("cedar-ws-{looked_at}:/workspace");
    let run = Command::new("docker").args(["run", "-d", "-v", &volume, &config().image, "sleep", "300"]).output().unwrap();
    assert!(run.status.success());
    sandboxes[1].destroy().await;
    assert!(seal::held("docker", kept).await.unwrap() && seal::held("docker", looked_at).await.unwrap());

    assert!(leftovers::remove("docker", &Instance::default()).await.unwrap() >= 2);
    for ws in [kept, looked_at] {
        assert!(!seal::held("docker", ws).await.unwrap());
        assert_eq!(entries(ws), 0, "the files are still in memory");
        // As they were sealed, they come back.
        let read = factory.read_workspace_file(ws, "a.txt", 100).await.unwrap().unwrap();
        assert_eq!(read.bytes, format!("{SECRET}\n").as_bytes());
        factory.remove_workspace(ws).await.unwrap();
    }
    assert_eq!(leftovers::remove("docker", &Instance::default()).await.unwrap(), 0);
}

#[tokio::test]
#[ignore = "needs Docker and the cedar-sandbox image"]
async fn turning_encryption_on_seals_workspaces_on_disk_and_off_writes_them_back() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let plain = DockerSandboxFactory::new(config());
    let ws = Uuid::now_v7();
    let sb = plain.create(Uuid::now_v7(), ws).await.unwrap();
    sb.exec(&format!("echo {SECRET} > before.txt"), 10 * SECOND, 1000).await.unwrap();
    sb.destroy().await;
    assert_eq!(seal::backing("docker", ws).await.unwrap(), Backing::Disk);

    // On: the next start seals it and removes the volume on disk.
    let sealing = DockerSandboxFactory::new(config()).with_seal(seal(dir.path()));
    assert_eq!(sealing.prepare_workspaces().await.unwrap(), 1);
    assert!(sealed_file(dir.path(), ws).exists());
    assert_eq!(seal::backing("docker", ws).await.unwrap(), Backing::Missing);
    assert_eq!(sealing.prepare_workspaces().await.unwrap(), 0);
    let read = sealing.read_workspace_file(ws, "before.txt", 100).await.unwrap().unwrap();
    assert_eq!(read.bytes, format!("{SECRET}\n").as_bytes());
    let sb = sealing.create(Uuid::now_v7(), ws).await.unwrap();
    sb.exec("echo while-on > during.txt", 10 * SECOND, 1000).await.unwrap();
    sealing.seal_workspace(ws).await.unwrap();
    sb.destroy().await;

    // Off: back on disk, both files, and no seal left.
    assert_eq!(sealing.unseal_all().await.unwrap(), 1);
    assert!(!sealed_file(dir.path(), ws).exists());
    assert_eq!(seal::backing("docker", ws).await.unwrap(), Backing::Disk);
    let names: Vec<String> = plain.list_workspace_files(ws).await.unwrap().files.into_iter().map(|f| f.path).collect();
    assert_eq!(names, ["before.txt", "during.txt"]);
    plain.remove_workspace(ws).await.unwrap();
}

/// Not ignored: needs no Docker, only a `docker` that can't be run.
#[tokio::test]
async fn without_docker_encryption_turns_off_unless_a_workspace_is_sealed() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = config();
    cfg.docker_bin = dir.path().join("no-docker-here").to_string_lossy().into_owned();
    let seal = seal(dir.path());
    let docker = DockerSandboxFactory::new(cfg).with_seal(seal.clone());
    // Nothing sealed: nothing to write back, so turning encryption off goes ahead.
    assert_eq!(docker.unseal_all().await.unwrap(), 0);
    // A sealed workspace would be lost with the key file, so it stops there.
    let ws = Uuid::new_v4();
    std::fs::create_dir_all(dir.path().join("workspaces")).unwrap();
    std::fs::write(sealed_file(dir.path(), ws), b"sealed").unwrap();
    let error = docker.unseal_all().await.unwrap_err();
    assert!(format!("{error:#}").contains("needs Docker"), "{error:#}");
}

/// Needs no Docker: only the sealed files change.
#[tokio::test]
async fn sealed_workspaces_move_to_a_new_key() {
    use cedar_vault::{stream, WORKSPACES};
    let dir = tempfile::tempdir().unwrap();
    let keys = dir.path().join("cedar.db.keys");
    let (mut vault, old, _) = Vault::create(&keys, "a long enough password", None, KdfParams::for_tests()).unwrap();
    let (new, _) = vault.rotate(&old, "a long enough password").unwrap();
    let (old, new) = (old.db_key(WORKSPACES), new.db_key(WORKSPACES));
    let seal = Seal::new(new.clone(), Seal::dir_beside(&keys), "64m".into()).unwrap();
    let files = SECRET.repeat(20_000);
    let put = async |ws: Uuid, key: &cedar_vault::DbKey| {
        let mut out = Vec::new();
        stream::seal(key.bytes(), ws.as_bytes(), files.as_bytes(), &mut out).await.unwrap();
        std::fs::write(sealed_file(dir.path(), ws), &out).unwrap();
        out
    };
    let (moves, moved, damaged) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    put(moves, &old).await;
    let as_it_was = put(moved, &new).await;
    let mut cut = put(damaged, &old).await;
    cut.truncate(cut.len() / 2);
    std::fs::write(sealed_file(dir.path(), damaged), &cut).unwrap();
    let left = sealed_file(dir.path(), Uuid::now_v7()).with_extension("sealing");
    std::fs::write(&left, "from a crash").unwrap();

    assert_eq!(seal.change_key(std::slice::from_ref(&old)).await.unwrap(), 1);
    let now = std::fs::read(sealed_file(dir.path(), moves)).unwrap();
    let mut plain = Vec::new();
    stream::open(new.bytes(), moves.as_bytes(), now.as_slice(), &mut plain).await.unwrap();
    assert!(plain == files.as_bytes());
    assert!(stream::open(old.bytes(), moves.as_bytes(), now.as_slice(), tokio::io::sink()).await.is_err());
    assert!(std::fs::read(sealed_file(dir.path(), moved)).unwrap() == as_it_was);
    assert!(std::fs::read(sealed_file(dir.path(), damaged)).unwrap() == cut, "a damaged one is left alone");
    assert!(!left.exists());
    assert_eq!(seal.change_key(&[old]).await.unwrap(), 0);
}

/// Docker's default log driver writes what a container prints to the disk: here, the plain files.
/// A stand-in for `docker` notes how it is run, so this needs no daemon.
#[cfg(unix)]
#[tokio::test]
async fn docker_keeps_no_log_of_a_workspace_being_sealed_or_restored() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let (docker, calls) = (dir.path().join("docker"), dir.path().join("calls"));
    // Reads what it is given only when restoring (`-i`), as the real one does.
    let script = format!("#!/bin/sh\necho \"$*\" | head -n 1 >> '{}'\ncase \"$*\" in *' -i '*) cat > /dev/null;; *) echo files;; esac\n", calls.display());
    std::fs::write(&docker, script).unwrap();
    std::fs::set_permissions(&docker, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (docker, seal, ws) = (docker.to_str().unwrap(), seal(dir.path()), Uuid::now_v7());

    seal.seal(docker, &config(), ws).await.unwrap();
    seal.restore(docker, &config(), ws, ":", &[]).await.unwrap();
    let calls = std::fs::read_to_string(calls).unwrap();
    assert_eq!(calls.lines().count(), 2, "{calls}");
    for call in calls.lines() {
        assert!(call.starts_with("run ") && call.contains("--log-driver none"), "{call}");
    }
}
