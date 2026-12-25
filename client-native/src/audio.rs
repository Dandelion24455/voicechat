//! All samples between the devices and Opus are mono f32 at 48 kHz.
use crate::cli::Devices;
use anyhow::{Context, Result, ensure};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{
    Device, FromSample, SampleFormat, SampleRate, SizedSample, Stream, StreamConfig,
    SupportedStreamConfig,
};
use std::collections::{HashMap, VecDeque};
use std::io::{BufWriter, Write};
use std::num::NonZeroUsize;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU8, Ordering},
};
use str0m::media::Mid;

pub const FRAME: usize = 960;
const LIMIT: usize = 5 * FRAME;
type Samples = VecDeque<f32>;
type Mixer = HashMap<Mid, Samples>;

fn append(q: &mut Samples, samples: impl Iterator<Item = f32>) {
    for v in samples {
        if q.len() == LIMIT {
            q.pop_front();
        }
        q.push_back(v);
    }
}

// Phase uses integer rate units so partial callbacks never accumulate clock drift.
struct Converter {
    from: u32,
    to: u32,
    phase: u32,
    pair: [f32; 2],
}

impl Converter {
    fn new(from: u32, to: u32) -> Self {
        Self {
            from,
            to,
            phase: to,
            pair: [0.; 2],
        }
    }

    fn next(&mut self, mut read: impl FnMut() -> Option<f32>) -> Option<f32> {
        if self.from == self.to {
            return read();
        }
        while self.phase >= self.to {
            let x = read()?;
            self.pair = [self.pair[1], x];
            self.phase -= self.to;
        }
        let [a, b] = self.pair;
        let out = a + (b - a) * (self.phase as f32 / self.to as f32);
        self.phase += self.from;
        Some(out)
    }
}

fn render<T: SizedSample + FromSample<f32>>(
    peers: &mut Mixer,
    output: &mut [T],
    channels: usize,
    rate: &mut Converter,
    volume: u8,
) {
    let gain = volume as f32 / 100.;
    for frame in output.chunks_exact_mut(channels) {
        let value = rate
            .next(|| Some(peers.values_mut().filter_map(|q| q.pop_front()).sum()))
            .unwrap();
        frame.fill(T::from_sample((value * gain).clamp(-1., 1.)));
    }
}

pub fn list_devices() -> Result<()> {
    let host = cpal::default_host();
    println!("Audio backend: {}", host.id().name());
    for input in [true, false] {
        let devices = if input {
            host.input_devices()
        } else {
            host.output_devices()
        }?;
        let label = if input { "--input" } else { "--output" };
        let mut devices = devices.peekable();
        if devices.peek().is_none() {
            println!("{label}  no available devices");
        }
        for (i, device) in devices.enumerate() {
            let name = device.name().unwrap_or_else(|_| "unknown".to_owned());
            println!("{label} {}  {name}", i + 1);
        }
    }
    Ok(())
}

fn select_device(host: &cpal::Host, input: bool, number: Option<NonZeroUsize>) -> Result<Device> {
    let kind = if input {
        "microphone"
    } else {
        "playback device"
    };
    if let Some(index) = number {
        let mut list = if input {
            host.input_devices()
        } else {
            host.output_devices()
        }?;
        return list
            .nth(index.get() - 1)
            .with_context(|| format!("no {kind} #{index}, check --devices"));
    }
    if input {
        host.default_input_device()
    } else {
        host.default_output_device()
    }
    .with_context(|| format!("no default {kind}"))
}

fn config(device: &Device, input: bool) -> Result<SupportedStreamConfig> {
    let configs: Vec<_> = if input {
        device.supported_input_configs()?.collect()
    } else {
        device.supported_output_configs()?.collect()
    };
    for hz in [48000, 44100] {
        if let Some(range) = configs
            .iter()
            .filter(|c| {
                matches!(
                    c.sample_format(),
                    SampleFormat::F32 | SampleFormat::I16 | SampleFormat::U16
                ) && c.min_sample_rate().0 <= hz
                    && c.max_sample_rate().0 >= hz
            })
            .min_by_key(|c| (c.channels(), c.sample_format() != SampleFormat::F32))
        {
            return Ok(range.with_sample_rate(SampleRate(hz)));
        }
    }
    // WASAPI can expose only the device mix format (e.g. a hands-free headset).
    let fallback = if input {
        device.default_input_config()
    } else {
        device.default_output_config()
    }?;
    ensure!(
        (8000..=96000).contains(&fallback.sample_rate().0)
            && matches!(
                fallback.sample_format(),
                SampleFormat::F32 | SampleFormat::I16 | SampleFormat::U16
            ),
        "unsupported device format: {fallback:?}"
    );
    Ok(fallback)
}

struct Capture {
    queue: Samples,
    muted: bool,
    epoch: u64,
}

#[derive(Clone)]
pub struct Controls {
    capture: Arc<Mutex<Capture>>,
    volume: Arc<AtomicU8>,
    mixer: Arc<Mutex<Mixer>>,
}

impl Controls {
    pub(crate) fn new(muted: bool) -> Self {
        Self {
            capture: Arc::new(Mutex::new(Capture {
                queue: Samples::with_capacity(LIMIT),
                muted,
                epoch: 0,
            })),
            volume: Arc::new(AtomicU8::new(100)),
            mixer: Arc::new(Mutex::new(Mixer::new())),
        }
    }

    pub fn muted(&self) -> bool {
        self.capture.lock().unwrap().muted
    }

    pub fn toggle(&self) -> bool {
        let mut c = self.capture.lock().unwrap();
        c.queue.clear();
        c.epoch += 1;
        c.muted = !c.muted;
        c.muted
    }

    pub fn set_volume(&self, volume: u8) {
        self.volume.store(volume, Ordering::Relaxed);
    }

    // Earcon goes directly to local playback, never to the encoder. Build it
    // before taking the mixer lock so the audio callback is not held up.
    #[cfg(windows)]
    pub fn toggle_with_cue(&self) {
        let muted = self.toggle();
        let notes = if muted { [740., 494.] } else { [494., 740.] };
        let cue: Samples = notes
            .into_iter()
            .flat_map(|hz| {
                (0..1920).map(move |i| {
                    let t = i as f32 / 48000.;
                    let fade = (std::f32::consts::PI * i as f32 / 1920.).sin();
                    0.045 * fade * (std::f32::consts::TAU * hz * t).sin()
                })
            })
            .collect();
        self.mixer.lock().unwrap().insert("puffcue".into(), cue);
    }
}

fn input_stream<T: SizedSample>(
    mic: &Device,
    config: &StreamConfig,
    controls: Controls,
) -> Result<Stream>
where
    f32: FromSample<T>,
{
    let channels = config.channels as usize;
    let hz = config.sample_rate.0;
    let mut rate = Converter::new(hz, 48000);
    let mut epoch = 0;
    Ok(mic.build_input_stream(
        config,
        move |data: &[T], _| {
            let Ok(mut c) = controls.capture.try_lock() else {
                return;
            };
            if c.muted {
                return;
            }
            if epoch != c.epoch {
                rate = Converter::new(hz, 48000);
                epoch = c.epoch;
            }
            let mut mono = data.chunks_exact(channels).map(|frame| {
                frame.iter().map(|&x| f32::from_sample_(x)).sum::<f32>() / channels as f32
            });
            append(
                &mut c.queue,
                std::iter::from_fn(|| rate.next(|| mono.next())),
            );
        },
        |e| eprintln!("input error: {e}"),
        None,
    )?)
}

fn output_stream<T: SizedSample + FromSample<f32>>(
    speaker: &Device,
    config: &StreamConfig,
    mixer: Arc<Mutex<Mixer>>,
    volume: Arc<AtomicU8>,
) -> Result<Stream> {
    let channels = config.channels as usize;
    let mut rate = Converter::new(48000, config.sample_rate.0);
    Ok(speaker.build_output_stream(
        config,
        move |data: &mut [T], _| {
            if let Ok(mut peers) = mixer.try_lock() {
                render(
                    &mut peers,
                    data,
                    channels,
                    &mut rate,
                    volume.load(Ordering::Relaxed),
                );
            } else {
                data.fill(T::EQUILIBRIUM);
            }
        },
        |e| eprintln!("output error: {e}"),
        None,
    )?)
}

struct Probe {
    input: Vec<f32>,
    cursor: usize,
    output: BufWriter<std::fs::File>,
}

pub struct Audio {
    controls: Controls,
    mixer: Arc<Mutex<Mixer>>,
    _streams: Option<(Stream, Stream)>,
    probe: Option<Probe>,
}

impl Audio {
    pub fn open(files: Option<(String, String)>, muted: bool, devices: Devices) -> Result<Self> {
        let controls = Controls::new(muted);
        let mixer = controls.mixer.clone();
        let mut result = Self {
            controls: controls.clone(),
            mixer: mixer.clone(),
            _streams: None,
            probe: None,
        };
        if let Some((input, output)) = files {
            let raw = std::fs::read(input)?;
            ensure!(!raw.is_empty() && raw.len() % 2 == 0, "expected s16le PCM");
            let input = raw
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&v| i16::from_le_bytes(v) as f32 / 32768.)
                .collect();
            let output = BufWriter::new(std::fs::File::create_new(output)?);
            result.probe = Some(Probe {
                input,
                cursor: 0,
                output,
            });
            return Ok(result);
        }
        let host = cpal::default_host();
        let mic = select_device(&host, true, devices.input)?;
        let speaker = select_device(&host, false, devices.output)?;
        eprintln!(
            "microphone: {} | playback: {}",
            mic.name().unwrap_or_default(),
            speaker.name().unwrap_or_default()
        );
        let ic = config(&mic, true)?;
        let oc = config(&speaker, false)?;
        eprintln!(
            "input: {} Hz {:?} | output: {} Hz {:?}",
            ic.sample_rate().0,
            ic.sample_format(),
            oc.sample_rate().0,
            oc.sample_format()
        );
        let input = match ic.sample_format() {
            SampleFormat::F32 => input_stream::<f32>(&mic, &ic.config(), controls.clone()),
            SampleFormat::I16 => input_stream::<i16>(&mic, &ic.config(), controls.clone()),
            SampleFormat::U16 => input_stream::<u16>(&mic, &ic.config(), controls.clone()),
            _ => unreachable!(),
        }?;
        let output = match oc.sample_format() {
            SampleFormat::F32 => {
                output_stream::<f32>(&speaker, &oc.config(), mixer, controls.volume)
            }
            SampleFormat::I16 => {
                output_stream::<i16>(&speaker, &oc.config(), mixer, controls.volume)
            }
            SampleFormat::U16 => {
                output_stream::<u16>(&speaker, &oc.config(), mixer, controls.volume)
            }
            _ => unreachable!(),
        }?;
        output.play()?;
        input.play()?;
        result._streams = Some((input, output));
        Ok(result)
    }

    pub async fn check(devices: Devices) -> Result<()> {
        let mut audio = Self::open(None, false, devices)?;
        eprintln!("Local only. Listen for two quiet tones, then speak into the microphone.");
        let mut timer = tokio::time::interval(std::time::Duration::from_millis(20));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut peak = 0f32;
        let mut overall = 0f32;
        let mut capture_seen = false;
        let mut tone = [0f32; FRAME];
        let started = std::time::Instant::now();
        for frame in 0..250 {
            timer.tick().await;
            if matches!(frame, 10..=19 | 30..=39) {
                let hz = if frame < 20 { 500.0 } else { 700.0 };
                for (i, sample) in tone.iter_mut().enumerate() {
                    *sample = 0.04 * (std::f32::consts::TAU * hz * i as f32 / 48000.).sin();
                }
                audio.push("test".into(), &tone);
            }
            capture_seen |= !audio.controls.capture.lock().unwrap().queue.is_empty();
            let samples = audio.frame()?;
            if frame >= 50 {
                for x in samples {
                    peak = peak.max(x.abs());
                }
                if frame % 50 == 49 {
                    eprintln!(
                        "microphone peak: {:.1} dBFS",
                        20. * peak.max(0.000001).log10()
                    );
                    overall = overall.max(peak);
                    peak = 0.;
                }
            }
        }
        let elapsed = started.elapsed().as_secs_f64();
        eprintln!("audio timer: {:.1} ticks/s (target 50)", 249. / elapsed);
        ensure!(
            capture_seen,
            "no microphone callbacks, check device and microphone permissions"
        );
        ensure!(
            audio.mixer.lock().unwrap().values().all(Samples::is_empty),
            "playback queue not drained"
        );
        ensure!(
            overall > 0.00001,
            "microphone silent, check mute, volume and device selection"
        );
        eprintln!(
            "Input signal detected and output queue drained. Confirm the tones were audible."
        );
        Ok(())
    }

    pub fn controls(&self) -> Controls {
        self.controls.clone()
    }

    pub fn reset(&self) {
        let mut c = self.controls.capture.lock().unwrap();
        c.queue.clear();
        c.epoch += 1;
        self.mixer.lock().unwrap().clear();
    }

    pub fn frame(&mut self) -> Result<[f32; FRAME]> {
        let mut buf = [0.; FRAME];
        if let Some(p) = self.probe.as_mut() {
            render(
                &mut self.mixer.lock().unwrap(),
                &mut buf,
                1,
                &mut Converter::new(48000, 48000),
                self.controls.volume.load(Ordering::Relaxed),
            );
            let mut bytes = [0; FRAME * 2];
            for (b, sample) in bytes.as_chunks_mut::<2>().0.iter_mut().zip(buf.iter()) {
                *b = ((*sample * 32767.) as i16).to_le_bytes();
            }
            p.output.write_all(&bytes)?;
            let muted = self.controls.muted();
            for x in &mut buf {
                *x = if muted { 0. } else { p.input[p.cursor] };
                p.cursor = (p.cursor + 1) % p.input.len();
            }
        } else {
            let mut c = self.controls.capture.lock().unwrap();
            for x in &mut buf {
                *x = c.queue.pop_front().unwrap_or_default();
            }
        }
        Ok(buf)
    }

    pub fn push(&self, mid: Mid, pcm: &[f32]) {
        let mut mixer = self.mixer.lock().unwrap();
        let q = mixer
            .entry(mid)
            .or_insert_with(|| Samples::with_capacity(LIMIT));
        append(q, pcm.iter().copied());
    }

    pub fn remove(&self, mid: Mid) {
        self.mixer.lock().unwrap().remove(&mid);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bound_latency_and_mix() {
        let mut peers = Mixer::new();
        let q = peers.entry("a".into()).or_default();
        append(
            q,
            std::iter::once(-1.).chain(std::iter::repeat_n(0.6, LIMIT)),
        );
        assert_eq!(q.len(), LIMIT);
        peers.insert("b".into(), Samples::from([0.7]));
        let mut out = [0f32; 4];
        render(
            &mut peers,
            &mut out,
            2,
            &mut Converter::new(48000, 48000),
            100,
        );
        assert_eq!(out, [1., 1., 0.6, 0.6]);
    }

    #[test]
    fn resampling_preserves_duration_across_callbacks() {
        for (from, to) in [
            (44100, 48000),
            (48000, 44100),
            (48000, 48000),
            (16000, 48000),
            (48000, 16000),
            (96000, 48000),
        ] {
            let input = vec![0.25; from as usize];
            let mut rate = Converter::new(from, to);
            let mut out = Vec::new();
            for chunk in input.chunks(127) {
                let mut samples = chunk.iter().copied();
                out.extend(std::iter::from_fn(|| rate.next(|| samples.next())));
            }
            assert_eq!(out.len(), to as usize);
            assert!(out[4..].iter().all(|x| *x == 0.25));
        }
    }

    #[test]
    fn mute_clears_capture_and_volume_is_local() {
        let c = Controls::new(false);
        c.capture.lock().unwrap().queue.push_back(0.2);
        assert!(c.toggle());
        c.set_volume(50);
        assert!(!c.toggle());
        assert!(c.capture.lock().unwrap().queue.is_empty());
        let mut peers = Mixer::from([("a".into(), Samples::from([0.5]))]);
        let mut out = [0i16; 2];
        render(
            &mut peers,
            &mut out,
            2,
            &mut Converter::new(48000, 48000),
            c.volume.load(Ordering::Relaxed),
        );
        assert_eq!(out, [8192, 8192]);
    }

    #[cfg(windows)]
    #[test]
    fn earcons_only_reach_playback() {
        let c = Controls::new(true);
        c.toggle_with_cue();
        assert!(!c.muted());
        assert!(c.capture.lock().unwrap().queue.is_empty());
        let opening = c.mixer.lock().unwrap()[&Mid::from("puffcue")].clone();
        c.toggle_with_cue();
        assert!(c.muted());
        assert_ne!(opening, c.mixer.lock().unwrap()[&Mid::from("puffcue")]);
        assert!(opening.len() <= LIMIT);
    }
}
