//! The models beside the one that writes: speech to text ([`speech`]), which a person dictates
//! with and the agent's `transcribe_audio` uses, and image generation ([`images`]), which the
//! agent's `generate_image` uses. Each is off until an admin turns it on, and what cedar
//! downloads for them is pinned by size and SHA-256.

pub mod images;
pub mod speech;

use crate::config::Config;
use anyhow::Result;
use images::Images;
use speech::Speech;
use std::sync::Arc;

/// The server's media models.
#[derive(Clone)]
pub struct Media {
    pub speech: Arc<Speech>,
    pub images: Arc<Images>,
}

impl Media {
    /// As the last run left them: on or off, with whatever is on the disk. Where pictures are
    /// made is read from the database later (see [`crate::integrations::Integrations::reload`]).
    pub fn open(cfg: &Config) -> Result<Self> {
        Ok(Self {
            speech: Arc::new(Speech::open(cfg.voice_dir.clone(), cfg.voice_command.clone())),
            images: Arc::new(Images::new(images::local::Local::open(cfg.image_dir.clone(), cfg.image_command.clone()))?),
        })
    }
}
