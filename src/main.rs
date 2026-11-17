//! Rust EQ Max — a single executable:
//!
//!   rust-eq-max.exe            settings window (also starts the engine if needed)
//!   rust-eq-max.exe --engine   windowless background audio engine (autostart)
//!   rust-eq-max.exe --update   update to the newest release (result goes to engine.log)
//!
//! Direct build (`--features direct`, no VB-Cable), run elevated by the window:
//!   rust-eq-max.exe --direct-apply {guid},{guid}   put the EQ on these playback devices
//!   rust-eq-max.exe --direct-uninstall             remove the audio filter from Windows
//!   rust-eq-max.exe --direct-diagnose              write %ProgramData%\rust-eq-max\diagnostics.txt
//!   rust-eq-max.exe --tray                         tray icon only (started by the window / at sign-in)

#![cfg_attr(windows, windows_subsystem = "windows")]

mod engine;
mod gui;

use rust_eq_max::config::log_line;
use rust_eq_max::update;

pub const ENGINE_FLAG: &str = "--engine";
pub const UPDATE_FLAG: &str = "--update";
/// Engine started by the app (window / updater) rather than by the sign-in
/// autostart, which is skipped when "Turn off when closed" is set.
pub const FROM_APP_FLAG: &str = "--from-app";

fn main() {
    update::cleanup_after_update();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |flag: &str| args.iter().any(|a| a == flag);
    #[cfg(all(windows, feature = "direct"))]
    {
        use rust_eq_max::direct;
        let pos = |flag: &str| args.iter().position(|a| a == flag);
        let result = if let Some(i) = pos(direct::APPLY_FLAG) {
            let ids: Vec<String> = args
                .get(i + 1)
                .map(|l| l.split(',').filter(|s| !s.is_empty()).map(String::from).collect())
                .unwrap_or_default();
            Some(direct::apply(&ids))
        } else if pos(direct::UNINSTALL_FLAG).is_some() {
            Some(direct::uninstall())
        } else if pos(rust_eq_max::tray::TRAY_FLAG).is_some() {
            rust_eq_max::tray::run_standalone(|| {
                let on: Vec<String> = direct::status()
                    .endpoints
                    .into_iter()
                    .filter(|e| e.eq_on)
                    .map(|e| e.name)
                    .collect();
                if on.is_empty() {
                    "EQ not active on any device".into()
                } else {
                    format!("EQ on: {}", on.join(", "))
                }
            });
            return;
        } else if pos(direct::DIAGNOSE_FLAG).is_some() {
            Some(direct::diagnose().map(|_| ()))
        } else {
            None
        };
        if let Some(r) = result {
            if let Err(e) = r {
                say(&format!("error: {e}"));
                std::process::exit(1);
            }
            return;
        }
    }
    if has(UPDATE_FLAG) {
        if let Err(e) = cli_update() {
            say(&format!("update failed: {e}"));
            std::process::exit(1);
        }
    } else if has(ENGINE_FLAG) {
        engine::run(has(FROM_APP_FLAG));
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
        update::Applied::Replaced => say(&format!("updated to v{}", u.version)),
    }
    Ok(())
}
