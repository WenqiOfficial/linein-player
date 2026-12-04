use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrackSettings {
    pub gain: f32, // Linear gain: 0.0 to 2.0 (1.0 = 0dB)
    pub pan: f32,  // -1.0 (Left) to +1.0 (Right), 0.0 = Center
    pub mute: bool,
    pub solo: bool,
}

impl Default for TrackSettings {
    fn default() -> Self {
        Self {
            gain: 1.0,
            pan: 0.0,
            mute: false,
            solo: false,
        }
    }
}

pub struct Mixer;

#[derive(Default)]
pub(crate) struct GainRamp {
    current: [f32; 2],
    target: [f32; 2],
    remaining: usize,
}

impl GainRamp {
    pub fn apply(&mut self, audio: &mut [f32], target: [f32; 2], duration: usize) {
        if self.target != target {
            self.target = target;
            self.remaining = duration.max(1);
        }
        for frame in audio.as_chunks_mut::<2>().0 {
            for (channel, sample) in frame.iter_mut().enumerate() {
                if self.remaining > 0 {
                    self.current[channel] +=
                        (target[channel] - self.current[channel]) / self.remaining as f32;
                }
                *sample *= self.current[channel];
            }
            self.remaining = self.remaining.saturating_sub(1);
        }
    }
}

impl Mixer {
    pub fn gains(settings: &TrackSettings, mono: bool) -> [f32; 2] {
        if settings.mute {
            return [0.0; 2];
        }
        let pan = settings.pan.clamp(-1.0, 1.0);
        if mono {
            let angle = (pan + 1.0) * std::f32::consts::FRAC_PI_4;
            [angle.cos() * settings.gain, angle.sin() * settings.gain]
        } else {
            [
                settings.gain * (1.0 - pan.max(0.0)),
                settings.gain * (1.0 + pan.min(0.0)),
            ]
        }
    }
    /// Mix an input stereo buffer into master stereo buffer with track settings
    /// Uses true Equal-Power sinusoidal pan law (-3dB at center)
    pub fn mix_track(master: &mut [f32], track_samples: &[f32], settings: &TrackSettings) {
        if settings.mute || settings.gain <= 0.0 {
            return;
        }

        let [left_gain, right_gain] = Self::gains(settings, true);

        let frames = master.len().min(track_samples.len()) / 2;
        for i in 0..frames {
            let in_l = track_samples[i * 2];
            let in_r = track_samples[i * 2 + 1];

            master[i * 2] += in_l * left_gain;
            master[i * 2 + 1] += in_r * right_gain;
        }
    }

    /// Apply smooth, continuous soft-knee saturation limiter without amplitude discontinuity
    /// For |s| <= 0.8: linear pass-through (zero distortion)
    /// For |s| > 0.8: C1-continuous hyperbolic tangent compression up to 1.0
    pub fn soft_limit(buffer: &mut [f32]) {
        const THRESHOLD: f32 = 0.8;
        const MARGIN: f32 = 1.0 - THRESHOLD; // 0.2

        for sample in buffer.iter_mut() {
            let s = *sample;
            if s > THRESHOLD {
                *sample = THRESHOLD + MARGIN * ((s - THRESHOLD) / MARGIN).tanh();
            } else if s < -THRESHOLD {
                *sample = -THRESHOLD - MARGIN * ((-s - THRESHOLD) / MARGIN).tanh();
            }
        }
    }

    /// Clear buffer to silence
    pub fn clear(buffer: &mut [f32]) {
        buffer.fill(0.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_equal_power_pan() {
        let mut master = vec![0.0f32; 4];
        let track = vec![1.0f32, 1.0f32, 1.0f32, 1.0f32];
        let settings = TrackSettings {
            gain: 1.0,
            pan: 0.0,
            mute: false,
            solo: false,
        };

        Mixer::mix_track(&mut master, &track, &settings);
        // Center pan should have ~0.7071 on both L and R
        assert!((master[0] - std::f32::consts::FRAC_1_SQRT_2).abs() < 0.01);
        assert!((master[1] - std::f32::consts::FRAC_1_SQRT_2).abs() < 0.01);
    }

    #[test]
    fn test_soft_limit_continuity() {
        // Test continuity at boundary 0.8
        let mut at_boundary = vec![0.8f32];
        Mixer::soft_limit(&mut at_boundary);
        assert!((at_boundary[0] - 0.8).abs() < 1e-6);

        // Test near boundary
        let mut just_above = vec![0.801f32];
        Mixer::soft_limit(&mut just_above);
        assert!((just_above[0] - 0.8).abs() < 0.01);
        assert!(just_above[0] > 0.8);
    }
}
