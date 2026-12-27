//! Optional acoustic echo cancellation. Playback reference and mic are mono 48 kHz.
use super::{BLOCK, FRAME};
use std::{ffi::c_void, ptr::NonNull};

unsafe extern "C" {
    fn speex_echo_state_init(frame: i32, tail: i32) -> *mut c_void;
    fn speex_echo_ctl(s: *mut c_void, request: i32, data: *mut c_void) -> i32;
    fn speex_echo_state_reset(s: *mut c_void);
    fn speex_echo_cancellation(
        s: *mut c_void,
        mic: *const i16,
        reference: *const i16,
        out: *mut i16,
    );
    fn speex_echo_state_destroy(s: *mut c_void);
}

pub struct Echo {
    state: NonNull<c_void>,
    epoch: u64,
}

impl Echo {
    pub fn new() -> Option<Self> {
        // SAFETY: 10 ms blocks, 200 ms filter tail; owned by this sender only.
        let state = NonNull::new(unsafe { speex_echo_state_init(BLOCK as i32, 9600) })?;
        let this = Self { state, epoch: 0 };
        let mut hz = 48000_i32;
        // SAFETY: SPEEX_ECHO_SET_SAMPLING_RATE consumes a pointer to an int.
        let rc = unsafe { speex_echo_ctl(state.as_ptr(), 24, (&raw mut hz).cast()) };
        (rc == 0).then_some(this)
    }

    pub fn apply(&mut self, mic: &mut [f32; FRAME], reference: &[f32; FRAME], epoch: u64) {
        if epoch != self.epoch {
            // SAFETY: exclusive access, valid state created above.
            unsafe { speex_echo_state_reset(self.state.as_ptr()) };
            self.epoch = epoch;
        }
        let sample = |v: f32| (v * 32768.).round() as i16;
        for (near, far) in mic
            .as_chunks_mut::<BLOCK>()
            .0
            .iter_mut()
            .zip(reference.as_chunks::<BLOCK>().0)
        {
            let input = near.map(sample);
            let playback = far.map(sample);
            let mut result = [0i16; BLOCK];
            // SAFETY: distinct buffers of exactly one configured frame.
            unsafe {
                speex_echo_cancellation(
                    self.state.as_ptr(),
                    input.as_ptr(),
                    playback.as_ptr(),
                    result.as_mut_ptr(),
                )
            };
            for (x, y) in near.iter_mut().zip(result) {
                *x = f32::from(y) / 32768.;
            }
        }
    }
}
impl Drop for Echo {
    fn drop(&mut self) {
        // SAFETY: unique owner, destroyed exactly once.
        unsafe { speex_echo_state_destroy(self.state.as_ptr()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn delayed_echo_and_reset() {
        let mut echo = Echo::new().unwrap();
        let mut history = [[0.; FRAME]; 3];
        let mut seed = 777u32;
        let (mut before, mut after) = (0_f64, 0_f64);
        let mut elapsed = Vec::new();
        for i in 0..400 {
            let far = std::array::from_fn(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                (seed as i32 as f32 / 2147483648.) * 0.25
            });
            let mut near = history[i % 3].map(|x| x * 0.35);
            history[i % 3] = far;
            let power = |x: &[f32; FRAME]| x.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>();
            if i >= 300 {
                before += power(&near);
            }
            let t = std::time::Instant::now();
            echo.apply(&mut near, &far, 0);
            elapsed.push(t.elapsed().as_micros());
            if i >= 300 {
                after += power(&near);
            }
        }
        elapsed.sort_unstable();
        eprintln!(
            "60 ms echo attenuation {:.1} dB, AEC P50/P95 {} / {} us",
            10. * (before / after).log10(),
            elapsed[200],
            elapsed[380]
        );
        assert!(after < before * 0.3);
        // Near-end tone must survive while the loudspeaker is still active.
        let mut correlation = 0.;
        let mut energy = 0.;
        for i in 400..450 {
            let far = std::array::from_fn(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                (seed as i32 as f32 / 2147483648.) * 0.25
            });
            let local: [f32; FRAME] =
                std::array::from_fn(|j| 0.11 * (std::f32::consts::TAU * j as f32 / 48.).sin());
            let mut near = std::array::from_fn(|j| history[i % 3][j] * 0.35 + local[j]);
            history[i % 3] = far;
            echo.apply(&mut near, &far, 0);
            for (x, y) in near.into_iter().zip(local) {
                correlation += x * y;
                energy += y * y;
            }
        }
        assert!(correlation / energy > 0.65);
        let mut quiet = [0.; FRAME];
        echo.apply(&mut quiet, &[0.; FRAME], 1);
        assert_eq!(quiet, [0.; FRAME]);
    }
}
