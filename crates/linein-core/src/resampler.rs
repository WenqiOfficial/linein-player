pub struct AudioResampler {
    in_rate: u32,
    out_rate: u32,
    channels: usize,
}

impl AudioResampler {
    pub fn new(in_rate: u32, out_rate: u32, channels: usize, _chunk_size: usize) -> Self {
        Self {
            in_rate,
            out_rate,
            channels,
        }
    }

    /// Resample interleaved f32 input into interleaved f32 output using 4-point Cubic Hermite (Catmull-Rom) interpolation.
    /// Provides smooth C1-continuous frequency reconstruction, zero latency, and significantly lower aliasing distortion.
    pub fn resample_interleaved(&mut self, input: &[f32], output: &mut Vec<f32>) {
        if self.in_rate == self.out_rate {
            output.extend_from_slice(input);
            return;
        }

        let num_input_frames = input.len() / self.channels;
        if num_input_frames < 4 {
            // Fall back to direct copy if block is too small for 4-point window
            output.extend_from_slice(input);
            return;
        }

        let ratio = self.out_rate as f64 / self.in_rate as f64;
        let est_output_frames = (num_input_frames as f64 * ratio).ceil() as usize;
        output.reserve(est_output_frames * self.channels);

        let step = self.in_rate as f64 / self.out_rate as f64;
        let mut pos = 1.0f64; // Start at frame 1 so y0 (frame 0) is valid

        let max_idx = num_input_frames.saturating_sub(2);
        while (pos as usize) < max_idx {
            let idx = pos as usize;
            let frac = (pos - idx as f64) as f32;

            for ch in 0..self.channels {
                let y0 = input[(idx - 1) * self.channels + ch];
                let y1 = input[idx * self.channels + ch];
                let y2 = input[(idx + 1) * self.channels + ch];
                let y3 = input[(idx + 2) * self.channels + ch];

                // 4-point, 3rd-order Hermite (Catmull-Rom) spline coefficients
                let c0 = y1;
                let c1 = 0.5 * (y2 - y0);
                let c2 = y0 - 2.5 * y1 + 2.0 * y2 - 0.5 * y3;
                let c3 = 0.5 * (y3 - y0) + 1.5 * (y1 - y2);

                let interp = ((c3 * frac + c2) * frac + c1) * frac + c0;
                output.push(interp);
            }
            pos += step;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_resampler_same_rate() {
        let mut r = AudioResampler::new(48000, 48000, 2, 256);
        let input = vec![0.5; 512];
        let mut out = Vec::new();
        r.resample_interleaved(&input, &mut out);
        assert_eq!(out.len(), 512);
    }

    #[test]
    fn test_resampler_cubic_conversion() {
        let mut r = AudioResampler::new(44100, 48000, 2, 256);
        let input = vec![0.5; 882]; // 441 frames
        let mut out = Vec::new();
        r.resample_interleaved(&input, &mut out);
        assert!(!out.is_empty());
        assert!((out.len() as isize - 960).abs() < 40);
    }
}
