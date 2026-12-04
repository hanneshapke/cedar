//! Voice input for Cedar, on the computer Cedar runs on: what is said into a microphone is
//! written down by NVIDIA's Parakeet TDT 0.6B v3, run by sherpa-onnx on the processor. No
//! recording leaves the computer.
//!
//! [`release`] names what is installed (a pinned release of sherpa-onnx and the pinned model)
//! and [`wav`] reads a recording; those two only read and decide. [`install`] downloads and
//! unpacks, [`transcribe`] runs the program on a recording.

pub mod install;
pub mod release;
pub mod transcribe;
pub mod wav;
