//! The sound as the speaker model hears it: 13 numbers for each hundredth of
//! a second (mel-frequency cepstral coefficients), counted exactly as in the
//! program the model was trained with, as it only knows those.

use std::f64::consts::PI;

pub const RATE: usize = 16_000;
/// How many samples further the next set of numbers is.
pub const STEP: usize = RATE / 100;
const WINDOW: usize = RATE / 40;
const BINS: usize = 512;
const FILTERS: usize = 26;
const KEPT: usize = super::lrasd::TONES;

/// A signal's strength at each frequency, in place: a fast Fourier transform
/// of [`BINS`] samples.
fn transform(real: &mut [f64; BINS], imaginary: &mut [f64; BINS]) {
    let bits = BINS.trailing_zeros();
    for at in 0..BINS {
        let other = at.reverse_bits() >> (usize::BITS - bits);
        if at < other {
            real.swap(at, other);
            imaginary.swap(at, other);
        }
    }
    let mut length = 2;
    while length <= BINS {
        let half = length / 2;
        for turn in 0..half {
            let (sin, cos) = (-2.0 * PI * turn as f64 / length as f64).sin_cos();
            for start in (turn..BINS).step_by(length) {
                let (r, i) = (real[start + half], imaginary[start + half]);
                let (r, i) = (r * cos - i * sin, r * sin + i * cos);
                real[start + half] = real[start] - r;
                imaginary[start + half] = imaginary[start] - i;
                real[start] += r;
                imaginary[start] += i;
            }
        }
        length *= 2;
    }
}

pub struct Tones {
    /// How much of each frequency each filter lets through.
    filters: Vec<[f64; BINS / 2 + 1]>,
    cosines: [[f64; FILTERS]; KEPT],
}

impl Default for Tones {
    fn default() -> Self {
        let mel = |hertz: f64| 2595.0 * (1.0 + hertz / 700.0).log10();
        let hertz = |mel: f64| 700.0 * (10f64.powf(mel / 2595.0) - 1.0);
        let highest = mel(RATE as f64 / 2.0);
        let edges: Vec<f64> = (0..FILTERS + 2)
            .map(|at| hertz(highest * at as f64 / (FILTERS + 1) as f64))
            .map(|hertz| ((BINS + 1) as f64 * hertz / RATE as f64).floor())
            .collect();
        let filters = edges
            .windows(3)
            .map(|edges| {
                let mut filter = [0.0; BINS / 2 + 1];
                for (at, through) in filter.iter_mut().enumerate() {
                    let at = at as f64;
                    if at >= edges[0] && at < edges[1] {
                        *through = (at - edges[0]) / (edges[1] - edges[0]);
                    } else if at >= edges[1] && at < edges[2] {
                        *through = (edges[2] - at) / (edges[2] - edges[1]);
                    }
                }
                filter
            })
            .collect();
        let count = FILTERS as f64;
        let cosines = std::array::from_fn(|k| {
            let scale = (if k == 0 { 1.0 } else { 2.0 } / count).sqrt();
            // The higher ones are small, and lifted to the others' size.
            let lift = 1.0 + 11.0 * (PI * k as f64 / 22.0).sin();
            std::array::from_fn(|n| {
                scale * lift * (PI * k as f64 * (2 * n + 1) as f64 / (2.0 * count)).cos()
            })
        });
        Self { filters, cosines }
    }
}

impl Tones {
    /// The numbers at sample `at`. `samples` may begin before and end after:
    /// what is missing is silent.
    pub fn at(&self, samples: &[i16], at: usize) -> [f32; KEPT] {
        let sample = |at: usize| samples.get(at).map_or(0.0, |sample| f64::from(*sample));
        let (mut real, mut imaginary) = ([0.0; BINS], [0.0; BINS]);
        for (n, value) in real.iter_mut().take(WINDOW).enumerate() {
            let before = match at + n {
                0 => 0.0,
                now => sample(now - 1),
            };
            *value = sample(at + n) - 0.97 * before;
        }
        transform(&mut real, &mut imaginary);
        let power: [f64; BINS / 2 + 1] = std::array::from_fn(|k| {
            (real[k] * real[k] + imaginary[k] * imaginary[k]) / BINS as f64
        });
        let log = |value: f64| if value == 0.0 { f64::EPSILON } else { value }.ln();
        let heard: [f64; FILTERS] = std::array::from_fn(|filter| {
            let through = self.filters[filter].iter().zip(&power);
            log(through.map(|(through, power)| through * power).sum())
        });
        let mut tones = self
            .cosines
            .map(|row| row.iter().zip(&heard).map(|(c, h)| c * h).sum::<f64>() as f32);
        // The first one is how loud it is.
        tones[0] = log(power.iter().sum()) as f32;
        tones
    }
}
