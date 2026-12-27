//! Puff's SFU exchanges ICE, DTLS and RTP parameters directly (no SDP).
use crate::api::text;
use crate::audio::{Audio, FRAME};
use anyhow::{Context, Result, bail, ensure};
use opus::{Channels, Decoder};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    time::{Duration, Instant},
};
use str0m::format::{Codec, FormatParams};
use str0m::media::{Frequency, MediaKind, MediaTime, Mid};
use str0m::net::{Protocol, Receive};
use str0m::rtp::{Extension, Ssrc};
use str0m::{Candidate, Event, IceConnectionState, IceCreds, Input, Output, Rtc};
use tokio::net::UdpSocket;

const LEVEL: &str = "urn:ietf:params:rtp-hdrext:ssrc-audio-level";

pub fn codec(pt: u8) -> Value {
    json!({"mimeType":"audio/opus","clockRate":48000,"channels":2,"payloadType":pt,
        "parameters":{"useinbandfec":1,"minptime":10},"rtcpFeedback":[]})
}

pub fn capabilities(pt: u8) -> Value {
    let mut opus = codec(pt);
    opus["kind"] = json!("audio");
    opus["preferredPayloadType"] = opus.as_object_mut().unwrap().remove("payloadType").unwrap();
    json!({"codecs":[opus],"headerExtensions":[]})
}

pub fn payload_type(caps: &Value) -> Result<u8> {
    let pt = caps["codecs"]
        .as_array()
        .context("missing codecs")?
        .iter()
        .find(|c| {
            c["mimeType"]
                .as_str()
                .is_some_and(|m| m.eq_ignore_ascii_case("audio/opus"))
                && c["clockRate"] == 48000
        })
        .and_then(|c| c["preferredPayloadType"].as_u64())
        .context("router lacks Opus")?;
    ensure!(pt <= 127, "invalid payload type");
    Ok(pt as u8)
}

struct Peer {
    ssrc: Ssrc,
    mid: Mid,
    decoder: Decoder,
    previous: Option<(u64, u64)>,
}

impl Peer {
    // Only infer a short loss when both sequence numbers and the 48 kHz
    // RTP clock agree. Silence suppression alone can also skip timestamps.
    fn decode(
        &mut self,
        seq: u64,
        time: u64,
        packet: &[u8],
        mut push: impl FnMut(&[f32]),
    ) -> opus::Result<u64> {
        let mut pcm = [0f32; 5760];
        let mut concealed = 0;
        let regular = self.decoder.get_nb_samples(packet)? == FRAME;
        if let Some((last, then)) = self.previous.filter(|_| regular) {
            let step = seq.saturating_sub(last);
            if (2..=4).contains(&step) && time.checked_sub(then) == Some(step * FRAME as u64) {
                for missing in (1..step).rev() {
                    // The next packet may carry FEC for its immediate predecessor.
                    let fec = missing == 1;
                    let data = if fec { packet } else { &[] };
                    let n = self.decoder.decode_float(data, &mut pcm[..FRAME], fec)?;
                    push(&pcm[..n]);
                    concealed += 1;
                }
            }
        }
        let n = self.decoder.decode_float(packet, &mut pcm, false)?;
        push(&pcm[..n]);
        self.previous = regular.then_some((seq, time));
        Ok(concealed)
    }
}

pub struct Link {
    pub id: String,
    socket: UdpSocket,
    rtc: Rtc,
    local: SocketAddr,
    remote: SocketAddr,
    deadline: Instant,
    started: Instant,
    pt: u8,
    tx: Option<Ssrc>,
    peers: HashMap<String, Peer>,
    timestamp: u64,
    pub received: u64,
    pub concealed: u64,
    pub invalid: u64,
    pub sent: u64,
}

impl Link {
    pub async fn new(msg: &Value, pt: u8, send: bool) -> Result<(Self, Value)> {
        let c = msg["iceCandidates"]
            .as_array()
            .context("ICE candidates")?
            .iter()
            .find(|c| c["protocol"] == "udp")
            .context("no UDP candidate")?;
        let ip = c["ip"]
            .as_str()
            .or_else(|| c["address"].as_str())
            .context("ICE IP")?
            .parse::<IpAddr>()?;
        let remote = SocketAddr::new(ip, c["port"].as_u64().context("ICE port")?.try_into()?);
        let socket = UdpSocket::bind(if ip.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" }).await?;
        socket.connect(remote).await?;
        let local = socket.local_addr()?;
        let mut config = Rtc::builder()
            .clear_codecs()
            .clear_extension_map()
            .set_reordering_size_audio(2);
        if send {
            config = config.set_extension(1, Extension::AudioLevel);
        }
        config.codec_config().add_config(
            pt.into(),
            None,
            Codec::Opus,
            Frequency::FORTY_EIGHT_KHZ,
            Some(2),
            FormatParams {
                min_p_time: Some(10),
                use_inband_fec: Some(true),
                ..Default::default()
            },
        );
        let now = Instant::now();
        let mut rtc = config.build(now);
        rtc.add_local_candidate(Candidate::host(local, "udp")?)
            .context("no local ICE candidate")?;
        rtc.add_remote_candidate(Candidate::host(remote, "udp")?);
        let ice = &msg["iceParameters"];
        let fp = msg["dtlsParameters"]["fingerprints"]
            .as_array()
            .context("DTLS fingerprints")?
            .iter()
            .find(|f| f["algorithm"] == "sha-256")
            .context("missing DTLS fingerprint")?;
        let mut direct = rtc.direct_api();
        direct.set_ice_controlling(true);
        direct.set_remote_ice_credentials(IceCreds {
            ufrag: text(ice, "usernameFragment")?.into(),
            pass: text(ice, "password")?.into(),
        });
        direct.set_remote_fingerprint(
            format!("sha-256 {}", text(fp, "value")?)
                .parse()
                .map_err(anyhow::Error::msg)?,
        );
        let fingerprint = direct.local_dtls_fingerprint().to_string();
        let (algorithm, value) = fingerprint.split_once(' ').context("local fingerprint")?;
        let dtls = json!({"role":"client","fingerprints":[{"algorithm":algorithm,"value":value}]});
        let tx = if send {
            let ssrc = direct.new_ssrc();
            let mid = "0".into();
            direct.declare_media(mid, MediaKind::Audio);
            direct.declare_stream_tx(ssrc, None, mid, None);
            Some(ssrc)
        } else {
            None
        };
        direct.start_dtls(true)?;
        rtc.handle_input(Input::Timeout(now))?;
        Ok((
            Self {
                id: text(msg, "id")?.into(),
                socket,
                rtc,
                local,
                remote,
                pt,
                tx,
                peers: HashMap::new(),
                timestamp: 0,
                deadline: now,
                started: now,
                received: 0,
                concealed: 0,
                invalid: 0,
                sent: 0,
            },
            dtls,
        ))
    }

    pub fn producer(&self) -> Value {
        let ssrc = *self.tx.expect("producer transport");
        json!({"type":"produce","transportId":self.id,"kind":"audio","rtpParameters":{
            "mid":"0","codecs":[codec(self.pt)],"encodings":[{"ssrc":ssrc}],
            "headerExtensions":[{"uri":LEVEL,"id":1,"encrypt":false,"parameters":{}}],
            "rtcp":{"cname":format!("puff-{ssrc}"),"reducedSize":true,"mux":true}
        }})
    }

    pub fn subscribe(&mut self, msg: &Value) -> Result<()> {
        let id = text(msg, "producerId")?;
        if self.peers.contains_key(id) {
            return Ok(());
        }
        let params = &msg["rtpParameters"];
        ensure!(
            params["codecs"][0]["payloadType"] == self.pt,
            "unexpected RTP codec"
        );
        let raw: u32 = params["encodings"][0]["ssrc"]
            .as_u64()
            .context("consumer SSRC")?
            .try_into()?;
        let ssrc = raw.into();
        let mid: Mid = text(params, "mid")?.into();
        let mut direct = self.rtc.direct_api();
        direct.declare_media(mid, MediaKind::Audio);
        direct.expect_stream_rx(ssrc, None, mid, None);
        self.peers.insert(
            id.into(),
            Peer {
                mid,
                ssrc,
                previous: None,
                decoder: Decoder::new(48000, Channels::Mono)?,
            },
        );
        Ok(())
    }

    pub fn unsubscribe(&mut self, id: &str, audio: &Audio) {
        if let Some(peer) = self.peers.remove(id) {
            self.rtc.direct_api().remove_stream_rx(peer.ssrc);
            self.rtc.direct_api().remove_media(peer.mid);
            audio.remove(peer.mid);
        }
    }

    pub fn connected(&self) -> bool {
        self.rtc.is_connected()
    }

    pub fn send(&mut self, data: &[u8], level: i8) -> Result<()> {
        let writer = self.rtc.writer("0".into()).context("missing Opus sender")?;
        let time = MediaTime::new(self.timestamp, Frequency::FORTY_EIGHT_KHZ);
        writer
            .audio_level(level, level > -50)
            .write(self.pt.into(), Instant::now(), time, data)?;
        self.timestamp += FRAME as u64;
        self.sent += 1;
        Ok(())
    }

    pub async fn flush(&mut self, audio: &Audio) -> Result<()> {
        ensure!(
            self.connected() || self.started.elapsed() < Duration::from_secs(15),
            "UDP/DTLS connection timeout"
        );
        loop {
            match self.rtc.poll_output()? {
                Output::Timeout(t) => {
                    self.deadline = t;
                    return Ok(());
                }
                Output::Transmit(tx) => {
                    self.socket.send(&tx.contents).await?;
                }
                Output::Event(Event::Connected) => eprintln!(
                    "{} connected",
                    if self.tx.is_some() { "send" } else { "receive" }
                ),
                Output::Event(Event::IceConnectionStateChange(
                    IceConnectionState::Disconnected,
                )) => bail!("ICE disconnected"),
                Output::Event(Event::MediaData(frame)) => {
                    if let Some(peer) = self.peers.values_mut().find(|p| p.mid == frame.mid) {
                        let seq = **frame.seq_range.end();
                        match peer.decode(seq, frame.time.numer(), &frame.data, |pcm| {
                            audio.push(frame.mid, pcm)
                        }) {
                            Ok(count) => {
                                self.received += 1;
                                self.concealed += count;
                            }
                            Err(_) => {
                                peer.previous = None;
                                self.invalid += 1;
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }

    pub async fn advance(&mut self) -> Result<()> {
        let mut buf = [0u8; 4096];
        let input = tokio::select! {
            result=self.socket.recv(&mut buf)=>{
                let n=result?;
                let Ok(contents)=buf[..n].try_into() else {return Ok(())};
                Input::Receive(Instant::now(),Receive{proto:Protocol::Udp,source:self.remote,destination:self.local,contents})
            }
            _=tokio::time::sleep_until(self.deadline.into())=>Input::Timeout(Instant::now())
        };
        self.rtc.handle_input(input)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn router_opus_payload_is_dynamic() {
        for pt in [100, 111, 120] {
            assert_eq!(payload_type(&capabilities(pt)).unwrap(), pt);
            assert_eq!(codec(pt)["payloadType"], pt);
        }
        assert!(payload_type(&capabilities(128)).is_err());
        assert!(payload_type(&json!({"codecs":[]})).is_err());
    }

    #[test]
    fn playout_under_stalls_and_loss() {
        // 20 s of alternating tones and pauses. Virtual clock, no hardware,
        // network, accounts or scheduler timing. Feed both queues identical PCM.
        let mut enc = crate::voice_encoder().unwrap();
        let packets: Vec<_> = (0..1000)
            .map(|i| {
                let mut pcm = [0.; FRAME];
                if i % 100 < 50 {
                    for (j, x) in pcm.iter_mut().enumerate() {
                        *x = 0.15 * (std::f32::consts::TAU * j as f32 / 120.).sin();
                    }
                }
                let mut packet = [0; 1500];
                let n = enc.encode_float(&pcm, &mut packet).unwrap();
                packet[..n].to_vec()
            })
            .collect();

        for (stall, loss, period) in [
            (0, 0, 1000),
            (3, 0, 1000),
            (0, 1, 1000),
            (0, 2, 1000),
            (0, 3, 1000),
            (0, 5, 1000),
            (3, 0, 150),
        ] {
            let mut peer = Peer {
                ssrc: 1.into(),
                mid: "0".into(),
                previous: None,
                decoder: Decoder::new(48000, Channels::Mono).unwrap(),
            };
            let mut lab = crate::audio::PlaybackLab::new();
            let mut next = 0;
            let mut concealed = 0;
            for i in 0..packets.len() {
                // Pause delivery, then release in order. Independently,
                // drop a fixed burst every second, starting 400 ms into it.
                if !(50..50 + stall).contains(&(i % period)) {
                    while next <= i {
                        let seq = next as u64;
                        if !(20..20 + loss).contains(&(next % 50)) {
                            concealed += peer
                                .decode(seq, seq * FRAME as u64, &packets[next], |pcm| {
                                    lab.receive(pcm)
                                })
                                .unwrap();
                        }
                        next += 1;
                    }
                }
                lab.tick();
                lab.tick();
            }
            let (before, after, trim, overflow) = lab.stats();
            eprintln!(
                "stall={}ms period={period} loss={loss}/50 concealed={concealed} empty_ms={:?} end_ms={before}->{after} trim_ms={trim} overflow_ms={overflow}",
                stall * 20,
                lab.empty.map(|n| n / 48)
            );
            assert_eq!(lab.empty[0], lab.empty[1]);
            assert_eq!(overflow, 0);
            assert_eq!(concealed, if loss <= 3 { loss as u64 * 20 } else { 0 });
            if period == 150 {
                assert_eq!((before, after, trim), (60, 60, 0));
            } else if stall > 0 {
                assert_eq!((before, after, trim), (60, 10, 50));
            } else {
                assert_eq!((after, trim), (before, 0));
            }
        }
    }

    #[test]
    fn only_conceal_short_confirmed_gaps() {
        let mut peer = Peer {
            ssrc: 1.into(),
            mid: "0".into(),
            previous: None,
            decoder: Decoder::new(48000, Channels::Mono).unwrap(),
        };
        let mut enc = opus::Encoder::new(48000, Channels::Mono, opus::Application::Voip).unwrap();
        enc.set_inband_fec(true).unwrap();
        enc.set_packet_loss_perc(10).unwrap();
        let mut packet = [0; 1500];
        for (seq, ts, missing) in [
            (1, 1, 0),
            (3, 3, 1),
            (7, 7, 3),
            (8, 11, 0),
            (10, 16, 0),
            (20, 26, 0),
        ] {
            let n = enc.encode_float(&[0.25; FRAME], &mut packet).unwrap();
            let mut samples = 0;
            let count = peer
                .decode(seq, ts * FRAME as u64, &packet[..n], |pcm| {
                    samples += pcm.len();
                    assert!(pcm.iter().all(|x| x.is_finite()));
                })
                .unwrap();
            assert_eq!(count, missing);
            assert_eq!(samples, FRAME * (1 + missing as usize));
        }
    }
}
