//! Rust EQ Max engine: captures what applications play into a playback device
//! (the virtual cable, via WASAPI loopback), applies the 16-band EQ and plays
//! it on another playback device.
//! Runs windowless in the background; hot-reloads %APPDATA%\rust-eq-max\config.toml.


use arc_swap::ArcSwap;
use cpal::traits::{DeviceTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use ringbuf::traits::{Consumer, Observer, Producer, Split};
use ringbuf::{HeapCons, HeapProd, HeapRb};
use rust_eq_max::config::{self, log_line, Config, STATUS_ADDR};
use rust_eq_max::devices;
use rust_eq_max::dsp::{EqDesign, Processor};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

pub fn run(started_by_app: bool) {
    if !started_by_app && Config::load_or_default().stop_on_close {
        log_line("\"Turn off when the window is closed\" is on: not starting in the background");
        return;
    }
    // Single instance + status endpoint for the GUI.
    let listener = match TcpListener::bind(STATUS_ADDR) {
        Ok(l) => l,
        Err(_) => {
            log_line("another engine instance is already running; exiting");
            return;
        }
    };
    let status = Arc::new(Mutex::new(String::from("starting")));
    let quit = Arc::new(AtomicBool::new(false));
    {
        let status = status.clone();
        let quit = quit.clone();
        thread::spawn(move || {
            for s in listener.incoming().flatten() {
                handle_client(s, &status, &quit);
            }
        });
    }
    let set_status = |s: String| {
        log_line(&s);
        *status.lock().unwrap() = s;
    };

    log_line("engine started");
    // Tray icon (its own thread + message loop); "Quit" sets `quit`.
    let tray = {
        let status = status.clone();
        rust_eq_max::tray::spawn(
            move || status.lock().map(|s| s.clone()).unwrap_or_default(),
            quit.clone(),
        )
    };
    let path = config::config_path();
    let mut cfg = Config::load_or_default();
    let mut mtime = modified(&path);
    let mut engine: Option<Engine> = None;
    let mut last_attempt: Option<Instant> = None;
    let mut last_default_check = Instant::now();
    let mut last_error = String::new();

    loop {
        // 0. Stop on request (updater / settings window).
        if quit.load(Ordering::Relaxed) {
            drop(engine.take()); // closes the audio streams
            let _ = tray.join(); // icon removed before the process exits
            log_line("engine stopped on request");
            return;
        }

        // 1. Hot-reload config.
        let m = modified(&path);
        if m != mtime {
            mtime = m;
            match Config::load(&path) {
                Ok(new) => {
                    let restart = new.capture_device != cfg.capture_device
                        || new.output_device != cfg.output_device
                        || new.loopback_guard != cfg.loopback_guard
                        || new.latency_ms != cfg.latency_ms;
                    cfg = new;
                    if restart {
                        engine = None;
                        last_attempt = None;
                    } else if let Some(e) = &engine {
                        e.update(&cfg);
                    }
                }
                Err(e) => log_line(&format!("config reload failed, keeping old: {e}")),
            }
        }

        // 2. Device lost / stream error -> restart.
        if engine.as_ref().is_some_and(|e| e.failed.load(Ordering::Relaxed)) {
            engine = None;
            set_status("audio device lost, reconnecting".into());
        }

        // 3. Follow the Windows default device when no explicit output is set.
        if last_default_check.elapsed() > Duration::from_secs(1) {
            last_default_check = Instant::now();
            let default_changed = cfg.output_device.is_empty()
                && engine.as_ref().is_some_and(|e| {
                    devices::default_output_name(&cpal::default_host()).is_some_and(|dn| {
                        dn != e.out_name
                            && dn != e.in_name
                            && !devices::is_guarded(&dn, &cfg.loopback_guard)
                    })
                });
            if default_changed {
                engine = None;
                last_attempt = None;
            }
        }

        // 4. (Re)start.
        if engine.is_none() && last_attempt.is_none_or(|t| t.elapsed() > Duration::from_secs(2)) {
            last_attempt = Some(Instant::now());
            match Engine::start(&cfg) {
                Ok(e) => {
                    set_status(e.description.clone());
                    last_error.clear();
                    engine = Some(e);
                }
                Err(err) => {
                    let s = format!("error: {err}");
                    if s != last_error {
                        set_status(s.clone());
                        last_error = s;
                    }
                }
            }
        }

        thread::sleep(Duration::from_millis(250));
    }
}

/// One request on the status port: `status` -> status line, `quit` -> `bye`
/// and the engine shuts down (see `rust_eq_max::ipc`).
fn handle_client(mut s: TcpStream, status: &Mutex<String>, quit: &AtomicBool) {
    let _ = s.set_read_timeout(Some(Duration::from_millis(500)));
    let mut line = String::new();
    if let Ok(clone) = s.try_clone() {
        let _ = BufReader::new(clone).read_line(&mut line);
    }
    let reply = if line.trim() == "quit" {
        quit.store(true, Ordering::Relaxed);
        "bye".to_string()
    } else {
        status.lock().unwrap().clone()
    };
    let _ = s.write_all(reply.as_bytes());
}

fn modified(p: &Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

struct Engine {
    _input: cpal::Stream,
    _output: cpal::Stream,
    design: Arc<ArcSwap<EqDesign>>,
    out_rate: f64,
    failed: Arc<AtomicBool>,
    in_name: String,
    out_name: String,
    description: String,
}

impl Engine {
    fn update(&self, cfg: &Config) {
        self.design.store(Arc::new(EqDesign::new(cfg, self.out_rate)));
    }

    fn start(cfg: &Config) -> Result<Engine, String> {
        let host = cpal::default_host();
        let (in_name, in_dev) = devices::find_capture(&host, &cfg.capture_device)?;
        let (out_name, out_dev) = devices::find_output(&host, cfg, &in_name)?;

        // Loopback capture of a playback device uses that device's mix format;
        // cpal enables AUDCLNT_STREAMFLAGS_LOOPBACK for input streams on render devices.
        let in_sc = in_dev.default_output_config().map_err(|e| e.to_string())?;
        let out_sc = out_dev.default_output_config().map_err(|e| e.to_string())?;
        let in_cfg: cpal::StreamConfig = in_sc.config();
        let out_cfg: cpal::StreamConfig = out_sc.config();
        let in_ch = in_cfg.channels as usize;
        let out_ch = out_cfg.channels as usize;
        let in_rate = in_cfg.sample_rate.0 as f64;
        let out_rate = out_cfg.sample_rate.0 as f64;

        let target = ((in_rate * cfg.latency_ms as f64 / 1000.0) as usize).max(64);
        let capacity = (target * 8).max(in_rate as usize / 2) * in_ch;
        let (prod, cons) = HeapRb::<f32>::new(capacity).split();

        let failed = Arc::new(AtomicBool::new(false));
        let design = Arc::new(ArcSwap::from_pointee(EqDesign::new(cfg, out_rate)));

        let state = OutState {
            cons,
            in_ch,
            out_ch,
            base_step: in_rate / out_rate,
            target,
            frac: 1.0,
            adj: 0.0,
            primed: false,
            prev: vec![0.0; in_ch],
            cur: vec![0.0; in_ch],
            frame: vec![0.0; out_ch],
            trash: vec![0.0; 4096 * in_ch],
            proc: Processor::new(out_ch),
            design: design.clone(),
        };

        let input = match in_sc.sample_format() {
            SampleFormat::F32 => build_input::<f32>(&in_dev, &in_cfg, prod, failed.clone()),
            SampleFormat::I16 => build_input::<i16>(&in_dev, &in_cfg, prod, failed.clone()),
            SampleFormat::I32 => build_input::<i32>(&in_dev, &in_cfg, prod, failed.clone()),
            SampleFormat::U16 => build_input::<u16>(&in_dev, &in_cfg, prod, failed.clone()),
            SampleFormat::F64 => build_input::<f64>(&in_dev, &in_cfg, prod, failed.clone()),
            f => Err(format!("unsupported capture sample format {f:?}")),
        }?;
        let output = match out_sc.sample_format() {
            SampleFormat::F32 => build_output::<f32>(&out_dev, &out_cfg, state, failed.clone()),
            SampleFormat::I16 => build_output::<i16>(&out_dev, &out_cfg, state, failed.clone()),
            SampleFormat::I32 => build_output::<i32>(&out_dev, &out_cfg, state, failed.clone()),
            SampleFormat::U16 => build_output::<u16>(&out_dev, &out_cfg, state, failed.clone()),
            SampleFormat::F64 => build_output::<f64>(&out_dev, &out_cfg, state, failed.clone()),
            f => Err(format!("unsupported playback sample format {f:?}")),
        }?;
        input.play().map_err(|e| e.to_string())?;
        output.play().map_err(|e| e.to_string())?;

        let description = format!(
            "{in_name} ({} Hz, {in_ch} ch) -> {out_name} ({} Hz, {out_ch} ch)",
            in_rate as u32, out_rate as u32
        );
        Ok(Engine {
            _input: input,
            _output: output,
            design,
            out_rate,
            failed,
            in_name: in_name.clone(),
            out_name,
            description,
        })
    }
}

fn error_handler(failed: Arc<AtomicBool>) -> impl FnMut(cpal::StreamError) + Send + 'static {
    move |e| {
        log_line(&format!("stream error: {e}"));
        failed.store(true, Ordering::Relaxed);
    }
}

fn build_input<T>(
    dev: &cpal::Device,
    cfg: &cpal::StreamConfig,
    mut prod: HeapProd<f32>,
    failed: Arc<AtomicBool>,
) -> Result<cpal::Stream, String>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let ch = cfg.channels as usize;
    let mut scratch: Vec<f32> = Vec::with_capacity(32768);
    dev.build_input_stream(
        cfg,
        move |data: &[T], _: &cpal::InputCallbackInfo| {
            // Push whole frames only; drop on overflow (the output side
            // also trims excess so this practically never happens).
            let room = prod.vacant_len() / ch * ch;
            let n = data.len().min(room);
            scratch.clear();
            scratch.extend(data[..n].iter().map(|s| s.to_sample::<f32>()));
            prod.push_slice(&scratch);
        },
        error_handler(failed),
        None,
    )
    .map_err(|e| e.to_string())
}

fn build_output<T>(
    dev: &cpal::Device,
    cfg: &cpal::StreamConfig,
    mut st: OutState,
    failed: Arc<AtomicBool>,
) -> Result<cpal::Stream, String>
where
    T: SizedSample + FromSample<f32>,
{
    let mut buf: Vec<f32> = Vec::with_capacity(32768);
    dev.build_output_stream(
        cfg,
        move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
            buf.clear();
            buf.resize(data.len(), 0.0);
            st.render(&mut buf);
            for (o, s) in data.iter_mut().zip(&buf) {
                *o = T::from_sample(*s);
            }
        },
        error_handler(failed),
        None,
    )
    .map_err(|e| e.to_string())
}

/// Output-side state: adaptive linear resampler (handles different sample
/// rates and clock drift between the virtual and the real device), channel
/// mapping and the EQ itself.
struct OutState {
    cons: HeapCons<f32>,
    in_ch: usize,
    out_ch: usize,
    base_step: f64,
    target: usize,
    frac: f64,
    adj: f64,
    primed: bool,
    prev: Vec<f32>,
    cur: Vec<f32>,
    frame: Vec<f32>,
    trash: Vec<f32>,
    proc: Processor,
    design: Arc<ArcSwap<EqDesign>>,
}

impl OutState {
    fn render(&mut self, out: &mut [f32]) {
        let (in_ch, out_ch) = (self.in_ch, self.out_ch);
        let frames = out.len() / out_ch;
        let design = self.design.load();
        let fill = self.cons.occupied_len() / in_ch;

        if !self.primed {
            if fill < self.target {
                out.fill(0.0);
                return;
            }
            self.primed = true;
        }

        // Too much buffered (latency creep): drop the excess.
        if fill > self.target * 3 + frames {
            let mut excess = (fill - self.target) * in_ch;
            while excess > 0 {
                let n = excess.min(self.trash.len());
                let got = self.cons.pop_slice(&mut self.trash[..n]);
                if got == 0 {
                    break;
                }
                excess -= got;
            }
        }

        // Gentle (<= 0.3 %) speed correction keeps the buffer near target.
        let err = (fill as f64 - self.target as f64) / self.target as f64;
        self.adj = self.adj * 0.95 + err.clamp(-1.0, 1.0) * 0.05;
        let step = self.base_step * (1.0 + 0.003 * self.adj);

        for f in 0..frames {
            while self.frac >= 1.0 {
                if self.cons.occupied_len() < in_ch {
                    // Underrun: output silence and re-buffer.
                    self.primed = false;
                    out[f * out_ch..].fill(0.0);
                    self.proc.flush_denormals();
                    return;
                }
                std::mem::swap(&mut self.prev, &mut self.cur);
                self.cons.pop_slice(&mut self.cur);
                self.frac -= 1.0;
            }
            let t = self.frac as f32;
            for c in 0..out_ch {
                // Mono -> all channels; stereo -> front L/R; extra outputs silent.
                let src = if in_ch == 1 { 0 } else { c };
                self.frame[c] = if src < in_ch {
                    self.prev[src] + (self.cur[src] - self.prev[src]) * t
                } else {
                    0.0
                };
            }
            self.proc.process_frame(&design, &mut self.frame);
            out[f * out_ch..(f + 1) * out_ch].copy_from_slice(&self.frame);
            self.frac += step;
        }
        self.proc.flush_denormals();
    }
}
