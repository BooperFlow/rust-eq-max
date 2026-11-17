use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Number of EQ bands. Fixed by design.
pub const NUM_BANDS: usize = 16;

/// The engine listens here; connecting returns a one-line status. Also acts as
/// a single-instance lock for the engine.
pub const STATUS_ADDR: &str = "127.0.0.1:47613";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilterType {
    Peaking,
    LowShelf,
    HighShelf,
    LowPass,
    HighPass,
    Notch,
}

impl FilterType {
    pub const ALL: [FilterType; 6] = [
        FilterType::Peaking,
        FilterType::LowShelf,
        FilterType::HighShelf,
        FilterType::LowPass,
        FilterType::HighPass,
        FilterType::Notch,
    ];

    pub fn label(self) -> &'static str {
        match self {
            FilterType::Peaking => "Peaking",
            FilterType::LowShelf => "Low shelf",
            FilterType::HighShelf => "High shelf",
            FilterType::LowPass => "Low pass",
            FilterType::HighPass => "High pass",
            FilterType::Notch => "Notch",
        }
    }

    /// Whether the gain parameter has any effect for this filter type.
    pub fn uses_gain(self) -> bool {
        matches!(
            self,
            FilterType::Peaking | FilterType::LowShelf | FilterType::HighShelf
        )
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Band {
    pub enabled: bool,
    #[serde(rename = "type")]
    pub kind: FilterType,
    /// Centre / corner frequency in Hz.
    pub freq: f32,
    /// Gain in dB (peaking and shelf filters only).
    pub gain_db: f32,
    /// Quality factor (bandwidth). For shelves this is the shelf slope Q.
    pub q: f32,
}

impl Default for Band {
    fn default() -> Self {
        Band {
            enabled: true,
            kind: FilterType::Peaking,
            freq: 1000.0,
            gain_db: 0.0,
            q: 1.0,
        }
    }
}

/// 16 bands spaced 2/3 octave apart (ISO R10 series every other value).
pub const DEFAULT_FREQS: [f32; NUM_BANDS] = [
    20.0, 31.5, 50.0, 80.0, 125.0, 200.0, 315.0, 500.0, 800.0, 1250.0, 2000.0, 3150.0, 5000.0,
    8000.0, 12500.0, 16000.0,
];

pub fn default_bands() -> Vec<Band> {
    DEFAULT_FREQS
        .iter()
        .map(|&freq| Band {
            freq,
            q: 2.0,
            ..Band::default()
        })
        .collect()
}

pub const DEFAULT_VIRTUAL_SINK: &str = "rust_eq_max";

/// Fixed stream format between the engine and the audio server (the server
/// converts to/from whatever the devices use).
pub const SAMPLE_RATE: u32 = 48000;
pub const CHANNELS: usize = 2;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// When false the engine passes audio through untouched.
    pub enabled: bool,
    /// Gain applied before the filters, in dB. Use negative values to avoid
    /// clipping when boosting.
    pub preamp_db: f32,
    /// Internal name of the virtual output device the engine creates
    /// (letters, digits, `_`, `-`, `.` only).
    pub virtual_sink: String,
    /// Name shown for the virtual device in apps and sound settings.
    pub virtual_sink_description: String,
    /// Real playback device (sink name). Empty = system default playback
    /// device. The virtual device itself is never used (feedback loop).
    pub output_device: String,
    /// Target buffering between the virtual device and the real device.
    pub latency_ms: u32,
    /// Turn the EQ off when the settings window is closed: stop the engine,
    /// remove the virtual device and don't start in the background at login.
    pub stop_on_close: bool,
    /// Auto gain: make quiet sound louder and loud sound quieter. Works with
    /// the EQ on or off.
    pub autogain: bool,
    /// Loudness auto gain aims for, in dB RMS (-30 .. -6).
    pub autogain_target_db: f32,
    pub bands: Vec<Band>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            enabled: true,
            preamp_db: 0.0,
            virtual_sink: DEFAULT_VIRTUAL_SINK.into(),
            virtual_sink_description: "Rust EQ Max".into(),
            output_device: String::new(),
            latency_ms: 40,
            stop_on_close: false,
            autogain: false,
            autogain_target_db: -18.0,
            bands: default_bands(),
        }
    }
}

impl Config {
    /// Force exactly 16 bands and sane parameter ranges.
    pub fn normalize(&mut self) {
        let defaults = default_bands();
        self.bands.truncate(NUM_BANDS);
        while self.bands.len() < NUM_BANDS {
            self.bands.push(defaults[self.bands.len()].clone());
        }
        for b in &mut self.bands {
            b.freq = sanitize(b.freq, 1000.0).clamp(10.0, 24000.0);
            b.gain_db = sanitize(b.gain_db, 0.0).clamp(-30.0, 30.0);
            b.q = sanitize(b.q, 1.0).clamp(0.05, 50.0);
        }
        self.preamp_db = sanitize(self.preamp_db, 0.0).clamp(-40.0, 20.0);
        self.latency_ms = self.latency_ms.clamp(10, 1000);
        // These end up in audio-server command arguments: keep them plain.
        self.virtual_sink.retain(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
        if self.virtual_sink.is_empty() {
            self.virtual_sink = DEFAULT_VIRTUAL_SINK.into();
        }
        self.virtual_sink_description.retain(|c| !matches!(c, '"' | '\'' | '\\' | '{' | '}' | '=') && !c.is_control());
        if self.virtual_sink_description.trim().is_empty() {
            self.virtual_sink_description = "Rust EQ Max".into();
        }
        self.autogain_target_db = sanitize(self.autogain_target_db, -18.0).clamp(-30.0, -6.0);
    }

    pub fn load(path: &Path) -> Result<Config, String> {
        let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut cfg: Config =
            toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        cfg.normalize();
        Ok(cfg)
    }

    /// Load the user config, creating it with defaults if missing or broken.
    pub fn load_or_default() -> Config {
        let path = config_path();
        match Config::load(&path) {
            Ok(c) => c,
            Err(e) => {
                if path.exists() {
                    log_line(&format!("config unreadable, using defaults: {e}"));
                    let _ = fs::copy(&path, path.with_extension("toml.bad"));
                }
                let c = Config::default();
                let _ = c.save(&path);
                c
            }
        }
    }

    /// Atomic save (write temp file, then rename) so the engine never reads a
    /// half-written file.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let text = toml::to_string_pretty(self).map_err(io::Error::other)?;
        write_atomic(path, &text)
    }
}

/// A preset stores only the sound settings, not the device selection.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Preset {
    pub preamp_db: f32,
    pub bands: Vec<Band>,
}

impl Preset {
    pub fn from_config(c: &Config) -> Preset {
        Preset {
            preamp_db: c.preamp_db,
            bands: c.bands.clone(),
        }
    }

    pub fn apply_to(&self, c: &mut Config) {
        c.preamp_db = self.preamp_db;
        c.bands = self.bands.clone();
        c.normalize();
    }

    pub fn load(name: &str) -> Result<Preset, String> {
        let path = preset_path(name);
        let text = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn save(&self, name: &str) -> io::Result<()> {
        let text = toml::to_string_pretty(self).map_err(io::Error::other)?;
        write_atomic(&preset_path(name), &text)
    }
}

fn sanitize(v: f32, fallback: f32) -> f32 {
    if v.is_finite() {
        v
    } else {
        fallback
    }
}

fn write_atomic(path: &Path, text: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, text)?;
    fs::rename(&tmp, path)
}

/// `$XDG_CONFIG_HOME/rust-eq-max` (usually `~/.config/rust-eq-max`).
pub fn app_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("rust-eq-max")
}

pub fn config_path() -> PathBuf {
    app_dir().join("config.toml")
}

pub fn presets_dir() -> PathBuf {
    app_dir().join("presets")
}

pub fn log_path() -> PathBuf {
    app_dir().join("engine.log")
}

/// Keep only characters that are safe in a file name.
pub fn sanitize_preset_name(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.'))
        .collect::<String>()
        .trim()
        .trim_matches('.')
        .to_string()
}

pub fn preset_path(name: &str) -> PathBuf {
    presets_dir().join(format!("{}.toml", sanitize_preset_name(name)))
}

pub fn list_presets() -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(presets_dir())
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .filter_map(|e| {
                    let p = e.path();
                    (p.extension()? == "toml")
                        .then(|| p.file_stem()?.to_str().map(String::from))
                        .flatten()
                })
                .collect()
        })
        .unwrap_or_default();
    names.sort_by_key(|n| n.to_lowercase());
    names
}

/// Append a timestamped line to the engine log (truncated when > 1 MB).
pub fn log_line(msg: &str) {
    let path = log_path();
    let _ = fs::create_dir_all(app_dir());
    if fs::metadata(&path).map(|m| m.len() > 1_000_000).unwrap_or(false) {
        let _ = fs::remove_file(&path);
    }
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "[{secs}] {msg}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_normalize() {
        let mut c = Config::default();
        c.bands.truncate(3);
        c.bands[0].q = f32::NAN;
        let text = toml::to_string_pretty(&c).unwrap();
        let mut back: Config = toml::from_str(&text).unwrap();
        back.normalize();
        assert_eq!(back.bands.len(), NUM_BANDS);
        assert_eq!(back.bands[0].q, 1.0);
    }

    #[test]
    fn partial_config_uses_defaults() {
        let c: Config = toml::from_str("preamp_db = -3.0").unwrap();
        assert_eq!(c.preamp_db, -3.0);
        assert_eq!(c.bands.len(), NUM_BANDS);
        assert_eq!(c.virtual_sink, DEFAULT_VIRTUAL_SINK);
    }

    #[test]
    fn device_names_are_sanitized() {
        let mut c = Config {
            virtual_sink: "evil sink=1 }".into(),
            virtual_sink_description: "My \"EQ\" }".into(),
            ..Config::default()
        };
        c.normalize();
        assert_eq!(c.virtual_sink, "evilsink1");
        assert_eq!(c.virtual_sink_description, "My EQ ");
    }

    #[test]
    fn preset_names_are_sanitized() {
        assert_eq!(sanitize_preset_name("../..\\evil:name"), "evilname");
        assert_eq!(sanitize_preset_name(" Bass boost "), "Bass boost");
    }
}
