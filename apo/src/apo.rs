//! The COM object, its class factory and the DLL exports.

use crate::config::{config_path, Config};
use crate::dsp::{EqDesign, Processor};
use crate::{CLSID_U128, FRIENDLY_NAME};
use arc_swap::ArcSwap;
use std::cell::UnsafeCell;
use std::ffi::c_void;
use std::path::Path;
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows::core::{implement, Interface, IUnknown, Result, GUID, HRESULT};
use windows::Win32::Foundation::{
    BOOL, CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_INVALIDARG, E_OUTOFMEMORY, E_POINTER,
    S_FALSE,
};
use windows::Win32::Media::Audio::Apo::*;
use windows::Win32::System::Com::{CoTaskMemAlloc, IClassFactory, IClassFactory_Impl};

pub const CLSID: GUID = GUID::from_u128(CLSID_U128);

/// KSDATAFORMAT_SUBTYPE_IEEE_FLOAT
const IEEE_FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);
const MAX_CHANNELS: u32 = 32;

/// Append a line to `%ProgramData%\rust-eq-max\apo.log` (never from the
/// real-time thread). Shows whether Windows loads the filter at all.
pub fn apo_log(msg: &str) {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let line = format!("[{secs}] pid {} {msg}", std::process::id());
    // Windows Audio runs with a restricted token; if the shared folder isn't
    // writable, fall back to the service account's own temp folder
    // (C:\Windows\ServiceProfiles\LocalService\AppData\Local\Temp).
    let shared = crate::config::app_dir().join("apo.log");
    if append(&shared, &line).is_err() {
        let _ = append(
            &std::env::temp_dir().join("rust-eq-max-apo.log"),
            &format!("{line} (shared log not writable)"),
        );
    }
}

fn append(path: &Path, line: &str) -> std::io::Result<()> {
    if std::fs::metadata(path).is_ok_and(|m| m.len() > 256 * 1024) {
        let _ = std::fs::remove_file(path);
    }
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(f, "{line}")
}

/// State shared with the config watcher thread.
struct Shared {
    design: ArcSwap<EqDesign>,
    config: Mutex<Config>,
    rate: AtomicU32,
    channels: AtomicU32,
    stop: AtomicBool,
    /// Statistics from the real-time thread (relaxed atomics only).
    blocks: AtomicU64,
    peak_in: AtomicU32,
    peak_out: AtomicU32,
}

impl Shared {
    fn redesign(&self) {
        let rate = self.rate.load(Ordering::Relaxed).max(8000) as f64;
        let cfg = self.config.lock().unwrap_or_else(|e| e.into_inner());
        self.design.store(Arc::new(EqDesign::new(&cfg, rate)));
    }
}

fn load_config() -> Config {
    match Config::load(&config_path()) {
        Ok(c) => c,
        Err(e) => {
            apo_log(&format!("config not readable, EQ is flat: {e}"));
            Config::default()
        }
    }
}

fn modified(p: &Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

/// Poll the config file and swap in a new EQ design when it changes.
fn watch(shared: Arc<Shared>) {
    let path = config_path();
    let mut mtime = modified(&path);
    let mut last_report = Instant::now();
    let mut reported_blocks = 0u64;
    while !shared.stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(250));
        let m = modified(&path);
        if m != mtime {
            mtime = m;
            match Config::load(&path) {
                Ok(cfg) => {
                    *shared.config.lock().unwrap_or_else(|e| e.into_inner()) = cfg;
                    shared.redesign();
                }
                Err(e) => apo_log(&format!("config reload failed: {e}")),
            }
        }
        // Every 30 s while audio flows: proof that sound passes through.
        let blocks = shared.blocks.load(Ordering::Relaxed);
        if last_report.elapsed() > Duration::from_secs(30) && blocks != reported_blocks {
            last_report = Instant::now();
            reported_blocks = blocks;
            let d = shared.design.load();
            let pin = f32::from_bits(shared.peak_in.swap(0, Ordering::Relaxed));
            let pout = f32::from_bits(shared.peak_out.swap(0, Ordering::Relaxed));
            apo_log(&format!(
                "processing: {blocks} blocks, {} ch @ {} Hz, peak in {pin:.3} out {pout:.3}, EQ {} with {} active bands",
                shared.channels.load(Ordering::Relaxed),
                shared.rate.load(Ordering::Relaxed),
                if d.enabled { "on" } else { "off" },
                d.filters.len()
            ));
        }
    }
}

/// Real-time state: only touched by the audio engine thread that calls
/// LockForProcess / APOProcess / Reset (the engine never calls them concurrently).
struct Rt {
    proc: Processor,
    channels: u32,
    locked: bool,
    initialized: bool,
}

struct RtCell(UnsafeCell<Rt>);
// SAFETY: see `Rt` – the audio engine serializes these calls.
unsafe impl Sync for RtCell {}
unsafe impl Send for RtCell {}

#[implement(
    IAudioProcessingObject,
    IAudioProcessingObjectRT,
    IAudioProcessingObjectConfiguration,
    IAudioSystemEffects
)]
pub struct EqApo {
    shared: Arc<Shared>,
    rt: RtCell,
}

impl EqApo {
    pub fn new() -> EqApo {
        let cfg = load_config();
        let shared = Arc::new(Shared {
            design: ArcSwap::from_pointee(EqDesign::new(&cfg, 48000.0)),
            config: Mutex::new(cfg),
            rate: AtomicU32::new(48000),
            channels: AtomicU32::new(2),
            stop: AtomicBool::new(false),
            blocks: AtomicU64::new(0),
            peak_in: AtomicU32::new(0),
            peak_out: AtomicU32::new(0),
        });
        apo_log(&format!("created by {}", exe_name()));
        let s = shared.clone();
        let _ = std::thread::Builder::new()
            .name("rust-eq-max-apo-config".into())
            .spawn(move || watch(s));
        EqApo {
            shared,
            rt: RtCell(UnsafeCell::new(Rt {
                proc: Processor::new(2),
                channels: 2,
                locked: false,
                initialized: false,
            })),
        }
    }

    #[allow(clippy::mut_from_ref)]
    fn rt(&self) -> &mut Rt {
        unsafe { &mut *self.rt.0.get() }
    }
}

fn exe_name() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_default()
}

impl Default for EqApo {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for EqApo {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
    }
}

/// (channels, sample rate) of a float32 format, or an error for anything else.
fn float_format(t: Option<&IAudioMediaType>) -> Result<(u32, f32)> {
    let t = t.ok_or_else(|| windows::core::Error::from(E_POINTER))?;
    let mut f = UNCOMPRESSEDAUDIOFORMAT::default();
    unsafe { t.GetUncompressedAudioFormat(&mut f)? };
    if f.guidFormatType != IEEE_FLOAT
        || f.dwBytesPerSampleContainer != 4
        || f.dwSamplesPerFrame == 0
        || f.dwSamplesPerFrame > MAX_CHANNELS
        || !(f.fFramesPerSecond > 0.0)
    {
        return Err(APOERR_FORMAT_NOT_SUPPORTED.into());
    }
    Ok((f.dwSamplesPerFrame, f.fFramesPerSecond))
}

fn wide<const N: usize>(s: &str) -> [u16; N] {
    let mut out = [0u16; N];
    for (o, c) in out.iter_mut().zip(s.encode_utf16().take(N - 1)) {
        *o = c;
    }
    out
}

pub fn registration_properties() -> APO_REG_PROPERTIES {
    APO_REG_PROPERTIES {
        clsid: CLSID,
        Flags: APO_FLAG(APO_FLAG_DEFAULT.0 | APO_FLAG_INPLACE.0),
        szFriendlyName: wide(FRIENDLY_NAME),
        szCopyrightInfo: wide("MIT License"),
        u32MajorVersion: 1,
        u32MinorVersion: 0,
        u32MinInputConnections: 1,
        u32MaxInputConnections: 1,
        u32MinOutputConnections: 1,
        u32MaxOutputConnections: 1,
        u32MaxInstances: u32::MAX,
        u32NumAPOInterfaces: 1,
        iidAPOInterfaceList: [IAudioProcessingObject::IID],
    }
}

impl IAudioProcessingObject_Impl for EqApo_Impl {
    fn Reset(&self) -> Result<()> {
        let rt = self.rt();
        rt.proc = Processor::new(rt.channels as usize);
        Ok(())
    }

    fn GetLatency(&self) -> Result<i64> {
        Ok(0)
    }

    fn GetRegistrationProperties(&self) -> Result<*mut APO_REG_PROPERTIES> {
        unsafe {
            let p = CoTaskMemAlloc(std::mem::size_of::<APO_REG_PROPERTIES>()) as *mut APO_REG_PROPERTIES;
            if p.is_null() {
                return Err(E_OUTOFMEMORY.into());
            }
            p.write(registration_properties());
            Ok(p)
        }
    }

    fn Initialize(&self, cbdatasize: u32, _pbydata: *const u8) -> Result<()> {
        // 32/48/56.. bytes = APOInitSystemEffects / 2 / 3 (tells which slot type loaded us).
        apo_log(&format!("Initialize ({cbdatasize} bytes of init data)"));
        // The init data (APOInitSystemEffects*) describes the endpoint; the EQ
        // is the same on every device, so nothing in it is needed.
        let rt = self.rt();
        if rt.initialized {
            return Err(APOERR_ALREADY_INITIALIZED.into());
        }
        rt.initialized = true;
        Ok(())
    }

    fn IsInputFormatSupported(
        &self,
        _poppositeformat: Option<&IAudioMediaType>,
        prequestedinputformat: Option<&IAudioMediaType>,
    ) -> Result<IAudioMediaType> {
        float_format(prequestedinputformat)?;
        Ok(prequestedinputformat.unwrap().clone())
    }

    fn IsOutputFormatSupported(
        &self,
        _poppositeformat: Option<&IAudioMediaType>,
        prequestedoutputformat: Option<&IAudioMediaType>,
    ) -> Result<IAudioMediaType> {
        float_format(prequestedoutputformat)?;
        Ok(prequestedoutputformat.unwrap().clone())
    }

    fn GetInputChannelCount(&self) -> Result<u32> {
        Ok(self.rt().channels)
    }
}

impl IAudioProcessingObjectConfiguration_Impl for EqApo_Impl {
    fn LockForProcess(
        &self,
        u32numinputconnections: u32,
        ppinputconnections: *const *const APO_CONNECTION_DESCRIPTOR,
        u32numoutputconnections: u32,
        ppoutputconnections: *const *const APO_CONNECTION_DESCRIPTOR,
    ) -> Result<()> {
        let rt = self.rt();
        if !rt.initialized {
            return Err(APOERR_NOT_INITIALIZED.into());
        }
        if rt.locked {
            return Err(APOERR_APO_LOCKED.into());
        }
        if u32numinputconnections != 1
            || u32numoutputconnections != 1
            || ppinputconnections.is_null()
            || ppoutputconnections.is_null()
        {
            return Err(E_INVALIDARG.into());
        }
        let (inp, out) = unsafe { (*ppinputconnections, *ppoutputconnections) };
        if inp.is_null() || out.is_null() {
            return Err(E_POINTER.into());
        }
        let (ch_in, rate_in) = float_format(unsafe { (*inp).pFormat.as_ref() })?;
        let (ch_out, rate_out) = float_format(unsafe { (*out).pFormat.as_ref() })?;
        if ch_in != ch_out || rate_in != rate_out {
            return Err(APOERR_INVALID_CONNECTION_FORMAT.into());
        }
        rt.channels = ch_in;
        rt.proc = Processor::new(ch_in as usize);
        self.shared.channels.store(ch_in, Ordering::Relaxed);
        self.shared.rate.store(rate_in.round() as u32, Ordering::Relaxed);
        apo_log(&format!("LockForProcess: float32, {ch_in} ch @ {rate_in} Hz"));
        self.shared.redesign();
        rt.locked = true;
        Ok(())
    }

    fn UnlockForProcess(&self) -> Result<()> {
        let rt = self.rt();
        if !rt.locked {
            return Err(APOERR_ALREADY_UNLOCKED.into());
        }
        rt.locked = false;
        Ok(())
    }
}

impl IAudioProcessingObjectRT_Impl for EqApo_Impl {
    fn APOProcess(
        &self,
        u32numinputconnections: u32,
        ppinputconnections: *const *const APO_CONNECTION_PROPERTY,
        u32numoutputconnections: u32,
        ppoutputconnections: *mut *mut APO_CONNECTION_PROPERTY,
    ) {
        let rt = self.rt();
        if !rt.locked
            || u32numinputconnections < 1
            || u32numoutputconnections < 1
            || ppinputconnections.is_null()
            || ppoutputconnections.is_null()
        {
            return;
        }
        unsafe {
            let (ip, op) = (*ppinputconnections, *ppoutputconnections);
            if ip.is_null() || op.is_null() {
                return;
            }
            let (i, o) = (&*ip, &mut *op);
            let frames = i.u32ValidFrameCount;
            o.u32ValidFrameCount = frames;
            if i.u32BufferFlags == BUFFER_SILENT || i.pBuffer == 0 || o.pBuffer == 0 {
                o.u32BufferFlags = i.u32BufferFlags;
                return;
            }
            let ch = rt.channels as usize;
            let n = frames as usize * ch;
            let src = i.pBuffer as *const f32;
            let dst = o.pBuffer as *mut f32;
            if src != dst as *const f32 {
                std::ptr::copy_nonoverlapping(src, dst, n);
            }
            let buf = std::slice::from_raw_parts_mut(dst, n);
            let design = self.shared.design.load();
            let (mut pin, mut pout) = (0f32, 0f32);
            for frame in buf.chunks_exact_mut(ch) {
                for x in frame.iter() {
                    pin = pin.max(x.abs());
                }
                rt.proc.process_frame(&design, frame);
                for x in frame.iter() {
                    pout = pout.max(x.abs());
                }
            }
            let sh = &self.shared;
            sh.blocks.fetch_add(1, Ordering::Relaxed);
            if pin > f32::from_bits(sh.peak_in.load(Ordering::Relaxed)) {
                sh.peak_in.store(pin.to_bits(), Ordering::Relaxed);
            }
            if pout > f32::from_bits(sh.peak_out.load(Ordering::Relaxed)) {
                sh.peak_out.store(pout.to_bits(), Ordering::Relaxed);
            }
            rt.proc.flush_denormals();
            o.u32BufferFlags = BUFFER_VALID;
        }
    }

    fn CalcInputFrames(&self, u32outputframecount: u32) -> u32 {
        u32outputframecount
    }

    fn CalcOutputFrames(&self, u32inputframecount: u32) -> u32 {
        u32inputframecount
    }
}

impl IAudioSystemEffects_Impl for EqApo_Impl {}

#[implement(IClassFactory)]
struct Factory;

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(
        &self,
        punkouter: Option<&IUnknown>,
        riid: *const GUID,
        ppvobject: *mut *mut c_void,
    ) -> Result<()> {
        if ppvobject.is_null() || riid.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe { *ppvobject = std::ptr::null_mut() };
        if punkouter.is_some() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        let unk: IUnknown = EqApo::new().into();
        unsafe { unk.query(riid, ppvobject).ok() }
    }

    fn LockServer(&self, _flock: BOOL) -> Result<()> {
        Ok(())
    }
}

/// COM entry point used by audiodg.exe.
#[no_mangle]
pub unsafe extern "system" fn DllGetClassObject(
    rclsid: *const GUID,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    if rclsid.is_null() || riid.is_null() || ppv.is_null() {
        return E_POINTER;
    }
    *ppv = std::ptr::null_mut();
    if *rclsid != CLSID {
        return CLASS_E_CLASSNOTAVAILABLE;
    }
    let factory: IClassFactory = Factory.into();
    factory.query(riid, ppv)
}

/// Never unload: the config watcher threads live as long as the process.
#[no_mangle]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    S_FALSE
}

#[cfg(test)]
mod tests;
