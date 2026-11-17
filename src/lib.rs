//! Rust EQ Max shared library: configuration, DSP and device helpers used by both
//! the background engine (`rust-eq-max --engine`) and the settings window (`rust-eq-max`).

pub mod backend;
pub mod config;
pub mod dsp;
pub mod ipc;
pub mod tray;
pub mod update;
