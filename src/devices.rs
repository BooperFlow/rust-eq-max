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

pub fn input_names() -> Vec<String> {
    cpal::default_host()
        .input_devices()
        .map(|it| named(it).0)
        .unwrap_or_default()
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

/// Find the capture side of the virtual cable.
pub fn find_input(host: &cpal::Host, wanted: &str) -> Result<(String, cpal::Device), String> {
    let (names, devs) = named(host.input_devices().map_err(|e| e.to_string())?);
    let i = pick(&names, wanted).ok_or_else(|| {
        format!(
            "virtual capture device '{wanted}' not found (is VB-Audio Virtual Cable installed?)"
        )
    })?;
    Ok((names[i].clone(), devs.into_iter().nth(i).unwrap()))
}

/// Find the real playback device, never returning the virtual cable itself.
pub fn find_output(host: &cpal::Host, cfg: &Config) -> Result<(String, cpal::Device), String> {
    let (names, devs) = named(host.output_devices().map_err(|e| e.to_string())?);
    let guard = &cfg.loopback_guard;
    let take = |i: usize, devs: Vec<cpal::Device>| (names[i].clone(), devs.into_iter().nth(i).unwrap());

    if let Some(i) = pick(&names, &cfg.output_device) {
        if is_guarded(&names[i], guard) {
            return Err(format!(
                "refusing to play into '{}': it is the virtual device (feedback loop)",
                names[i]
            ));
        }
        return Ok(take(i, devs));
    }
    // Configured device missing (e.g. headphones unplugged) or "system default".
    if let Some(dn) = default_output_name(host) {
        if !is_guarded(&dn, guard) {
            if let Some(i) = names.iter().position(|n| *n == dn) {
                return Ok(take(i, devs));
            }
        }
    }
    // Default is the virtual cable (common: user made it the default) – use
    // the first real device instead.
    let i = names
        .iter()
        .position(|n| !is_guarded(n, guard))
        .ok_or("no real output device found")?;
    Ok(take(i, devs))
}
