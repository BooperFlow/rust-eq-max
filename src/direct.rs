//! Direct mode (no VB-Cable, no extra software): the EQ runs as an audio
//! processing object (APO) inside the Windows audio engine, on the playback
//! devices the user picks. The APO DLL (`apo/` crate) is embedded in this exe.
//!
//! What `apply` does (elevated, `rust-eq-max.exe --direct-apply {guid},...`):
//! 1. writes the DLL to `%ProgramFiles%\rust-eq-max\rust_eq_max_apo-<ver>.dll`
//!    and registers it (COM class + audio engine APO registration);
//! 2. makes `%ProgramData%\rust-eq-max` (the config) writable for users and
//!    readable for LOCAL SERVICE (audiodg.exe runs as that account);
//! 3. for each chosen device, puts the APO into one effect slot of the device's
//!    `FxProperties` (the original value is backed up under
//!    `HKLM\SOFTWARE\rust-eq-max\Backup` and restored when turned off), and
//!    makes sure "audio enhancements" are on for it;
//! 4. restarts the Windows Audio service so the change takes effect.
//!
//! The endpoint keys are protected (owned by the system), so they are opened
//! with `REG_OPTION_BACKUP_RESTORE` and the backup/restore privileges that
//! every elevated administrator has, instead of changing their permissions.

use crate::config::{self, log_line};
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use windows::core::{HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, HANDLE, LUID, WIN32_ERROR};
use windows::Win32::Security::{
    AdjustTokenPrivileges, LookupPrivilegeValueW, LUID_AND_ATTRIBUTES, SE_PRIVILEGE_ENABLED,
    TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, OpenProcessToken, WaitForSingleObject, INFINITE,
};
use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

/// The APO DLL, built from the `apo/` crate before this exe.
static APO_DLL: &[u8] = include_bytes!(env!("RUST_EQ_MAX_APO_DLL"));

/// Must match `apo/src/lib.rs`.
pub const APO_CLSID: &str = "{447DE349-4AFF-41B2-97AC-D78947894AAB}";
const IID_IAUDIOPROCESSINGOBJECT: &str = "{FD7F2B29-24D0-4B5C-B177-592C39F9CA10}";

pub const APPLY_FLAG: &str = "--direct-apply";
pub const UNINSTALL_FLAG: &str = "--direct-uninstall";
pub const DIAGNOSE_FLAG: &str = "--direct-diagnose";

/// `DisableProtectedAudioDG = 1` lets audiodg.exe load filters that aren't
/// signed by Microsoft (the same setting Equalizer APO uses).
const AUDIO_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Audio";
const PROTECTED_DG: &str = "DisableProtectedAudioDG";
const GLOBAL_BACKUP: &str = "_global";

const RENDER: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Render";
const OUR_KEY: &str = r"SOFTWARE\rust-eq-max";
const BACKUP_KEY: &str = r"SOFTWARE\rust-eq-max\Backup";
/// PKEY_FX_* property set (FxProperties value names are "<set>,<id>").
const FX_SET: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d}";
/// PKEY_AudioEndpoint_Disable_SysFx ("Disable all enhancements").
const DISABLE_SYSFX: &str = "{1da5d803-d492-4edd-8c23-e0c0ffee7f0e},5";
/// PKEY_Device_DeviceDesc ("Speakers") / PKEY_DeviceInterface_FriendlyName ("Realtek Audio").
const NAME_DESC: &str = "{a45c254e-df1c-4efd-8020-67d146a850e0},2";
const NAME_IFACE: &str = "{b3f8fa53-0004-438e-9003-51a46e139bfc},6";
const DEVICE_STATE_ACTIVE: u32 = 1;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Effect slots, most preferred first: (property id, REG_MULTI_SZ?).
/// New-style drivers (SFX/MFX/EFX, or Windows 11 composite lists) ignore the
/// legacy pre/post-mix slots, so an existing new-style slot is taken over;
/// otherwise the legacy post-mix (GFX) slot is used.
const NEW_STYLE_SLOTS: [(u32, bool); 6] = [(15, true), (7, false), (13, true), (5, false), (14, true), (6, false)];
const LEGACY_SLOT: (u32, bool) = (2, false);

fn fx_name(id: u32) -> String {
    format!("{FX_SET},{id}")
}

// ------------------------------------------------------------- registry --

fn wide(s: &str) -> HSTRING {
    HSTRING::from(s)
}

fn sz_bytes(s: &str) -> Vec<u8> {
    s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

fn multi_sz_bytes(items: &[&str]) -> Vec<u8> {
    let mut v: Vec<u16> = Vec::new();
    for s in items {
        v.extend(s.encode_utf16());
        v.push(0);
    }
    v.push(0);
    v.into_iter().flat_map(u16::to_le_bytes).collect()
}

fn utf16_text(data: &[u8]) -> String {
    let u: Vec<u16> = data.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    String::from_utf16_lossy(&u)
        .split('\0')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn check(e: WIN32_ERROR, what: &str) -> Result<(), String> {
    if e == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(format!("{what}: {}", windows::core::Error::from(e.to_hresult()).message()))
    }
}

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

impl Key {
    fn open(path: &str) -> Option<Key> {
        let mut h = HKEY::default();
        let r = unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, &wide(path), 0, KEY_READ, &mut h) };
        (r == ERROR_SUCCESS).then_some(Key(h))
    }

    /// Open or create for writing. `privileged` bypasses the key's permissions
    /// (needs the backup and restore privileges, see `enable_privileges`).
    fn create(path: &str, privileged: bool) -> Result<Key, String> {
        let mut h = HKEY::default();
        let opts = if privileged { REG_OPTION_BACKUP_RESTORE } else { REG_OPTION_NON_VOLATILE };
        let r = unsafe {
            RegCreateKeyExW(
                HKEY_LOCAL_MACHINE,
                &wide(path),
                0,
                PCWSTR::null(),
                opts,
                KEY_READ | KEY_WRITE,
                None,
                &mut h,
                None,
            )
        };
        check(r, &format!(r"HKLM\{path}"))?;
        Ok(Key(h))
    }

    fn subkeys(&self) -> Vec<String> {
        let mut out = Vec::new();
        for i in 0.. {
            let mut buf = [0u16; 256];
            let mut len = buf.len() as u32;
            let r = unsafe {
                RegEnumKeyExW(self.0, i, PWSTR(buf.as_mut_ptr()), &mut len, None, PWSTR::null(), None, None)
            };
            if r != ERROR_SUCCESS {
                break;
            }
            out.push(String::from_utf16_lossy(&buf[..len as usize]));
        }
        out
    }

    fn value_names(&self) -> Vec<String> {
        let mut out = Vec::new();
        for i in 0.. {
            let mut buf = [0u16; 512];
            let mut len = buf.len() as u32;
            let r = unsafe {
                RegEnumValueW(self.0, i, PWSTR(buf.as_mut_ptr()), &mut len, None, None, None, None)
            };
            if r != ERROR_SUCCESS {
                break;
            }
            out.push(String::from_utf16_lossy(&buf[..len as usize]));
        }
        out
    }

    /// (type, raw data)
    fn get(&self, name: &str) -> Option<(REG_VALUE_TYPE, Vec<u8>)> {
        let name = wide(name);
        let mut ty = REG_VALUE_TYPE::default();
        let mut len = 0u32;
        let r = unsafe { RegQueryValueExW(self.0, &name, None, Some(&mut ty), None, Some(&mut len)) };
        if r != ERROR_SUCCESS {
            return None;
        }
        let mut data = vec![0u8; len as usize];
        let r = unsafe {
            RegQueryValueExW(self.0, &name, None, Some(&mut ty), Some(data.as_mut_ptr()), Some(&mut len))
        };
        if r != ERROR_SUCCESS {
            return None;
        }
        data.truncate(len as usize);
        Some((ty, data))
    }

    fn get_text(&self, name: &str) -> Option<String> {
        match self.get(name)? {
            (t, d) if t == REG_SZ || t == REG_EXPAND_SZ || t == REG_MULTI_SZ => Some(utf16_text(&d)),
            _ => None,
        }
    }

    fn get_dword(&self, name: &str) -> Option<u32> {
        match self.get(name)? {
            (t, d) if t == REG_DWORD && d.len() >= 4 => Some(u32::from_le_bytes([d[0], d[1], d[2], d[3]])),
            _ => None,
        }
    }

    fn set(&self, name: &str, ty: REG_VALUE_TYPE, data: &[u8]) -> Result<(), String> {
        let r = unsafe { RegSetValueExW(self.0, &wide(name), 0, ty, Some(data)) };
        check(r, &format!("set value {name}"))
    }

    fn set_sz(&self, name: &str, v: &str) -> Result<(), String> {
        self.set(name, REG_SZ, &sz_bytes(v))
    }

    fn set_dword(&self, name: &str, v: u32) -> Result<(), String> {
        self.set(name, REG_DWORD, &v.to_le_bytes())
    }

    fn delete_value(&self, name: &str) {
        unsafe {
            let _ = RegDeleteValueW(self.0, &wide(name));
        }
    }
}

fn delete_tree(path: &str) {
    unsafe {
        let _ = RegDeleteTreeW(HKEY_LOCAL_MACHINE, &wide(path));
        let _ = RegDeleteKeyW(HKEY_LOCAL_MACHINE, &wide(path));
    }
}

fn enable_privileges() -> Result<(), String> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token)
            .map_err(|e| format!("OpenProcessToken: {}", e.message()))?;
        for name in ["SeBackupPrivilege", "SeRestorePrivilege"] {
            let mut luid = LUID::default();
            LookupPrivilegeValueW(PCWSTR::null(), &wide(name), &mut luid)
                .map_err(|e| format!("{name}: {}", e.message()))?;
            let tp = TOKEN_PRIVILEGES {
                PrivilegeCount: 1,
                Privileges: [LUID_AND_ATTRIBUTES { Luid: luid, Attributes: SE_PRIVILEGE_ENABLED }],
            };
            AdjustTokenPrivileges(token, false, Some(&tp), 0, None, None)
                .map_err(|e| format!("{name}: {}", e.message()))?;
            // Succeeds even when the privilege is missing; that sets this error.
            if windows::Win32::Foundation::GetLastError()
                == windows::Win32::Foundation::ERROR_NOT_ALL_ASSIGNED
            {
                let _ = CloseHandle(token);
                return Err(format!("{name} is not available: run as administrator"));
            }
        }
        let _ = CloseHandle(token);
    }
    Ok(())
}

/// Start the tray icon (`--tray`) at sign-in, for the current user only.
pub fn set_tray_autostart(on: bool) {
    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const NAME: &str = "Rust EQ Max (tray)";
    let mut h = HKEY::default();
    let r = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            &wide(RUN),
            0,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_READ | KEY_WRITE,
            None,
            &mut h,
            None,
        )
    };
    if r != ERROR_SUCCESS {
        return;
    }
    let key = Key(h);
    if on {
        if let Ok(exe) = std::env::current_exe() {
            let _ = key.set_sz(NAME, &format!("\"{}\" {}", exe.display(), crate::tray::TRAY_FLAG));
        }
    } else {
        key.delete_value(NAME);
    }
}

// -------------------------------------------------------------- status --

#[derive(Clone, Debug, PartialEq)]
pub struct Endpoint {
    /// Registry key name, `{guid}`.
    pub id: String,
    pub name: String,
    /// The EQ is attached to this device.
    pub eq_on: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub endpoints: Vec<Endpoint>,
    /// Version of the installed audio filter, if any.
    pub installed_version: Option<String>,
}

impl Status {
    /// The audio filter is installed but from another version of this app.
    pub fn needs_reinstall(&self) -> bool {
        self.installed_version
            .as_deref()
            .is_some_and(|v| v != crate::update::CURRENT_VERSION)
            && self.endpoints.iter().any(|e| e.eq_on)
    }
}

fn endpoint_has_apo(id: &str) -> bool {
    let Some(fx) = Key::open(&format!(r"{RENDER}\{id}\FxProperties")) else {
        return false;
    };
    let clsid = APO_CLSID.to_lowercase();
    fx.value_names()
        .iter()
        .filter_map(|n| fx.get_text(n))
        .any(|t| t.to_lowercase().contains(&clsid))
}

/// Active playback devices and whether the EQ is on for each (no admin needed).
pub fn status() -> Status {
    let mut endpoints = Vec::new();
    if let Some(render) = Key::open(RENDER) {
        for id in render.subkeys() {
            let Some(dev) = Key::open(&format!(r"{RENDER}\{id}")) else { continue };
            if dev.get_dword("DeviceState") != Some(DEVICE_STATE_ACTIVE) {
                continue;
            }
            let props = Key::open(&format!(r"{RENDER}\{id}\Properties"));
            let desc = props.as_ref().and_then(|p| p.get_text(NAME_DESC)).unwrap_or_default();
            let iface = props.as_ref().and_then(|p| p.get_text(NAME_IFACE)).unwrap_or_default();
            let name = match (desc.is_empty(), iface.is_empty()) {
                (false, false) => format!("{desc} ({iface})"),
                (false, true) => desc,
                (true, false) => iface,
                (true, true) => id.clone(),
            };
            endpoints.push(Endpoint { eq_on: endpoint_has_apo(&id), id, name });
        }
    }
    endpoints.sort_by_key(|e| e.name.to_lowercase());
    let installed_version = Key::open(OUR_KEY).and_then(|k| k.get_text("ApoVersion"));
    Status { endpoints, installed_version }
}

// ------------------------------------------------------- elevated helper --

/// Run this exe elevated (UAC prompt) with `args` and wait for it.
pub fn run_elevated(args: &str) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let (verb, file, params) = (wide("runas"), wide(&exe.to_string_lossy()), wide(args));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    unsafe {
        ShellExecuteExW(&mut info).map_err(|e| {
            if e.code() == windows::Win32::Foundation::ERROR_CANCELLED.to_hresult() {
                "Cancelled: administrator permission is needed to change Windows audio settings."
                    .to_string()
            } else {
                format!("Could not start the elevated helper: {}", e.message())
            }
        })?;
        if info.hProcess.is_invalid() {
            return Err("The elevated helper did not start.".into());
        }
        WaitForSingleObject(info.hProcess, INFINITE);
        let mut code = 1u32;
        let _ = GetExitCodeProcess(info.hProcess, &mut code);
        let _ = CloseHandle(info.hProcess);
        if code != 0 {
            return Err(last_log_line().unwrap_or_else(|| format!("failed (exit code {code})")));
        }
    }
    Ok(())
}

fn last_log_line() -> Option<String> {
    let text = fs::read_to_string(config::log_path()).ok()?;
    let line = text.lines().rev().find(|l| !l.trim().is_empty())?;
    Some(match line.split_once("] ") {
        Some((_, msg)) => msg.to_string(),
        None => line.to_string(),
    })
}

/// Turn the EQ on for exactly the devices in `ids` (and off for the others).
/// Runs elevated.
pub fn apply(ids: &[String]) -> Result<(), String> {
    enable_privileges()?;
    let dll = install_dll()?;
    register(&dll)?;
    prepare_data_dir();

    let render = Key::open(RENDER).ok_or("no audio devices found in the registry")?;
    for id in render.subkeys() {
        let want = ids.iter().any(|w| w.eq_ignore_ascii_case(&id));
        let on = endpoint_has_apo(&id);
        if want && !on {
            attach(&id)?;
            log_line(&format!("EQ attached to {id}"));
        } else if !want && on {
            detach(&id)?;
            log_line(&format!("EQ removed from {id}"));
        }
    }
    if ids.is_empty() {
        restore_global();
    } else {
        let audio = Key::create(AUDIO_KEY, true)?;
        backup(GLOBAL_BACKUP, "Audio", &audio, PROTECTED_DG)?;
        audio.set_dword(PROTECTED_DG, 1)?;
    }
    let ours = Key::create(OUR_KEY, false)?;
    ours.set_sz("ApoVersion", crate::update::CURRENT_VERSION)?;
    ours.set_sz("ApoDll", &dll.to_string_lossy())?;

    restart_audio_service()?;
    remove_old_dlls(&dll);
    Ok(())
}

/// Remove everything from Windows (settings and presets are kept).
pub fn uninstall() -> Result<(), String> {
    enable_privileges()?;
    if let Some(render) = Key::open(RENDER) {
        for id in render.subkeys() {
            if endpoint_has_apo(&id) || Key::open(&format!(r"{BACKUP_KEY}\{id}")).is_some() {
                detach(&id)?;
            }
        }
    }
    restore_global();
    delete_tree(&format!(r"SOFTWARE\Classes\AudioEngine\AudioProcessingObjects\{APO_CLSID}"));
    delete_tree(&format!(r"SOFTWARE\Classes\CLSID\{APO_CLSID}"));
    delete_tree(OUR_KEY);
    restart_audio_service()?;
    let _ = fs::remove_dir_all(program_dir());
    log_line("audio filter removed from Windows");
    Ok(())
}

fn program_dir() -> PathBuf {
    std::env::var_os("ProgramFiles")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files"))
        .join("rust-eq-max")
}

fn dll_name() -> String {
    format!("rust_eq_max_apo-{}.dll", crate::update::CURRENT_VERSION)
}

/// Versioned file name: a loaded DLL can't be overwritten, a new name can be
/// written any time and is picked up by the audio service restart.
fn install_dll() -> Result<PathBuf, String> {
    let dir = program_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let path = dir.join(dll_name());
    if fs::read(&path).is_ok_and(|b| b == APO_DLL) {
        return Ok(path);
    }
    let tmp = dir.join("rust_eq_max_apo.tmp");
    fs::write(&tmp, APO_DLL).map_err(|e| format!("{}: {e}", tmp.display()))?;
    fs::rename(&tmp, &path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path)
}

fn remove_old_dlls(keep: &std::path::Path) {
    if let Ok(rd) = fs::read_dir(program_dir()) {
        for e in rd.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            if p != keep && name.starts_with("rust_eq_max_apo") {
                let _ = fs::remove_file(p);
            }
        }
    }
}

fn register(dll: &std::path::Path) -> Result<(), String> {
    let clsid = Key::create(&format!(r"SOFTWARE\Classes\CLSID\{APO_CLSID}"), false)?;
    clsid.set_sz("", "Rust EQ Max APO")?;
    let server = Key::create(&format!(r"SOFTWARE\Classes\CLSID\{APO_CLSID}\InprocServer32"), false)?;
    server.set_sz("", &dll.to_string_lossy())?;
    server.set_sz("ThreadingModel", "Both")?;

    let apo = Key::create(
        &format!(r"SOFTWARE\Classes\AudioEngine\AudioProcessingObjects\{APO_CLSID}"),
        false,
    )?;
    apo.set_sz("FriendlyName", "Rust EQ Max")?;
    apo.set_sz("Copyright", "MIT License")?;
    apo.set_dword("MajorVersion", 1)?;
    apo.set_dword("MinorVersion", 0)?;
    apo.set_dword("Flags", 0x0f)?; // APO_FLAG_DEFAULT | APO_FLAG_INPLACE
    apo.set_dword("MinInputConnections", 1)?;
    apo.set_dword("MaxInputConnections", 1)?;
    apo.set_dword("MinOutputConnections", 1)?;
    apo.set_dword("MaxOutputConnections", 1)?;
    apo.set_dword("MaxInstances", u32::MAX)?;
    apo.set_dword("NumAPOInterfaces", 1)?;
    apo.set_sz("APOInterface0", IID_IAUDIOPROCESSINGOBJECT)?;
    Ok(())
}

/// Config folder: users may edit, audiodg.exe (LOCAL SERVICE) may read.
fn prepare_data_dir() {
    let dir = config::app_dir();
    let _ = fs::create_dir_all(&dir);
    let ok = Command::new("icacls")
        .arg(&dir)
        .args([
            "/grant",
            "*S-1-5-32-545:(OI)(CI)M", // Users: the settings window saves here
            "*S-1-5-19:(OI)(CI)M",     // LOCAL SERVICE: audiodg.exe's account
            "*S-1-5-33:(OI)(CI)M",     // WRITE RESTRICTED: audiodg's restricted token
            "*S-1-15-2-1:(OI)(CI)M",   // ALL APPLICATION PACKAGES (isolated audiodg)
            "*S-1-15-2-2:(OI)(CI)M",   // ALL RESTRICTED APPLICATION PACKAGES
            "*S-1-1-0:(OI)(CI)RX",     // Everyone: read
            "/T",
            "/C",
            "/Q",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .is_ok_and(|s| s.success());
    if !ok {
        log_line("warning: could not set permissions on the config folder");
    }
}

/// Remember the original value of `name` under `Backup\{id}\{sub}` (once).
/// A missing value is stored as REG_NONE.
fn backup(id: &str, sub: &str, key: &Key, name: &str) -> Result<(), String> {
    let b = Key::create(&format!(r"{BACKUP_KEY}\{id}\{sub}"), false)?;
    if b.get(name).is_some() {
        return Ok(());
    }
    match key.get(name) {
        Some((ty, data)) => b.set(name, ty, &data),
        None => b.set(name, REG_NONE, &[]),
    }
}

fn attach(id: &str) -> Result<(), String> {
    let fx = Key::create(&format!(r"{RENDER}\{id}\FxProperties"), true)?;
    let (slot, multi) = NEW_STYLE_SLOTS
        .iter()
        .copied()
        .find(|(n, _)| fx.get(&fx_name(*n)).is_some())
        .unwrap_or(LEGACY_SLOT);
    let name = fx_name(slot);
    backup(id, "FxProperties", &fx, &name)?;
    if multi {
        fx.set(&name, REG_MULTI_SZ, &multi_sz_bytes(&[APO_CLSID]))?;
    } else {
        fx.set_sz(&name, APO_CLSID)?;
    }

    // "Disable all enhancements" / "Audio enhancements: Off" would keep the
    // APO from loading. Depending on the Windows version it is stored in
    // either key.
    if fx.get_dword(DISABLE_SYSFX).is_some_and(|v| v != 0) {
        backup(id, "FxProperties", &fx, DISABLE_SYSFX)?;
        fx.set_dword(DISABLE_SYSFX, 0)?;
    }
    let props = Key::create(&format!(r"{RENDER}\{id}\Properties"), true)?;
    if props.get_dword(DISABLE_SYSFX).is_some_and(|v| v != 0) {
        backup(id, "Properties", &props, DISABLE_SYSFX)?;
        props.set_dword(DISABLE_SYSFX, 0)?;
    }
    Ok(())
}

fn detach(id: &str) -> Result<(), String> {
    for sub in ["FxProperties", "Properties"] {
        let Some(b) = Key::open(&format!(r"{BACKUP_KEY}\{id}\{sub}")) else { continue };
        let target = Key::create(&format!(r"{RENDER}\{id}\{sub}"), true)?;
        for name in b.value_names() {
            match b.get(&name) {
                Some((ty, _)) if ty == REG_NONE => target.delete_value(&name),
                Some((ty, data)) => target.set(&name, ty, &data)?,
                None => {}
            }
        }
    }
    // Anything of ours left without a backup (e.g. the backup was lost).
    if let Ok(fx) = Key::create(&format!(r"{RENDER}\{id}\FxProperties"), true) {
        let clsid = APO_CLSID.to_lowercase();
        for name in fx.value_names() {
            if fx.get_text(&name).is_some_and(|t| t.to_lowercase().contains(&clsid)) {
                fx.delete_value(&name);
            }
        }
    }
    delete_tree(&format!(r"{BACKUP_KEY}\{id}"));
    Ok(())
}

fn restore_global() {
    let Some(b) = Key::open(&format!(r"{BACKUP_KEY}\{GLOBAL_BACKUP}\Audio")) else { return };
    if let Ok(audio) = Key::create(AUDIO_KEY, true) {
        for name in b.value_names() {
            match b.get(&name) {
                Some((ty, _)) if ty == REG_NONE => audio.delete_value(&name),
                Some((ty, data)) => {
                    let _ = audio.set(&name, ty, &data);
                }
                None => {}
            }
        }
    }
    delete_tree(&format!(r"{BACKUP_KEY}\{GLOBAL_BACKUP}"));
}

/// Restart Windows Audio *and* Windows Audio Endpoint Builder: the endpoint
/// builder caches the devices' effect settings, so restarting only Windows
/// Audio doesn't pick up the change (a reboot always does).
fn restart_audio_service() -> Result<(), String> {
    let net = |args: &[&str]| {
        Command::new("net")
            .args(args)
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .is_ok_and(|s| s.success())
    };
    // Stopping the endpoint builder (/y) also stops Windows Audio, which
    // depends on it; starting Windows Audio starts the builder again.
    net(&["stop", "AudioEndpointBuilder", "/y"]);
    net(&["stop", "audiosrv", "/y"]);
    for _ in 0..3 {
        if net(&["start", "audiosrv"]) || service_running("audiosrv") {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_secs(2));
    }
    Err("Windows Audio did not start again. Restart your computer.".into())
}

fn service_running(name: &str) -> bool {
    Command::new("sc")
        .args(["query", name])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("RUNNING"))
}

fn command_output(cmd: &str, args: &[&str]) -> String {
    match Command::new(cmd).args(args).creation_flags(CREATE_NO_WINDOW).output() {
        Ok(o) => format!(
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        )
        .trim()
        .to_string(),
        Err(e) => format!("({cmd} failed: {e})"),
    }
}

fn tail(path: &std::path::Path, lines: usize) -> String {
    match fs::read_to_string(path) {
        Ok(t) => {
            let v: Vec<&str> = t.lines().collect();
            v[v.len().saturating_sub(lines)..].join("\n")
        }
        Err(e) => format!("({}: {e})", path.display()),
    }
}

fn head(path: &std::path::Path, lines: usize) -> String {
    match fs::read_to_string(path) {
        Ok(t) => t.lines().take(lines).collect::<Vec<_>>().join("\n"),
        Err(e) => format!("({}: {e})", path.display()),
    }
}

fn dump_values(out: &mut String, path: &str) {
    match Key::open(path) {
        None => out.push_str(&format!("  [{path}] (missing)\n")),
        Some(k) => {
            out.push_str(&format!("  [{path}]\n"));
            for name in k.value_names() {
                let shown = match k.get(&name) {
                    Some((t, d)) if t == REG_DWORD && d.len() >= 4 => {
                        format!("dword {}", u32::from_le_bytes([d[0], d[1], d[2], d[3]]))
                    }
                    Some((t, d)) if t == REG_SZ || t == REG_EXPAND_SZ || t == REG_MULTI_SZ => {
                        format!("\"{}\"", utf16_text(&d).replace('\n', " | "))
                    }
                    Some((t, d)) => format!("type {} ({} bytes)", t.0, d.len()),
                    None => "?".into(),
                };
                out.push_str(&format!("    {name} = {shown}\n"));
            }
        }
    }
}

/// Everything needed to see why the EQ doesn't apply. Written to
/// `%ProgramData%\rust-eq-max\diagnostics.txt` (run elevated for the
/// audiodg module list).
pub fn diagnose() -> Result<std::path::PathBuf, String> {
    let mut o = String::new();
    o.push_str(&format!("rust-eq-max {} direct diagnostics\n\n", crate::update::CURRENT_VERSION));
    o.push_str("== Windows ==\n");
    // Only the version values (the key also holds owner and product IDs).
    if let Some(k) = Key::open(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion") {
        for n in ["ProductName", "DisplayVersion", "CurrentBuild"] {
            o.push_str(&format!("  {n} = {}\n", k.get_text(n).unwrap_or_default()));
        }
        o.push_str(&format!("  UBR = {:?}\n", k.get_dword("UBR")));
    }
    o.push_str("\n== Rust EQ Max registration ==\n");
    dump_values(&mut o, OUR_KEY);
    dump_values(&mut o, &format!(r"SOFTWARE\Classes\CLSID\{APO_CLSID}\InprocServer32"));
    if let Some(p) = Key::open(&format!(r"SOFTWARE\Classes\CLSID\{APO_CLSID}\InprocServer32"))
        .and_then(|k| k.get_text(""))
    {
        o.push_str(&format!("  DLL exists: {}\n", std::path::Path::new(&p).exists()));
    }
    dump_values(&mut o, &format!(r"SOFTWARE\Classes\AudioEngine\AudioProcessingObjects\{APO_CLSID}"));
    dump_values(&mut o, AUDIO_KEY);

    o.push_str("\n== Playback devices ==\n");
    for e in status().endpoints {
        o.push_str(&format!("\n* {} {} eq_on={}\n", e.name, e.id, e.eq_on));
        dump_values(&mut o, &format!(r"{RENDER}\{}\FxProperties", e.id));
        if let Some(p) = Key::open(&format!(r"{RENDER}\{}\Properties", e.id)) {
            o.push_str(&format!("  Properties {DISABLE_SYSFX} = {:?}\n", p.get_dword(DISABLE_SYSFX)));
        }
        dump_values(&mut o, &format!(r"{BACKUP_KEY}\{}\FxProperties", e.id));
    }

    o.push_str("\n== Services ==\n");
    for svc in ["audiosrv", "AudioEndpointBuilder"] {
        o.push_str(&format!("{svc}: running={}\n", service_running(svc)));
    }
    o.push_str("\n== audiodg.exe modules (needs admin) ==\n");
    o.push_str(&command_output("tasklist", &["/m", "rust_eq_max_apo*"]));
    o.push_str("\n\n== Config folder permissions ==\n");
    o.push_str(&command_output("icacls", &[&config::app_dir().to_string_lossy()]));
    o.push_str("\n\n== config.toml (start) ==\n");
    o.push_str(&head(&config::config_path(), 14));
    o.push_str("\n\n== apo.log (written by the filter inside Windows Audio) ==\n");
    o.push_str(&tail(&config::app_dir().join("apo.log"), 40));
    o.push_str("\n\n== filter fallback log (LocalService temp, needs admin) ==\n");
    let windir = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    o.push_str(&tail(
        &PathBuf::from(windir)
            .join(r"ServiceProfiles\LocalService\AppData\Local\Temp\rust-eq-max-apo.log"),
        40,
    ));
    o.push_str("\n\n== engine.log ==\n");
    o.push_str(&tail(&config::log_path(), 20));
    o.push('\n');

    let path = config::app_dir().join("diagnostics.txt");
    let _ = fs::create_dir_all(config::app_dir());
    fs::write(&path, o).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn string_encodings() {
        assert_eq!(sz_bytes("ab"), vec![b'a', 0, b'b', 0, 0, 0]);
        assert_eq!(multi_sz_bytes(&["a"]), vec![b'a', 0, 0, 0, 0, 0]);
        assert_eq!(utf16_text(&multi_sz_bytes(&["x", "y"])), "x\ny");
        assert_eq!(fx_name(7), "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},7");
    }

    #[test]
    fn embedded_dll_is_a_dll() {
        assert_eq!(&APO_DLL[..2], b"MZ");
    }

    #[test]
    fn status_reads_without_admin() {
        // Must not panic, whatever audio devices the machine has.
        let _ = status();
    }
}
