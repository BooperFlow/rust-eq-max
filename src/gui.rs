//! Rust EQ Max settings app. Edits %APPDATA%\rust-eq-max\config.toml; the engine picks
//! up every change live.


use eframe::egui::{self, Align2, Color32, FontId, Pos2, Sense, Slider, Stroke, Vec2};
use rust_eq_max::config::{self, Config, FilterType, Preset, NUM_BANDS};
use rust_eq_max::ipc;
use rust_eq_max::update::{self, Applied, Update};
use rust_eq_max::devices;
use rust_eq_max::dsp::EqDesign;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(feature = "direct")]
#[path = "gui_direct.rs"]
mod direct_ui;

/// Direct build: the EQ runs inside the Windows audio engine, no engine process.
const DIRECT: bool = cfg!(feature = "direct");

const PLOT_FS: f64 = 48000.0;
const F_MIN: f64 = 20.0;
const F_MAX: f64 = 20000.0;
const DB_RANGE: f64 = 24.0;

pub fn run() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Rust EQ Max")
            .with_inner_size([1080.0, 780.0])
            .with_min_inner_size([720.0, 520.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Rust EQ Max",
        options,
        Box::new(|cc| Ok(Box::new(App::new(cc.egui_ctx.clone())))),
    )
}

#[derive(Clone)]
enum UpdState {
    Idle,
    Checking,
    UpToDate,
    Available(Update),
    Working(String),
    /// Error message; `true` = show it in the banner (manual check / update).
    Failed(String, bool),
}

#[derive(Clone)]
enum EngineStatus {
    Unknown,
    Running(String),
    NotRunning,
}

struct App {
    cfg: Config,
    saved: Config,
    dirty_at: Option<Instant>,
    last_disk_check: Instant,
    selected: usize,
    dragging: Option<usize>,
    outputs: Vec<String>,
    status: Arc<Mutex<EngineStatus>>,
    presets: Vec<String>,
    preset_name: String,
    message: String,
    upd: Arc<Mutex<UpdState>>,
    ctx: egui::Context,
    #[cfg(feature = "direct")]
    direct: direct_ui::DirectState,
}

impl App {
    fn new(ctx: egui::Context) -> App {
        let mut cfg = Config::load_or_default();
        if cfg.paused {
            // Direct mode: the window is open again, so the EQ is back on.
            cfg.paused = false;
            let _ = cfg.save(&config::config_path());
        }
        // Opening the settings window also makes sure the engine is running.
        // (If one already runs, the new one exits immediately: single instance.)
        let mut message = String::new();
        if !DIRECT && matches!(query_engine(), EngineStatus::NotRunning) {
            if let Err(e) = spawn_engine() {
                message = format!("Could not start engine: {e}");
            }
        }
        // Direct build: the tray icon is its own small process.
        #[cfg(feature = "direct")]
        {
            rust_eq_max::tray::ensure_tray();
            rust_eq_max::direct::set_tray_autostart(!cfg.stop_on_close);
        }
        let status = Arc::new(Mutex::new(EngineStatus::Unknown));
        if !DIRECT {
            let status = status.clone();
            let ctx = ctx.clone();
            thread::spawn(move || loop {
                let s = query_engine();
                *status.lock().unwrap() = s;
                ctx.request_repaint();
                thread::sleep(Duration::from_secs(1));
            });
        }
        let mut app = App {
            saved: cfg.clone(),
            cfg,
            dirty_at: None,
            last_disk_check: Instant::now(),
            selected: 8,
            dragging: None,
            outputs: vec![],
            status,
            presets: config::list_presets(),
            preset_name: String::new(),
            message,
            upd: Arc::new(Mutex::new(UpdState::Idle)),
            #[cfg(feature = "direct")]
            direct: direct_ui::DirectState::new(&ctx),
            ctx,
        };
        app.refresh_devices();
        app.start_check(false);
        app
    }

    // ----------------------------------------------------------- updates --

    fn set_upd(&self, s: UpdState) {
        *self.upd.lock().unwrap() = s;
        self.ctx.request_repaint();
    }

    /// Look for a newer release in the background. Errors from the automatic
    /// startup check stay quiet (shown as a tooltip only).
    fn start_check(&self, manual: bool) {
        self.set_upd(UpdState::Checking);
        let (upd, ctx) = (self.upd.clone(), self.ctx.clone());
        thread::spawn(move || {
            let result = match update::check() {
                Ok(Some(u)) => UpdState::Available(u),
                Ok(None) if manual => UpdState::UpToDate,
                Ok(None) => UpdState::Idle,
                Err(e) => UpdState::Failed(e, manual),
            };
            *upd.lock().unwrap() = result;
            ctx.request_repaint();
        });
    }

    /// Download + install, then reopen the window from the new version.
    fn start_update(&mut self, u: Update) {
        if self.cfg.save(&config::config_path()).is_ok() {
            self.saved = self.cfg.clone();
        }
        self.set_upd(UpdState::Working(format!("Downloading v{}…", u.version)));
        let (upd, ctx) = (self.upd.clone(), self.ctx.clone());
        thread::spawn(move || {
            let progress = |done: u64, total: u64| {
                let pct = if total > 0 { done * 100 / total } else { 0 };
                *upd.lock().unwrap() =
                    UpdState::Working(format!("Downloading v{}… {pct}%", u.version));
                ctx.request_repaint();
            };
            let result = update::download(&u, &progress).and_then(|path| {
                *upd.lock().unwrap() = UpdState::Working(format!("Installing v{}…", u.version));
                ctx.request_repaint();
                update::apply(&u, &path)
            });
            match result {
                // The installer takes over (and reopens the window).
                Ok(Applied::InstallerStarted) => std::process::exit(0),
                Ok(Applied::Replaced) => {
                    let _ = update::relaunch_gui();
                    std::process::exit(0);
                }
                Err(e) => {
                    *upd.lock().unwrap() = UpdState::Failed(e, true);
                    ctx.request_repaint();
                }
            }
        });
    }

    fn update_banner(&mut self, ctx: &egui::Context) {
        let st = self.upd.lock().unwrap().clone();
        if !matches!(
            st,
            UpdState::Available(_) | UpdState::Working(_) | UpdState::UpToDate | UpdState::Failed(_, true)
        ) {
            return;
        }
        egui::TopBottomPanel::top("update_banner").show(ctx, |ui| {
            ui.horizontal(|ui| match st {
                UpdState::Available(u) => {
                    ui.colored_label(
                        Color32::from_rgb(80, 160, 230),
                        format!(
                            "Update available: v{} (you have v{})",
                            u.version,
                            update::CURRENT_VERSION
                        ),
                    );
                    if ui.button("Update now").clicked() {
                        self.start_update(u.clone());
                    }
                    ui.hyperlink_to("What's new", &u.page_url);
                    if ui.small_button("Later").clicked() {
                        self.set_upd(UpdState::Idle);
                    }
                }
                UpdState::Working(msg) => {
                    ui.spinner();
                    ui.label(msg);
                }
                UpdState::UpToDate => {
                    ui.label(format!(
                        "You have the latest version (v{}).",
                        update::CURRENT_VERSION
                    ));
                    if ui.small_button("OK").clicked() {
                        self.set_upd(UpdState::Idle);
                    }
                }
                UpdState::Failed(msg, _) => {
                    ui.colored_label(Color32::from_rgb(225, 85, 75), msg);
                    if ui.small_button("OK").clicked() {
                        self.set_upd(UpdState::Idle);
                    }
                }
                _ => {}
            });
        });
    }

    fn refresh_devices(&mut self) {
        // Enumerate on a worker thread: WASAPI wants its own COM apartment.
        if let Ok(o) = thread::spawn(devices::output_names).join() {
            self.outputs = o;
        }
    }

    fn start_engine(&mut self) {
        self.message = match spawn_engine() {
            Ok(()) => "Engine started.".into(),
            Err(e) => format!("Could not start engine: {e}"),
        };
    }

    fn auto_preamp(&mut self) {
        let mut c = self.cfg.clone();
        c.preamp_db = 0.0;
        c.enabled = true;
        let d = EqDesign::new(&c, PLOT_FS);
        let peak = (0..=400)
            .map(|i| d.response_db(F_MIN * (F_MAX / F_MIN).powf(i as f64 / 400.0), PLOT_FS))
            .fold(f64::MIN, f64::max);
        self.cfg.preamp_db = -((peak.max(0.0) * 10.0).ceil() / 10.0) as f32;
    }

    /// Pick up changes made outside the window (tray "EQ on", hand edits),
    /// unless the window has unsaved changes of its own.
    fn reload_external(&mut self, ctx: &egui::Context) {
        if self.last_disk_check.elapsed() < Duration::from_secs(1) {
            return;
        }
        self.last_disk_check = Instant::now();
        if self.cfg != self.saved {
            return;
        }
        if let Ok(disk) = Config::load(&config::config_path()) {
            if disk != self.saved {
                self.cfg = disk.clone();
                self.saved = disk;
                ctx.request_repaint();
            }
        }
        ctx.request_repaint_after(Duration::from_secs(1));
    }

    fn autosave(&mut self, ctx: &egui::Context) {
        self.reload_external(ctx);
        if self.cfg == self.saved {
            self.dirty_at = None;
            return;
        }
        let now = Instant::now();
        let since = *self.dirty_at.get_or_insert(now);
        if now - since >= Duration::from_millis(100) {
            match self.cfg.save(&config::config_path()) {
                Ok(()) => {
                    self.saved = self.cfg.clone();
                    self.dirty_at = None;
                    return;
                }
                Err(e) => {
                    self.message = format!("Save failed: {e}");
                    self.dirty_at = Some(now);
                }
            }
        }
        ctx.request_repaint_after(Duration::from_millis(110));
    }

    // ---------------------------------------------------------------- UI --

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("Rust EQ Max");
            ui.separator();
            #[cfg(feature = "direct")]
            self.direct_status_ui(ui);
            #[cfg(not(feature = "direct"))]
            self.engine_status_ui(ui);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let st = self.upd.lock().unwrap().clone();
                let busy = matches!(st, UpdState::Checking | UpdState::Working(_));
                let label = if matches!(st, UpdState::Checking) { "Checking…" } else { "Check for updates" };
                let mut btn = ui.add_enabled(!busy, egui::Button::new(label));
                if let UpdState::Failed(msg, false) = &st {
                    btn = btn.on_hover_text(format!("Last automatic check failed: {msg}"));
                }
                if btn.clicked() {
                    self.start_check(true);
                }
                ui.weak(format!("v{}", update::CURRENT_VERSION));
            });
        });
    }

    #[cfg_attr(feature = "direct", allow(dead_code))]
    fn engine_status_ui(&mut self, ui: &mut egui::Ui) {
        let st = self.status.lock().unwrap().clone();
        match st {
            EngineStatus::Running(s) => {
                ui.colored_label(Color32::from_rgb(80, 190, 120), "Engine running:");
                ui.label(s);
            }
            EngineStatus::NotRunning => {
                ui.colored_label(Color32::from_rgb(225, 85, 75), "Engine not running");
                if ui.button("Start engine").clicked() {
                    self.start_engine();
                }
            }
            EngineStatus::Unknown => {
                ui.label("Checking engine…");
            }
        }
    }

    #[cfg_attr(feature = "direct", allow(dead_code))]
    fn devices_ui(&mut self, ui: &mut egui::Ui) {
        egui::CollapsingHeader::new("Devices")
            .default_open(true)
            .show(ui, |ui| {
                egui::Grid::new("devices")
                    .num_columns(2)
                    .spacing([12.0, 6.0])
                    .show(ui, |ui| {
                        ui.label("Capture sound played into")
                            .on_hover_text(
                                "A playback device. Apps play into it and Rust EQ Max records \
                                 what it plays (loopback), never a microphone.",
                            );
                        egui::ComboBox::from_id_salt("cap_dev")
                            .width(420.0)
                            .selected_text(self.cfg.capture_device.clone())
                            .show_ui(ui, |ui| {
                                for n in &self.outputs {
                                    ui.selectable_value(&mut self.cfg.capture_device, n.clone(), n.as_str());
                                }
                            });
                        ui.end_row();

                        ui.label("Send processed audio to");
                        let sel = if self.cfg.output_device.is_empty() {
                            "Windows default (real device)".to_string()
                        } else {
                            self.cfg.output_device.clone()
                        };
                        let capture = self.cfg.capture_device.clone();
                        egui::ComboBox::from_id_salt("out_dev")
                            .width(420.0)
                            .selected_text(sel)
                            .show_ui(ui, |ui| {
                                ui.selectable_value(
                                    &mut self.cfg.output_device,
                                    String::new(),
                                    "Windows default (real device)",
                                );
                                // Everything except the captured device (feedback loop).
                                for n in &self.outputs {
                                    if *n != capture {
                                        ui.selectable_value(
                                            &mut self.cfg.output_device,
                                            n.clone(),
                                            n.as_str(),
                                        );
                                    }
                                }
                            });
                        if !self.cfg.output_device.is_empty()
                            && self.cfg.output_device == self.cfg.capture_device
                        {
                            self.cfg.output_device.clear();
                        }
                        ui.end_row();

                        ui.label("Latency");
                        ui.add(Slider::new(&mut self.cfg.latency_ms, 10..=500).suffix(" ms"));
                        ui.end_row();
                    });
                ui.horizontal(|ui| {
                    if ui.button("Refresh devices").clicked() {
                        self.refresh_devices();
                    }
                    ui.weak(
                        "In your apps (or Windows Sound settings) choose the captured playback \
                         device as output, e.g. \"CABLE Input\" or whatever you renamed it to.",
                    );
                });
            });
    }

    fn plot_ui(&mut self, ui: &mut egui::Ui) {
        let size = Vec2::new(ui.available_width(), 240.0);
        let (resp, painter) = ui.allocate_painter(size, Sense::click_and_drag());
        let rect = resp.rect;
        let vis = ui.visuals().clone();
        let accent = vis.selection.stroke.color;
        let weak = vis.weak_text_color();
        painter.rect_filled(rect, 6.0, vis.extreme_bg_color);

        let span = (F_MAX / F_MIN).ln();
        let x_of = |f: f64| rect.left() + ((f / F_MIN).ln() / span) as f32 * rect.width();
        let f_of =
            |x: f32| F_MIN * (span * ((x - rect.left()) / rect.width()).clamp(0.0, 1.0) as f64).exp();
        let y_of = |db: f64| {
            rect.center().y - (db.clamp(-DB_RANGE, DB_RANGE) / DB_RANGE) as f32 * rect.height() * 0.5
        };
        let db_of = |y: f32| ((rect.center().y - y) / (rect.height() * 0.5)) as f64 * DB_RANGE;

        let grid = Stroke::new(1.0_f32, weak.gamma_multiply(0.25));
        let font = FontId::proportional(11.0);
        for f in [20.0, 50.0, 100.0, 200.0, 500.0, 1e3, 2e3, 5e3, 1e4, 2e4] {
            let x = x_of(f);
            painter.line_segment([Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())], grid);
            painter.text(Pos2::new(x + 3.0, rect.bottom() - 2.0), Align2::LEFT_BOTTOM, fmt_freq(f as f32), font.clone(), weak);
        }
        for db in [-18.0, -12.0, -6.0, 0.0, 6.0, 12.0, 18.0] {
            let y = y_of(db);
            let s = if db == 0.0 { Stroke::new(1.0_f32, weak.gamma_multiply(0.6)) } else { grid };
            painter.line_segment([Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)], s);
            painter.text(Pos2::new(rect.left() + 3.0, y - 1.0), Align2::LEFT_BOTTOM, format!("{db:+} dB"), font.clone(), weak);
        }

        let design = EqDesign::new(&self.cfg, PLOT_FS);
        let n = rect.width().max(2.0) as usize;
        let pts: Vec<Pos2> = (0..=n)
            .map(|i| {
                let x = rect.left() + i as f32 * rect.width() / n as f32;
                Pos2::new(x, y_of(design.response_db(f_of(x), PLOT_FS)))
            })
            .collect();
        let curve_color = if self.cfg.enabled { accent } else { weak };
        painter.add(egui::Shape::line(pts, Stroke::new(2.0_f32, curve_color)));

        // Band handles.
        let handles: Vec<(usize, Pos2)> = self
            .cfg
            .bands
            .iter()
            .enumerate()
            .map(|(i, b)| {
                let g = if b.kind.uses_gain() { b.gain_db as f64 } else { 0.0 };
                (i, Pos2::new(x_of(b.freq as f64), y_of(g)))
            })
            .collect();
        for &(i, p) in &handles {
            let b = &self.cfg.bands[i];
            let sel = i == self.selected;
            let col = if !b.enabled { weak.gamma_multiply(0.5) } else if sel { accent } else { vis.text_color() };
            painter.circle(p, if sel { 7.0 } else { 5.0 }, if sel { col } else { Color32::TRANSPARENT }, Stroke::new(1.5_f32, col));
            painter.text(p + Vec2::new(0.0, -9.0), Align2::CENTER_BOTTOM, format!("{}", i + 1), FontId::proportional(10.0), col);
        }

        // Interaction: drag a handle to move freq/gain, scroll to change Q.
        if resp.drag_started() || resp.clicked() {
            if let Some(p) = resp.interact_pointer_pos() {
                if let Some(&(i, _)) = handles
                    .iter()
                    .filter(|(_, h)| h.distance(p) < 14.0)
                    .min_by(|a, b| a.1.distance(p).total_cmp(&b.1.distance(p)))
                {
                    self.selected = i;
                    self.dragging = resp.drag_started().then_some(i);
                }
            }
        }
        if let (Some(i), Some(p)) = (self.dragging, resp.interact_pointer_pos()) {
            if resp.dragged() {
                let b = &mut self.cfg.bands[i];
                b.freq = (f_of(p.x) as f32).round().clamp(10.0, 22000.0);
                if b.kind.uses_gain() {
                    b.gain_db = ((db_of(p.y).clamp(-DB_RANGE, DB_RANGE) * 10.0).round() / 10.0) as f32;
                }
            }
        }
        if resp.drag_stopped() {
            self.dragging = None;
        }
        if resp.hovered() {
            let scroll = ui.input(|i| i.raw_scroll_delta.y);
            if scroll != 0.0 {
                let b = &mut self.cfg.bands[self.selected];
                b.q = (b.q * (1.0 + scroll * 0.002)).clamp(0.1, 20.0);
            }
        }
        resp.on_hover_text("Drag a numbered handle to move a band; scroll to change the selected band's Q.");
    }

    fn bands_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.cfg.enabled, "EQ enabled");
            ui.separator();
            ui.label("Preamp");
            ui.add(Slider::new(&mut self.cfg.preamp_db, -24.0..=12.0).step_by(0.1).suffix(" dB"));
            if ui
                .button("Auto preamp")
                .on_hover_text("Lower the preamp so the biggest boost cannot clip")
                .clicked()
            {
                self.auto_preamp();
            }
            ui.separator();
            if ui.button("Flatten").on_hover_text("All gains to 0 dB").clicked() {
                self.cfg.bands.iter_mut().for_each(|b| b.gain_db = 0.0);
                self.cfg.preamp_db = 0.0;
            }
            if ui.button("Default bands").on_hover_text("Restore default frequencies/types").clicked() {
                self.cfg.bands = config::default_bands();
                self.cfg.preamp_db = 0.0;
            }
        });
        ui.horizontal(|ui| {
            ui.toggle_value(&mut self.cfg.autogain, "Auto gain").on_hover_text(
                "Evens out the volume: quiet sound gets louder (up to +20 dB) and loud sound \
                 quieter. Works with the EQ on or off.",
            );
            ui.add_enabled_ui(self.cfg.autogain, |ui| {
                ui.label("Target");
                ui.add(Slider::new(&mut self.cfg.autogain_target_db, -30.0..=-6.0).step_by(1.0).suffix(" dB"))
                    .on_hover_text("Loudness to aim for. Higher = louder overall.");
            });
        });
        ui.add_space(4.0);
        egui::ScrollArea::horizontal().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().slider_width = 150.0;
                for i in 0..NUM_BANDS {
                    ui.vertical(|ui| {
                        ui.set_width(54.0);
                        let b = &mut self.cfg.bands[i];
                        let active = b.enabled && b.kind.uses_gain();
                        let r = ui.add_enabled(
                            active,
                            Slider::new(&mut b.gain_db, -24.0..=24.0).vertical().step_by(0.1).show_value(false),
                        );
                        let gain_text = if b.kind.uses_gain() { format!("{:+.1}", b.gain_db) } else { short_type(b.kind).into() };
                        let label = fmt_freq(b.freq);
                        ui.label(gain_text);
                        let clicked = ui.selectable_label(self.selected == i, label).clicked();
                        if clicked || r.changed() || r.drag_started() {
                            self.selected = i;
                        }
                    });
                }
            });
        });
    }

    fn band_editor(&mut self, ui: &mut egui::Ui) {
        let i = self.selected;
        ui.horizontal(|ui| {
            ui.strong(format!("Band {}", i + 1));
            if ui.small_button("<").clicked() {
                self.selected = (i + NUM_BANDS - 1) % NUM_BANDS;
            }
            if ui.small_button(">").clicked() {
                self.selected = (i + 1) % NUM_BANDS;
            }
        });
        let b = &mut self.cfg.bands[i];
        egui::Grid::new("band_edit").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
            ui.label("Enabled");
            ui.checkbox(&mut b.enabled, "");
            ui.end_row();
            ui.label("Type");
            egui::ComboBox::from_id_salt("band_type")
                .selected_text(b.kind.label())
                .show_ui(ui, |ui| {
                    for k in FilterType::ALL {
                        ui.selectable_value(&mut b.kind, k, k.label());
                    }
                });
            ui.end_row();
            ui.label("Frequency");
            ui.add(Slider::new(&mut b.freq, 10.0..=22000.0).logarithmic(true).suffix(" Hz"));
            ui.end_row();
            ui.label("Gain");
            ui.add_enabled(b.kind.uses_gain(), Slider::new(&mut b.gain_db, -24.0..=24.0).step_by(0.1).suffix(" dB"));
            ui.end_row();
            ui.label("Q");
            ui.add(Slider::new(&mut b.q, 0.1..=20.0).logarithmic(true));
            ui.end_row();
        });
    }

    fn close_setting_ui(&mut self, ui: &mut egui::Ui) {
        let hint = if DIRECT {
            "When this window is closed, the EQ is bypassed (sound passes through \
             unchanged). It comes back when you open Rust EQ Max again. When unticked, \
             the EQ stays on all the time."
        } else {
            "When this window is closed, the engine stops and doesn't start at sign-in; \
             opening Rust EQ Max starts it again. Apps that play into the virtual \
             device are silent while it's off. When unticked, the engine keeps running \
             in the background."
        };
        ui.checkbox(&mut self.cfg.stop_on_close, "Turn off the EQ when this window is closed")
            .on_hover_text(hint);
    }

    fn presets_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("Preset");
            ui.add(egui::TextEdit::singleline(&mut self.preset_name).desired_width(160.0).hint_text("name"));
            let name = config::sanitize_preset_name(&self.preset_name);
            if ui.add_enabled(!name.is_empty(), egui::Button::new("Save")).clicked() {
                self.message = match Preset::from_config(&self.cfg).save(&name) {
                    Ok(()) => format!("Saved preset \"{name}\"."),
                    Err(e) => format!("Save failed: {e}"),
                };
                self.presets = config::list_presets();
            }
            let mut to_load = None;
            egui::ComboBox::from_id_salt("presets")
                .selected_text("Load…")
                .show_ui(ui, |ui| {
                    for p in &self.presets {
                        if ui.selectable_label(false, p.as_str()).clicked() {
                            to_load = Some(p.clone());
                        }
                    }
                });
            if let Some(p) = to_load {
                self.message = match Preset::load(&p) {
                    Ok(pr) => {
                        pr.apply_to(&mut self.cfg);
                        self.preset_name = p.clone();
                        format!("Loaded \"{p}\".")
                    }
                    Err(e) => format!("Load failed: {e}"),
                };
            }
            if ui.add_enabled(self.presets.contains(&name), egui::Button::new("Delete")).clicked() {
                let _ = std::fs::remove_file(config::preset_path(&name));
                self.presets = config::list_presets();
                self.message = format!("Deleted \"{name}\".");
            }
            ui.separator();
            ui.weak(self.message.as_str());
        });
    }
}

impl eframe::App for App {
    /// Window closed: save, and turn the EQ off if the user asked for that.
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        let path = config::config_path();
        if self.cfg.stop_on_close {
            if DIRECT {
                self.cfg.paused = true;
                #[cfg(feature = "direct")]
                {
                    rust_eq_max::tray::stop_tray();
                    rust_eq_max::direct::set_tray_autostart(false);
                }
            } else {
                ipc::stop_engine(Duration::from_secs(3));
            }
        }
        let _ = self.cfg.save(&path);
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        egui::TopBottomPanel::top("top").show(ctx, |ui| self.top_bar(ui));
        self.update_banner(ctx);
        #[cfg(feature = "direct")]
        self.direct_banner(ctx);
        egui::TopBottomPanel::bottom("bottom").show(ctx, |ui| self.presets_ui(ui));
        egui::CentralPanel::default().show(ctx, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                #[cfg(feature = "direct")]
                self.direct_devices_ui(ui);
                #[cfg(not(feature = "direct"))]
                self.devices_ui(ui);
                self.close_setting_ui(ui);
                ui.separator();
                self.plot_ui(ui);
                ui.add_space(6.0);
                self.bands_ui(ui);
                ui.separator();
                self.band_editor(ui);
            });
        });
        self.autosave(ctx);
    }
}

impl Drop for App {
    fn drop(&mut self) {
        if self.cfg != self.saved {
            let _ = self.cfg.save(&config::config_path());
        }
    }
}

fn spawn_engine() -> std::io::Result<()> {
    update::spawn_engine()
}

fn query_engine() -> EngineStatus {
    match ipc::send("status") {
        Some(msg) => EngineStatus::Running(msg),
        None => EngineStatus::NotRunning,
    }
}

fn fmt_freq(f: f32) -> String {
    if f >= 1000.0 {
        let k = f / 1000.0;
        if (k - k.round()).abs() < 0.05 { format!("{:.0}k", k) } else { format!("{:.1}k", k) }
    } else {
        format!("{:.0}", f)
    }
}

fn short_type(k: FilterType) -> &'static str {
    match k {
        FilterType::Peaking => "PK",
        FilterType::LowShelf => "LS",
        FilterType::HighShelf => "HS",
        FilterType::LowPass => "LP",
        FilterType::HighPass => "HP",
        FilterType::Notch => "NO",
    }
}
