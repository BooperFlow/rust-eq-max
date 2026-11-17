//! Settings window parts for the Direct build: pick the playback devices that
//! get the EQ (no VB-Cable, no separate output device).

use super::App;
use eframe::egui::{self, Color32};
use rust_eq_max::direct::{self, Status};
use rust_eq_max::update;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

#[derive(Clone)]
enum Job {
    Idle,
    Running(String),
    Done(Result<String, String>),
}

pub struct DirectState {
    status: Arc<Mutex<Option<Status>>>,
    /// Device ids ticked in the window but not applied yet (`None` = the
    /// window shows what Windows currently has).
    pending: Option<Vec<String>>,
    job: Arc<Mutex<Job>>,
    ctx: egui::Context,
}

impl DirectState {
    pub fn new(ctx: &egui::Context) -> DirectState {
        let status = Arc::new(Mutex::new(None));
        {
            let (status, ctx) = (status.clone(), ctx.clone());
            thread::spawn(move || loop {
                let s = direct::status();
                let changed = status.lock().unwrap().as_ref() != Some(&s);
                if changed {
                    *status.lock().unwrap() = Some(s);
                    ctx.request_repaint();
                }
                thread::sleep(Duration::from_secs(2));
            });
        }
        DirectState {
            status,
            pending: None,
            job: Arc::new(Mutex::new(Job::Idle)),
            ctx: ctx.clone(),
        }
    }

    fn status(&self) -> Option<Status> {
        self.status.lock().unwrap().clone()
    }

    fn busy(&self) -> bool {
        matches!(*self.job.lock().unwrap(), Job::Running(_))
    }

    /// Run this exe elevated with `args` in the background.
    fn run(&mut self, label: &str, args: String, done: &str) {
        *self.job.lock().unwrap() = Job::Running(label.into());
        let (job, status, ctx, done) =
            (self.job.clone(), self.status.clone(), self.ctx.clone(), done.to_string());
        self.pending = None;
        thread::spawn(move || {
            let r = direct::run_elevated(&args).map(|()| done);
            *status.lock().unwrap() = Some(direct::status());
            *job.lock().unwrap() = Job::Done(r);
            ctx.request_repaint();
        });
    }

    /// Write the diagnostics report (elevated, to see inside audiodg.exe) and
    /// open it in Notepad.
    fn diagnose(&mut self) {
        *self.job.lock().unwrap() = Job::Running("Collecting diagnostics…".into());
        let (job, ctx) = (self.job.clone(), self.ctx.clone());
        thread::spawn(move || {
            let path = rust_eq_max::config::app_dir().join("diagnostics.txt");
            // Without admin (UAC cancelled) the report is still useful.
            let r = direct::run_elevated(direct::DIAGNOSE_FLAG)
                .or_else(|_| direct::diagnose().map(|_| ()))
                .map(|()| {
                    let _ = std::process::Command::new("notepad").arg(&path).spawn();
                    format!("Diagnostics written to {}. Send its contents to get help.", path.display())
                });
            *job.lock().unwrap() = Job::Done(r);
            ctx.request_repaint();
        });
    }

    fn apply(&mut self, ids: &[String]) {
        let args = format!("{} {}", direct::APPLY_FLAG, ids.join(","));
        let done = if ids.is_empty() {
            "EQ turned off on all devices."
        } else {
            "Done. The EQ is now on for the ticked devices. Not hearing it? Restart the \
             PC once; if it still doesn't apply, click Diagnostics…"
        };
        self.run("Applying (Windows audio restarts for a moment)…", args, done);
    }
}

fn on_ids(s: &Status) -> Vec<String> {
    s.endpoints.iter().filter(|e| e.eq_on).map(|e| e.id.clone()).collect()
}

impl App {
    pub(super) fn direct_status_ui(&mut self, ui: &mut egui::Ui) {
        match self.direct.status() {
            None => {
                ui.label("Reading audio devices…");
            }
            Some(s) => {
                let on: Vec<&str> =
                    s.endpoints.iter().filter(|e| e.eq_on).map(|e| e.name.as_str()).collect();
                if on.is_empty() {
                    ui.colored_label(Color32::from_rgb(225, 85, 75), "EQ not active on any device");
                } else {
                    ui.colored_label(Color32::from_rgb(80, 190, 120), "EQ active on:");
                    ui.label(on.join(", "));
                }
            }
        }
    }

    pub(super) fn direct_banner(&mut self, ctx: &egui::Context) {
        let Some(s) = self.direct.status() else { return };
        if !s.needs_reinstall() || self.direct.busy() {
            return;
        }
        egui::TopBottomPanel::top("direct_banner").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.colored_label(
                    Color32::from_rgb(80, 160, 230),
                    format!(
                        "Finish the update: Windows still uses the v{} audio filter.",
                        s.installed_version.as_deref().unwrap_or("?")
                    ),
                );
                if ui.button(format!("Install v{} (admin)", update::CURRENT_VERSION)).clicked() {
                    self.direct.apply(&on_ids(&s));
                }
            });
        });
    }

    pub(super) fn direct_devices_ui(&mut self, ui: &mut egui::Ui) {
        egui::CollapsingHeader::new("Devices")
            .default_open(true)
            .show(ui, |ui| {
                let Some(s) = self.direct.status() else {
                    ui.spinner();
                    return;
                };
                let current = on_ids(&s);
                let busy = self.direct.busy();
                ui.label("Use the EQ on these playback devices:");
                if s.endpoints.is_empty() {
                    ui.weak("No active playback devices found.");
                }
                let mut sel = self.direct.pending.clone().unwrap_or_else(|| current.clone());
                for e in &s.endpoints {
                    ui.horizontal(|ui| {
                        let mut ticked = sel.contains(&e.id);
                        if ui.add_enabled(!busy, egui::Checkbox::new(&mut ticked, &e.name)).changed() {
                            sel.retain(|x| *x != e.id);
                            if ticked {
                                sel.push(e.id.clone());
                            }
                        }
                        if e.eq_on {
                            ui.colored_label(Color32::from_rgb(80, 190, 120), "EQ on");
                        }
                    });
                }
                let changed = {
                    let (mut a, mut b) = (sel.clone(), current.clone());
                    a.sort();
                    b.sort();
                    a != b
                };
                self.direct.pending = changed.then_some(sel.clone());

                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(changed && !busy, egui::Button::new("Apply (admin)"))
                        .on_hover_text("Windows asks for administrator permission. Sound stops for a moment while Windows Audio restarts.")
                        .clicked()
                    {
                        self.direct.apply(&sel);
                    }
                    if changed && ui.add_enabled(!busy, egui::Button::new("Undo")).clicked() {
                        self.direct.pending = None;
                    }
                    if ui
                        .add_enabled(!busy, egui::Button::new("Diagnostics…"))
                        .on_hover_text("Writes a report on why the EQ may not apply and opens it in Notepad.")
                        .clicked()
                    {
                        self.direct.diagnose();
                    }
                    let installed = s.installed_version.is_some();
                    if ui
                        .add_enabled(installed && !busy, egui::Button::new("Remove from Windows…"))
                        .on_hover_text("Turns the EQ off on every device, restores the devices' own sound effects and deletes the audio filter. Your EQ settings and presets are kept.")
                        .clicked()
                    {
                        rust_eq_max::tray::stop_tray();
                        direct::set_tray_autostart(false);
                        self.direct.run(
                            "Removing the audio filter…",
                            direct::UNINSTALL_FLAG.to_string(),
                            "Removed from Windows. You can delete this .exe now, or tick a device to use the EQ again.",
                        );
                    }
                });

                let job = self.direct.job.lock().unwrap().clone();
                match job {
                    Job::Idle => {}
                    Job::Running(msg) => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(msg);
                        });
                    }
                    Job::Done(Ok(msg)) => {
                        ui.colored_label(Color32::from_rgb(80, 190, 120), msg);
                    }
                    Job::Done(Err(msg)) => {
                        ui.colored_label(Color32::from_rgb(225, 85, 75), msg);
                    }
                }
                ui.weak(
                    "The EQ runs inside Windows' own audio engine on the ticked devices, so \
                     every app's sound on them is equalized, with no extra device to pick. \
                     While it's on, it replaces that device's own sound enhancements (for \
                     example Realtek or Dolby effects); they come back when you untick it. \
                     Settings apply live, even with this window closed.",
                );
            });
    }
}
