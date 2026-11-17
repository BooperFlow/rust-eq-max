//! Biquad filters (RBJ Audio EQ Cookbook), transposed direct form II, f64 state.

use crate::config::{Band, Config, FilterType, NUM_BANDS};
use std::f64::consts::PI;

#[derive(Clone, Copy, Debug)]
pub struct Coef {
    pub b0: f64,
    pub b1: f64,
    pub b2: f64,
    pub a1: f64,
    pub a2: f64,
}

impl Coef {
    /// Design one band at sample rate `fs`. Returns `None` when the band is
    /// disabled or acoustically a no-op (e.g. peaking filter at 0 dB).
    pub fn design(band: &Band, fs: f64) -> Option<Coef> {
        if !band.enabled || (band.kind.uses_gain() && band.gain_db.abs() < 1e-3) {
            return None;
        }
        let f = (band.freq as f64).clamp(5.0, fs * 0.49);
        let q = (band.q as f64).max(0.01);
        let a = 10f64.powf(band.gain_db as f64 / 40.0);
        let w0 = 2.0 * PI * f / fs;
        let (sin, cos) = w0.sin_cos();
        let alpha = sin / (2.0 * q);
        let sa = 2.0 * a.sqrt() * alpha;

        let (b0, b1, b2, a0, a1, a2) = match band.kind {
            FilterType::Peaking => (
                1.0 + alpha * a,
                -2.0 * cos,
                1.0 - alpha * a,
                1.0 + alpha / a,
                -2.0 * cos,
                1.0 - alpha / a,
            ),
            FilterType::LowShelf => (
                a * ((a + 1.0) - (a - 1.0) * cos + sa),
                2.0 * a * ((a - 1.0) - (a + 1.0) * cos),
                a * ((a + 1.0) - (a - 1.0) * cos - sa),
                (a + 1.0) + (a - 1.0) * cos + sa,
                -2.0 * ((a - 1.0) + (a + 1.0) * cos),
                (a + 1.0) + (a - 1.0) * cos - sa,
            ),
            FilterType::HighShelf => (
                a * ((a + 1.0) + (a - 1.0) * cos + sa),
                -2.0 * a * ((a - 1.0) + (a + 1.0) * cos),
                a * ((a + 1.0) + (a - 1.0) * cos - sa),
                (a + 1.0) - (a - 1.0) * cos + sa,
                2.0 * ((a - 1.0) - (a + 1.0) * cos),
                (a + 1.0) - (a - 1.0) * cos - sa,
            ),
            FilterType::LowPass => (
                (1.0 - cos) / 2.0,
                1.0 - cos,
                (1.0 - cos) / 2.0,
                1.0 + alpha,
                -2.0 * cos,
                1.0 - alpha,
            ),
            FilterType::HighPass => (
                (1.0 + cos) / 2.0,
                -(1.0 + cos),
                (1.0 + cos) / 2.0,
                1.0 + alpha,
                -2.0 * cos,
                1.0 - alpha,
            ),
            FilterType::Notch => (1.0, -2.0 * cos, 1.0, 1.0 + alpha, -2.0 * cos, 1.0 - alpha),
        };
        Some(Coef {
            b0: b0 / a0,
            b1: b1 / a0,
            b2: b2 / a0,
            a1: a1 / a0,
            a2: a2 / a0,
        })
    }

    /// Magnitude response in dB at frequency `f`.
    pub fn magnitude_db(&self, f: f64, fs: f64) -> f64 {
        let w = 2.0 * PI * f / fs;
        let (s1, c1) = w.sin_cos();
        let (s2, c2) = (2.0 * w).sin_cos();
        let nr = self.b0 + self.b1 * c1 + self.b2 * c2;
        let ni = -(self.b1 * s1 + self.b2 * s2);
        let dr = 1.0 + self.a1 * c1 + self.a2 * c2;
        let di = -(self.a1 * s1 + self.a2 * s2);
        10.0 * ((nr * nr + ni * ni) / (dr * dr + di * di)).max(1e-30).log10()
    }
}

/// An immutable, ready-to-run EQ design for one sample rate. The engine swaps
/// whole designs atomically when the config changes.
#[derive(Clone, Debug)]
pub struct EqDesign {
    pub enabled: bool,
    pub preamp: f64,
    /// (band index, coefficients) for every active band.
    pub filters: Vec<(usize, Coef)>,
}

impl EqDesign {
    pub fn new(cfg: &Config, fs: f64) -> EqDesign {
        EqDesign {
            enabled: cfg.enabled && !cfg.paused,
            preamp: 10f64.powf(cfg.preamp_db as f64 / 20.0),
            filters: cfg
                .bands
                .iter()
                .take(NUM_BANDS)
                .enumerate()
                .filter_map(|(i, b)| Coef::design(b, fs).map(|c| (i, c)))
                .collect(),
        }
    }

    /// Total response (preamp + all filters) in dB at frequency `f`.
    pub fn response_db(&self, f: f64, fs: f64) -> f64 {
        if !self.enabled {
            return 0.0;
        }
        20.0 * self.preamp.log10()
            + self
                .filters
                .iter()
                .map(|(_, c)| c.magnitude_db(f, fs))
                .sum::<f64>()
    }
}

/// Per-channel filter state.
pub struct Processor {
    state: Vec<[f64; 2]>,
}

impl Processor {
    pub fn new(channels: usize) -> Processor {
        Processor {
            state: vec![[0.0; 2]; channels * NUM_BANDS],
        }
    }

    /// Process one interleaved frame in place (len must be <= channels).
    #[inline]
    pub fn process_frame(&mut self, d: &EqDesign, frame: &mut [f32]) {
        if !d.enabled {
            return;
        }
        for (c, s) in frame.iter_mut().enumerate() {
            let mut x = *s as f64 * d.preamp;
            for (band, k) in &d.filters {
                let st = &mut self.state[c * NUM_BANDS + band];
                let y = k.b0 * x + st[0];
                st[0] = k.b1 * x - k.a1 * y + st[1];
                st[1] = k.b2 * x - k.a2 * y;
                x = y;
            }
            *s = (x as f32).clamp(-1.0, 1.0);
        }
    }

    /// Avoid denormal slowdowns after long silence.
    pub fn flush_denormals(&mut self) {
        for st in &mut self.state {
            for z in st.iter_mut() {
                if z.abs() < 1e-30 {
                    *z = 0.0;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FS: f64 = 48000.0;

    fn band(kind: FilterType, freq: f32, gain_db: f32, q: f32) -> Band {
        Band {
            enabled: true,
            kind,
            freq,
            gain_db,
            q,
        }
    }

    #[test]
    fn peaking_hits_target_gain() {
        let c = Coef::design(&band(FilterType::Peaking, 1000.0, 6.0, 1.0), FS).unwrap();
        assert!((c.magnitude_db(1000.0, FS) - 6.0).abs() < 0.01);
        assert!(c.magnitude_db(20.0, FS).abs() < 0.1);
    }

    #[test]
    fn shelves_and_passes() {
        let ls = Coef::design(&band(FilterType::LowShelf, 200.0, -8.0, 0.707), FS).unwrap();
        assert!((ls.magnitude_db(20.0, FS) + 8.0).abs() < 0.2);
        assert!(ls.magnitude_db(10000.0, FS).abs() < 0.1);
        let hp = Coef::design(&band(FilterType::HighPass, 100.0, 0.0, 0.707), FS).unwrap();
        assert!((hp.magnitude_db(100.0, FS) + 3.01).abs() < 0.05);
        assert!(hp.magnitude_db(10.0, FS) < -35.0);
    }

    #[test]
    fn paused_bypasses_the_eq() {
        let mut cfg = Config::default();
        cfg.bands[0].gain_db = 6.0;
        cfg.paused = true;
        let d = EqDesign::new(&cfg, 48000.0);
        let mut frame = [0.5f32, -0.5];
        Processor::new(2).process_frame(&d, &mut frame);
        assert_eq!(frame, [0.5, -0.5]);
    }

    #[test]
    fn flat_bands_are_skipped() {
        let d = EqDesign::new(&Config::default(), FS);
        assert!(d.filters.is_empty());
        assert!(d.response_db(1000.0, FS).abs() < 1e-9);
    }

    #[test]
    fn processor_matches_response() {
        // Feed a 1 kHz sine through a +6 dB peak; steady-state amplitude ~ 2x.
        let mut cfg = Config::default();
        cfg.bands[8] = band(FilterType::Peaking, 1000.0, 6.0, 1.0);
        let d = EqDesign::new(&cfg, FS);
        let mut p = Processor::new(1);
        let mut peak = 0.0f32;
        for n in 0..48000 {
            let mut s = [0.25 * (2.0 * PI * 1000.0 * n as f64 / FS).sin() as f32];
            p.process_frame(&d, &mut s);
            if n > 24000 {
                peak = peak.max(s[0].abs());
            }
        }
        assert!((peak / 0.25 - 10f32.powf(6.0 / 20.0)).abs() < 0.02, "{peak}");
    }
}
