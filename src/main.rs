//! Rust EQ Max — a single executable:
//!
//!   rust-eq-max                            settings window (also starts the engine if needed)
//!   rust-eq-max --engine                   background audio engine (autostart)
//!   rust-eq-max --remove-virtual-device    remove the virtual output device

mod engine;
mod gui;

pub const ENGINE_FLAG: &str = "--engine";

/// Removes the virtual output device (used by the uninstaller).
pub const REMOVE_FLAG: &str = "--remove-virtual-device";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == REMOVE_FLAG) {
        let cfg = rust_eq_max::config::Config::load_or_default();
        let result = rust_eq_max::backend::Backend::detect()
            .and_then(|b| b.remove_virtual_sink(&cfg.virtual_sink));
        if let Err(e) = result {
            eprintln!("{e}");
            std::process::exit(1);
        }
    } else if args.iter().any(|a| a == ENGINE_FLAG) {
        engine::run();
    } else if let Err(e) = gui::run() {
        rust_eq_max::config::log_line(&format!("settings window failed: {e}"));
        std::process::exit(1);
    }
}
