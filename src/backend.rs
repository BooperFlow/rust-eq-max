//! Talks to the Linux sound server through its standard command-line tools,
//! so the binary has no native audio library dependencies:
//!
//! * **PipeWire** (most current distributions): `pw-dump`, `pw-cli`, `pw-cat`
//! * **PulseAudio** (fallback): `pactl`, `parec`, `pacat`
//!
//! Audio is exchanged with the tools as raw interleaved f32 at
//! [`SAMPLE_RATE`] / [`CHANNELS`]; the sound server converts as needed.

use crate::config::{Config, CHANNELS, SAMPLE_RATE};
use std::path::Path;
use std::process::{Command, Stdio};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    PipeWire,
    Pulse,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sink {
    /// Internal name (PipeWire `node.name` / PulseAudio sink name).
    pub name: String,
    /// Human-readable name.
    pub description: String,
}

fn in_path(cmd: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|paths| {
        std::env::split_paths(&paths).any(|dir| Path::new(&dir).join(cmd).is_file())
    })
}

fn run(cmd: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(cmd)
        .args(args)
        .env("LC_ALL", "C") // pactl output is localized otherwise
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("cannot run {cmd}: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "{cmd} {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

impl Backend {
    /// Prefer native PipeWire tools; fall back to the PulseAudio tools (which
    /// also work on PipeWire through pipewire-pulse).
    pub fn detect() -> Result<Backend, String> {
        if ["pw-dump", "pw-cli", "pw-cat"].iter().all(|c| in_path(c)) {
            Ok(Backend::PipeWire)
        } else if ["pactl", "parec", "pacat"].iter().all(|c| in_path(c)) {
            Ok(Backend::Pulse)
        } else {
            Err("no sound server tools found: install pipewire-bin (pw-cat, pw-cli, pw-dump) \
                 or pulseaudio-utils (pactl, parec, pacat)"
                .into())
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Backend::PipeWire => "PipeWire",
            Backend::Pulse => "PulseAudio",
        }
    }

    /// All playback devices, plus the current default sink name.
    pub fn sinks(self) -> Result<(Vec<Sink>, Option<String>), String> {
        match self {
            Backend::PipeWire => Ok(parse_pw_dump(&run("pw-dump", &[])?)),
            Backend::Pulse => {
                let sinks = parse_pactl_sinks(&run("pactl", &["list", "sinks"])?);
                let default = run("pactl", &["get-default-sink"])
                    .ok()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .or_else(|| {
                        run("pactl", &["info"]).ok().and_then(|info| {
                            info.lines()
                                .find_map(|l| l.trim().strip_prefix("Default Sink: "))
                                .map(String::from)
                        })
                    });
                Ok((sinks, default))
            }
        }
    }

    /// Create the virtual output device if it does not exist yet.
    pub fn ensure_virtual_sink(self, cfg: &Config) -> Result<(), String> {
        let (sinks, _) = self.sinks()?;
        if sinks.iter().any(|s| s.name == cfg.virtual_sink) {
            return Ok(());
        }
        let (name, desc) = (&cfg.virtual_sink, &cfg.virtual_sink_description);
        match self {
            Backend::PipeWire => {
                // object.linger keeps the node alive after pw-cli exits.
                let props = format!(
                    "{{ factory.name=support.null-audio-sink node.name={name} \
                     node.description=\"{desc}\" media.class=Audio/Sink \
                     object.linger=true audio.position=[FL FR] audio.rate={SAMPLE_RATE} }}"
                );
                run("pw-cli", &["create-node", "adapter", &props])?;
            }
            Backend::Pulse => {
                run(
                    "pactl",
                    &[
                        "load-module",
                        "module-null-sink",
                        &format!("sink_name={name}"),
                        &format!("sink_properties='device.description=\"{desc}\"'"),
                        &format!("rate={SAMPLE_RATE}"),
                        &format!("channels={CHANNELS}"),
                    ],
                )?;
            }
        }
        // Give the server a moment to publish the new device.
        std::thread::sleep(std::time::Duration::from_millis(300));
        Ok(())
    }

    /// Remove the virtual output device (used by the uninstaller).
    pub fn remove_virtual_sink(self, sink_name: &str) -> Result<(), String> {
        match self {
            Backend::PipeWire => {
                let dump: serde_json::Value = serde_json::from_str(&run("pw-dump", &[])?)
                    .map_err(|e| format!("pw-dump: {e}"))?;
                for obj in dump.as_array().into_iter().flatten() {
                    let props = &obj["info"]["props"];
                    if obj["type"] == "PipeWire:Interface:Node"
                        && props["node.name"] == sink_name
                        && props["media.class"] == "Audio/Sink"
                    {
                        if let Some(id) = obj["id"].as_u64() {
                            run("pw-cli", &["destroy", &id.to_string()])?;
                        }
                    }
                }
            }
            Backend::Pulse => {
                let modules = run("pactl", &["list", "short", "modules"])?;
                let needle = format!("sink_name={sink_name}");
                for line in modules.lines() {
                    let mut cols = line.split('\t');
                    let (Some(id), Some(module), Some(args)) = (cols.next(), cols.next(), cols.next())
                    else {
                        continue;
                    };
                    if module == "module-null-sink" && args.split_whitespace().any(|a| a == needle) {
                        run("pactl", &["unload-module", id])?;
                    }
                }
            }
        }
        Ok(())
    }

    /// Command that writes the virtual device's audio (raw f32) to stdout.
    pub fn capture_command(self, sink_name: &str) -> Command {
        let mut c;
        match self {
            Backend::PipeWire => {
                c = Command::new("pw-cat");
                c.args(["--record", "--raw", "--target", sink_name, "--latency", "10ms"])
                    .args(["-P", "{ stream.capture.sink=true node.name=rust-eq-max-capture node.dont-reconnect=true }"])
                    .args(pw_format_args())
                    .arg("-");
            }
            Backend::Pulse => {
                c = Command::new("parec");
                c.arg(format!("--device={sink_name}.monitor"))
                    .args(pa_format_args())
                    .args(["--latency-msec=10", "--client-name=rust-eq-max", "--stream-name=capture"]);
            }
        }
        c
    }

    /// Command that plays raw f32 from stdin on the given sink.
    pub fn playback_command(self, sink_name: &str, latency_ms: u32) -> Command {
        let mut c;
        match self {
            Backend::PipeWire => {
                c = Command::new("pw-cat");
                c.args(["--playback", "--raw", "--target", sink_name])
                    .args(["--latency", &format!("{latency_ms}ms")])
                    .args(["-P", "{ node.name=rust-eq-max-output node.description=\"Rust EQ Max output\" node.dont-reconnect=true }"])
                    .args(pw_format_args())
                    .arg("-");
            }
            Backend::Pulse => {
                c = Command::new("pacat");
                c.arg("--playback")
                    .arg(format!("--device={sink_name}"))
                    .args(pa_format_args())
                    .arg(format!("--latency-msec={latency_ms}"))
                    .args(["--client-name=rust-eq-max", "--stream-name=Equalizer output"]);
            }
        }
        c
    }
}

fn pw_format_args() -> [String; 6] {
    [
        "--format".into(),
        "f32".into(),
        "--rate".into(),
        SAMPLE_RATE.to_string(),
        "--channels".into(),
        CHANNELS.to_string(),
    ]
}

fn pa_format_args() -> [String; 4] {
    [
        "--raw".into(),
        "--format=float32le".into(),
        format!("--rate={SAMPLE_RATE}"),
        format!("--channels={CHANNELS}"),
    ]
}

/// Pick the real output sink for the engine: the configured one, else the
/// system default, else the first real device. Never the virtual sink.
pub fn pick_output(cfg: &Config, sinks: &[Sink], default: Option<&str>) -> Result<Sink, String> {
    let real = |s: &&Sink| s.name != cfg.virtual_sink;
    if !cfg.output_device.is_empty() {
        if cfg.output_device == cfg.virtual_sink {
            return Err("the output device is the virtual device itself (feedback loop)".into());
        }
        if let Some(s) = sinks.iter().filter(real).find(|s| s.name == cfg.output_device) {
            return Ok(s.clone());
        }
        // Configured device missing (e.g. unplugged): fall through to default.
    }
    if let Some(d) = default {
        if let Some(s) = sinks.iter().filter(real).find(|s| s.name == d) {
            return Ok(s.clone());
        }
    }
    sinks
        .iter()
        .find(real)
        .cloned()
        .ok_or_else(|| "no real output device found".into())
}

pub fn parse_pw_dump(text: &str) -> (Vec<Sink>, Option<String>) {
    let Ok(serde_json::Value::Array(objs)) = serde_json::from_str::<serde_json::Value>(text) else {
        return (vec![], None);
    };
    let mut sinks = vec![];
    let mut default = None;
    for o in &objs {
        if o["type"] == "PipeWire:Interface:Node" {
            let p = &o["info"]["props"];
            if p["media.class"] == "Audio/Sink" {
                if let Some(name) = p["node.name"].as_str() {
                    let description = p["node.description"]
                        .as_str()
                        .or_else(|| p["node.nick"].as_str())
                        .unwrap_or(name);
                    sinks.push(Sink {
                        name: name.into(),
                        description: description.into(),
                    });
                }
            }
        } else if o["type"] == "PipeWire:Interface:Metadata" && o["props"]["metadata.name"] == "default" {
            for m in o["metadata"].as_array().into_iter().flatten() {
                if m["key"] == "default.audio.sink" {
                    // Value is {"name": "..."} (sometimes as a JSON string).
                    let v = &m["value"];
                    default = v["name"].as_str().map(String::from).or_else(|| {
                        v.as_str()
                            .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
                            .and_then(|j| j["name"].as_str().map(String::from))
                    });
                }
            }
        }
    }
    (sinks, default)
}

pub fn parse_pactl_sinks(text: &str) -> Vec<Sink> {
    fn flush(cur: &mut Option<Sink>, sinks: &mut Vec<Sink>) {
        if let Some(mut s) = cur.take() {
            if !s.name.is_empty() {
                if s.description.is_empty() {
                    s.description = s.name.clone();
                }
                sinks.push(s);
            }
        }
    }
    let mut sinks = vec![];
    let mut cur: Option<Sink> = None;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with("Sink #") {
            flush(&mut cur, &mut sinks);
            cur = Some(Sink {
                name: String::new(),
                description: String::new(),
            });
        } else if let Some(c) = cur.as_mut() {
            if let Some(v) = t.strip_prefix("Name: ") {
                if c.name.is_empty() {
                    c.name = v.into();
                }
            } else if let Some(v) = t.strip_prefix("Description: ") {
                if c.description.is_empty() {
                    c.description = v.into();
                }
            }
        }
    }
    flush(&mut cur, &mut sinks);
    sinks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pw_dump() {
        let text = r#"[
          {"id": 57, "type": "PipeWire:Interface:Node", "info": {"props": {
              "media.class": "Audio/Sink", "node.name": "alsa_out", "node.description": "Speakers"}}},
          {"id": 60, "type": "PipeWire:Interface:Node", "info": {"props": {
              "media.class": "Audio/Source", "node.name": "mic"}}},
          {"id": 79, "type": "PipeWire:Interface:Node", "info": {"props": {
              "media.class": "Audio/Sink", "node.name": "rust_eq_max", "node.description": "Rust EQ Max"}}},
          {"id": 40, "type": "PipeWire:Interface:Metadata", "props": {"metadata.name": "default"},
           "metadata": [{"subject": 0, "key": "default.audio.sink", "type": "Spa:String:JSON",
                         "value": {"name": "alsa_out"}}]}
        ]"#;
        let (sinks, def) = parse_pw_dump(text);
        assert_eq!(sinks.len(), 2);
        assert_eq!(sinks[0].description, "Speakers");
        assert_eq!(def.as_deref(), Some("alsa_out"));
    }

    #[test]
    fn parses_pactl() {
        let text = "Sink #0\n\tState: RUNNING\n\tName: alsa_out\n\tDescription: Speakers\n\
                    \tProperties:\n\t\tdevice.description = \"Speakers\"\n\
                    Sink #1\n\tName: rust_eq_max\n\tDescription: Rust EQ Max\n";
        let s = parse_pactl_sinks(text);
        assert_eq!(s.len(), 2);
        assert_eq!(s[1].name, "rust_eq_max");
        assert_eq!(s[0].description, "Speakers");
    }

    #[test]
    fn never_outputs_to_virtual_sink() {
        let sinks = vec![
            Sink { name: "rust_eq_max".into(), description: "Rust EQ Max".into() },
            Sink { name: "hdmi".into(), description: "HDMI".into() },
        ];
        let cfg = Config::default();
        // Default device is the virtual sink -> first real device.
        assert_eq!(pick_output(&cfg, &sinks, Some("rust_eq_max")).unwrap().name, "hdmi");
        let bad = Config { output_device: "rust_eq_max".into(), ..Config::default() };
        assert!(pick_output(&bad, &sinks, None).is_err());
        let only_virtual = &sinks[..1];
        assert!(pick_output(&cfg, only_virtual, None).is_err());
    }
}
