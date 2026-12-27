//! 10 ms control loop. No lookahead or extra audio buffering.
use super::BLOCK;

pub(super) struct Dynamics {
    gain: f32,
    envelope: f32,
    hold: u8,
    recent: u8,
    gate: f32,
    floor: f32,
    limit: f32,
    previous_probability: f32,
}

impl Default for Dynamics {
    fn default() -> Self {
        Self {
            gain: 1.,
            envelope: 0.,
            hold: 0,
            recent: 0,
            gate: 1.,
            floor: 0.001,
            limit: 1.,
            previous_probability: 0.,
        }
    }
}

impl Dynamics {
    pub(super) fn apply(&mut self, pcm: &mut [f32; BLOCK], probability: f32) {
        // RNNoise reconstructs the preceding window. Open on either side of the boundary.
        let p = probability.max(self.previous_probability);
        self.previous_probability = probability;
        let rms = (pcm.iter().map(|x| x * x).sum::<f32>() / BLOCK as f32).sqrt();
        let peak = pcm.iter().fold(0_f32, |v, x| v.max(x.abs()));
        // The model can lose confidence mid-word after a loud call. Allow a
        // weaker syllable to extend a recent voice decision, never an isolated click.
        let syllable = rms > self.floor.max(0.001) * 5. && peak < 6. * rms;
        self.recent = self.recent.saturating_sub(1);
        if p >= 0.38 || (p >= 0.20 && rms > self.floor * 3.) {
            self.hold = 22;
            self.recent = 45;
        } else if self.recent > 0 && syllable && p > 0.02 {
            self.hold = self.hold.saturating_sub(1).max(12);
        } else {
            self.hold = self.hold.saturating_sub(1);
        }
        let speaking = self.hold > 0;
        if !speaking && p < 0.15 {
            self.floor += (rms.clamp(0.0001, 0.008) - self.floor) * 0.025;
        }
        // Attenuate rather than cutting off quiet endings. A short, high-crest
        // transient outside speech gets extra suppression, never during hold.
        let click = !speaking && p < 0.12 && peak > 0.025 && peak > 8. * rms;
        let target_gate = if speaking {
            1.
        } else if click {
            0.18
        } else {
            0.45
        };
        let old_gate = self.gate;
        self.gate += (target_gate - self.gate) * if speaking || click { 1. } else { 0.12 };

        let old_gain = self.gain;
        let confident = p >= 0.55;
        if (confident || (speaking && syllable && p > 0.02)) && rms > (self.floor * 2.5).max(0.003)
        {
            self.envelope = if self.envelope == 0. {
                rms
            } else {
                self.envelope
                    + (rms - self.envelope) * if rms > self.envelope { 0.40 } else { 0.065 }
            };
            // Target about -21 dBFS, bounded to +/- 9 dB. Boost slowly.
            let mut desired = (0.089 / self.envelope).clamp(0.355, 2.82);
            if !confident {
                desired = desired.min(self.gain.max(1.6));
            }
            self.gain += (desired - self.gain)
                * if desired < self.gain {
                    0.23
                } else if !confident {
                    0.035
                } else if self.gain < 1. {
                    0.06
                } else {
                    0.018
                };
        } else if !speaking {
            // Expire old boosts in silence so they cannot lift the next noise burst.
            self.gain += (1. - self.gain) * 0.02;
            self.envelope = 0.;
        }
        // Current block peak is already available. Use immediate attack and
        // a slower release without adding another block of delay.
        let ceiling = (0.94
            / (peak * old_gain.max(self.gain) * old_gate.max(self.gate)).max(0.00001))
        .min(1.);
        let start = self.limit.min(ceiling);
        self.limit = start + (ceiling - start) * 0.06;
        for (i, x) in pcm.iter_mut().enumerate() {
            let t = (i + 1) as f32 / BLOCK as f32;
            let gate = if click {
                self.gate
            } else {
                old_gate + (self.gate - old_gate) * t
            };
            let gain = old_gain + (self.gain - old_gain) * t;
            *x = (*x * gain * gate * (start + (self.limit - start) * t)).clamp(-0.94, 0.94);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn soft_speech_gains_but_noise_does_not() {
        let mut d = Dynamics::default();
        for _ in 0..200 {
            d.apply(&mut [0.02; BLOCK], 0.95);
        }
        assert!(d.gain > 2. && d.gain <= 2.82);
        let mut shout = [0.98; BLOCK];
        d.apply(&mut shout, 0.99);
        assert!(shout.iter().all(|x| x.abs() <= 0.94));
        for _ in 0..300 {
            d.apply(&mut [0.002; BLOCK], 0.01);
        }
        assert!(d.gain <= 1.01 && d.gate < 0.5);
    }

    #[test]
    fn recovers_soft_speech_after_shouting() {
        let mut d = Dynamics::default();
        for _ in 0..60 {
            d.apply(&mut [0.4; BLOCK], 0.99);
        }
        assert!(d.gain < 0.5);
        for _ in 0..60 {
            d.apply(&mut [0.02; BLOCK], 0.92);
        }
        assert!(d.gain > 1.25);
    }
    #[test]
    fn quieter_syllables_need_recent_voice_evidence() {
        let mut d = Dynamics::default();
        for _ in 0..40 {
            d.apply(&mut [0.014; BLOCK], 0.07);
        }
        assert_eq!(d.gain, 1.);
        d.apply(&mut [0.05; BLOCK], 0.9);
        for _ in 0..40 {
            d.apply(&mut [0.032; BLOCK], 0.07);
        }
        assert_eq!(d.gate, 1.);
        assert!(d.gain > 1.15 && d.gain <= 1.6);
    }
    #[test]
    fn keep_word_end_and_attenuate_isolated_click() {
        let mut d = Dynamics::default();
        d.apply(&mut [0.07; BLOCK], 0.9);
        for _ in 0..18 {
            d.apply(&mut [0.005; BLOCK], 0.01);
        }
        assert_eq!(d.gate, 1.);
        for _ in 0..40 {
            d.apply(&mut [0.; BLOCK], 0.);
        }
        let mut click = [0.; BLOCK];
        click[0] = 0.4;
        d.apply(&mut click, 0.);
        assert!(click[0] < 0.10 && click[0] > 0.);
    }
}
