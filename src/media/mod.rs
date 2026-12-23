//! The models beside the one that writes: speech to text ([`speech`]), which a person dictates
//! with and the agent's `transcribe_audio` uses, text to speech ([`tts`]), which the agent's
//! `generate_speech` uses, and image generation ([`images`]), which its `generate_image` uses.
//! Each is off until an admin chooses where it runs: on this computer, where what cedar downloads
//! for it is pinned by size and SHA-256, or by a provider ([`provider`]).

pub mod images;
pub mod provider;
pub mod speech;
pub mod tts;

use crate::config::Config;
use anyhow::Result;
use images::Images;
use speech::Speech;
use std::sync::Arc;
use tts::Tts;

/// The server's media models.
#[derive(Clone)]
pub struct Media {
    pub speech: Arc<Speech>,
    pub images: Arc<Images>,
    pub tts: Arc<Tts>,
}

impl Media {
    /// As the last run left them, with whatever is on the disk. Where recordings are written
    /// down, text read aloud and pictures made is read from the database later (see
    /// [`crate::integrations::Integrations::reload`]).
    pub fn open(cfg: &Config) -> Result<Self> {
        Ok(Self {
            speech: Arc::new(Speech::open(cfg.voice_dir.clone(), cfg.voice_command.clone())?),
            images: Arc::new(Images::new(images::local::Local::open(cfg.image_dir.clone(), cfg.image_command.clone()))?),
            tts: Arc::new(Tts::new(tts::local::Local::open(cfg.tts_dir.clone(), cfg.tts_command.clone()))?),
        })
    }
}
