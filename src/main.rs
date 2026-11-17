//! Rust EQ Max — a single executable with two modes:
//!
//!   rust-eq-max.exe            settings window (also starts the engine if needed)
//!   rust-eq-max.exe --engine   windowless background audio engine (autostart)

#![cfg_attr(windows, windows_subsystem = "windows")]

mod engine;
mod gui;

pub const ENGINE_FLAG: &str = "--engine";

fn main() {
    if std::env::args().skip(1).any(|a| a == ENGINE_FLAG) {
        engine::run();
    } else if let Err(e) = gui::run() {
        rust_eq_max::config::log_line(&format!("settings window failed: {e}"));
        std::process::exit(1);
    }
}
