//! Getting sherpa-onnx and the model onto the disk: download (picking up where an earlier try
//! stopped), check against the pinned size and SHA-256, unpack. Nothing needs administrator
//! rights; everything goes under one folder the caller names:
//!
//! ```text
//! <root>/runtime/<release>-<platform>/   the job's program and the libraries it loads
//! <root>/models/<model>/                 the model's files
//! <root>/downloads/                      wheels on their way, removed once unpacked
//! ```
//!
//! Writing speech down and speaking (see [`Job`]) are installed under a root of their own each, so
//! either can be removed without the other.

use crate::release::{Asset, Job, Manifest, Platform, DECODER, ENCODER, JOINER, TOKENS};
pub use cedar_llama::install::{Error, Event};
use cedar_llama::install::{fetch, have, need_space};
use std::path::{Path, PathBuf};
use tokio_util::sync::CancellationToken;

fn io(what: &str, path: &Path, e: std::io::Error) -> Error {
    Error::Io(format!("{what} {}: {e}", path.display()))
}

/// The folder a release of sherpa-onnx is unpacked into.
pub fn runtime_dir(root: &Path, manifest: &Manifest, platform: Platform) -> PathBuf {
    root.join("runtime")
        .join(format!("{}-{}", manifest.runtime, platform.id()))
}

/// The program of the pinned release, if that release is installed.
pub fn installed_runtime(root: &Path, manifest: &Manifest, platform: Platform) -> Option<PathBuf> {
    let exe = runtime_dir(root, manifest, platform).join(platform.exe(manifest.job));
    exe.is_file().then_some(exe)
}

/// The speech-to-text model on the disk: what the program is given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelFiles {
    pub encoder: PathBuf,
    pub decoder: PathBuf,
    pub joiner: PathBuf,
    pub tokens: PathBuf,
}

impl ModelFiles {
    /// The files in the folder they are kept in.
    pub fn in_dir(dir: &Path) -> Self {
        Self {
            encoder: dir.join(ENCODER),
            decoder: dir.join(DECODER),
            joiner: dir.join(JOINER),
            tokens: dir.join(TOKENS),
        }
    }
}

/// The folder the files of a job's model are kept in.
pub fn model_dir(root: &Path, job: Job) -> PathBuf {
    root.join("models").join(job.model_id())
}

/// The model's folder, if all of its files are fully downloaded. A file has its name only once
/// its hash was checked, so the size is all that is looked at here.
pub fn installed_model(root: &Path, manifest: &Manifest) -> Option<PathBuf> {
    let dir = model_dir(root, manifest.job);
    let whole = |file: &Asset| {
        std::fs::metadata(dir.join(&file.name)).is_ok_and(|m| m.is_file() && m.len() == file.size)
    };
    manifest.model().iter().all(whole).then_some(dir)
}

/// Takes out of a wheel what Cedar runs, into `dir`, flat: the one program from the programs'
/// wheel (which holds some forty), the libraries from the other. On Linux and macOS the
/// program looks for its libraries in its own folder; on Windows that is where they are looked
/// for anyway. Nothing else of the wheel is written, and nothing outside `dir`.
pub fn unpack(wheel: &Path, dir: &Path, platform: Platform, job: Job) -> Result<(), Error> {
    let bad = |e: &dyn std::fmt::Display| Error::Unpack(format!("{}: {e}", wheel.display()));
    std::fs::create_dir_all(dir).map_err(|e| io("creating", dir, e))?;
    let file = std::fs::File::open(wheel).map_err(|e| io("opening", wheel, e))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| bad(&e))?;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| bad(&e))?;
        if !entry.is_file() {
            continue;
        }
        let path = entry.name().replace('\\', "/");
        let name = path.rsplit('/').next().unwrap_or_default().to_string();
        // The program is in `<name>.data/data/bin/` (`Scripts/` on Windows); the libraries are
        // in `sherpa_onnx/lib/`. The Windows wheel repeats them in `Scripts/`, which is skipped.
        let program = name == platform.exe(job) && path.contains(".data/data/");
        let library = path.starts_with("sherpa_onnx/lib/") && platform.is_library(&name);
        if !(program || library) || name.is_empty() {
            continue;
        }
        let dest = dir.join(&name);
        let mut out = std::fs::File::create(&dest).map_err(|e| io("writing", &dest, e))?;
        std::io::copy(&mut entry, &mut out).map_err(|e| bad(&e))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = if program { 0o755 } else { 0o644 };
            std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(mode))
                .map_err(|e| io("marking", &dest, e))?;
        }
    }
    Ok(())
}

async fn fetch_all(
    files: &[(Asset, PathBuf)],
    cancel: &CancellationToken,
    on_event: &impl Fn(Event),
) -> Result<(), Error> {
    let total: u64 = files.iter().map(|(a, _)| a.size).sum();
    let mut before = 0;
    for (asset, dest) in files {
        fetch(
            &asset.url,
            dest,
            asset.size,
            &asset.sha256,
            cancel,
            |got| match got {
                Some(got) => on_event(Event::Downloading {
                    got: before + got,
                    total,
                }),
                None => on_event(Event::Checking),
            },
        )
        .await?;
        before += asset.size;
    }
    Ok(())
}

/// Installs the pinned release of sherpa-onnx under `root` and returns its program. Already
/// there: nothing is downloaded. The folder gets its name only once everything is unpacked, so
/// a try that stopped halfway is never taken for an install; other releases are removed at the
/// end.
pub async fn install_runtime(
    manifest: &Manifest,
    platform: Platform,
    root: &Path,
    cancel: &CancellationToken,
    on_event: impl Fn(Event),
) -> Result<PathBuf, Error> {
    if let Some(exe) = installed_runtime(root, manifest, platform) {
        return Ok(exe);
    }
    let wheels = manifest.wheels(platform).ok_or_else(|| {
        Error::Unpack(format!(
            "sherpa-onnx {} has no build for {}",
            manifest.runtime,
            platform.id()
        ))
    })?;
    let downloads = root.join("downloads");
    let files: Vec<(Asset, PathBuf)> = wheels
        .into_iter()
        .map(|w| {
            let dest = downloads.join(&w.name);
            (w, dest)
        })
        .collect();
    let total: u64 = files.iter().map(|(a, _)| a.size).sum();
    let mut done = 0;
    for (asset, dest) in &files {
        done += have(dest, asset.size).await;
    }
    // The wheels, and about three times their size unpacked.
    need_space(root, (total - done) + 3 * total)?;
    fetch_all(&files, cancel, &on_event).await?;

    on_event(Event::Unpacking);
    let dir = runtime_dir(root, manifest, platform);
    let staging = dir.with_extension("tmp");
    let unpacked = {
        let staging = staging.clone();
        let job = manifest.job;
        let wheels: Vec<PathBuf> = files.iter().map(|(_, dest)| dest.clone()).collect();
        tokio::task::spawn_blocking(move || {
            let _ = std::fs::remove_dir_all(&staging);
            wheels
                .iter()
                .try_for_each(|wheel| unpack(wheel, &staging, platform, job))
        })
        .await
        .map_err(|e| Error::Io(e.to_string()))?
    };
    if let Err(e) = unpacked {
        let _ = tokio::fs::remove_dir_all(&staging).await;
        return Err(e);
    }
    let libraries = std::fs::read_dir(&staging).is_ok_and(|entries| {
        entries
            .flatten()
            .any(|e| platform.is_library(&e.file_name().to_string_lossy()))
    });
    if !staging.join(platform.exe(manifest.job)).is_file() || !libraries {
        let _ = tokio::fs::remove_dir_all(&staging).await;
        return Err(Error::Unpack(format!(
            "sherpa-onnx {} has no {} or none of its libraries",
            manifest.runtime,
            platform.exe(manifest.job)
        )));
    }
    let _ = tokio::fs::remove_dir_all(&dir).await;
    tokio::fs::rename(&staging, &dir)
        .await
        .map_err(|e| io("saving", &dir, e))?;

    // The wheels, and whatever an earlier version of Cedar installed.
    let _ = tokio::fs::remove_dir_all(&downloads).await;
    if let Ok(mut entries) = tokio::fs::read_dir(root.join("runtime")).await {
        while let Ok(Some(entry)) = entries.next_entry().await {
            if entry.path() != dir {
                let _ = tokio::fs::remove_dir_all(entry.path()).await;
            }
        }
    }
    Ok(dir.join(platform.exe(manifest.job)))
}

/// Downloads the model into its folder under `root` and says where that is.
pub async fn install_model(
    manifest: &Manifest,
    root: &Path,
    cancel: &CancellationToken,
    on_event: impl Fn(Event),
) -> Result<PathBuf, Error> {
    let dir = model_dir(root, manifest.job);
    let files: Vec<(Asset, PathBuf)> = manifest
        .model()
        .iter()
        .map(|f| (f.clone(), dir.join(&f.name)))
        .collect();
    let total: u64 = files.iter().map(|(a, _)| a.size).sum();
    let mut on_disk = 0;
    for (asset, dest) in &files {
        on_disk += have(dest, asset.size).await;
    }
    if on_disk < total {
        need_space(&dir, total - on_disk)?;
    }
    fetch_all(&files, cancel, &on_event).await?;
    Ok(dir)
}

/// Deletes everything that was installed or half downloaded. A folder that is not there is fine.
pub async fn remove(root: &Path) -> Result<(), Error> {
    for part in ["runtime", "models", "downloads"] {
        let dir = root.join(part);
        match tokio::fs::remove_dir_all(&dir).await {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(io("deleting", &dir, e)),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::release::MODEL_ID;
    use sha2::{Digest, Sha256};
    use std::io::Write;
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn temp(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("cedar-voice-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sha(bytes: &[u8]) -> String {
        hex::encode(Sha256::digest(bytes))
    }

    /// A zip archive of `(path, contents)`.
    fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        for (path, contents) in entries {
            writer.start_file(*path, options).unwrap();
            writer.write_all(contents).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    /// A server that answers `GET /<name>` with that file, and counts what it served.
    async fn serve(files: Vec<(String, Vec<u8>)>) -> (String, Arc<std::sync::Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = asked.clone();
        let files = Arc::new(files);
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let (files, log) = (files.clone(), log.clone());
                tokio::spawn(async move {
                    let mut request = Vec::new();
                    let mut buf = [0u8; 1024];
                    while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                        match socket.read(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => request.extend_from_slice(&buf[..n]),
                        }
                    }
                    let text = String::from_utf8_lossy(&request).into_owned();
                    let path = text.split_whitespace().nth(1).unwrap_or("/").to_string();
                    log.lock().unwrap().push(path.clone());
                    let found = files.iter().find(|(name, _)| path.ends_with(name.as_str()));
                    let response = match found {
                        Some((_, body)) => {
                            let mut r = format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                body.len()
                            )
                            .into_bytes();
                            r.extend_from_slice(body);
                            r
                        }
                        None => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
                    };
                    let _ = socket.write_all(&response).await;
                    let _ = socket.shutdown().await;
                });
            }
        });
        (base, asked)
    }

    /// A manifest whose files are `files`, served from `base`.
    fn manifest(base: &str, platform: Platform, wheels: &[&[u8]; 2], model: &[(&str, &[u8])]) -> Manifest {
        let mut text = String::from("runtime 9.9.9\n");
        for (name, body) in platform.wheels("9.9.9").iter().zip(wheels) {
            // The manifest takes https addresses only; the test's server is put in afterwards.
            text.push_str(&format!("https://test.invalid/{name} {} {}\n", body.len(), sha(body)));
        }
        text.push_str("model owner/repo abc\n");
        for (name, body) in model {
            text.push_str(&format!("{name} {} {}\n", body.len(), sha(body)));
        }
        let mut manifest = Manifest::parse(&text).unwrap();
        manifest.redirect_for_tests(base);
        manifest
    }

    const MODEL: [(&str, &[u8]); 4] = [
        (ENCODER, b"the encoder"),
        (DECODER, b"the decoder"),
        (JOINER, b"the joiner"),
        (TOKENS, b"a 0\nb 1\n"),
    ];

    #[tokio::test]
    async fn the_runtime_is_unpacked_flat() {
        let platform = Platform::LinuxX64;
        let bin = zip_of(&[
            ("sherpa_onnx_bin-9.9.9.data/data/bin/sherpa-onnx-offline", b"#!program"),
            ("sherpa_onnx_bin-9.9.9.data/data/bin/sherpa-onnx-offline-tts", b"another program"),
            ("sherpa_onnx_bin-9.9.9.dist-info/RECORD", b"..."),
        ]);
        let core = zip_of(&[
            ("sherpa_onnx/lib/libonnxruntime.so", b"onnx"),
            ("sherpa_onnx/lib/libsherpa-onnx-c-api.so", b"c api"),
            ("sherpa_onnx/include/sherpa-onnx/c-api/c-api.h", b"header"),
            ("sherpa_onnx/__main__.py", b"python"),
            // Not under sherpa_onnx/lib: left alone, whatever it is called.
            ("../../evil.so", b"evil"),
            ("elsewhere/libevil.so", b"evil"),
        ]);
        let (base, asked) = serve(vec![
            (platform.wheels("9.9.9")[0].clone(), bin.clone()),
            (platform.wheels("9.9.9")[1].clone(), core.clone()),
        ])
        .await;
        let manifest = manifest(&base, platform, &[&bin, &core], &MODEL);
        let root = temp("runtime");
        // What an earlier version left behind goes once the new one is in.
        std::fs::create_dir_all(root.join("runtime/1.0.0-linux-x64")).unwrap();
        assert_eq!(installed_runtime(&root, &manifest, platform), None);

        let cancel = CancellationToken::new();
        let events = std::sync::Mutex::new(Vec::new());
        let exe = install_runtime(&manifest, platform, &root, &cancel, |e| events.lock().unwrap().push(e))
            .await
            .unwrap();
        let dir = root.join("runtime/9.9.9-linux-x64");
        assert_eq!(exe, dir.join("sherpa-onnx-offline"));
        assert_eq!(installed_runtime(&root, &manifest, platform), Some(exe.clone()));
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, ["libonnxruntime.so", "libsherpa-onnx-c-api.so", "sherpa-onnx-offline"]);
        assert_eq!(std::fs::read(&exe).unwrap(), b"#!program");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&exe).unwrap().permissions().mode() & 0o777, 0o755);
        }
        // Nothing was written outside the folder, and the leftovers are gone.
        assert!(!root.join("evil.so").exists() && !root.join("runtime/evil.so").exists());
        assert!(!root.join("runtime/1.0.0-linux-x64").exists());
        assert!(!root.join("downloads").exists());
        let events = events.into_inner().unwrap();
        assert!(events.contains(&Event::Unpacking) && events.contains(&Event::Checking));

        // A second time downloads nothing.
        let before = asked.lock().unwrap().len();
        assert_eq!(before, 2);
        install_runtime(&manifest, platform, &root, &cancel, |_| {}).await.unwrap();
        assert_eq!(asked.lock().unwrap().len(), before);
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn a_windows_wheel_keeps_its_programs_elsewhere() {
        let platform = Platform::WindowsX64;
        let bin = zip_of(&[("sherpa_onnx_bin-9.9.9.data/data/Scripts/sherpa-onnx-offline.exe", b"MZ")]);
        let core = zip_of(&[
            ("sherpa_onnx/lib/onnxruntime.dll", b"onnx"),
            ("sherpa_onnx/lib/sherpa-onnx-c-api.lib", b"import library"),
            ("sherpa_onnx_core-9.9.9.data/data/Scripts/onnxruntime.dll", b"a copy"),
        ]);
        let dir = temp("windows");
        let (a, b) = (dir.join("bin.whl"), dir.join("core.whl"));
        std::fs::write(&a, &bin).unwrap();
        std::fs::write(&b, &core).unwrap();
        let out = dir.join("out");
        unpack(&a, &out, platform, Job::Transcribe).unwrap();
        unpack(&b, &out, platform, Job::Transcribe).unwrap();
        let mut names: Vec<String> = std::fs::read_dir(&out)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, ["onnxruntime.dll", "sherpa-onnx-offline.exe"]);
        assert_eq!(std::fs::read(out.join("onnxruntime.dll")).unwrap(), b"onnx");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn each_job_gets_its_own_program() {
        let platform = Platform::LinuxX64;
        let bin = zip_of(&[
            ("sherpa_onnx_bin-9.9.9.data/data/bin/sherpa-onnx-offline", b"writes down"),
            ("sherpa_onnx_bin-9.9.9.data/data/bin/sherpa-onnx-offline-tts", b"speaks"),
            ("sherpa_onnx_bin-9.9.9.data/data/bin/sherpa-onnx-offline-tts-play", b"plays"),
        ]);
        let dir = temp("jobs");
        let wheel = dir.join("bin.whl");
        std::fs::write(&wheel, &bin).unwrap();
        let out = dir.join("out");
        unpack(&wheel, &out, platform, Job::Speak).unwrap();
        let names: Vec<_> = std::fs::read_dir(&out).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, ["sherpa-onnx-offline-tts"]);
        assert_eq!(std::fs::read(out.join("sherpa-onnx-offline-tts")).unwrap(), b"speaks");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn a_wheel_without_the_program_is_not_an_install() {
        let platform = Platform::MacosArm64;
        let bin = zip_of(&[("sherpa_onnx_bin-9.9.9.data/data/bin/sherpa-onnx", b"the wrong one")]);
        let core = zip_of(&[("sherpa_onnx/lib/libonnxruntime.dylib", b"onnx")]);
        let (base, _) = serve(vec![
            (platform.wheels("9.9.9")[0].clone(), bin.clone()),
            (platform.wheels("9.9.9")[1].clone(), core.clone()),
        ])
        .await;
        let manifest = manifest(&base, platform, &[&bin, &core], &MODEL);
        let root = temp("no-program");
        let err = install_runtime(&manifest, platform, &root, &CancellationToken::new(), |_| {})
            .await
            .unwrap_err();
        assert!(matches!(err, Error::Unpack(_)), "{err:?}");
        assert_eq!(installed_runtime(&root, &manifest, platform), None);
        assert!(!root.join("runtime/9.9.9-macos-arm64.tmp").exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn the_model_is_downloaded_checked_and_removed() {
        let platform = Platform::LinuxX64;
        let files: Vec<(String, Vec<u8>)> = MODEL.iter().map(|(n, b)| (n.to_string(), b.to_vec())).collect();
        let (base, asked) = serve(files).await;
        let manifest = manifest(&base, platform, &[b"x", b"y"], &MODEL);
        let root = temp("model");
        assert_eq!(installed_model(&root, &manifest), None);
        let cancel = CancellationToken::new();
        let got = install_model(&manifest, &root, &cancel, |_| {}).await.unwrap();
        let dir = root.join("models").join(MODEL_ID);
        assert_eq!(got, dir);
        let files = ModelFiles::in_dir(&got);
        assert_eq!(files.encoder, dir.join(ENCODER));
        assert_eq!(files.tokens, dir.join(TOKENS));
        assert_eq!(std::fs::read(&files.joiner).unwrap(), b"the joiner");
        assert_eq!(installed_model(&root, &manifest), Some(got));
        assert_eq!(asked.lock().unwrap().len(), 4);
        assert!(asked.lock().unwrap().iter().all(|p| p.starts_with("/owner/repo/resolve/abc/")));

        // A file that is not the one pinned is deleted, not used.
        let wrong = Manifest::parse(&format!(
            "runtime 9.9.9\nmodel owner/repo abc\n{ENCODER} 11 {}\n{DECODER} 11 {h}\n{JOINER} 10 {h}\n{TOKENS} 8 {h}\n",
            sha(b"the encoder"),
            h = "0".repeat(64)
        ))
        .map(|mut m| {
            m.redirect_for_tests(&base);
            m
        })
        .unwrap();
        let other = temp("model-wrong");
        let err = install_model(&wrong, &other, &cancel, |_| {}).await.unwrap_err();
        assert_eq!(err, Error::Changed(DECODER.into()));
        assert_eq!(installed_model(&other, &wrong), None);
        assert!(!other.join("models").join(MODEL_ID).join(DECODER).exists());

        remove(&root).await.unwrap();
        assert!(!root.join("models").exists());
        // Removing what is not there is fine.
        remove(&root).await.unwrap();
        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_dir_all(other);
    }
}
