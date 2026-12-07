//! Reading a recording as it arrives and writing it the one way the model's program is given it:
//! a WAV file of 16-bit samples on one channel. Recorders differ in what they put in the file
//! (extra chunks before the sound, two channels, 32-bit floats); reading it here and writing it
//! anew means the program only ever sees a file Cedar made.

use std::fmt;

/// The longest recording that is written down, in seconds. A dictated message is shorter; the
/// limit keeps one request from holding the processor for minutes.
pub const MAX_SECONDS: u32 = 120;
/// The sample rates taken. The model works at 16,000 samples a second, which is what the pages
/// and the apps record at; the program converts any other.
pub const MIN_RATE: u32 = 8_000;
pub const MAX_RATE: u32 = 48_000;
/// What a recording of [`MAX_SECONDS`] may weigh at most: two channels of 32-bit floats at
/// [`MAX_RATE`], and a little for the header.
pub const MAX_BYTES: usize = (MAX_SECONDS * MAX_RATE * 2 * 4) as usize + 4096;

/// Sound on one channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Audio {
    /// Samples a second.
    pub sample_rate: u32,
    pub samples: Vec<i16>,
}

impl Audio {
    pub fn seconds(&self) -> f32 {
        self.samples.len() as f32 / self.sample_rate as f32
    }
}

/// Why a recording was not taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// Not a WAV file, or one cut short.
    NotWav(&'static str),
    /// A WAV file of a kind that is not read here; the text says what.
    Unsupported(String),
    /// No sound in it.
    Empty,
    TooLong {
        seconds: u32,
        /// The most that would have been taken.
        max_seconds: u32,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotWav(why) => write!(f, "not a WAV recording: {why}"),
            Self::Unsupported(what) => write!(f, "a WAV recording Cedar can't read: {what}"),
            Self::Empty => write!(f, "the recording is empty"),
            Self::TooLong { seconds, max_seconds } => write!(
                f,
                "the recording is {seconds} seconds long; at most {max_seconds} are written down"
            ),
        }
    }
}

impl std::error::Error for Error {}

const PCM: u16 = 1;
const FLOAT: u16 = 3;
/// "Extensible": the real format is in the first two bytes of the sub-format further on.
const EXTENSIBLE: u16 = 0xFFFE;

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

/// Reads a dictated recording: a WAV file of at most [`MAX_SECONDS`] (see [`parse_within`]).
pub fn parse(bytes: &[u8]) -> Result<Audio, Error> {
    parse_within(bytes, MAX_SECONDS)
}

/// Reads a WAV file of at most `max_seconds`: 16-bit samples or 32-bit floats, one channel or
/// several (which are averaged into one). Chunks other than the format and the sound are skipped.
pub fn parse_within(bytes: &[u8], max_seconds: u32) -> Result<Audio, Error> {
    if bytes.len() < 12 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(Error::NotWav("it does not start as one"));
    }
    let mut format = None;
    let mut at = 12;
    let data = loop {
        let (Some(id), Some(size)) = (bytes.get(at..at + 4), u32_at(bytes, at + 4)) else {
            return Err(Error::NotWav("it has no sound in it"));
        };
        let start = at + 8;
        if id == b"data" {
            // A recorder that wrote the file as it went may have left the length at zero or at
            // the largest number; the sound then runs to the end of the file.
            let end = match start.checked_add(size as usize) {
                Some(end) if size > 0 && end <= bytes.len() => end,
                _ => bytes.len(),
            };
            break &bytes[start..end];
        }
        let Some(end) = start
            .checked_add(size as usize)
            .filter(|end| *end <= bytes.len())
        else {
            return Err(Error::NotWav("it is cut short"));
        };
        if id == b"fmt " {
            format = Some(&bytes[start..end]);
        }
        // Chunks are padded to an even length.
        at = end + (size as usize & 1);
    };
    let fmt = format.ok_or(Error::NotWav("it does not say how the sound is stored"))?;
    let (Some(mut kind), Some(channels), Some(sample_rate), Some(bits)) = (
        u16_at(fmt, 0),
        u16_at(fmt, 2),
        u32_at(fmt, 4),
        u16_at(fmt, 14),
    ) else {
        return Err(Error::NotWav("its format is cut short"));
    };
    if kind == EXTENSIBLE {
        kind = u16_at(fmt, 24).ok_or(Error::NotWav("its format is cut short"))?;
    }
    if !(1..=8).contains(&channels) {
        return Err(Error::Unsupported(format!("{channels} channels")));
    }
    if !(MIN_RATE..=MAX_RATE).contains(&sample_rate) {
        return Err(Error::Unsupported(format!(
            "{sample_rate} samples a second"
        )));
    }
    let channels = channels as usize;
    let width = match (kind, bits) {
        (PCM, 16) => 2,
        (FLOAT, 32) => 4,
        _ => {
            return Err(Error::Unsupported(format!(
                "format {kind} with {bits} bits a sample; 16-bit PCM is what to send"
            )))
        }
    };
    let frames = data.len() / (width * channels);
    if frames == 0 {
        return Err(Error::Empty);
    }
    let seconds = (frames as u64).div_ceil(sample_rate as u64) as u32;
    if frames as u64 > max_seconds as u64 * sample_rate as u64 {
        return Err(Error::TooLong { seconds, max_seconds });
    }
    let sample = |frame: usize, channel: usize| -> f32 {
        let at = (frame * channels + channel) * width;
        if width == 2 {
            i16::from_le_bytes([data[at], data[at + 1]]) as f32
        } else {
            let v = f32::from_le_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]);
            // A float that is not a number would otherwise become a click.
            if v.is_finite() {
                v * 32767.0
            } else {
                0.0
            }
        }
    };
    let samples = (0..frames)
        .map(|frame| {
            let sum: f32 = (0..channels).map(|channel| sample(frame, channel)).sum();
            (sum / channels as f32)
                .round()
                .clamp(i16::MIN as f32, i16::MAX as f32) as i16
        })
        .collect();
    Ok(Audio {
        sample_rate,
        samples,
    })
}

/// Writes the sound as a WAV file: the plain 44-byte header, then 16-bit samples on one channel.
pub fn encode(audio: &Audio) -> Vec<u8> {
    let data_len = (audio.samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&PCM.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&audio.sample_rate.to_le_bytes());
    // Bytes a second, bytes a frame, bits a sample.
    out.extend_from_slice(&(audio.sample_rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for sample in &audio.samples {
        out.extend_from_slice(&sample.to_le_bytes());
    }
    out
}

/// The longest piece a long recording is cut into, in seconds: what the model writes down well
/// in one go, and what keeps its memory small.
pub const PIECE_SECONDS: u32 = 30;
/// How much of a piece's end is searched for a pause to cut at.
const SEARCH_SECONDS: u32 = 10;
/// The stretch of sound whose loudness is compared, in milliseconds.
const FRAME_MS: u32 = 100;

/// A part of a longer recording, and where in it the part starts.
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    /// Seconds from the start of the whole recording.
    pub start: f32,
    pub audio: Audio,
}

/// Cuts a recording into pieces of at most [`PIECE_SECONDS`], each cut placed at the quietest
/// moment of the piece's last seconds, so that words are not cut in two where the speaker
/// pauses at all. A recording that short already is one piece.
pub fn split(audio: &Audio) -> Vec<Piece> {
    let rate = audio.sample_rate.max(1) as usize;
    let longest = PIECE_SECONDS as usize * rate;
    let search = SEARCH_SECONDS as usize * rate;
    let frame = (FRAME_MS as usize * rate / 1000).max(1);
    let mut pieces = Vec::new();
    let mut from = 0;
    while from < audio.samples.len() {
        let rest = audio.samples.len() - from;
        let to = if rest <= longest {
            audio.samples.len()
        } else {
            // The frame with the least energy among those that end the piece in time.
            let first = from + longest - search;
            let mut best = (u64::MAX, from + longest);
            let mut at = first;
            while at + frame <= from + longest {
                let energy: u64 = audio.samples[at..at + frame]
                    .iter()
                    .map(|s| (*s as i64 * *s as i64) as u64)
                    .sum();
                if energy < best.0 {
                    best = (energy, at + frame / 2);
                }
                at += frame;
            }
            best.1
        };
        pieces.push(Piece {
            start: from as f32 / rate as f32,
            audio: Audio {
                sample_rate: audio.sample_rate,
                samples: audio.samples[from..to].to_vec(),
            },
        });
        from = to;
    }
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A WAV file from its parts: the format chunk's fields, chunks to put before the sound, and
    /// the sound's bytes.
    fn wav(kind: u16, channels: u16, rate: u32, bits: u16, extra: &[(&[u8; 4], &[u8])], data: &[u8]) -> Vec<u8> {
        let mut body = b"WAVEfmt ".to_vec();
        body.extend_from_slice(&16u32.to_le_bytes());
        body.extend_from_slice(&kind.to_le_bytes());
        body.extend_from_slice(&channels.to_le_bytes());
        body.extend_from_slice(&rate.to_le_bytes());
        body.extend_from_slice(&(rate * channels as u32 * bits as u32 / 8).to_le_bytes());
        body.extend_from_slice(&(channels * bits / 8).to_le_bytes());
        body.extend_from_slice(&bits.to_le_bytes());
        for (id, chunk) in extra {
            body.extend_from_slice(*id);
            body.extend_from_slice(&(chunk.len() as u32).to_le_bytes());
            body.extend_from_slice(chunk);
            if chunk.len() % 2 == 1 {
                body.push(0);
            }
        }
        body.extend_from_slice(b"data");
        body.extend_from_slice(&(data.len() as u32).to_le_bytes());
        body.extend_from_slice(data);
        let mut out = b"RIFF".to_vec();
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&body);
        out
    }

    fn pcm(samples: &[i16]) -> Vec<u8> {
        samples.iter().flat_map(|s| s.to_le_bytes()).collect()
    }

    #[test]
    fn what_was_written_reads_back() {
        let audio = Audio {
            sample_rate: 16_000,
            samples: vec![0, 1, -1, i16::MAX, i16::MIN, 1234],
        };
        let bytes = encode(&audio);
        assert_eq!(bytes.len(), 44 + 12);
        assert_eq!(parse(&bytes).unwrap(), audio);
        assert_eq!(audio.seconds(), 6.0 / 16_000.0);
    }

    #[test]
    fn chunks_before_the_sound_are_skipped() {
        // An iPhone's recorder pads the header with a FLLR chunk; others add a LIST of tags,
        // here of an odd length, which is padded.
        let bytes = wav(
            1,
            1,
            16_000,
            16,
            &[(b"FLLR", &[0; 40]), (b"LIST", b"INFOabc")],
            &pcm(&[5, -5, 7]),
        );
        assert_eq!(parse(&bytes).unwrap().samples, [5, -5, 7]);
    }

    #[test]
    fn several_channels_become_one() {
        let bytes = wav(1, 2, 44_100, 16, &[], &pcm(&[100, 300, -50, 50, 7, 8]));
        let audio = parse(&bytes).unwrap();
        assert_eq!(audio.sample_rate, 44_100);
        assert_eq!(audio.samples, [200, 0, 8]);
    }

    #[test]
    fn floats_are_read() {
        let floats: Vec<u8> = [0.0f32, 0.5, -1.0, 2.0, f32::NAN]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let audio = parse(&wav(3, 1, 16_000, 32, &[], &floats)).unwrap();
        // Louder than full scale is clipped; what is not a number is silence.
        assert_eq!(audio.samples, [0, 16384, -32767, 32767, 0]);
        // The extensible header some recorders write, with the real format further on.
        let mut bytes = wav(EXTENSIBLE, 1, 16_000, 16, &[], &pcm(&[9]));
        // Grow the format chunk to 40 bytes: 2 of extra size, 2 valid bits, 4 channel mask, then
        // the sub-format, which starts with the format.
        let mut ext = vec![22u8, 0, 16, 0, 0, 0, 0, 0];
        ext.extend_from_slice(&PCM.to_le_bytes());
        ext.extend_from_slice(&[0; 14]);
        bytes.splice(36..36, ext);
        bytes[16..20].copy_from_slice(&40u32.to_le_bytes());
        assert_eq!(parse(&bytes).unwrap().samples, [9]);
    }

    #[test]
    fn a_length_the_recorder_never_filled_in() {
        let mut bytes = wav(1, 1, 16_000, 16, &[], &pcm(&[1, 2, 3]));
        let at = bytes.len() - 6 - 4;
        bytes[at..at + 4].copy_from_slice(&0u32.to_le_bytes());
        assert_eq!(parse(&bytes).unwrap().samples, [1, 2, 3]);
        bytes[at..at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(parse(&bytes).unwrap().samples, [1, 2, 3]);
    }

    #[test]
    fn what_is_refused() {
        assert!(matches!(parse(b""), Err(Error::NotWav(_))));
        assert!(matches!(parse(b"OggS\0\0\0\0\0\0\0\0\0\0\0\0"), Err(Error::NotWav(_))));
        assert!(matches!(parse(b"RIFF\x04\0\0\0WAVE"), Err(Error::NotWav(_))));
        // A chunk that says it is longer than the file.
        let mut cut = wav(1, 1, 16_000, 16, &[(b"LIST", &[0; 8])], &pcm(&[1]));
        cut[40..44].copy_from_slice(&9999u32.to_le_bytes());
        assert!(matches!(parse(&cut), Err(Error::NotWav(_))));
        assert_eq!(parse(&wav(1, 1, 16_000, 16, &[], &[])), Err(Error::Empty));
        // One byte is not a sample.
        assert_eq!(parse(&wav(1, 1, 16_000, 16, &[], &[1])), Err(Error::Empty));
        assert!(matches!(parse(&wav(1, 1, 16_000, 8, &[], &[1, 2])), Err(Error::Unsupported(_))));
        assert!(matches!(parse(&wav(6, 1, 8_000, 8, &[], &[1, 2])), Err(Error::Unsupported(_)))); // A-law
        assert!(matches!(parse(&wav(1, 0, 16_000, 16, &[], &pcm(&[1]))), Err(Error::Unsupported(_))));
        assert!(matches!(parse(&wav(1, 1, 96_000, 16, &[], &pcm(&[1]))), Err(Error::Unsupported(_))));
        assert!(matches!(parse(&wav(1, 1, 4_000, 16, &[], &pcm(&[1]))), Err(Error::Unsupported(_))));
        let long = vec![0u8; (MAX_SECONDS as usize * 8_000 + 1) * 2];
        assert_eq!(
            parse(&wav(1, 1, 8_000, 16, &[], &long)),
            Err(Error::TooLong { seconds: MAX_SECONDS + 1, max_seconds: MAX_SECONDS })
        );
        // Exactly the limit is taken.
        assert!(parse(&wav(1, 1, 8_000, 16, &[], &long[..long.len() - 2])).is_ok());
        // The largest recording that is taken fits the limit the server puts on the request.
        assert!(MAX_BYTES >= 44 + (MAX_SECONDS * MAX_RATE * 8) as usize);
    }

    #[test]
    fn a_long_recording_is_cut_where_it_is_quiet() {
        let rate = 8_000usize;
        // 70 seconds of sound with a pause of half a second at 25 s and at 52 s.
        let mut samples = vec![8_000i16; 70 * rate];
        for pause in [25, 52] {
            samples[pause * rate..pause * rate + rate / 2].fill(0);
        }
        let audio = Audio { sample_rate: rate as u32, samples };
        let pieces = split(&audio);
        assert_eq!(pieces.len(), 3);
        assert_eq!(pieces[0].start, 0.0);
        // Each cut is inside its pause.
        assert!((25.0..25.5).contains(&pieces[1].start), "{}", pieces[1].start);
        assert!((52.0..52.5).contains(&pieces[2].start), "{}", pieces[2].start);
        // Nothing is lost or said twice.
        let total: usize = pieces.iter().map(|p| p.audio.samples.len()).sum();
        assert_eq!(total, audio.samples.len());
        assert!(pieces.iter().all(|p| p.audio.seconds() <= PIECE_SECONDS as f32));

        // A short one stays whole; an empty one has no pieces.
        let short = Audio { sample_rate: 16_000, samples: vec![1; 16_000] };
        assert_eq!(split(&short), vec![Piece { start: 0.0, audio: short.clone() }]);
        assert!(split(&Audio { sample_rate: 16_000, samples: vec![] }).is_empty());
    }

    #[test]
    fn a_longer_limit_for_files() {
        let two_minutes_and_a_bit = wav(PCM, 1, 8_000, 16, &[], &vec![0u8; 8_000 * 2 * 130]);
        assert!(matches!(parse(&two_minutes_and_a_bit), Err(Error::TooLong { seconds: 130, max_seconds: 120 })));
        assert_eq!(parse_within(&two_minutes_and_a_bit, 600).unwrap().samples.len(), 8_000 * 130);
    }
}
