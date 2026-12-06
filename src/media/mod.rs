//! The models beside the one that writes: speech to text ([`speech`]), which a person dictates
//! with and the agent's `transcribe_audio` uses. Each is off until an admin turns it on, and
//! what it downloads is pinned by size and SHA-256.

pub mod speech;

use crate::config::Config;
use speech::Speech;
use std::sync::Arc;

/// The server's media models.
#[derive(Clone)]
pub struct Media {
    pub speech: Arc<Speech>,
}

impl Media {
    /// As the last run left them: on or off, with whatever is on the disk.
    pub fn open(cfg: &Config) -> Self {
        Self {
            speech: Arc::new(Speech::open(cfg.voice_dir.clone(), cfg.voice_command.clone())),
        }
    }
}
