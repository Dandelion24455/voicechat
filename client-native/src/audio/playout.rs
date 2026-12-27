//! Per-speaker backlog control, on the receive side, never the device callback.
use super::{FRAME, LIMIT, Samples, append};

const STEP: usize = FRAME / 2; // 10 ms at 48 kHz
const SECOND: usize = 48000 / FRAME;
const WINDOW: usize = 4 * SECOND;
const QUIET: f32 = 0.003; // Require the entire frame below about -50 dBFS peak.

pub(super) struct Track {
    pub(super) pcm: Samples,
    pub(super) trimmed: u64,
    pub(super) overflow: u64,
    surplus_frames: usize,
    watch: usize,
    cooldown: usize,
}

impl From<Samples> for Track {
    fn from(pcm: Samples) -> Self {
        Self {
            pcm,
            trimmed: 0,
            overflow: 0,
            surplus_frames: 0,
            watch: 0,
            cooldown: 0,
        }
    }
}

impl Default for Track {
    fn default() -> Self {
        Samples::with_capacity(LIMIT).into()
    }
}

impl Track {
    pub(super) fn push(&mut self, frame: &[f32]) {
        // A recurring stall can consume the reserve we just reduced. Back off
        // until 30 s of decoded audio have passed without another empty arrival.
        if self.pcm.is_empty() && (self.watch != 0 || self.cooldown != 0) {
            self.cooldown = 30 * 48000;
            self.watch = 0;
        }
        self.watch = self.watch.saturating_sub(frame.len());
        self.cooldown = self.cooldown.saturating_sub(frame.len());
        // Natural late arrivals create a cushion without delaying healthy streams.
        // Only shrink it when the minimum pre-arrival depth has stayed >=20 ms
        // for four seconds of normal Opus frames. Always leave >=10 ms in reserve.
        if self.cooldown != 0 || frame.len() != FRAME || self.pcm.len() < FRAME {
            self.surplus_frames = 0;
        } else {
            self.surplus_frames = (self.surplus_frames + 1).min(WINDOW);
        }
        if self.surplus_frames == WINDOW && frame.iter().all(|v| v.abs() < QUIET) {
            // Overlap the two halves. Preserve both boundaries of the incoming frame.
            let shorter = (0..STEP).map(|i| {
                let w = i as f32 / (STEP - 1) as f32;
                frame[i] * (1. - w) + frame[i + STEP] * w
            });
            self.enqueue(shorter);
            self.trimmed += STEP as u64;
            self.watch = 10 * 48000;
            // Once stable, allow one step per second until the next low arrival.
            self.surplus_frames = WINDOW - SECOND;
        } else {
            self.enqueue(frame.iter().copied());
        }
    }

    fn enqueue(&mut self, samples: impl ExactSizeIterator<Item = f32>) {
        let lost = (self.pcm.len() + samples.len()).saturating_sub(LIMIT);
        if lost != 0 {
            self.overflow += lost as u64;
            self.surplus_frames = 0;
        }
        append(&mut self.pcm, samples);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stable_and_speech_paths_are_sample_exact() {
        let mut track = Track::default();
        for _ in 0..200 {
            track.push(&[0.001; FRAME]);
            assert!(track.pcm.drain(..).eq([0.001; FRAME]));
        }
        track.push(&[0.; FRAME]);
        let mut soft = [0.; FRAME];
        soft[700] = 0.004;
        for _ in 0..200 {
            track.push(&soft);
            track.pcm.drain(..FRAME);
            assert!(track.pcm.iter().copied().eq(soft));
        }
        assert_eq!(track.trimmed, 0);
    }

    #[test]
    fn low_water_and_nonstandard_frames_restart_the_window() {
        for length in [0, STEP, FRAME * 2] {
            let mut track = Track::default();
            track.push(&[0.; FRAME]);
            for _ in 1..WINDOW {
                track.push(&[0.; FRAME]);
                track.pcm.drain(..FRAME);
            }
            if length == 0 {
                track.pcm.clear();
            } else {
                track.push(&vec![0.; length]);
            }
            track.push(&[0.; FRAME]);
            assert_eq!(track.trimmed, 0);
        }
    }

    #[test]
    fn repeated_starvation_pauses_then_rearms() {
        let mut track = Track::default();
        track.push(&[0.; FRAME]);
        for _ in 0..WINDOW {
            track.push(&[0.; FRAME]);
            track.pcm.drain(..FRAME);
        }
        assert_eq!(track.trimmed, STEP as u64);
        track.pcm.clear();
        track.push(&[0.; FRAME]);
        for _ in 0..30 * SECOND {
            track.push(&[0.; FRAME]);
            track.pcm.drain(..FRAME);
        }
        assert_eq!(track.trimmed, STEP as u64);
        for _ in 0..WINDOW {
            track.push(&[0.; FRAME]);
            track.pcm.drain(..FRAME);
        }
        assert_eq!(track.trimmed, FRAME as u64);
    }

    #[test]
    fn overlap_preserves_edges_and_overflow_is_counted() {
        let mut track = Track::default();
        track.push(&[0.; FRAME]);
        for _ in 1..WINDOW {
            track.push(&[0.; FRAME]);
            track.pcm.drain(..FRAME);
        }
        let mut quiet = [0.001; FRAME];
        quiet[STEP..].fill(-0.001);
        track.push(&quiet);
        assert_eq!(track.pcm.len(), FRAME + STEP);
        assert_eq!(track.pcm[FRAME], 0.001);
        assert_eq!(track.pcm.back(), Some(&-0.001));
        assert_eq!(track.trimmed, STEP as u64);
        track.push(&[0.25; LIMIT]);
        assert_eq!(track.overflow, (FRAME + STEP) as u64);
        assert!(track.pcm.into_iter().eq([0.25; LIMIT]));
    }
}
