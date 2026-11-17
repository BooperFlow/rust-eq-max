//! Rust EQ Max engine (Linux): creates the virtual output device, captures what
//! applications play into it, applies the 16-band EQ and plays the result on
//! the real output device. Runs in the background and hot-reloads
//! ~/.config/rust-eq-max/config.toml.

use arc_swap::ArcSwap;
use ringbuf::traits::{Consumer, Observer, Producer, Split};
use ringbuf::{HeapCons, HeapProd, HeapRb};
use rust_eq_max::backend::{self, Backend};
use rust_eq_max::config::{self, log_line, Config, CHANNELS, SAMPLE_RATE, STATUS_ADDR};
use rust_eq_max::dsp::{EqDesign, Processor};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

const FRAME_BYTES: usize = CHANNELS * 4;
/// Frames written to the playback process per block (5 ms).
const BLOCK_FRAMES: usize = SAMPLE_RATE as usize / 200;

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
    // Tray icon; "Quit" there also removes the virtual device so apps fall
    // back to the real output instead of going silent.
    let tray_quit = Arc::new(AtomicBool::new(false));
    let tray = rust_eq_max::tray::spawn(status.clone(), tray_quit.clone());
    {
        let (quit, tray_quit) = (quit.clone(), tray_quit.clone());
        thread::spawn(move || loop {
            if tray_quit.load(Ordering::Relaxed) {
                quit.store(true, Ordering::Relaxed);
                return;
            }
            thread::sleep(Duration::from_millis(200));
        });
    }
    let backend = loop {
        if quit.load(Ordering::Relaxed) {
            log_line("engine stopped on request");
            return;
        }
        match Backend::detect() {
            Ok(b) => break b,
            Err(e) => {
                set_status(format!("error: {e}"));
                thread::sleep(Duration::from_secs(5));
            }
        }
    };

    let path = config::config_path();
    let mut cfg = Config::load_or_default();
    let mut mtime = modified(&path);
    let mut engine: Option<Engine> = None;
    let mut last_attempt: Option<Instant> = None;
    let mut last_device_check = Instant::now();
    let mut last_error = String::new();

    loop {
        // 0. Stop on request (updater / settings window).
        if quit.load(Ordering::Relaxed) {
            drop(engine.take()); // stops the capture/playback helpers
            if tray_quit.load(Ordering::Relaxed) {
                if let Err(e) = backend.remove_virtual_sink(&cfg.virtual_sink) {
                    log_line(&format!("could not remove the virtual device: {e}"));
                }
            }
            drop(tray);
            log_line("engine stopped on request");
            return;
        }

        // 1. Hot-reload config.
        let m = modified(&path);
        if m != mtime {
            mtime = m;
            match Config::load(&path) {
                Ok(new) => {
                    let restart = new.virtual_sink != cfg.virtual_sink
                        || new.output_device != cfg.output_device
                        || new.latency_ms != cfg.latency_ms;
                    tray.set_enabled(new.enabled);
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

        // 2. Capture/playback process died -> restart.
        if engine.as_ref().is_some_and(|e| e.failed.load(Ordering::Relaxed)) {
            engine = None;
            set_status("audio stream stopped, reconnecting".into());
        }

        // 3. Follow device changes: default device switched, chosen device
        //    unplugged/plugged back in, virtual device removed.
        if last_device_check.elapsed() > Duration::from_secs(1) {
            last_device_check = Instant::now();
            let stale = engine.as_ref().is_some_and(|e| match backend.sinks() {
                Ok((sinks, default)) => {
                    !sinks.iter().any(|s| s.name == cfg.virtual_sink)
                        || backend::pick_output(&cfg, &sinks, default.as_deref())
                            .map_or(true, |s| s.name != e.out_name)
                }
                Err(_) => false,
            });
            if stale {
                engine = None;
                last_attempt = None;
            }
        }

        // 4. (Re)start.
        if engine.is_none() && last_attempt.is_none_or(|t| t.elapsed() > Duration::from_secs(2)) {
            last_attempt = Some(Instant::now());
            match Engine::start(backend, &cfg) {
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
    capture: Child,
    playback: Child,
    design: Arc<ArcSwap<EqDesign>>,
    failed: Arc<AtomicBool>,
    out_name: String,
    description: String,
}

impl Drop for Engine {
    fn drop(&mut self) {
        // Killing the helpers ends the reader/writer threads (EOF / EPIPE).
        for c in [&mut self.capture, &mut self.playback] {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

impl Engine {
    fn update(&self, cfg: &Config) {
        self.design
            .store(Arc::new(EqDesign::new(cfg, SAMPLE_RATE as f64)));
    }

    fn start(backend: Backend, cfg: &Config) -> Result<Engine, String> {
        backend.ensure_virtual_sink(cfg)?;
        let (sinks, default) = backend.sinks()?;
        let out = backend::pick_output(cfg, &sinks, default.as_deref())?;

        // Split the latency budget between our buffer and the server's.
        let ring_ms = (cfg.latency_ms / 2).max(10);
        let server_ms = cfg.latency_ms.saturating_sub(ring_ms).max(10);

        let mut capture = backend
            .capture_command(&cfg.virtual_sink)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("cannot start capture: {e}"))?;
        let mut playback = match backend
            .playback_command(&out.name, server_ms)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
        {
            Ok(p) => p,
            Err(e) => {
                let _ = capture.kill();
                let _ = capture.wait();
                return Err(format!("cannot start playback: {e}"));
            }
        };

        for (tag, err) in [("capture", capture.stderr.take()), ("playback", playback.stderr.take())] {
            if let Some(err) = err {
                thread::spawn(move || {
                    for line in BufReader::new(err).lines().map_while(Result::ok) {
                        log_line(&format!("{tag}: {line}"));
                    }
                });
            }
        }

        let failed = Arc::new(AtomicBool::new(false));
        let design = Arc::new(ArcSwap::from_pointee(EqDesign::new(cfg, SAMPLE_RATE as f64)));

        let target = (SAMPLE_RATE as usize * ring_ms as usize / 1000).max(64);
        let capacity = (target * 8).max(SAMPLE_RATE as usize / 2) * CHANNELS;
        let (prod, cons) = HeapRb::<f32>::new(capacity).split();

        let stdout = capture.stdout.take().ok_or("capture has no stdout")?;
        let stdin = playback.stdin.take().ok_or("playback has no stdin")?;
        shrink_pipe(&stdin);

        {
            let failed = failed.clone();
            thread::spawn(move || reader(stdout, prod, failed));
        }
        {
            let failed = failed.clone();
            let state = OutState {
                cons,
                in_ch: CHANNELS,
                out_ch: CHANNELS,
                base_step: 1.0,
                target,
                frac: 1.0,
                adj: 0.0,
                primed: false,
                prev: vec![0.0; CHANNELS],
                cur: vec![0.0; CHANNELS],
                frame: vec![0.0; CHANNELS],
                trash: vec![0.0; 4096 * CHANNELS],
                proc: Processor::new(CHANNELS),
                design: design.clone(),
            };
            thread::spawn(move || writer(stdin, state, failed));
        }

        let description = format!(
            "{}: {} ({}) -> {} ({} Hz, {} ch)",
            backend.label(),
            cfg.virtual_sink_description,
            cfg.virtual_sink,
            out.description,
            SAMPLE_RATE,
            CHANNELS
        );
        Ok(Engine {
            capture,
            playback,
            design,
            failed,
            out_name: out.name,
            description,
        })
    }
}

/// The kernel's default 64 KiB pipe would add ~170 ms of latency in front of
/// the playback process; keep it small.
fn shrink_pipe(stdin: &std::process::ChildStdin) {
    use std::os::fd::AsRawFd;
    // SAFETY: plain fcntl on a pipe fd we own; failure is harmless.
    unsafe {
        libc::fcntl(stdin.as_raw_fd(), libc::F_SETPIPE_SZ, 8192);
    }
}

/// Capture process stdout (raw f32le) -> ring buffer.
fn reader(mut src: impl Read, mut prod: HeapProd<f32>, failed: Arc<AtomicBool>) {
    let mut buf = [0u8; 8192];
    let mut pending: Vec<u8> = Vec::with_capacity(16384);
    let mut samples: Vec<f32> = Vec::with_capacity(4096);
    loop {
        let n = match src.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        pending.extend_from_slice(&buf[..n]);
        let whole = pending.len() / FRAME_BYTES * FRAME_BYTES;
        samples.clear();
        samples.extend(
            pending[..whole]
                .chunks_exact(4)
                .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])),
        );
        pending.drain(..whole);
        // Push whole frames only; drop on overflow.
        let room = prod.vacant_len() / CHANNELS * CHANNELS;
        let take = samples.len().min(room);
        prod.push_slice(&samples[..take]);
    }
    log_line("capture stream ended");
    failed.store(true, Ordering::Relaxed);
}

/// Ring buffer -> EQ -> playback process stdin. Blocking writes pace this
/// loop at the real device's clock.
fn writer(mut dst: impl Write, mut st: OutState, failed: Arc<AtomicBool>) {
    let mut block = vec![0f32; BLOCK_FRAMES * CHANNELS];
    let mut bytes: Vec<u8> = Vec::with_capacity(block.len() * 4);
    loop {
        st.render(&mut block);
        bytes.clear();
        for s in &block {
            bytes.extend_from_slice(&s.to_le_bytes());
        }
        if dst.write_all(&bytes).is_err() {
            break;
        }
    }
    log_line("playback stream ended");
    failed.store(true, Ordering::Relaxed);
}

/// Output-side state: adaptive linear resampler (absorbs clock drift between
/// the virtual and the real device), channel mapping and the EQ itself.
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
