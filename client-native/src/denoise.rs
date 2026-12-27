//! Local, send-only RNNoise stage. Never called on the device callback thread.
mod dynamics;
pub mod echo;
use crate::audio::FRAME;
use std::{ffi::c_void, ptr::NonNull, sync::OnceLock};

const BLOCK: usize = 480;
const _: () = assert!(FRAME == 2 * BLOCK);

unsafe extern "C" {
    fn puff_rnnoise_prepare() -> i32;
    fn rnnoise_get_frame_size() -> i32;
    fn rnnoise_create(model: *mut c_void) -> *mut c_void;
    fn rnnoise_process_frame(state: *mut c_void, output: *mut f32, input: *const f32) -> f32;
    fn rnnoise_destroy(state: *mut c_void);
}

struct Model(NonNull<c_void>, dynamics::Dynamics);

impl Model {
    fn new() -> Option<Self> {
        static READY: OnceLock<bool> = OnceLock::new();
        // SAFETY: serialize the upstream lazy FFT table setup before sharing the tables.
        if !READY.get_or_init(|| unsafe {
            rnnoise_get_frame_size() == BLOCK as i32 && puff_rnnoise_prepare() == 1
        }) {
            return None;
        }
        // SAFETY: null selects the built-in model. Each stream owns exactly one state.
        NonNull::new(unsafe { rnnoise_create(std::ptr::null_mut()) })
            .map(|ptr| Self(ptr, Default::default()))
    }

    fn block(&mut self, pcm: &mut [f32; BLOCK]) {
        // Xiph's API accepts floats in signed 16-bit PCM units, including in-place use.
        for x in pcm.iter_mut() {
            *x = if x.is_finite() {
                x.clamp(-1., 1.) * 32768.
            } else {
                0.
            };
        }
        let data = pcm.as_mut_ptr();
        // SAFETY: the array has exactly the verified frame length and exclusive access.
        let probability = unsafe { rnnoise_process_frame(self.0.as_ptr(), data, data) };
        for x in pcm.iter_mut() {
            *x = if x.is_finite() {
                (*x / 32768.).clamp(-1., 1.)
            } else {
                0.
            };
        }
        self.1.apply(pcm, probability);
    }
}
impl Drop for Model {
    fn drop(&mut self) {
        // SAFETY: this pointer was returned by rnnoise_create and is never shared.
        unsafe { rnnoise_destroy(self.0.as_ptr()) }
    }
}

#[derive(Default)]
pub struct SendFilter {
    state: Option<Model>,
    epoch: u64,
}

impl SendFilter {
    // A new epoch covers rapid mute/unmute or mode changes between two ticks.
    // false means initialization failed, leaving raw PCM untouched.
    pub fn process(
        &mut self,
        pcm: &mut [f32; FRAME],
        epoch: u64,
        muted: bool,
        enabled: bool,
    ) -> bool {
        if self.epoch != epoch || muted || !enabled {
            self.state = None;
            self.epoch = epoch;
        }
        if muted {
            pcm.fill(0.);
            return true;
        }
        if !enabled {
            return true;
        }
        if self.state.is_none() {
            self.state = Model::new();
        }
        let Some(model) = self.state.as_mut() else {
            return false;
        };
        for block in pcm.as_chunks_mut::<BLOCK>().0 {
            model.block(block);
        }
        true
    }
}

#[cfg(test)]
mod quality;
#[cfg(test)]
mod tests {
    use super::*;
    fn tone() -> [f32; FRAME] {
        std::array::from_fn(|i| 0.3 * (i as f32 * 0.044).sin())
    }

    #[test]
    fn two_blocks_keep_history_and_bypass_is_exact() {
        let mut reference = Model::new().unwrap();
        let mut filter = SendFilter::default();
        let mut pcm = tone();
        assert!(filter.process(&mut pcm, 0, false, false));
        assert_eq!(pcm, tone());
        assert!(filter.state.is_none());
        for _ in 0..5 {
            let mut actual = tone();
            let mut expected = actual;
            for block in expected.as_chunks_mut::<BLOCK>().0 {
                reference.block(block);
            }
            assert!(filter.process(&mut actual, 1, false, true));
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn mute_recovery_and_mode_changes_clear_overlap() {
        let mut f = SendFilter::default();
        for (epoch, muted, on) in [(1, true, true), (2, false, false), (3, false, true)] {
            assert!(f.process(&mut tone(), 0, false, true));
            let mut pcm = if muted { tone() } else { [0.; FRAME] };
            assert!(f.process(&mut pcm, epoch, muted, on));
            assert_eq!(pcm, [0.; FRAME]);
            assert!(f.process(&mut pcm, epoch + 1, false, true));
            assert_eq!(pcm, [0.; FRAME]);
        }
    }

    #[test]
    fn non_finite_and_excessive_input_is_bounded() {
        let mut f = SendFilter::default();
        for _ in 0..8 {
            let mut pcm = std::array::from_fn(|i| [f32::NAN, f32::INFINITY, -8., 7.][i % 4]);
            assert!(f.process(&mut pcm, 0, false, true));
            assert!(pcm.iter().all(|x| x.is_finite() && x.abs() <= 1.));
        }
    }
}
