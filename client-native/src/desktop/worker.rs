use super::{store, store::Settings};
use crate::{
    Monitor,
    api::Api,
    audio::{Audio, Controls},
    cli::Devices,
    supervise,
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::Duration;
use tokio::sync::{mpsc as queue, oneshot};
use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};
pub const EVENTS: u32 = WM_APP + 11;
const ORIGIN: &str = "https://dandelions.fun";
#[cfg(test)]
mod tests;

#[derive(Clone, Deserialize, Debug)]
pub struct Room {
    pub id: String,
    pub name: String,
    pub invite_code: String,
}
impl Room {
    fn valid(&self) -> bool {
        !self.id.is_empty()
            && self
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    }
}
pub enum Destination {
    Code(String),
    Create(String),
    Known(String),
}
pub enum Request {
    Login {
        name: String,
        password: String,
        register: bool,
        remember: bool,
    },
    Resume {
        name: String,
        session: String,
    },
    List,
    Check(Devices),
    Enter(
        Destination,
        Devices,
        bool,
        bool,
        bool,
        u8,
        oneshot::Receiver<()>,
    ),
    Logout,
    Exit,
}
pub enum Event {
    Logged(String, bool, bool),
    SignedOut(bool),
    Rooms(Vec<Room>),
    Progress(Room, Controls),
    Ready,
    DeviceState(bool),
    DenoiseFailed,
    Retry,
    Members(Vec<String>),
    Talking(String),
    Level(i8),
    Left,
    Checked,
    Error(&'static str),
}
struct Sink {
    window: usize,
    send: mpsc::Sender<Event>,
    visible: Arc<AtomicBool>,
}
impl Sink {
    fn emit(&self, event: Event) {
        if self.send.send(event).is_ok() && self.window != 0 {
            // Only a wake-up crosses the Win32 queue. All data stays in the Rust channel.
            unsafe {
                PostMessageW(self.window as _, EVENTS, 0, 0);
            }
        }
    }
}
impl Monitor for Sink {
    fn denoise_failed(&self) {
        self.emit(Event::DenoiseFailed)
    }
    fn device_state(&self, recovering: bool) {
        self.emit(Event::DeviceState(recovering))
    }
    fn ready(&self) {
        self.emit(Event::Ready)
    }
    fn reconnecting(&self) {
        self.emit(Event::Retry)
    }
    fn members(&self, m: &[Value]) {
        self.emit(Event::Members(
            m.iter()
                .filter_map(|v| v["username"].as_str().map(str::to_owned))
                .collect(),
        ))
    }
    fn speaker(&self, name: &str) {
        if self.visible() {
            self.emit(Event::Talking(name.into()))
        }
    }
    fn meter(&self, db: i8) {
        self.emit(Event::Level(db))
    }
    fn visible(&self) -> bool {
        self.visible.load(Ordering::Relaxed)
    }
}

pub struct Worker {
    pub tx: queue::UnboundedSender<Request>,
    pub rx: mpsc::Receiver<Event>,
    pub visible: Arc<AtomicBool>,
    pub thread: Option<std::thread::JoinHandle<()>>,
}
impl Worker {
    pub fn start(window: usize) -> Self {
        let (tx, mut inbox) = queue::unbounded_channel();
        let (send, rx) = mpsc::channel();
        let visible = Arc::new(AtomicBool::new(true));
        let ui = Sink {
            window,
            send,
            visible: visible.clone(),
        };
        let thread = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("runtime");
            runtime.block_on(async {
                let mut client = Client::default();
                while let Some(task) = inbox.recv().await {
                    if matches!(task, Request::Exit) {
                        client.close().await;
                        break;
                    }
                    let auth = matches!(task, Request::Login { .. });
                    let test = matches!(task, Request::Check(_));
                    let result = client.handle(task, &ui).await;
                    if let Err(e) = result {
                        if unauthorized(&e) && !auth {
                            client.api = None;
                            client.session = None;
                            ui.emit(Event::SignedOut(store::forget().is_ok()));
                        }
                        ui.emit(Event::Error(if test {
                            "未检测到声音，请检查设备和麦克风权限"
                        } else {
                            message(&e, auth)
                        }));
                    }
                }
            })
        });
        Self {
            tx,
            rx,
            visible,
            thread: Some(thread),
        }
    }
}
fn status(e: &anyhow::Error) -> Option<u16> {
    e.downcast_ref::<reqwest::Error>()?
        .status()
        .map(|s| s.as_u16())
}
fn unauthorized(e: &anyhow::Error) -> bool {
    status(e) == Some(401)
}
fn message(e: &anyhow::Error, login: bool) -> &'static str {
    match status(e) {
        Some(401) if login => "用户名或密码不正确，请重新输入",
        Some(401) => "登录已过期，请重新登录",
        Some(404) => "房间不存在，请检查邀请码或刷新列表",
        Some(409) => "该用户名已注册，请直接登录",
        Some(503) => "登录服务暂不可用，请稍后重试",
        Some(429) => "操作过于频繁，请稍后再试",
        Some(400) => "请检查用户名、密码或房间格式",
        _ if e.is::<crate::AudioFailure>() => "音频设备不可用，请检查设置",
        _ if e.is::<reqwest::Error>() => "无法连接服务器，请检查网络后重试",
        _ => "连接失败，请检查网络和设备后重试",
    }
}
#[derive(Default)]
struct Client {
    #[cfg(test)]
    origin: String,
    api: Option<Api>,
    session: Option<String>,
}
impl Client {
    fn new_api(&self) -> Result<Api> {
        #[cfg(test)]
        if !self.origin.is_empty() {
            return Api::new(&self.origin);
        }
        Api::new(ORIGIN)
    }
    async fn close(&mut self) {
        if self.session.is_none()
            && let Some(api) = self.api.take()
        {
            let _ = tokio::time::timeout(Duration::from_secs(2), api.logout()).await;
        }
        self.api = None;
        self.session = None;
    }
    async fn renew(&mut self) -> Result<()> {
        let secret = self.session.as_deref().context("session expired")?;
        let mut fresh = self.new_api()?;
        fresh.refresh(secret).await?;
        self.api = Some(fresh);
        Ok(())
    }
    async fn request(&mut self, path: &str, body: Option<Value>) -> Result<Value> {
        let api = self.api.as_ref().context("not logged in")?;
        match api.request(path, body.clone()).await {
            Err(e) if unauthorized(&e) && self.session.is_some() => {
                self.renew().await?;
                self.api.as_ref().unwrap().request(path, body).await
            }
            other => other,
        }
    }
    async fn join(&mut self, to: Destination) -> Result<Room> {
        let room = match to {
            Destination::Create(name) => self.request("rooms", Some(json!({"name":name}))).await?,
            Destination::Code(code) => self
                .request("rooms/join-by-code", Some(json!({"code":code})))
                .await?["room"]
                .take(),
            Destination::Known(id) => {
                ensure!(
                    !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'),
                    "invalid room id"
                );
                self.request(&format!("rooms/{id}/join"), Some(json!({})))
                    .await?["room"]
                    .take()
            }
        };
        let room: Room = serde_json::from_value(room)?;
        ensure!(room.valid(), "invalid room");
        Ok(room)
    }
    async fn handle(&mut self, task: Request, ui: &Sink) -> Result<()> {
        match task {
            Request::Resume { name, session } => {
                let mut api = self.new_api()?;
                for retry in 0..=3 {
                    match api.refresh(&session).await {
                        Err(e) if retry < 3 && !crate::api::permanent_error(&e) => {
                            tokio::time::sleep(Duration::from_secs(1 << retry)).await
                        }
                        Err(e) => return Err(e),
                        Ok(()) => break,
                    }
                }
                self.session = Some(session);
                self.api = Some(api);
                ui.emit(Event::Logged(name, true, true));
            }
            Request::Login {
                name,
                password,
                register,
                remember,
            } => {
                let mut api = self.new_api()?;
                let secret = api
                    .authenticate(&name, &password, register, remember)
                    .await?;
                drop(password);
                self.session = secret.filter(|s| remember && store::remember(&name, s).is_ok());
                if self.session.is_none() {
                    store::forget()?;
                }
                self.api = Some(api);
                ui.emit(Event::Logged(name, false, self.session.is_some()));
            }
            Request::List => {
                let rows: Vec<Room> = serde_json::from_value(self.request("rooms", None).await?)?;
                ui.emit(Event::Rooms(rows.into_iter().filter(Room::valid).collect()));
            }
            Request::Enter(to, devices, muted, denoise, aec, volume, mut stop) => {
                let run = async {
                    let room = self.join(to).await?;
                    let mut renewed = None;
                    let mut audio =
                        Audio::open(None, muted, devices, aec).context(crate::AudioFailure)?;
                    let controls = audio.controls();
                    controls.set_volume(volume);
                    controls.set_denoise(denoise);
                    ui.emit(Event::Progress(room.clone(), controls.clone()));
                    loop {
                        match supervise(self.api.as_ref().unwrap(), &room.id, &mut audio, ui).await
                        {
                            Err(e)
                                if unauthorized(&e)
                                    && self.session.is_some()
                                    && renewed.is_none_or(|at: std::time::Instant| {
                                        at.elapsed() >= Duration::from_secs(60)
                                    }) =>
                            {
                                ui.emit(Event::Retry);
                                self.renew().await?;
                                renewed = Some(std::time::Instant::now());
                            }
                            result => return result,
                        }
                    }
                };
                tokio::select! {
                  biased;
                  _=&mut stop=>{},
                  result=run=>result?,
                }
                ui.emit(Event::Left);
            }
            Request::Check(devices) => {
                Audio::check(devices).await?;
                ui.emit(Event::Checked);
            }
            Request::Logout => {
                let cleared = store::forget().is_ok();
                let session = self.session.take();
                let revoked = if let Some(api) = self.api.take() {
                    tokio::time::timeout(Duration::from_secs(3), async {
                        if let Some(secret) = session {
                            api.request("session/revoke", Some(json!({"refresh_token":secret})))
                                .await?;
                            Ok(())
                        } else {
                            api.logout().await
                        }
                    })
                    .await
                    .is_ok_and(|r| r.is_ok())
                } else {
                    true
                };
                ui.emit(Event::SignedOut(cleared));
                if !revoked && cleared {
                    ui.emit(Event::Error("已在本机退出，未能确认服务端注销"));
                }
            }
            Request::Exit => {}
        }
        Ok(())
    }
}
pub fn sorted(rooms: &mut [Room], prefs: &Settings) {
    rooms.sort_by_key(|r| {
        prefs
            .recent
            .iter()
            .position(|id| id == &r.id)
            .unwrap_or(usize::MAX)
    })
}
#[test]
fn rejects_untrusted_room_path() {
    let mut r = Room {
        id: "abcd-1234".into(),
        invite_code: "TEST".into(),
        name: "room".into(),
    };
    assert!(r.valid());
    for id in ["", "../logout", "a/b", "?token"] {
        r.id = id.into();
        assert!(!r.valid());
    }
}
