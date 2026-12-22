//! Speech for Cedar, on the computer Cedar runs on, both ways and with sherpa-onnx on the
//! processor: what is said into a microphone or in a recording is written down by NVIDIA's
//! Parakeet TDT 0.6B v3, and text is read aloud by Supertone's Supertonic 3. No recording and no
//! text leaves the computer.
//!
//! [`release`] names what is installed (a pinned release of sherpa-onnx and the pinned models)
//! and [`wav`] reads and writes sound; those two only read and decide. [`install`] downloads and
//! unpacks, [`transcribe`] runs the program on a recording, [`speak`] on a text.

pub mod install;
pub mod release;
pub mod speak;
pub mod transcribe;
pub mod wav;
