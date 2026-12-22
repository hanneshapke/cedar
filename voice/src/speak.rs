//! Reading a text aloud: `sherpa-onnx-offline-tts` is run on it, and the sound is read from the
//! WAV file it writes. As with writing speech down, the program runs once per piece of text and is
//! gone afterwards; the model is small enough (about 150 MB) that loading it takes under a second.

use crate::release::{
    TTS_CONFIG, TTS_DURATION, TTS_INDEXER, TTS_LANGUAGES, TTS_TEXT_ENCODER, TTS_VECTOR_ESTIMATOR, TTS_VOCODER, TTS_VOICES,
    TTS_VOICE_NAMES,
};
pub use crate::transcribe::Error;
use crate::transcribe::{flag, output, scratch_dir, threads};
use crate::wav::{self, Audio};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long one piece of text (see [`split`]) may take: loading the model, and about two minutes
/// of speech on a slow processor.
pub const TIMEOUT: Duration = Duration::from_secs(300);
/// The longest piece of text given to a model at once, in characters. Providers refuse requests
/// from a few thousand characters on.
pub const PIECE_CHARS: usize = 1500;
/// The longest sound taken for one piece; anything longer is not that text read aloud.
pub const MAX_PIECE_SECONDS: u32 = 1200;
/// Steps the model takes: more sound better and take longer. Its authors' setting for quality.
const STEPS: u32 = 8;

/// What reads text aloud.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Engine {
    /// sherpa-onnx with the folder of the model's files, as [`crate::install`] put them on the disk.
    Sherpa { exe: PathBuf, model: PathBuf },
    /// A program of the server owner's own (`TTS_COMMAND`): it reads the text from its standard
    /// input and writes a WAV file to `--output`; `--voice` and `--language` are given when they
    /// were asked for.
    Command(PathBuf),
}

/// The arguments for reading `text` aloud into `out`. A voice or a language the model doesn't know
/// is left out: the first voice then speaks, and the model reads the letters as they come.
pub fn args(model: &Path, threads: usize, text: &str, voice: Option<&str>, language: Option<&str>, out: &Path) -> Vec<OsString> {
    let sid = voice.and_then(|v| TTS_VOICE_NAMES.iter().position(|n| n.eq_ignore_ascii_case(v))).unwrap_or(0);
    let language = language.filter(|l| TTS_LANGUAGES.contains(l)).unwrap_or("na");
    vec![
        flag("supertonic-duration-predictor", &model.join(TTS_DURATION)),
        flag("supertonic-text-encoder", &model.join(TTS_TEXT_ENCODER)),
        flag("supertonic-vector-estimator", &model.join(TTS_VECTOR_ESTIMATOR)),
        flag("supertonic-vocoder", &model.join(TTS_VOCODER)),
        flag("supertonic-tts-json", &model.join(TTS_CONFIG)),
        flag("supertonic-unicode-indexer", &model.join(TTS_INDEXER)),
        flag("supertonic-voice-style", &model.join(TTS_VOICES)),
        format!("--lang={language}").into(),
        format!("--sid={sid}").into(),
        format!("--num-steps={STEPS}").into(),
        format!("--num-threads={threads}").into(),
        flag("output-filename", out),
        // What follows is the text, even if it starts like an option.
        "--".into(),
        text.into(),
    ]
}

/// Reads one piece of text aloud. The sound is in a folder of its own under `scratch` (readable
/// by this user only) while the program runs, then deleted.
pub async fn speak(engine: &Engine, text: &str, voice: Option<&str>, language: Option<&str>, scratch: &Path, id: &str) -> Result<Audio, Error> {
    let dir = scratch_dir(scratch, id).await?;
    let out = dir.0.join("speech.wav");
    match engine {
        Engine::Sherpa { exe, model } => {
            let mut command = tokio::process::Command::new(exe);
            command.args(args(model, threads(), text, voice, language, &out));
            output(&mut command, None, TIMEOUT).await?;
        }
        Engine::Command(program) => {
            let mut command = tokio::process::Command::new(program);
            command.arg("--output").arg(&out);
            for (name, value) in [("--voice", voice), ("--language", language)] {
                if let Some(value) = value {
                    command.arg(name).arg(value);
                }
            }
            output(&mut command, Some(text.as_bytes()), TIMEOUT).await?;
        }
    }
    let bytes = match tokio::fs::read(&out).await {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(Error::Failed("it wrote no sound".into())),
        Err(e) => return Err(Error::Io(e)),
    };
    wav::parse_within(&bytes, MAX_PIECE_SECONDS).map_err(Error::Audio)
}

/// Cuts a text into pieces of at most `max` characters, each as long as it can be: at the end of
/// a paragraph or a sentence where there is one, else between words, else anywhere.
pub fn split(text: &str, max: usize) -> Vec<String> {
    let max = max.max(1);
    let mut pieces = Vec::new();
    let mut rest = text.trim();
    while !rest.is_empty() {
        // The byte the first `max` characters end at.
        let Some((limit, _)) = rest.char_indices().nth(max) else {
            pieces.push(rest.to_string());
            break;
        };
        let window = &rest[..limit];
        // A sentence ends with its mark and a space after it, so "3.5" is not cut; Chinese and
        // Japanese ones need no space.
        let sentence = window
            .char_indices()
            .filter(|&(i, c)| {
                let end = i + c.len_utf8();
                match c {
                    '\n' | '。' | '！' | '？' => true,
                    '.' | '!' | '?' | '…' => rest[end..].starts_with(char::is_whitespace),
                    _ => false,
                }
            })
            .map(|(i, c)| i + c.len_utf8())
            .next_back();
        let word = || window.char_indices().filter(|(_, c)| c.is_whitespace()).map(|(i, _)| i).next_back();
        let cut = sentence.or_else(word).filter(|&at| at > 0).unwrap_or(limit);
        let piece = rest[..cut].trim();
        if !piece.is_empty() {
            pieces.push(piece.to_string());
        }
        rest = rest[cut..].trim_start();
    }
    pieces
}

/// Puts pieces of speech one after the other with a short pause between them. `None` when there
/// are none, or when their sample rates differ, which one model's never do.
pub fn join(pieces: Vec<Audio>) -> Option<Audio> {
    let mut pieces = pieces.into_iter();
    let mut whole = pieces.next()?;
    let pause = whole.sample_rate as usize / 4;
    for piece in pieces {
        if piece.sample_rate != whole.sample_rate {
            return None;
        }
        whole.samples.resize(whole.samples.len() + pause, 0);
        whole.samples.extend(piece.samples);
    }
    Some(whole)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_line() {
        let line = |voice, language| -> Vec<String> {
            args(Path::new("/data/tts/models/m"), 4, "--sid=3", voice, language, Path::new("/tmp/a b/speech.wav"))
                .into_iter()
                .map(|a| a.to_string_lossy().into_owned())
                .collect()
        };
        let asked = line(Some("m2"), Some("de"));
        // Joined as the system does it: with a backslash on Windows.
        let predictor = Path::new("/data/tts/models/m").join("duration_predictor.int8.onnx");
        assert_eq!(asked[0], format!("--supertonic-duration-predictor={}", predictor.display()));
        assert_eq!(
            asked[7..],
            ["--lang=de", "--sid=6", "--num-steps=8", "--num-threads=4", "--output-filename=/tmp/a b/speech.wav", "--", "--sid=3"]
        );
        // What the model doesn't know is not passed on: it would end with an error.
        assert_eq!(line(Some("nova"), Some("zh"))[7..9], ["--lang=na", "--sid=0"]);
        assert_eq!(line(None, None)[7..9], ["--lang=na", "--sid=0"]);
    }

    #[test]
    fn a_text_is_cut_where_one_would_breathe() {
        assert_eq!(split("  Short.  ", 100), ["Short."]);
        assert!(split(" \n ", 100).is_empty());
        assert_eq!(split("One is 3.5 long. Two follows. Three.", 30), ["One is 3.5 long. Two follows.", "Three."]);
        // Not inside the number, though it holds a point.
        assert_eq!(split("It is 3.5 metres", 12), ["It is 3.5", "metres"]);
        assert_eq!(split("Heading\nThe text goes on", 20), ["Heading", "The text goes on"]);
        assert_eq!(split("你好。再见。谢谢", 5), ["你好。", "再见。谢谢"]);
        // One long word is cut anywhere, between characters.
        assert_eq!(split("ééééé", 2), ["éé", "éé", "é"]);
        // Nothing is lost, and no piece is too long.
        let text = "A sentence with some words. ".repeat(200);
        let pieces = split(&text, 100);
        assert!(pieces.iter().all(|p| p.chars().count() <= 100));
        assert_eq!(pieces.join(" "), text.trim());
    }

    #[test]
    fn pieces_are_joined_with_a_pause() {
        let piece = |rate, samples: &[i16]| Audio { sample_rate: rate, samples: samples.to_vec() };
        let joined = join(vec![piece(8, &[1, 2]), piece(8, &[3])]).unwrap();
        assert_eq!(joined, piece(8, &[1, 2, 0, 0, 3]));
        assert_eq!(join(vec![piece(8, &[1]), piece(16, &[1])]), None);
        assert_eq!(join(vec![]), None);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_program_of_the_owners_own() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("cedar-voice-speak-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let sound = Audio { sample_rate: 16_000, samples: vec![5; 160] };
        std::fs::write(root.join("sound.wav"), wav::encode(&sound)).unwrap();
        let program = |name: &str, body: &str| {
            let path = root.join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            Engine::Command(path)
        };
        let scratch = root.join("tmp");
        let seen = root.join("seen");
        let good = program("good", &format!("cat > {0}; echo \"$3 $4 $5 $6\" >> {0}; cp {1} \"$2\"", seen.display(), root.join("sound.wav").display()));
        let spoken = speak(&good, "Hello there.", Some("anna"), Some("de"), &scratch, "a").await.unwrap();
        assert_eq!(spoken, sound);
        assert_eq!(std::fs::read_to_string(&seen).unwrap(), "Hello there.--voice anna --language de\n");
        assert!(!scratch.join("a").exists(), "the sound is not kept");

        let silent = program("silent", "exit 0");
        assert!(speak(&silent, "Hi", None, None, &scratch, "b").await.unwrap_err().to_string().contains("wrote no sound"));
        let failing = program("failing", "echo no voice >&2; exit 3");
        assert!(speak(&failing, "Hi", None, None, &scratch, "c").await.unwrap_err().to_string().contains("no voice"));
        let _ = std::fs::remove_dir_all(root);
    }
}
