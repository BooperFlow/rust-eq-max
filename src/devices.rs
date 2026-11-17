//! Audio device discovery (WASAPI on Windows via cpal).

use crate::config::Config;
use cpal::traits::{DeviceTrait, HostTrait};

pub fn is_guarded(name: &str, guard: &str) -> bool {
    let g = guard.trim();
    !g.is_empty() && name.to_lowercase().contains(&g.to_lowercase())
}

fn pick(names: &[String], wanted: &str) -> Option<usize> {
    let w = wanted.trim();
    if w.is_empty() {
        return None;
    }
    names.iter().position(|n| n == w).or_else(|| {
        let wl = w.to_lowercase();
        names.iter().position(|n| n.to_lowercase().contains(&wl))
    })
}

fn named<I: Iterator<Item = cpal::Device>>(it: I) -> (Vec<String>, Vec<cpal::Device>) {
    it.filter_map(|d| d.name().ok().map(|n| (n, d))).unzip()
}

pub fn output_names() -> Vec<String> {
    cpal::default_host()
        .output_devices()
        .map(|it| named(it).0)
        .unwrap_or_default()
}

pub fn default_output_name(host: &cpal::Host) -> Option<String> {
    host.default_output_device().and_then(|d| d.name().ok())
}

/// Find the playback device to capture with WASAPI loopback. Only playback
/// (render) devices are searched, so a microphone is never picked.
pub fn find_capture(host: &cpal::Host, wanted: &str) -> Result<(String, cpal::Device), String> {
    let (names, devs) = named(host.output_devices().map_err(|e| e.to_string())?);
    let i = pick(&names, wanted).ok_or_else(|| {
        if wanted.trim().is_empty() {
            "no playback device selected to capture from".to_string()
        } else {
            format!("playback device '{wanted}' to capture from not found (is VB-Audio Virtual Cable installed?)")
        }
    })?;
    Ok((names[i].clone(), devs.into_iter().nth(i).unwrap()))
}

/// Find the playback device to send processed audio to. It is never the
/// captured device itself (that would be a feedback loop). An explicitly chosen
/// device may be a virtual one; "Windows default" skips `loopback_guard` devices.
pub fn find_output(
    host: &cpal::Host,
    cfg: &Config,
    capture: &str,
) -> Result<(String, cpal::Device), String> {
    let (names, devs) = named(host.output_devices().map_err(|e| e.to_string())?);
    let guard = &cfg.loopback_guard;
    let take = |i: usize, devs: Vec<cpal::Device>| (names[i].clone(), devs.into_iter().nth(i).unwrap());
    let usable = |n: &str| n != capture && !is_guarded(n, guard);

    if let Some(i) = pick(&names, &cfg.output_device) {
        if names[i] == capture {
            return Err(format!(
                "'{}' is both the captured and the output device (feedback loop): pick another output",
                names[i]
            ));
        }
        return Ok(take(i, devs));
    }
    // Configured device missing (e.g. headphones unplugged) or "Windows default".
    if let Some(dn) = default_output_name(host) {
        if usable(&dn) {
            if let Some(i) = names.iter().position(|n| *n == dn) {
                return Ok(take(i, devs));
            }
        }
    }
    // The default is the virtual cable (common: user made it the default) or
    // the captured device: use the first other real device instead.
    let i = names
        .iter()
        .position(|n| usable(n))
        .ok_or("no other playback device to send the audio to")?;
    Ok(take(i, devs))
}
