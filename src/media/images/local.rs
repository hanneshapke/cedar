//! Making pictures on this computer. Filled in by the `cedar-image` crate's runtime and model;
//! until an admin turns it on and its files are there, nothing is offered.

use super::{Picture, Request};
use anyhow::{bail, Result};
use serde_json::{json, Value};

/// The image model on this computer: whether it is on, and what is installed.
#[derive(Default)]
pub struct Local {}

impl Local {
    /// Whether pictures can be made here at all.
    pub fn supported(&self) -> bool {
        false
    }

    pub fn unsupported_reason(&self) -> String {
        "Cedar has no image model for this kind of computer (IMAGE_COMMAND can name a program)".into()
    }

    /// Whether it is turned on (it may still be downloading).
    pub fn enabled(&self) -> bool {
        false
    }

    pub fn status(&self) -> Value {
        json!({ "state": "unsupported", "reason": self.unsupported_reason() })
    }

    pub async fn set_enabled(&self, _enabled: bool) -> std::io::Result<()> {
        Ok(())
    }

    pub async fn remove(&self) -> Result<(), String> {
        Ok(())
    }

    pub async fn generate(&self, _request: &Request) -> Result<Picture> {
        bail!("{}", self.unsupported_reason())
    }
}
