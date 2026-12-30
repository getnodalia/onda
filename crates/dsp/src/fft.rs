// SPDX-License-Identifier: MIT OR Apache-2.0
//! An iterative radix-2 fast Fourier transform, for analysis.

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Complex {
    pub re: f32,
    pub im: f32,
}

impl Complex {
    pub fn magnitude(self) -> f32 {
        self.re.hypot(self.im)
    }
}

/// Transform `data` in place (forward). Returns `false`, leaving it untouched, unless the length
/// is a power of two.
pub fn fft(data: &mut [Complex]) -> bool {
    let n = data.len();
    if !n.is_power_of_two() {
        return false;
    }
    if n < 2 {
        return true;
    }
    let bits = n.trailing_zeros();
    for i in 0..n {
        let j = i.reverse_bits() >> (usize::BITS - bits);
        if j > i {
            data.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let step = -core::f64::consts::TAU / len as f64;
        for k in 0..len / 2 {
            let (s, c) = (step * k as f64).sin_cos();
            let (wr, wi) = (c as f32, s as f32);
            let mut start = 0;
            while start < n {
                let a = data[start + k];
                let b = data[start + k + len / 2];
                let t = Complex {
                    re: b.re * wr - b.im * wi,
                    im: b.re * wi + b.im * wr,
                };
                data[start + k] = Complex {
                    re: a.re + t.re,
                    im: a.im + t.im,
                };
                data[start + k + len / 2] = Complex {
                    re: a.re - t.re,
                    im: a.im - t.im,
                };
                start += len;
            }
        }
        len *= 2;
    }
    true
}

/// The amplitude of each frequency of a block, through a Hann window, scaled so that a full-scale
/// sine reads about 1. The block is cut or padded to `size`, which must be a power of two.
pub fn magnitude_spectrum(block: &[f32], size: usize) -> Vec<f32> {
    let size = size.clamp(2, 1 << 18).next_power_of_two();
    let mut data: Vec<Complex> = (0..size)
        .map(|i| {
            let window = 0.5 - 0.5 * (core::f32::consts::TAU * i as f32 / size as f32).cos();
            Complex {
                re: crate::finite(block.get(i).copied().unwrap_or(0.0)) * window,
                im: 0.0,
            }
        })
        .collect();
    fft(&mut data);
    data.iter()
        .take(size / 2)
        .map(|c| c.magnitude() * 4.0 / size as f32)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_signals::sine;

    #[test]
    fn matches_the_direct_sum() {
        let n = 64;
        let input: Vec<Complex> = (0..n)
            .map(|i| Complex {
                re: (i as f32 * 0.37).sin(),
                im: (i as f32 * 0.11).cos(),
            })
            .collect();
        let mut fast = input.clone();
        assert!(fft(&mut fast));
        for (k, out) in fast.iter().enumerate() {
            let (mut re, mut im) = (0.0f32, 0.0f32);
            for (i, x) in input.iter().enumerate() {
                let (s, c) = (-core::f32::consts::TAU * (k * i % n) as f32 / n as f32).sin_cos();
                re += x.re * c - x.im * s;
                im += x.re * s + x.im * c;
            }
            assert!((re - out.re).abs() < 1e-3 && (im - out.im).abs() < 1e-3);
        }
    }

    #[test]
    fn a_sine_shows_at_its_bin() {
        let block = sine(1_500.0, 1.0, 48_000.0, 1_024);
        let spectrum = magnitude_spectrum(&block, 1_024);
        let bin = 1_500 * 1_024 / 48_000;
        assert!((spectrum[bin] - 1.0).abs() < 0.01, "{}", spectrum[bin]);
        assert!(!fft(&mut [Complex::default(); 3]));
    }
}
