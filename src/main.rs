//! Rust EQ Max — a single executable:
//!
//!   rust-eq-max.exe            settings window (also starts the engine if needed)
//!   rust-eq-max.exe --engine   windowless background audio engine (autostart)
//!   rust-eq-max.exe --update   update to the newest release (result goes to engine.log)

#![cfg_attr(windows, windows_subsystem = "windows")]

mod engine;
mod gui;

use rust_eq_max::config::log_line;
use rust_eq_max::update;

pub const ENGINE_FLAG: &str = "--engine";
pub const UPDATE_FLAG: &str = "--update";

fn main() {
    update::cleanup_after_update();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |flag: &str| args.iter().any(|a| a == flag);
    if has(UPDATE_FLAG) {
        if let Err(e) = cli_update() {
            say(&format!("update failed: {e}"));
            std::process::exit(1);
        }
    } else if has(ENGINE_FLAG) {
        engine::run();
    } else if let Err(e) = gui::run() {
        log_line(&format!("settings window failed: {e}"));
        std::process::exit(1);
    }
}

/// Windows GUI-subsystem programs have no console, so also log it.
fn say(msg: &str) {
    println!("{msg}");
    log_line(msg);
}

fn cli_update() -> Result<(), String> {
    say(&format!("rust-eq-max {} — checking for updates", update::CURRENT_VERSION));
    let Some(u) = update::check()? else {
        say("already up to date");
        return Ok(());
    };
    say(&format!("downloading v{} ({})", u.version, u.asset_name));
    let path = update::download(&u, &|_, _| {})?;
    match update::apply(&u, &path)? {
        update::Applied::InstallerStarted => say("installer started"),
        update::Applied::Replaced => say(&format!("updated to v{}; engine restarted", u.version)),
    }
    Ok(())
}
