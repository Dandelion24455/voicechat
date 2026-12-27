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
mod playout;
use playout::Track;
type Mixer = HashMap<Mid, Track>;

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
    primed: bool,
}

impl Converter {
    fn new(from: u32, to: u32) -> Self {
        Self {
            from,
            to,
            phase: to,
            pair: [0.; 2],
            primed: false,
        }
    }

    fn next(&mut self, mut read: impl FnMut() -> Option<f32>) -> Option<f32> {
        if self.from == self.to {
            return read();
        }
        while self.phase >= self.to {
            let x = read()?;
            // Seed both taps with the first sample, including after a mute/reset.
            self.pair = [if self.primed { self.pair[1] } else { x }, x];
            self.primed = true;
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
    mut reference: Option<&mut Samples>,
) {
    let gain = volume as f32 / 100.;
    for frame in output.chunks_exact_mut(channels) {
        let value = rate
            .next(|| {
                let mix: f32 = peers.values_mut().filter_map(|q| q.pcm.pop_front()).sum();
                // Tap one sample per consumed 48 kHz input, before device resampling.
                if let Some(q) = reference.as_deref_mut() {
                    if q.len() == 2 * FRAME {
                        q.pop_front();
                    }
                    q.push_back((mix * gain).clamp(-1., 1.));
                }
                Some(mix)
            })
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
        device
            .supported_input_configs()
            .into_iter()
            .flatten()
            .collect()
    } else {
        device
            .supported_output_configs()
            .into_iter()
            .flatten()
            .collect()
    };
    for hz in [48000, 44100] {
        if let Some(range) = configs
            .iter()
            .filter(|c| {
                matches!(
                    c.sample_format(),
                    SampleFormat::F32
                        | SampleFormat::I16
                        | SampleFormat::U16
                        | SampleFormat::U8
                        | SampleFormat::I32
                        | SampleFormat::I64
                ) && c.channels() > 0
                    && c.min_sample_rate().0 <= hz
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
        (8000..=192000).contains(&fallback.sample_rate().0)
            && fallback.channels() > 0
            && matches!(
                fallback.sample_format(),
                SampleFormat::F32
                    | SampleFormat::I16
                    | SampleFormat::U16
                    | SampleFormat::U8
                    | SampleFormat::I32
                    | SampleFormat::I64
            ),
        "unsupported device format: {fallback:?}"
    );
    Ok(fallback)
}

struct Capture {
    queue: Samples,
    muted: bool,
    denoise: bool,
    epoch: u64,
}

#[derive(Clone)]
pub struct Controls {
    capture: Arc<Mutex<Capture>>,
    reference: Option<Arc<Mutex<Samples>>>,
    recovering: Arc<std::sync::atomic::AtomicBool>,
    volume: Arc<AtomicU8>,
    mixer: Arc<Mutex<Mixer>>,
}

impl Controls {
    pub(crate) fn new(muted: bool) -> Self {
        Self {
            recovering: Default::default(),
            reference: None,
            capture: Arc::new(Mutex::new(Capture {
                queue: Samples::with_capacity(LIMIT),
                muted,
                epoch: 0,
                denoise: false,
            })),
            volume: Arc::new(AtomicU8::new(100)),
            mixer: Arc::new(Mutex::new(Mixer::new())),
        }
    }

    fn clear_reference(&self) {
        if let Some(q) = &self.reference {
            q.lock().unwrap().clear();
        }
    }
    fn disconnect(&self) {
        self.clear_reference();
        let mut c = self.capture.lock().unwrap();
        c.muted = true;
        c.queue.clear();
        c.epoch += 1;
        self.mixer.lock().unwrap().clear();
    }
    pub fn set_denoise(&self, enabled: bool) {
        let mut c = self.capture.lock().unwrap();
        if c.denoise != enabled {
            c.denoise = enabled;
            c.epoch += 1;
        }
    }
    pub fn denoise(&self) -> bool {
        self.capture.lock().unwrap().denoise
    }

    pub fn muted(&self) -> bool {
        self.capture.lock().unwrap().muted
    }

    pub fn toggle(&self) -> bool {
        self.clear_reference();
        let mut c = self.capture.lock().unwrap();
        c.queue.clear();
        c.epoch += 1;
        c.muted = self.recovering.load(Ordering::Acquire) || !c.muted;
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
        self.mixer
            .lock()
            .unwrap()
            .insert("puffcue".into(), cue.into());
    }
}

fn input_stream<T: SizedSample>(
    mic: &Device,
    config: &StreamConfig,
    controls: Controls,
    pulse: Arc<Pulse>,
) -> Result<Stream>
where
    f32: FromSample<T>,
{
    let error = pulse.clone();
    let channels = config.channels as usize;
    let hz = config.sample_rate.0;
    let mut rate = Converter::new(hz, 48000);
    let mut epoch = 0;
    Ok(mic.build_input_stream(
        config,
        move |data: &[T], _| {
            pulse.mark(Pulse::INPUT);
            let Ok(mut c) = controls.capture.try_lock() else {
                return;
            };
            if c.muted || controls.recovering.load(Ordering::Acquire) {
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
        move |_| error.mark(Pulse::ERROR),
        None,
    )?)
}

fn output_stream<T: SizedSample + FromSample<f32>>(
    speaker: &Device,
    config: &StreamConfig,
    mixer: Arc<Mutex<Mixer>>,
    volume: Arc<AtomicU8>,
    reference: Option<Arc<Mutex<Samples>>>,
    pulse: Arc<Pulse>,
) -> Result<Stream> {
    let error = pulse.clone();
    let channels = config.channels as usize;
    let mut rate = Converter::new(48000, config.sample_rate.0);
    Ok(speaker.build_output_stream(
        config,
        move |data: &mut [T], _| {
            pulse.mark(Pulse::OUTPUT);
            if let Ok(mut peers) = mixer.try_lock() {
                let mut tap = reference.as_ref().and_then(|q| q.try_lock().ok());
                render(
                    &mut peers,
                    data,
                    channels,
                    &mut rate,
                    volume.load(Ordering::Relaxed),
                    tap.as_deref_mut(),
                );
            } else {
                data.fill(T::EQUILIBRIUM);
            }
        },
        move |_| error.mark(Pulse::ERROR),
        None,
    )?)
}

// Each stream pair owns its flags. Delayed callbacks cannot affect a replacement.
#[derive(Default)]
struct Pulse(AtomicU8);
impl Pulse {
    const INPUT: u8 = 1;
    const OUTPUT: u8 = 2;
    const ERROR: u8 = 4;
    fn mark(&self, bit: u8) {
        self.0.fetch_or(bit, Ordering::Relaxed);
    }
}

#[derive(Default)]
struct Watch {
    seen: u8,
    ticks: u8,
}
impl Watch {
    fn failed(&mut self, pulse: &Pulse) -> bool {
        self.seen |= pulse.0.swap(0, Ordering::Relaxed);
        if self.seen & Pulse::ERROR != 0 {
            return true;
        }
        self.ticks += 1;
        if self.ticks < 6 {
            return false;
        }
        let stalled = self.seen != (Pulse::INPUT | Pulse::OUTPUT);
        *self = Self::default();
        stalled
    }
}

struct DeviceThread {
    stop: std::sync::mpsc::Sender<()>,
    task: Option<std::thread::JoinHandle<()>>,
}
impl Drop for DeviceThread {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(t) = self.task.take() {
            let _ = t.join();
        }
    }
}

type Names = [Option<String>; 2];
fn reopen(input: bool, name: &Option<String>) -> Result<Device> {
    let host = cpal::default_host();
    let Some(name) = name else {
        return select_device(&host, input, None);
    };
    let list = if input {
        host.input_devices()?
    } else {
        host.output_devices()?
    };
    let mut matches = list.filter(|d| d.name().as_ref().ok() == Some(name));
    let device = matches.next().context("selected device disconnected")?;
    ensure!(matches.next().is_none(), "ambiguous audio device");
    Ok(device)
}

fn maintain_streams<T>(
    mut streams: T,
    mut pulse: Arc<Pulse>,
    controls: &Controls,
    mut wait: impl FnMut(std::time::Duration) -> bool,
    mut open: impl FnMut(Arc<Pulse>) -> Result<T>,
) {
    use std::time::Duration;
    let state = &controls.recovering;
    let mut watch = Watch::default();
    while wait(Duration::from_millis(500)) {
        if !watch.failed(&pulse) {
            if state.load(Ordering::Acquire)
                && (watch.ticks == 0 || watch.seen == (Pulse::INPUT | Pulse::OUTPUT))
            {
                controls.disconnect();
                state.store(false, Ordering::Release);
                eprintln!("audio restored; microphone muted");
            }
            continue;
        }
        state.store(true, Ordering::Release);
        controls.disconnect();
        drop(streams);
        eprintln!("audio interrupted; reopening muted");
        let mut delay = 1;
        loop {
            if !wait(Duration::from_secs(delay)) {
                return;
            }
            pulse = Arc::new(Pulse::default());
            let attempt = open(pulse.clone());
            if let Ok(pair) = attempt {
                streams = pair;
                watch = Watch::default();
                break;
            }
            delay = (delay * 2).min(5);
        }
    }
}
impl DeviceThread {
    fn start(devices: Devices, controls: Controls) -> Result<Self> {
        use std::sync::mpsc;

        let (stop, rx) = mpsc::channel();
        let (init, ready) = mpsc::sync_channel(1);

        let task = std::thread::Builder::new()
            .name("puff-devices".into())
            .spawn(move || {
                let pulse = Arc::new(Pulse::default());
                let first = (|| -> Result<((Stream, Stream), Names)> {
                    let host = cpal::default_host();
                    let mic = select_device(&host, true, devices.input)?;
                    let speaker = select_device(&host, false, devices.output)?;
                    let names = [
                        devices.input.map(|_| mic.name()).transpose()?,
                        devices.output.map(|_| speaker.name()).transpose()?,
                    ];
                    Ok((
                        open_streams(mic, speaker, controls.clone(), pulse.clone())?,
                        names,
                    ))
                })();
                let (streams, names) = match first {
                    Ok(pair) => pair,
                    Err(e) => {
                        let _ = init.send(Err(e));
                        return;
                    }
                };
                if init.send(Ok(())).is_err() {
                    return;
                }
                maintain_streams(
                    streams,
                    pulse,
                    &controls,
                    |duration| {
                        matches!(
                            rx.recv_timeout(duration),
                            Err(mpsc::RecvTimeoutError::Timeout)
                        )
                    },
                    |pulse| {
                        open_streams(
                            reopen(true, &names[0])?,
                            reopen(false, &names[1])?,
                            controls.clone(),
                            pulse,
                        )
                    },
                );
            })?;
        let owner = Self {
            stop,
            task: Some(task),
        };
        ready.recv()??;
        Ok(owner)
    }
}
fn open_streams(
    mic: Device,
    speaker: Device,
    controls: Controls,
    pulse: Arc<Pulse>,
) -> Result<(Stream, Stream)> {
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
    let mixer = controls.mixer.clone();
    let input = match ic.sample_format() {
        SampleFormat::F32 => {
            input_stream::<f32>(&mic, &ic.config(), controls.clone(), pulse.clone())
        }
        SampleFormat::I16 => {
            input_stream::<i16>(&mic, &ic.config(), controls.clone(), pulse.clone())
        }
        SampleFormat::U16 => {
            input_stream::<u16>(&mic, &ic.config(), controls.clone(), pulse.clone())
        }
        SampleFormat::U8 => input_stream::<u8>(&mic, &ic.config(), controls.clone(), pulse.clone()),
        SampleFormat::I32 => {
            input_stream::<i32>(&mic, &ic.config(), controls.clone(), pulse.clone())
        }
        SampleFormat::I64 => {
            input_stream::<i64>(&mic, &ic.config(), controls.clone(), pulse.clone())
        }
        _ => anyhow::bail!("unsupported input format"),
    }?;
    let output = match oc.sample_format() {
        SampleFormat::F32 => output_stream::<f32>(
            &speaker,
            &oc.config(),
            mixer,
            controls.volume,
            controls.reference,
            pulse,
        ),
        SampleFormat::I16 => output_stream::<i16>(
            &speaker,
            &oc.config(),
            mixer,
            controls.volume,
            controls.reference,
            pulse,
        ),
        SampleFormat::U16 => output_stream::<u16>(
            &speaker,
            &oc.config(),
            mixer,
            controls.volume,
            controls.reference,
            pulse,
        ),
        SampleFormat::U8 => output_stream::<u8>(
            &speaker,
            &oc.config(),
            mixer,
            controls.volume,
            controls.reference,
            pulse,
        ),
        SampleFormat::I32 => output_stream::<i32>(
            &speaker,
            &oc.config(),
            mixer,
            controls.volume,
            controls.reference,
            pulse,
        ),
        SampleFormat::I64 => output_stream::<i64>(
            &speaker,
            &oc.config(),
            mixer,
            controls.volume,
            controls.reference,
            pulse,
        ),
        _ => anyhow::bail!("unsupported output format"),
    }?;
    output.play()?;
    input.play()?;
    Ok((input, output))
}
struct Probe {
    input: Vec<f32>,
    cursor: usize,
    output: BufWriter<std::fs::File>,
}

pub struct Audio {
    controls: Controls,
    mixer: Arc<Mutex<Mixer>>,
    devices: Option<DeviceThread>,
    probe: Option<Probe>,
    echo: Option<crate::denoise::echo::Echo>,
}

impl Audio {
    pub fn open(
        files: Option<(String, String)>,
        muted: bool,
        devices: Devices,
        aec: bool,
    ) -> Result<Self> {
        let mut controls = Controls::new(muted);
        let echo = if aec {
            controls.reference = Some(Arc::new(Mutex::new(Samples::with_capacity(2 * FRAME))));
            Some(crate::denoise::echo::Echo::new().context("AEC initialization failed")?)
        } else {
            None
        };
        let mixer = controls.mixer.clone();
        let mut result = Self {
            controls: controls.clone(),
            mixer: mixer.clone(),
            devices: None,
            probe: None,
            echo,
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
        result.devices = Some(DeviceThread::start(devices, controls)?);
        Ok(result)
    }

    pub async fn check(devices: Devices) -> Result<()> {
        let mut audio = Self::open(None, false, devices, false)?;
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
            ensure!(!audio.recovering(), "audio device disconnected");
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
            audio
                .mixer
                .lock()
                .unwrap()
                .values()
                .all(|q| q.pcm.is_empty()),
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

    pub fn recovering(&self) -> bool {
        self.controls.recovering.load(Ordering::Acquire)
    }
    pub fn controls(&self) -> Controls {
        self.controls.clone()
    }

    pub fn reset(&self) {
        self.controls.clear_reference();
        let mut c = self.controls.capture.lock().unwrap();
        c.queue.clear();
        c.epoch += 1;
        self.mixer.lock().unwrap().clear();
    }

    pub fn send_frame(
        &mut self,
        filter: &mut crate::denoise::SendFilter,
    ) -> Result<([f32; FRAME], bool)> {
        let (epoch, muted, enabled) = {
            let c = self.controls.capture.lock().unwrap();
            (c.epoch, c.muted || self.recovering(), c.denoise)
        };
        let mut pcm = self.frame()?;
        if !muted && let (Some(echo), Some(queue)) = (&mut self.echo, &self.controls.reference) {
            let mut reference = [0.; FRAME];
            {
                let mut q = queue.lock().unwrap();
                for v in &mut reference {
                    *v = q.pop_front().unwrap_or_default();
                }
            }
            echo.apply(&mut pcm, &reference, epoch);
        }
        // No capture lock during inference. Discard a frame racing mute or recovery.
        let ok = filter.process(&mut pcm, epoch, muted, enabled);
        let mut c = self.controls.capture.lock().unwrap();
        if epoch != c.epoch || c.muted || self.recovering() {
            pcm.fill(0.);
            return Ok((pcm, true));
        }
        if !ok {
            c.denoise = false;
            c.epoch += 1;
        }
        Ok((pcm, ok))
    }

    fn frame(&mut self) -> Result<[f32; FRAME]> {
        ensure!(
            !self
                .devices
                .as_ref()
                .is_some_and(|d| d.task.as_ref().is_some_and(|t| t.is_finished())),
            "audio worker stopped"
        );
        let mut buf = [0.; FRAME];
        if let Some(p) = self.probe.as_mut() {
            render(
                &mut self.mixer.lock().unwrap(),
                &mut buf,
                1,
                &mut Converter::new(48000, 48000),
                self.controls.volume.load(Ordering::Relaxed),
                None,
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
        mixer.entry(mid).or_default().push(pcm);
    }

    // Current maximum across tracks, cumulative counters across active tracks.
    pub fn playback_stats(&self) -> (usize, u64, u64) {
        self.mixer
            .lock()
            .unwrap()
            .values()
            .fold((0, 0, 0), |(depth, quiet, overflow), q| {
                (
                    depth.max(q.pcm.len()),
                    quiet + q.trimmed,
                    overflow + q.overflow,
                )
            })
    }

    pub fn remove(&self, mid: Mid) {
        self.mixer.lock().unwrap().remove(&mid);
    }
}

#[cfg(test)]
pub(crate) struct PlaybackLab {
    audio: Audio,
    legacy: Samples,
    rate: Converter,
    pub empty: [usize; 2],
}

#[cfg(test)]
impl PlaybackLab {
    pub fn new() -> Self {
        let controls = Controls::new(true);
        Self {
            audio: Audio {
                mixer: controls.mixer.clone(),
                controls,
                devices: None,
                probe: None,
                echo: None,
            },
            legacy: Samples::with_capacity(LIMIT),
            rate: Converter::new(48000, 48000),
            empty: [0; 2],
        }
    }

    pub fn receive(&mut self, pcm: &[f32]) {
        self.audio.push("0".into(), pcm);
        append(&mut self.legacy, pcm.iter().copied());
    }

    pub fn tick(&mut self) {
        let mut out = [0f32; FRAME / 2];
        let available = self.audio.playback_stats().0;
        self.empty[0] += out.len().saturating_sub(self.legacy.len());
        self.empty[1] += out.len().saturating_sub(available);
        self.legacy.drain(..self.legacy.len().min(out.len()));
        render(
            &mut self.audio.mixer.lock().unwrap(),
            &mut out,
            1,
            &mut self.rate,
            100,
            None,
        );
        assert!(out.iter().all(|x| x.is_finite()));
    }

    pub fn stats(&self) -> (usize, usize, u64, u64) {
        let (depth, trim, overflow) = self.audio.playback_stats();
        (self.legacy.len() / 48, depth / 48, trim / 48, overflow / 48)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn send_chain_drops_audio_during_recovery_and_resets_on_unmute() {
        let controls = Controls::new(false);
        controls.set_denoise(true);
        let mut audio = Audio {
            controls: controls.clone(),
            mixer: controls.mixer.clone(),
            devices: None,
            probe: None,
            echo: None,
        };
        let mut filter = crate::denoise::SendFilter::default();
        let feed = || {
            controls
                .capture
                .lock()
                .unwrap()
                .queue
                .extend((0..FRAME).map(|i| 0.25 * (i as f32 * 0.1).sin()))
        };
        feed();
        let (out, ok) = audio.send_frame(&mut filter).unwrap();
        assert!(ok && out.iter().any(|x| x.abs() > 0.000001));
        controls.recovering.store(true, Ordering::Release);
        feed();
        assert_eq!(audio.send_frame(&mut filter).unwrap().0, [0.; FRAME]);
        controls.disconnect();
        controls.recovering.store(false, Ordering::Release);
        assert!(controls.muted());
        assert_eq!(audio.send_frame(&mut filter).unwrap().0, [0.; FRAME]);
        assert!(!controls.toggle());
        assert_eq!(audio.send_frame(&mut filter).unwrap().0, [0.; FRAME]);
        feed();
        audio.reset();
        assert_eq!(audio.send_frame(&mut filter).unwrap().0, [0.; FRAME]);
    }
    #[test]
    fn device_recovery_retries_and_requires_both_callbacks() {
        let old = Arc::new(Pulse::default());
        old.mark(Pulse::ERROR);
        let c = Controls::new(false);
        let mut delays = Vec::new();
        let mut attempts = 0;
        maintain_streams(
            (),
            old.clone(),
            &c,
            |dur| {
                delays.push(dur.as_millis());
                assert!(delays.len() <= 6);
                delays.len() < 6
            },
            |new| {
                attempts += 1;
                assert!(c.muted() && c.recovering.load(Ordering::Acquire));
                if attempts < 3 {
                    anyhow::bail!("unplugged");
                }
                old.mark(Pulse::ERROR);
                new.mark(Pulse::INPUT | Pulse::OUTPUT);
                Ok(())
            },
        );
        assert_eq!(delays, [500, 1000, 2000, 4000, 500, 500]);
        assert_eq!(attempts, 3);
        assert!(c.muted() && !c.recovering.load(Ordering::Acquire));
    }

    #[test]
    fn stop_cancels_device_backoff() {
        let p = Arc::new(Pulse::default());
        p.mark(Pulse::ERROR);
        let c = Controls::new(false);
        maintain_streams(
            (),
            p,
            &c,
            |delay| delay.as_millis() == 500,
            |_| panic!("reopened after stop"),
        );
        assert!(c.muted());
    }

    #[test]
    fn watch_detects_errors_and_stalled_callbacks() {
        let mut w = Watch::default();
        let p = Pulse::default();
        for _ in 0..12 {
            p.mark(Pulse::INPUT);
            p.mark(Pulse::OUTPUT);
            assert!(!w.failed(&p));
        }
        for i in 0..6 {
            p.mark(Pulse::OUTPUT);
            assert_eq!(w.failed(&p), i == 5);
        }
        p.mark(Pulse::ERROR);
        assert!(w.failed(&p));
    }
    #[test]
    fn recovery_blocks_capture_until_explicit_unmute() {
        let c = Controls::new(false);
        c.set_volume(65);
        c.capture.lock().unwrap().queue.push_back(1.);
        c.recovering.store(true, Ordering::Release);
        c.disconnect();
        assert!(c.toggle());
        assert!(c.capture.lock().unwrap().queue.is_empty());
        c.recovering.store(false, Ordering::Release);
        assert!(c.muted());
        assert_eq!(c.volume.load(Ordering::Relaxed), 65);
        assert!(!c.toggle());
    }
    #[test]
    fn playback_reference_is_post_volume_mono_and_bounded() {
        let mut m = Mixer::from([("p".into(), Samples::from(vec![0.5; 3 * FRAME]).into())]);
        let mut r = Samples::with_capacity(2 * FRAME);
        let mut out = vec![0_f32; 3 * FRAME * 2];
        render(
            &mut m,
            &mut out,
            2,
            &mut Converter::new(48000, 48000),
            50,
            Some(&mut r),
        );
        assert_eq!(r.len(), 2 * FRAME);
        assert!(r.iter().chain(out.iter()).all(|x| *x == 0.25));
    }

    #[test]
    fn bound_latency_and_mix() {
        let mut peers = Mixer::new();
        let q = &mut peers.entry("a".into()).or_default().pcm;
        append(
            q,
            std::iter::once(-1.).chain(std::iter::repeat_n(0.6, LIMIT)),
        );
        assert_eq!(q.len(), LIMIT);
        peers.insert("b".into(), Samples::from([0.7]).into());
        let mut out = [0f32; 4];
        render(
            &mut peers,
            &mut out,
            2,
            &mut Converter::new(48000, 48000),
            100,
            None,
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
            (192000, 48000),
            (48000, 192000),
            (8000, 48000),
        ] {
            let input = vec![0.25; from as usize];
            let mut rate = Converter::new(from, to);
            let mut out = Vec::new();
            for chunk in input.chunks(127) {
                let mut samples = chunk.iter().copied();
                out.extend(std::iter::from_fn(|| rate.next(|| samples.next())));
            }
            assert_eq!(out.len(), to as usize);
            assert!(out.iter().all(|x| *x == 0.25));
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
        let mut peers = Mixer::from([("a".into(), Samples::from([0.5]).into())]);
        let mut out = [0i16; 2];
        render(
            &mut peers,
            &mut out,
            2,
            &mut Converter::new(48000, 48000),
            c.volume.load(Ordering::Relaxed),
            None,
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
        let opening = c.mixer.lock().unwrap()[&Mid::from("puffcue")].pcm.clone();
        c.toggle_with_cue();
        assert!(c.muted());
        assert_ne!(opening, c.mixer.lock().unwrap()[&Mid::from("puffcue")].pcm);
        assert!(opening.len() <= LIMIT);
    }
}
