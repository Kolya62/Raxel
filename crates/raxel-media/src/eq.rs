// SPDX-License-Identifier: GPL-3.0-or-later

//! Graphic equalizer: peaking biquads (RBJ cookbook) per band and channel.

pub const BANDS: usize = 5;
pub const BAND_FREQS: [f32; BANDS] = [60.0, 230.0, 910.0, 3600.0, 14000.0];
const Q: f32 = 1.0;

#[derive(Clone, Copy, Default)]
struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

impl Biquad {
    fn peaking(rate: f32, freq: f32, gain_db: f32) -> Self {
        let a = 10f32.powf(gain_db / 40.0);
        let w0 = 2.0 * std::f32::consts::PI * freq.min(rate * 0.45) / rate;
        let alpha = w0.sin() / (2.0 * Q);
        let cos = w0.cos();
        let a0 = 1.0 + alpha / a;
        Self {
            b0: (1.0 + alpha * a) / a0,
            b1: -2.0 * cos / a0,
            b2: (1.0 - alpha * a) / a0,
            a1: -2.0 * cos / a0,
            a2: (1.0 - alpha / a) / a0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    #[inline]
    fn run(&mut self, x: f32) -> f32 {
        // Transposed direct form II.
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

pub struct Equalizer {
    rate: f32,
    channels: usize,
    enabled: bool,
    gains: [f32; BANDS],
    /// `filters[channel][band]`
    filters: Vec<[Biquad; BANDS]>,
}

impl Equalizer {
    pub fn new(rate: f32, channels: usize) -> Self {
        let mut e = Self { rate, channels, enabled: false, gains: [0.0; BANDS], filters: Vec::new() };
        e.rebuild();
        e
    }

    fn rebuild(&mut self) {
        let bank: [Biquad; BANDS] = std::array::from_fn(|i| Biquad::peaking(self.rate, BAND_FREQS[i], self.gains[i]));
        self.filters = vec![bank; self.channels];
    }

    pub fn set(&mut self, enabled: bool, gains: [f32; BANDS]) {
        self.enabled = enabled;
        if gains != self.gains {
            self.gains = gains;
            self.rebuild();
        }
    }

    pub fn process(&mut self, samples: &mut [f32]) {
        if !self.enabled || self.gains.iter().all(|g| g.abs() < 0.01) {
            return;
        }
        // Headroom so boosts don't clip.
        let max_gain = self.gains.iter().cloned().fold(0.0f32, f32::max);
        let pre = 10f32.powf(-max_gain / 20.0);
        for frame in samples.chunks_exact_mut(self.channels) {
            for (c, s) in frame.iter_mut().enumerate() {
                let mut v = *s * pre;
                for f in self.filters[c].iter_mut() {
                    v = f.run(v);
                }
                *s = v.clamp(-1.0, 1.0);
            }
        }
    }
}
