use std::f64::consts::PI;

const PHASES: usize = 256;
const PPM: u64 = 1_000_000;

pub struct AudioResampler {
    input_step: u64,
    nominal_step: u64,
    output_step: u64,
    phase: u64,
    channels: usize,
    taps: usize,
    coefficients: Vec<f32>,
    history: Vec<f32>,
    cursor: usize,
    adaptive: bool,
}

impl AudioResampler {
    pub fn new(input: u32, output: u32, channels: usize, _block: usize) -> Self {
        assert!(input > 0 && output > 0 && channels > 0);
        let bandwidth = (output as f64 / input as f64).min(1.0);
        let taps = (64.0 / bandwidth).ceil() as usize | 1;
        let center = (taps / 2) as f64;
        let cutoff = 0.94 * bandwidth;
        let mut coefficients = Vec::with_capacity(PHASES * taps);
        for phase in 0..PHASES {
            let start = coefficients.len();
            for tap in 0..taps {
                let distance = tap as f64 - center - phase as f64 / PHASES as f64;
                let angle = 2.0 * PI * tap as f64 / (taps - 1) as f64;
                let window = 0.42 - 0.5 * angle.cos() + 0.08 * (2.0 * angle).cos();
                let sinc = if distance.abs() < 1e-12 {
                    cutoff
                } else {
                    (PI * cutoff * distance).sin() / (PI * distance)
                };
                coefficients.push((window * sinc) as f32);
            }
            let sum: f32 = coefficients[start..].iter().sum();
            for coefficient in &mut coefficients[start..] {
                *coefficient /= sum;
            }
        }
        Self {
            input_step: input as u64 * PPM,
            nominal_step: output as u64 * PPM,
            output_step: output as u64 * PPM,
            phase: 0,
            channels,
            taps,
            coefficients,
            history: vec![0.0; taps * 2 * channels],
            cursor: 0,
            adaptive: false,
        }
    }

    pub fn reset(&mut self) {
        self.phase = 0;
        self.history.fill(0.0);
        self.cursor = 0;
    }

    pub fn set_correction(&mut self, ppm: i32) {
        self.adaptive = true;
        self.output_step =
            self.nominal_step / PPM * (PPM as i64 + ppm.clamp(-2000, 2000) as i64) as u64;
    }

    pub fn input_frames_for(&self, output: usize) -> usize {
        (output as u64 * self.input_step)
            .saturating_sub(self.phase)
            .div_ceil(self.output_step) as usize
    }

    pub fn resample_interleaved(&mut self, input: &[f32], output: &mut Vec<f32>) {
        if !self.adaptive && self.input_step == self.output_step {
            output.extend_from_slice(&input[..input.len() / self.channels * self.channels]);
            return;
        }
        for frame in input.chunks_exact(self.channels) {
            self.cursor = self.cursor.checked_sub(1).unwrap_or(self.taps - 1);
            for start in [self.cursor, self.cursor + self.taps] {
                let offset = start * self.channels;
                self.history[offset..offset + self.channels].copy_from_slice(frame);
            }
            self.phase += self.output_step;
            while self.phase >= self.input_step {
                self.phase -= self.input_step;
                let bank = (self.phase * PHASES as u64 / self.output_step) as usize * self.taps;
                let kernel = &self.coefficients[bank..bank + self.taps];
                let start = self.cursor * self.channels;
                let history = &self.history[start..start + self.taps * self.channels];
                if self.channels == 2 {
                    let mut stereo = [0.0; 2];
                    for (pair, weight) in history.as_chunks::<2>().0.iter().zip(kernel) {
                        stereo[0] += pair[0] * weight;
                        stereo[1] += pair[1] * weight;
                    }
                    output.extend_from_slice(&stereo);
                } else {
                    for channel in 0..self.channels {
                        output.push(
                            history[channel..]
                                .iter()
                                .step_by(self.channels)
                                .zip(kernel)
                                .map(|(sample, weight)| sample * weight)
                                .sum(),
                        );
                    }
                }
            }
        }
    }

    pub fn finish(&mut self, output: &mut Vec<f32>) {
        if self.adaptive || self.input_step != self.output_step {
            self.resample_interleaved(&vec![0.0; (self.taps - 1) * self.channels], output);
        }
        self.reset();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(rate: u32, hz: f64) -> Vec<f32> {
        (0..rate)
            .map(|index| (0.5 * (2.0 * PI * hz * index as f64 / rate as f64).sin()) as f32)
            .collect()
    }

    #[test]
    fn unity_is_bit_exact() {
        let source = tone(48000, 10000.0);
        let mut out = Vec::new();
        let mut converter = AudioResampler::new(48000, 48000, 1, 64);
        converter.resample_interleaved(&source, &mut out);
        converter.finish(&mut out);
        assert_eq!(out, source);
    }

    #[test]
    fn chunk_boundaries_and_tail_are_identical() {
        let source = tone(44100, 10000.0);
        let render = |chunks: &[usize]| {
            let mut rate = AudioResampler::new(44100, 48000, 1, 64);
            let mut out = Vec::new();
            let mut offset = 0;
            for &size in chunks.iter().cycle() {
                let end = (offset + size).min(source.len());
                rate.resample_interleaved(&source[offset..end], &mut out);
                offset = end;
                if end == source.len() {
                    break;
                }
            }
            assert_eq!(out.len(), 48000);
            rate.finish(&mut out);
            out
        };
        let reference = render(&[44100]);
        let irregular: Vec<_> = (0..193)
            .scan(57_u32, |seed, _| {
                *seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                Some((*seed as usize % 1223) + 1)
            })
            .collect();
        for sizes in [&[1][..], &[64], &[257], &irregular] {
            assert_eq!(reference, render(sizes));
        }
    }

    #[test]
    fn downsampling_rejects_folded_tone() {
        let level = |hz| {
            let mut out = Vec::new();
            AudioResampler::new(96000, 48000, 1, 256)
                .resample_interleaved(&tone(96000, hz), &mut out);
            out[256..]
                .iter()
                .map(|sample| sample.abs())
                .fold(0.0, f32::max)
        };
        let attenuation = 20.0 * (level(30000.0) / level(6000.0)).log10();
        println!("30 kHz / 6 kHz: {attenuation:.2} dB");
        assert!(attenuation <= -60.0);
    }
}
