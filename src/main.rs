//! Rust EQ Max — a single executable:
//!
//!   rust-eq-max                            settings window (also starts the engine if needed)
//!   rust-eq-max --engine                   background audio engine (autostart)
//!   rust-eq-max --update                   update to the newest release
//!   rust-eq-max --remove-virtual-device    remove the virtual output device

mod engine;
mod gui;

use rust_eq_max::update;

pub const ENGINE_FLAG: &str = "--engine";
pub const UPDATE_FLAG: &str = "--update";
/// Removes the virtual output device (used by the uninstaller).
pub const REMOVE_FLAG: &str = "--remove-virtual-device";
/// Engine started by the app (window / updater) rather than by the login
/// autostart, which is skipped when "Turn off when closed" is set.
pub const FROM_APP_FLAG: &str = "--from-app";

fn main() {
    update::cleanup_after_update();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |flag: &str| args.iter().any(|a| a == flag);
    if has(REMOVE_FLAG) {
        let cfg = rust_eq_max::config::Config::load_or_default();
        let result = rust_eq_max::backend::Backend::detect()
            .and_then(|b| b.remove_virtual_sink(&cfg.virtual_sink));
        if let Err(e) = result {
            eprintln!("{e}");
            std::process::exit(1);
        }
    } else if has(UPDATE_FLAG) {
        if let Err(e) = cli_update() {
            eprintln!("{e}");
            std::process::exit(1);
        }
    } else if has(ENGINE_FLAG) {
        engine::run(has(FROM_APP_FLAG));
    } else if let Err(e) = gui::run() {
        rust_eq_max::config::log_line(&format!("settings window failed: {e}"));
        std::process::exit(1);
    }
}

fn cli_update() -> Result<(), String> {
    println!("rust-eq-max {} — checking for updates…", update::CURRENT_VERSION);
    let Some(u) = update::check()? else {
        println!("Already up to date.");
        return Ok(());
    };
    println!("Downloading v{} ({})…", u.version, u.asset_name);
    let path = update::download(&u, &|_, _| {})?;
    match update::apply(&u, &path)? {
        update::Applied::InstallerStarted => println!("Installer started."),
        update::Applied::Replaced => println!("Updated to v{}; engine restarted.", u.version),
    }
    Ok(())
}
