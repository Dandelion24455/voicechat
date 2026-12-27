//! Offline A/B. All input is generated in memory or read from a local synthetic fixture.
use super::*;
use opus::{Channels, Decoder};
use std::time::Instant;

const HZ: usize = 48000;
fn noise(n: usize) -> Vec<f32> {
    let mut seed = 1337u32;
    let mut fan = 0.;
    (0..n)
        .map(|i| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let white = (seed as i32) as f32 / 2147483648.;
            fan = 0.93 * fan + 0.07 * white;
            let hum = 0.012 * (i as f32 * std::f32::consts::TAU * 120. / HZ as f32).sin();
            let key = if (2 * HZ..8 * HZ).contains(&i) {
                0.17 * (-((i % 6353) as f32) / 125.).exp() * white
            } else {
                0.
            };
            0.07 * fan + hum + key
        })
        .collect()
}

fn round_trip(input: &[f32], on: bool) -> Vec<f32> {
    let mut encoder = crate::voice_encoder().unwrap();
    let mut decoder = Decoder::new(48000, Channels::Mono).unwrap();
    let mut filter = SendFilter::default();
    let mut result = vec![0.; input.len()];
    let mut packet = [0u8; 1500];
    let mut times = Vec::new();
    for (chunk, out) in input
        .as_chunks::<FRAME>()
        .0
        .iter()
        .zip(result.as_chunks_mut::<FRAME>().0.iter_mut())
    {
        let mut pcm = *chunk;
        let start = Instant::now();
        assert!(filter.process(&mut pcm, 0, false, on));
        times.push(start.elapsed().as_nanos());
        if !on {
            assert_eq!(pcm.as_slice(), chunk);
        }
        let n = encoder.encode_float(&pcm, &mut packet).unwrap();
        assert_eq!(
            decoder.decode_float(&packet[..n], out, false).unwrap(),
            FRAME
        );
    }
    times.sort_unstable();
    eprintln!(
        "rnnoise={on} frames={} p50={} ns p95={} ns",
        times.len(),
        times[times.len() / 2],
        times[times.len() * 95 / 100]
    );
    result
}

fn db(slice: &[f32]) -> f64 {
    10. * (slice.iter().map(|&x| f64::from(x).powi(2)).sum::<f64>() / slice.len() as f64)
        .max(1e-16)
        .log10()
}

#[test]
fn synthetic_noise_after_opus() {
    let input = noise(4 * HZ);
    let raw = round_trip(&input, false);
    let clean = round_trip(&input, true);
    let steady = HZ..2 * HZ;
    let keys = 2 * HZ + 1000..4 * HZ;
    for r in [steady.clone(), keys] {
        eprintln!(
            "noise RMS {:.2} -> {:.2} dBFS",
            db(&raw[r.clone()]),
            db(&clean[r])
        );
    }
    assert!(db(&raw[steady.clone()]) - db(&clean[steady]) > 3.);
}

#[test]
#[ignore = "requires local synthetic speech, see BENCHMARK.md"]
fn speech_comparison() {
    let raw = std::fs::read(std::env::var_os("PUFF_TTS_PCM").expect("set PUFF_TTS_PCM")).unwrap();
    let voice: Vec<_> = raw
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&b| i16::from_le_bytes(b) as f32 / 32768.)
        .collect();
    let peak = voice.iter().map(|x| x.abs()).fold(0f32, f32::max);
    assert!(peak > 0.01 && voice.len() <= 3 * HZ);
    let mut input = noise(16 * HZ);
    for (start, level) in [(3, 0.5), (6, 0.12), (9, 0.97), (12, 0.12)] {
        for (dst, &v) in input[start * HZ..].iter_mut().zip(&voice) {
            *dst = (*dst + level * v / peak).clamp(-1., 1.);
        }
    }
    let a = round_trip(&input, false);
    let b = round_trip(&input, true);
    let r = 9 * HZ..12 * HZ;
    let lag = (0..=FRAME)
        .map(|d| {
            let dot = a[r.clone()]
                .iter()
                .zip(&b[r.start + d..])
                .step_by(4)
                .map(|(x, y)| x * y)
                .sum::<f32>();
            (d, dot)
        })
        .max_by(|x, y| x.1.total_cmp(&y.1))
        .unwrap()
        .0;
    eprintln!("decoded offset: {lag} samples");
    assert!(lag <= 480 + 24, "more than 10.5 ms added by enhancement");
    for (i, j) in [(1, 2), (2, 3), (3, 6), (6, 9), (9, 12), (12, 15)] {
        let r = i * HZ..j * HZ;
        eprintln!(
            "{i}-{j}s RMS {:.2} -> {:.2} dBFS",
            db(&a[r.clone()]),
            db(&b[r.start + lag..r.end + lag])
        );
    }
    assert!(b.iter().all(|x| x.is_finite()));
    assert!(db(&b[r]) > -45.);
}
