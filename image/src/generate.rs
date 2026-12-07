//! Making one picture: run the program on a description and read the file it writes. The
//! program is started anew for each picture, so it holds no memory between them: the chat
//! model has the graphics card to itself the rest of the time.

use crate::install::ModelFiles;
use crate::release::{Part, CFG_SCALE, STEPS};
use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

/// How long one picture may take. On a graphics card that suits it, well under a minute; the
/// rest is for loading six gigabytes from a slow disk and for cards that only just suit.
pub const TIMEOUT: Duration = Duration::from_secs(15 * 60);
/// The largest file taken for a picture.
const MAX_BYTES: u64 = 64 << 20;

/// What makes the picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Engine {
    /// The stable-diffusion.cpp Cedar installed, with the model's files.
    Sd {
        exe: PathBuf,
        model: ModelFiles,
        /// Keep the model's parts in main memory and move each to the graphics card only while
        /// it works: for cards with their own memory, which the chat model fills too.
        offload: bool,
    },
    /// A program of the server owner's own: `--prompt <text> --width <n> --height <n> --output
    /// <file.png> [--seed <n>]`. It writes a PNG, JPEG or WebP to that file.
    Command(PathBuf),
}

/// One picture to make.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    pub prompt: String,
    pub width: u32,
    pub height: u32,
    pub seed: Option<u64>,
}

#[derive(Debug)]
pub enum Error {
    /// The program could not be started.
    Start(String),
    /// It ran and failed; what it last said.
    Failed(String),
    Timeout,
    /// It ended well and wrote no picture.
    NoPicture,
    Io(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Start(e) => write!(f, "the image program could not be started: {e}"),
            Self::Failed(e) => write!(f, "the image program failed: {e}"),
            Self::Timeout => write!(f, "the picture was not done after {} minutes", TIMEOUT.as_secs() / 60),
            Self::NoPicture => write!(f, "the image program wrote no picture"),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for Error {}

/// What stable-diffusion.cpp is started with. The description is the value of `-p`, whatever
/// it begins with: the program takes the next argument as it is.
pub fn sd_args(model: &ModelFiles, offload: bool, job: &Job, out: &Path) -> Vec<OsString> {
    let mut args: Vec<OsString> = Vec::new();
    for part in Part::ALL {
        args.push(part.flag().into());
        args.push(model.of(part).into());
    }
    let seed = job.seed.map(|s| s.to_string()).unwrap_or_else(|| "-1".into());
    for (flag, value) in [
        ("-p", job.prompt.clone()),
        ("--cfg-scale", CFG_SCALE.to_string()),
        ("--steps", STEPS.to_string()),
        ("-W", job.width.to_string()),
        ("-H", job.height.to_string()),
        ("--seed", seed),
    ] {
        args.push(flag.into());
        args.push(value.into());
    }
    if offload {
        args.push("--offload-to-cpu".into());
    }
    args.push("-o".into());
    args.push(out.into());
    args
}

/// What the owner's own program is started with.
pub fn command_args(job: &Job, out: &Path) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec![
        "--prompt".into(),
        job.prompt.clone().into(),
        "--width".into(),
        job.width.to_string().into(),
        "--height".into(),
        job.height.to_string().into(),
        "--output".into(),
        out.into(),
    ];
    if let Some(seed) = job.seed {
        args.push("--seed".into());
        args.push(seed.to_string().into());
    }
    args
}

/// What a program that failed last said that reads like a reason: stable-diffusion.cpp marks
/// its errors `[E]` and ends each line with where in its source it was written.
pub fn last_words(stdout: &str, stderr: &str) -> String {
    let lines = || stdout.lines().chain(stderr.lines()).map(str::trim).filter(|l| !l.is_empty());
    let line = lines().rfind(|l| l.starts_with("[E]")).or_else(|| lines().next_back()).unwrap_or("it said nothing");
    let line = line.strip_prefix("[E]").unwrap_or(line).trim();
    let line = line.rsplit_once(" --- ").map_or(line, |(text, _)| text);
    line.chars().take(300).collect()
}

/// Makes the picture and returns the file's bytes (a PNG from stable-diffusion.cpp). `scratch`
/// is where the file is written meanwhile; `id` keeps two pictures apart.
pub async fn generate(engine: &Engine, job: &Job, scratch: &Path, id: &str) -> Result<Vec<u8>, Error> {
    tokio::fs::create_dir_all(scratch).await.map_err(|e| Error::Io(format!("creating {}: {e}", scratch.display())))?;
    let out = scratch.join(format!("{id}.png"));
    let (program, args) = match engine {
        Engine::Sd { exe, model, offload } => (exe, sd_args(model, *offload, job, &out)),
        Engine::Command(program) => (program, command_args(job, &out)),
    };
    let mut command = tokio::process::Command::new(program);
    command
        .args(args)
        .current_dir(scratch)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    // No console window flashing up behind a desktop app.
    #[cfg(windows)]
    command.creation_flags(0x0800_0000);
    let result = async {
        let child = command.spawn().map_err(|e| Error::Start(e.to_string()))?;
        let output = match tokio::time::timeout(TIMEOUT, child.wait_with_output()).await {
            Ok(output) => output.map_err(|e| Error::Start(e.to_string()))?,
            // Dropping the child kills it.
            Err(_) => return Err(Error::Timeout),
        };
        if !output.status.success() {
            return Err(Error::Failed(last_words(&String::from_utf8_lossy(&output.stdout), &String::from_utf8_lossy(&output.stderr))));
        }
        match tokio::fs::metadata(&out).await {
            Ok(meta) if meta.is_file() && meta.len() > 0 && meta.len() <= MAX_BYTES => {}
            _ => return Err(Error::NoPicture),
        }
        tokio::fs::read(&out).await.map_err(|e| Error::Io(format!("reading the picture: {e}")))
    }
    .await;
    let _ = tokio::fs::remove_file(&out).await;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model() -> ModelFiles {
        ModelFiles { diffusion: "/m/z.gguf".into(), vae: "/m/ae.safetensors".into(), llm: "/m/qwen.gguf".into() }
    }

    fn words(args: Vec<OsString>) -> Vec<String> {
        args.into_iter().map(|a| a.to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn what_the_program_is_started_with() {
        let job = Job { prompt: "--help a fox".into(), width: 1216, height: 832, seed: Some(7) };
        assert_eq!(
            words(sd_args(&model(), true, &job, Path::new("/t/a.png"))),
            ["--diffusion-model", "/m/z.gguf", "--vae", "/m/ae.safetensors", "--llm", "/m/qwen.gguf",
             "-p", "--help a fox", "--cfg-scale", "1.0", "--steps", "8", "-W", "1216", "-H", "832", "--seed", "7",
             "--offload-to-cpu", "-o", "/t/a.png"]
        );
        // No seed asked for: a new picture each time.
        let unseeded = words(sd_args(&model(), false, &Job { seed: None, ..job.clone() }, Path::new("a.png")));
        assert!(unseeded.windows(2).any(|w| w == ["--seed", "-1"]) && !unseeded.contains(&"--offload-to-cpu".to_string()));
        assert_eq!(
            words(command_args(&job, Path::new("/t/a.png"))),
            ["--prompt", "--help a fox", "--width", "1216", "--height", "832", "--output", "/t/a.png", "--seed", "7"]
        );
        assert_eq!(command_args(&Job { seed: None, ..job }, Path::new("a.png")).len(), 8);
    }

    #[test]
    fn why_it_failed() {
        let out = "[W] unable to get CPU features --- ggml_extend_backend.cpp:763\n[E] failed to initialize diffusion backend --- model_runtime.cpp:80\n[E] generate failed: cannot load component from 'z.gguf' --- main.cpp:834\n";
        assert_eq!(last_words(out, ""), "generate failed: cannot load component from 'z.gguf'");
        assert_eq!(last_words("", "no GPU here\n\n"), "no GPU here");
        assert_eq!(last_words("", ""), "it said nothing");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_program_writes_the_picture() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("cedar-image-generate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let program = dir.join("draw.sh");
        // Writes what it was asked for into the file it was given.
        std::fs::write(&program, "#!/bin/sh\nprintf '%s|%s|%s|%s' \"$2\" \"$4\" \"$6\" \"${10}\" > \"$8\"\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let job = Job { prompt: "a fox; rm -rf \"$HOME\"".into(), width: 832, height: 1216, seed: Some(3) };
        let scratch = dir.join("tmp");
        let made = generate(&Engine::Command(program.clone()), &job, &scratch, "one").await.unwrap();
        assert_eq!(String::from_utf8(made).unwrap(), "a fox; rm -rf \"$HOME\"|832|1216|3");
        // The file is not kept.
        assert_eq!(std::fs::read_dir(&scratch).unwrap().count(), 0);

        std::fs::write(&program, "#!/bin/sh\necho '[E] out of memory --- x.cpp:1'\nexit 3\n").unwrap();
        let err = generate(&Engine::Command(program.clone()), &job, &scratch, "two").await.unwrap_err();
        assert_eq!(err.to_string(), "the image program failed: out of memory");
        std::fs::write(&program, "#!/bin/sh\nexit 0\n").unwrap();
        let err = generate(&Engine::Command(program), &job, &scratch, "three").await.unwrap_err();
        assert!(matches!(err, Error::NoPicture), "{err}");
        let err = generate(&Engine::Command(dir.join("missing")), &job, &scratch, "four").await.unwrap_err();
        assert!(matches!(err, Error::Start(_)), "{err}");
        let _ = std::fs::remove_dir_all(dir);
    }
}
