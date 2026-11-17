//! Rust EQ Max audio processing object (APO).
//!
//! A COM in-process server that the Windows audio engine (audiodg.exe) loads
//! for the playback devices it is attached to (see `src/direct.rs` in the main
//! crate). It runs the same 16-band EQ as the engine, reading
//! `%ProgramData%\rust-eq-max\config.toml` and reloading it when it changes.
//!
//! Real-time rules: `APOProcess` never allocates, locks or does I/O. The EQ
//! design is swapped atomically (`arc-swap`) by a background watcher thread.

#![allow(non_snake_case)]

#[path = "../../src/config.rs"]
pub mod config;
#[path = "../../src/dsp.rs"]
pub mod dsp;

#[cfg(windows)]
mod apo;
#[cfg(windows)]
pub use apo::*;

/// CLSID of the APO, `{447DE349-4AFF-41B2-97AC-D78947894AAB}`.
pub const CLSID_STR: &str = "{447DE349-4AFF-41B2-97AC-D78947894AAB}";
pub const CLSID_U128: u128 = 0x447de349_4aff_41b2_97ac_d78947894aab;
pub const FRIENDLY_NAME: &str = "Rust EQ Max";
