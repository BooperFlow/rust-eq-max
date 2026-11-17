//! Tray (notification area) icon of the background engine, over the
//! StatusNotifierItem D-Bus protocol: KDE, XFCE, Cinnamon, and GNOME with the
//! AppIndicator extension (on by default in Ubuntu). Pure Rust, no GTK.
//!
//! Click: open the settings window. Menu: Open settings, EQ on/off, Quit.

use crate::config::{self, log_line, Config};
use ksni::blocking::TrayMethods;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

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

fn argb_icon(size: u32, enabled: bool) -> ksni::Icon {
    let mut data = icon_rgba(size, enabled);
    for p in data.chunks_exact_mut(4) {
        p.rotate_right(1); // RGBA -> ARGB
    }
    ksni::Icon { width: size as i32, height: size as i32, data }
}

/// Flip `enabled` in the config file (the engine hot-reloads it).
fn toggle_enabled() {
    let mut cfg = Config::load_or_default();
    cfg.enabled = !cfg.enabled;
    if let Err(e) = cfg.save(&config::config_path()) {
        log_line(&format!("tray: could not save the config: {e}"));
    }
}

fn open_settings() {
    if let Err(e) = crate::update::relaunch_gui() {
        log_line(&format!("tray: could not open the settings window: {e}"));
    }
}

struct EqTray {
    status: Arc<Mutex<String>>,
    quit: Arc<AtomicBool>,
    enabled: bool,
}

impl ksni::Tray for EqTray {
    fn id(&self) -> String {
        "rust-eq-max".into()
    }
    fn title(&self) -> String {
        "Rust EQ Max".into()
    }
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        [22, 32, 48, 64].iter().map(|&s| argb_icon(s, self.enabled)).collect()
    }
    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: "Rust EQ Max".into(),
            description: self.status.lock().map(|s| s.clone()).unwrap_or_default(),
            ..Default::default()
        }
    }
    fn activate(&mut self, _x: i32, _y: i32) {
        open_settings();
    }
    fn menu_about_to_show(&mut self) {
        self.enabled = Config::load_or_default().enabled;
    }
    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::*;
        vec![
            StandardItem {
                label: "Open settings".into(),
                icon_name: "preferences-system".into(),
                activate: Box::new(|_| open_settings()),
                ..Default::default()
            }
            .into(),
            CheckmarkItem {
                label: "EQ on".into(),
                checked: self.enabled,
                activate: Box::new(|this: &mut Self| {
                    toggle_enabled();
                    this.enabled = !this.enabled;
                }),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: "Quit Rust EQ Max".into(),
                icon_name: "application-exit".into(),
                activate: Box::new(|this: &mut Self| this.quit.store(true, Ordering::Relaxed)),
                ..Default::default()
            }
            .into(),
        ]
    }
}

/// Keeps the icon alive; dropping it removes the icon.
pub struct Tray(Option<ksni::blocking::Handle<EqTray>>);

impl Tray {
    /// Refresh the icon (EQ on/off) after a config change.
    pub fn set_enabled(&self, enabled: bool) {
        if let Some(h) = &self.0 {
            h.update(|t| t.enabled = enabled);
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        if let Some(h) = self.0.take() {
            let _ = h.shutdown().wait();
        }
    }
}

/// Show the tray icon. `quit` is set when the user picks "Quit".
/// Without a tray (no D-Bus session or no SNI host) the engine still runs.
pub fn spawn(status: Arc<Mutex<String>>, quit: Arc<AtomicBool>) -> Tray {
    let tray = EqTray { status, quit, enabled: Config::load_or_default().enabled };
    // The engine may start at login before the panel: keep waiting for it.
    match tray.assume_sni_available(true).spawn() {
        Ok(h) => Tray(Some(h)),
        Err(e) => {
            log_line(&format!("no tray icon: {e}"));
            Tray(None)
        }
    }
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
        assert!(px.chunks_exact(4).any(|p| p == [0x2f, 0x8f, 0xe0, 255]), "blue background");
        assert!(icon_rgba(32, false).chunks_exact(4).any(|p| p == [0x86, 0x8a, 0x90, 255]));
    }
}
