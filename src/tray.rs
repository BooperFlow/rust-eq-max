//! Tray icon in the Windows notification area, shown while Rust EQ Max runs in
//! the background: by the engine (VB-Cable builds) or by `--tray` (Direct
//! build, where the EQ itself runs inside Windows Audio).
//!
//! Left click: open the settings window. Menu: Open settings, EQ on, Quit.

use crate::config::{self, log_line, Config};
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, PeekMessageW, TranslateMessage, MSG, PM_REMOVE,
};

/// Direct build: single-instance lock + "quit" endpoint of the `--tray` process.
pub const TRAY_ADDR: &str = "127.0.0.1:47614";
pub const TRAY_FLAG: &str = "--tray";

/// RGBA pixels of the app icon: EQ bars on a rounded square (gray when the
/// EQ is switched off).
pub fn icon_rgba(size: u32, enabled: bool) -> Vec<u8> {
    let s = size as f32;
    let bg: [u8; 3] = if enabled { [0x2f, 0x8f, 0xe0] } else { [0x86, 0x8a, 0x90] };
    let radius = s * 0.22;
    let bars = [0.45f32, 0.8, 0.55, 0.95, 0.65];
    let pad = s * 0.18;
    let inner = s - 2.0 * pad;
    let bw = inner / (bars.len() as f32 * 1.6 - 0.6);
    let gap = bw * 0.6;
    let mut px = vec![0u8; (size * size * 4) as usize];
    for y in 0..size {
        for x in 0..size {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let dx = (radius - fx).max(fx - (s - radius)).max(0.0);
            let dy = (radius - fy).max(fy - (s - radius)).max(0.0);
            if dx * dx + dy * dy > radius * radius {
                continue; // transparent corner
            }
            let mut c = [bg[0], bg[1], bg[2], 255];
            let rel = fx - pad;
            if rel >= 0.0 && fy < s - pad {
                let i = (rel / (bw + gap)) as usize;
                let within = rel - i as f32 * (bw + gap) < bw;
                if let Some(h) = bars.get(i) {
                    if within && fy >= pad + inner * (1.0 - h) {
                        c = [255, 255, 255, 255];
                    }
                }
            }
            let o = ((y * size + x) * 4) as usize;
            px[o..o + 4].copy_from_slice(&c);
        }
    }
    px
}

fn icon(enabled: bool) -> Option<Icon> {
    Icon::from_rgba(icon_rgba(32, enabled), 32, 32).ok()
}

fn open_settings() {
    if let Err(e) = crate::update::relaunch_gui() {
        log_line(&format!("tray: could not open the settings window: {e}"));
    }
}

/// Flip `enabled` in the config file (the engine / audio filter reloads it).
fn toggle_enabled() -> bool {
    let mut cfg = Config::load_or_default();
    cfg.enabled = !cfg.enabled;
    if let Err(e) = cfg.save(&config::config_path()) {
        log_line(&format!("tray: could not save the config: {e}"));
    }
    cfg.enabled
}

/// Windows tooltips are limited to 127 characters.
fn tooltip(status: &str) -> String {
    let t = format!("Rust EQ Max\n{status}");
    t.chars().take(127).collect()
}

/// Show the tray icon on the current thread until `quit` is set, either by
/// someone else or by its "Quit" entry (which also calls `on_quit` first).
pub fn run(status: impl Fn() -> String, quit: Arc<AtomicBool>, on_quit: impl Fn()) {
    let enabled = Config::load_or_default().enabled;
    let menu = Menu::new();
    let open = MenuItem::new("Open settings", true, None);
    let eq = CheckMenuItem::new("EQ on", true, enabled, None);
    let exit = MenuItem::new("Quit Rust EQ Max", true, None);
    let sep = PredefinedMenuItem::separator();
    if let Err(e) = menu.append_items(&[&open, &eq, &sep, &exit]) {
        log_line(&format!("tray menu: {e}"));
    }
    let tray = match TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .with_tooltip(tooltip(&status()))
        .with_icon(icon(enabled).expect("icon size is valid"))
        .build()
    {
        Ok(t) => t,
        Err(e) => {
            log_line(&format!("no tray icon: {e}"));
            while !quit.load(Ordering::Relaxed) {
                thread::sleep(Duration::from_millis(200));
            }
            return;
        }
    };

    let mut shown_enabled = enabled;
    let mut last_refresh = Instant::now();
    while !quit.load(Ordering::Relaxed) {
        // The icon's hidden window lives on this thread: pump its messages.
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        while let Ok(e) = MenuEvent::receiver().try_recv() {
            if e.id == *open.id() {
                open_settings();
            } else if e.id == *eq.id() {
                shown_enabled = toggle_enabled();
                eq.set_checked(shown_enabled);
                let _ = tray.set_icon(icon(shown_enabled));
            } else if e.id == *exit.id() {
                on_quit();
                quit.store(true, Ordering::Relaxed);
            }
        }
        while let Ok(e) = TrayIconEvent::receiver().try_recv() {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = e
            {
                open_settings();
            }
        }
        if last_refresh.elapsed() > Duration::from_secs(1) {
            last_refresh = Instant::now();
            let _ = tray.set_tooltip(Some(tooltip(&status())));
            let en = Config::load_or_default().enabled;
            if en != shown_enabled {
                shown_enabled = en;
                eq.set_checked(en);
                let _ = tray.set_icon(icon(en));
            }
        }
        thread::sleep(Duration::from_millis(30));
    }
    drop(tray); // removes the icon before the process exits
}

/// Run the tray on its own thread (the engine). Join the handle after
/// setting `quit` so the icon is gone before the process exits.
pub fn spawn(
    status: impl Fn() -> String + Send + 'static,
    quit: Arc<AtomicBool>,
) -> thread::JoinHandle<()> {
    thread::spawn(move || run(status, quit, || {}))
}

// ------------------------------------------------- Direct build `--tray` --

pub fn tray_running() -> bool {
    TRAY_ADDR
        .parse::<SocketAddr>()
        .is_ok_and(|a| TcpStream::connect_timeout(&a, Duration::from_millis(300)).is_ok())
}

/// Ask the `--tray` process to remove its icon and exit.
pub fn stop_tray() {
    if let Ok(a) = TRAY_ADDR.parse::<SocketAddr>() {
        if let Ok(mut s) = TcpStream::connect_timeout(&a, Duration::from_millis(300)) {
            let _ = s.write_all(b"quit\n");
        }
    }
}

/// Start `rust-eq-max.exe --tray` unless it already runs.
pub fn ensure_tray() {
    if tray_running() {
        return;
    }
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).arg(TRAY_FLAG).spawn();
    }
}

/// The `--tray` process: icon only. "Quit" turns the EQ off (bypass) until
/// the settings window is opened again, like closing the app with
/// "Turn off when closed".
pub fn run_standalone(status: impl Fn() -> String) {
    let Ok(listener) = TcpListener::bind(TRAY_ADDR) else {
        return; // already running
    };
    let quit = Arc::new(AtomicBool::new(false));
    {
        let quit = quit.clone();
        thread::spawn(move || {
            for s in listener.incoming().flatten() {
                let mut line = String::new();
                let _ = BufReader::new(&s).read_line(&mut line);
                if line.trim() == "quit" {
                    quit.store(true, Ordering::Relaxed);
                }
            }
        });
    }
    run(status, quit, || {
        let mut cfg = Config::load_or_default();
        cfg.paused = true;
        let _ = cfg.save(&config::config_path());
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_has_bars_and_transparent_corners() {
        let px = icon_rgba(32, true);
        assert_eq!(px.len(), 32 * 32 * 4);
        assert_eq!(px[3], 0, "corner is transparent");
        assert!(px.chunks_exact(4).any(|p| p == [255, 255, 255, 255]), "white bars");
        assert!(icon_rgba(32, false).chunks_exact(4).any(|p| p == [0x86, 0x8a, 0x90, 255]));
    }

    #[test]
    fn tooltip_fits_windows_limit() {
        assert!(tooltip(&"x".repeat(500)).chars().count() <= 127);
    }
}
