//! Rust EQ Max shared library: configuration, DSP and device helpers used by both
//! the background engine (`rust-eq-max --engine`) and the settings window (`rust-eq-max`).

pub mod config;
pub mod devices;
pub mod dsp;
pub mod ipc;
#[cfg(windows)]
pub mod tray;
pub mod update;
#[cfg(all(windows, feature = "direct"))]
pub mod direct;
