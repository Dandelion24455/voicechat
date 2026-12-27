#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

mod api;
mod audio;
mod cli;
mod denoise;
#[cfg(windows)]
mod desktop;
mod rtc;
#[cfg(windows)]
mod win;

use anyhow::{Context, Result, bail, ensure};
use api::{Api, Socket, text};
use audio::Audio;
use futures_util::{SinkExt, StreamExt};
use opus::{Application, Bitrate, Channels, Encoder};
use rtc::Link;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    env,
    time::{Duration, Instant},
};
use tokio::time::{MissedTickBehavior, interval};
use tokio_tungstenite::tungstenite::Message;

async fn send(socket: &mut Socket, value: Value) -> Result<()> {
    tokio::time::timeout(
        Duration::from_secs(5),
        socket.send(Message::Text(value.to_string().into())),
    )
    .await??;
    Ok(())
}

async fn advance(link: &mut Option<Link>) -> Result<()> {
    match link {
        Some(link) => link.advance().await,
        None => std::future::pending().await,
    }
}

// Optional UI notifications run on the audio runtime. Never perform I/O here.
trait Monitor {
    fn ready(&self) {}
    fn denoise_failed(&self) {}
    fn device_state(&self, _recovering: bool) {}
    fn reconnecting(&self) {}
    fn members(&self, _members: &[Value]) {}
    fn speaker(&self, _name: &str) {}
    fn meter(&self, _level: i8) {}
    fn visible(&self) -> bool {
        false
    }
}
impl Monitor for () {}

#[derive(Default)]
struct Call {
    producers: std::collections::HashMap<String, String>,
    ready_at: Option<Instant>,
    pt: u8,
    tx: Option<Link>,
    rx: Option<Link>,
    published: bool,
    pending: HashSet<String>,
    requested: HashSet<String>,
}

fn voice_encoder() -> Result<Encoder> {
    let mut encoder = Encoder::new(48000, Channels::Mono, Application::Voip)?;
    encoder.set_complexity(5)?;
    encoder.set_bitrate(Bitrate::Bits(32000))?;
    encoder.set_inband_fec(true)?;
    encoder.set_packet_loss_perc(5)?;
    Ok(encoder)
}

impl Call {
    async fn signal(
        &mut self,
        ws: &mut Socket,
        v: Value,
        audio: &Audio,
        ui: &dyn Monitor,
    ) -> Result<()> {
        match text(&v, "type")? {
            "routerRtpCapabilities" => {
                self.pt = rtc::payload_type(&v["routerRtpCapabilities"])?;
                for side in ["Producer", "Consumer"] {
                    send(ws, json!({"type":format!("create{side}Transport")})).await?;
                }
            }
            side @ ("producerTransportCreated" | "consumerTransportCreated") => {
                let sending = side == "producerTransportCreated";
                let (link, dtls) = Link::new(&v, self.pt, sending).await?;
                let action = if sending {
                    "connectProducerTransport"
                } else {
                    "connectConsumerTransport"
                };
                send(
                    ws,
                    json!({"type":action,"transportId":link.id,"dtlsParameters":dtls}),
                )
                .await?;
                if sending {
                    self.tx = Some(link)
                } else {
                    self.rx = Some(link)
                }
            }
            "connectProducerTransportAck" => {
                send(
                    ws,
                    self.tx.as_ref().context("producer not ready")?.producer(),
                )
                .await?;
            }
            "produced" => self.published = true,
            "newProducer" => {
                if let Some(name) = v["username"].as_str() {
                    self.producers
                        .insert(text(&v, "producerId")?.into(), name.into());
                }
                self.pending.insert(text(&v, "producerId")?.into());
            }
            "audioLevel" => {
                if let Some(name) = v["producerId"]
                    .as_str()
                    .and_then(|id| self.producers.get(id))
                {
                    ui.speaker(name);
                }
            }
            "producerClosed" => {
                let id = text(&v, "producerId")?;
                self.producers.remove(id);
                self.pending.remove(id);
                self.requested.remove(id);
                if let Some(rx) = &mut self.rx {
                    rx.unsubscribe(id, audio)
                }
            }
            "consumed" => {
                if self.requested.contains(text(&v, "producerId")?) {
                    self.rx
                        .as_mut()
                        .context("receiver not ready")?
                        .subscribe(&v)?;
                    send(ws, json!({"type":"resume","consumerId":v["id"]})).await?;
                }
            }
            "error" => bail!("SFU error: {}", v["message"]),
            _ => {}
        }
        Ok(())
    }

    async fn run(
        &mut self,
        mut media: Socket,
        mut room: Socket,
        audio: &mut Audio,
        ui: &dyn Monitor,
    ) -> Result<()> {
        let mut filter = denoise::SendFilter::default();
        let mut peak = -127;
        let mut recovering = false;
        let mut encoder = voice_encoder()?;
        let mut encoded = [0; 1500];
        let mut tick = interval(Duration::from_millis(20));
        tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
        #[cfg(windows)]
        let mut usage = win::Usage::new();
        let mut report = interval(Duration::from_secs(5));
        report.tick().await;
        let start = Instant::now();
        let mut room_seen = Instant::now();
        let mut ping = Instant::now();
        let mut last_pong = ping;
        loop {
            for link in [&mut self.tx, &mut self.rx].into_iter().flatten() {
                link.flush(audio).await?;
            }
            if let Some(rx) = self.rx.as_ref().filter(|r| r.connected()) {
                for id in self.pending.drain() {
                    if self.requested.insert(id.clone()) {
                        let request = json!({
                            "type":"consume",
                            "transportId":rx.id,
                            "producerId":id,
                            "rtpCapabilities":rtc::capabilities(self.pt)
                        });
                        send(&mut media, request).await?;
                    }
                }
                if self.ready_at.is_none()
                    && self.published
                    && self.tx.as_ref().is_some_and(Link::connected)
                {
                    audio.reset();
                    self.ready_at = Some(Instant::now());
                    ui.ready();
                    eprintln!("ready in {:.0} ms", start.elapsed().as_secs_f64() * 1000.);
                }
            }
            ensure!(
                self.ready_at.is_some() || start.elapsed() < Duration::from_secs(25),
                "media setup timeout"
            );
            tokio::select! {
                msg = media.next() => match msg.context("media WS ended")?? {
                    Message::Text(raw) => {
                        let msg: Value = serde_json::from_str(&raw)?;
                        if msg["type"] == "pong" { last_pong = Instant::now(); }
                        self.signal(&mut media, msg, audio,ui).await?;
                    }
                    Message::Ping(_) => media.flush().await?,
                    Message::Close(_) => bail!("media WS closed"),
                    _ => {}
                },
                msg = room.next() => {
                    room_seen = Instant::now();
                    match msg.context("room WS ended")?? {
                        Message::Text(raw) => {
                            let v: Value = serde_json::from_str(&raw)?;
                            if let Some(m) = v["members"].as_array() {
                                ui.members(m);
                                eprintln!("members={}", m.len());
                            }
                        }
                        Message::Ping(_) => room.flush().await?,
                        Message::Close(_) => bail!("room WS closed"),
                        _ => {}
                    }
                },
                res = advance(&mut self.tx) => res?,
                res = advance(&mut self.rx) => res?,
                _ = tick.tick(), if self.ready_at.is_some() => {
                    let current = audio.recovering();
                    if current != recovering {
                        recovering = current;
                        ui.device_state(recovering);
                    }
                    let (pcm, ok) = audio.send_frame(&mut filter).context(AudioFailure)?;
                    if !ok {
                        eprintln!("RNNoise unavailable, using raw microphone audio");
                        ui.denoise_failed();
                    }
                    let power = pcm.iter().map(|s| s * s).sum::<f32>() / pcm.len() as f32;
                    let level = (10. * power.log10()).clamp(-127., 0.) as i8;
                    let n = encoder.encode_float(&pcm, &mut encoded)?;
                    let tx = self.tx.as_mut().unwrap();
                    tx.send(&encoded[..n], level)?;
                    peak = peak.max(level);
                    if tx.sent.is_multiple_of(5) {
                        if ui.visible() { ui.meter(peak); }
                        peak = -127;
                    }
                }
                _ = report.tick() => {
                    #[cfg(windows)]
                    usage.report();
                    ensure!(room_seen.elapsed() < Duration::from_secs(75), "no room heartbeat");
                    ensure!(last_pong.elapsed() < Duration::from_secs(60), "no SFU heartbeat");
                    if ping.elapsed() >= Duration::from_secs(20) {
                        send(&mut media, json!({"type":"ping"})).await?;
                        ping = Instant::now();
                    }
                    if let (Some(tx), Some(rx)) = (&self.tx, &self.rx) {
                        let (depth, quiet, overflow) = audio.playback_stats();
                        eprintln!("frames_out={} frames_in={} concealed={} invalid={} queue_max_ms={} quiet_trim_ms={} overflow_ms={}", tx.sent, rx.received, rx.concealed, rx.invalid, depth / 48, quiet / 48, overflow / 48);
                    }
                }
            }
        }
    }
}

#[derive(Debug)]
struct AudioFailure;

impl std::fmt::Display for AudioFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("audio I/O failed")
    }
}

fn retry_delay(attempt: u32) -> Option<Duration> {
    (attempt < 8).then(|| Duration::from_secs((1u64 << attempt).min(15)))
}

async fn supervise(api: &Api, id: &str, audio: &mut Audio, ui: &dyn Monitor) -> Result<()> {
    let mut attempt = 0;
    loop {
        let mut call = Call::default();
        let error = match api.connect(id).await {
            Ok((media, room)) => match call.run(media, room, audio, ui).await {
                Ok(()) => return Ok(()),
                Err(e) => e,
            },
            Err(e) => e,
        };
        if api::permanent_error(&error) || error.is::<AudioFailure>() {
            return Err(error);
        }
        if call
            .ready_at
            .is_some_and(|t| t.elapsed() >= Duration::from_secs(30))
        {
            attempt = 0;
        }
        drop(call);
        ui.reconnecting();
        audio.reset();
        let Some(delay) = retry_delay(attempt) else {
            return Err(error.context("reconnect limit reached"));
        };
        attempt += 1;
        eprintln!(
            "disconnected ({error}), retry {attempt}/8 in {}s",
            delay.as_secs()
        );
        tokio::time::sleep(delay).await;
    }
}

async fn session(api: &Api, id: &str, mut audio: Audio, hotkey: bool) -> Result<()> {
    let controls = audio.controls();
    let (keys, mut input) = tokio::sync::mpsc::channel(4);
    #[cfg(windows)]
    CONSOLE_READER.store(true, std::sync::atomic::Ordering::Relaxed);
    std::thread::spawn(move || {
        for s in std::io::stdin().lines().map_while(Result::ok) {
            if keys.blocking_send(s).is_err() {
                break;
            }
        }
    });
    eprintln!(
        "m: mute/unmute | n: RNNoise | v 0..150: playback volume | q: quit | muted={}",
        controls.muted()
    );
    let interrupt = tokio::signal::ctrl_c();
    let hotkeys = async {
        #[cfg(windows)]
        if hotkey {
            win::listen(&controls).await;
        }
        #[cfg(not(windows))]
        let _ = hotkey;
        std::future::pending::<()>().await
    };
    let run = supervise(api, id, &mut audio, &());
    tokio::pin!(interrupt, run, hotkeys);
    loop {
        tokio::select! {
            _ = &mut hotkeys => unreachable!(),
            _ = &mut interrupt => return Ok(()),
            result = &mut run => return result,
            Some(key) = input.recv() => match key.trim() {
                "q" => return Ok(()),
                "n" => {
                    controls.set_denoise(!controls.denoise());
                    eprintln!("RNNoise={}",controls.denoise());
                }
                "m" => eprintln!("muted={}",controls.toggle()),
                cmd => match cmd.strip_prefix("v ").and_then(|s|s.trim().parse::<u8>().ok()) {
                    Some(v @ 0..=150) => { controls.set_volume(v); eprintln!("volume={v}%"); }
                    _ => eprintln!("use m, v 0..150 or q"),
                }
            }
        }
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    #[cfg(windows)]
    if std::env::args_os().len() == 1 || std::env::args().nth(1).as_deref() == Some("--tray") {
        return desktop::run(std::env::args_os().len() > 1);
    }
    #[cfg(windows)]
    win::attach();
    #[cfg(windows)]
    if std::env::args().nth(1).as_deref() == Some("--cli") {
        let result = match win::prompt() {
            Ok(command) => execute(command).await,
            Err(err) => Err(err),
        };
        if let Err(ref err) = result {
            eprintln!("{err:#}");
        }
        // A call starts a stdin reader. Only pause before that reader is started.
        if !CONSOLE_READER.load(std::sync::atomic::Ordering::Relaxed) {
            eprintln!("按回车关闭。");
            let _ = std::io::stdin().read_line(&mut String::new());
        }
        return result;
    }
    execute(cli::parse(env::args().skip(1))?).await
}

#[cfg(windows)]
static CONSOLE_READER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

async fn execute(command: cli::Command) -> Result<()> {
    let (user, code, devices, muted, hotkey, denoise, aec, files) = match command {
        cli::Command::Version => {
            println!("Puff v{}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        cli::Command::Help => {
            println!("{}", cli::HELP);
            return Ok(());
        }
        cli::Command::List => return audio::list_devices(),
        cli::Command::Check(devices) => return Audio::check(devices).await,
        cli::Command::Join {
            user,
            code,
            devices,
            muted,
            hotkey,
            denoise,
            aec,
            files,
        } => (user, code, devices, muted, hotkey, denoise, aec, files),
    };
    #[cfg(windows)]
    let _registration = if hotkey {
        Some(win::Hotkey::register()?)
    } else {
        None
    };
    let base = env::var("PUFF_URL").unwrap_or_else(|_| "https://dandelions.fun".into());
    let mut api = Api::new(&base)?;
    let password = match env::var("PUFF_PASSWORD") {
        Ok(p) => p,
        Err(_) => rpassword::prompt_password("Password: ")?,
    };
    api.login(&user, &password).await?;
    drop(password);
    let result = async {
        let id = api.join(&code).await?;
        let audio = Audio::open(files, muted, devices, aec)?;
        audio.controls().set_denoise(denoise);
        session(&api, &id, audio, hotkey).await
    }
    .await;
    match tokio::time::timeout(Duration::from_secs(2), api.logout()).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => eprintln!("logout: {e}"),
        Err(_) => eprintln!("logout timeout"),
    }
    result
}

#[test]
fn retries_are_bounded() {
    let delays: Vec<_> = (0..10)
        .filter_map(retry_delay)
        .map(|v| v.as_secs())
        .collect();
    assert_eq!(delays, [1, 2, 4, 8, 15, 15, 15, 15]);
}
