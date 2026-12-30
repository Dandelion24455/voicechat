mod paint;
mod shell;
mod store;
#[cfg(test)]
mod tests;
mod theme;
mod view;
mod worker;

use crate::{audio::Controls, cli::Devices};
use anyhow::Result;
use cpal::traits::{DeviceTrait, HostTrait};
use shell::*;
use std::{
    sync::atomic::Ordering,
    time::{Duration, Instant},
};
use store::Settings;
use tokio::sync::oneshot;
use worker::{Destination, Event, Request, Room, Worker};
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Login,
    Lobby,
    Call,
    Settings,
}
const LOGIN: i32 = 10;
const REGISTER: i32 = 11;
const SESSION_ONLY: &str = "自动登录不可用，仅本次登录有效";
const REMEMBER: i32 = 12;
const SETTINGS: i32 = 13;
const SIGNOUT: i32 = 14;
const JOIN: i32 = 15;
const CREATE: i32 = 16;
const REFRESH: i32 = 17;
const CHECK: i32 = 18;
const HOTKEY: i32 = 19;
const MUTED: i32 = 20;
const AUTOJOIN: i32 = 21;
const START: i32 = 22;
const LEAVE: i32 = 23;
const REVEAL: i32 = 24;
const NEW_ROOM: i32 = 25;
const DENOISE_ERROR: &str = "RNNoise 不可用，已切回原声";
const DENOISE: i32 = 26;
const AEC: i32 = 29;
const FOCUS_ROOM_FIELD: i32 = 30;
const COPY_INVITE: i32 = 31;
const ROOM_BASE: i32 = 100;

struct App {
    shell: Shell,
    worker: Worker,
    prefs: Settings,
    page: Page,
    revealed: bool,
    registering: bool,
    creating: bool,
    notice: &'static str,
    busy: bool,
    user: String,
    auto: bool,
    starting: bool,
    rooms: Vec<Room>,
    offset: usize,
    devices: [Vec<String>; 2],
    stop: Option<oneshot::Sender<()>>,
    controls: Option<Controls>,
    room: Option<Room>,
    ready: bool,
    shortcut: bool,
    members: Vec<String>,
    speaking: Option<(String, Instant)>,
    level: i8,
}

fn devices(input: bool) -> Vec<String> {
    let host = cpal::default_host();
    let mut names = vec!["使用系统默认设备".to_owned()];
    if let Ok(list) = if input {
        host.input_devices()
    } else {
        host.output_devices()
    } {
        names.extend(list.map(|d| d.name().unwrap_or_else(|_| "未命名设备".into())));
    }
    names
}
fn selection(list: &[String], name: &str) -> Option<std::num::NonZeroUsize> {
    list.iter()
        .position(|v| v == name)
        .and_then(std::num::NonZeroUsize::new)
}
fn code(text: &str) -> Option<String> {
    let s = text.trim();
    (s.len() == 4 && s.bytes().all(|b| b.is_ascii_alphanumeric())).then(|| s.to_ascii_uppercase())
}
fn new_app(shell: Shell, worker: Worker, prefs: Settings, starting: bool) -> App {
    App {
        shell,
        worker,
        prefs,
        page: Page::Login,
        revealed: false,
        registering: false,
        creating: false,
        notice: "",
        busy: false,
        user: String::new(),
        auto: false,
        starting,
        rooms: vec![],
        offset: 0,
        devices: Default::default(),
        stop: None,
        controls: None,
        room: None,
        ready: false,
        shortcut: false,
        members: vec![],
        speaking: None,
        level: -127,
    }
}

pub fn run(tray: bool) -> Result<()> {
    let Some(shell) = Shell::create()? else {
        return Ok(());
    };
    let worker = Worker::start(shell.hwnd as usize);
    let mut app = new_app(shell, worker, Settings::load(), store::startup());
    app.change(Page::Login);
    if store::clear_legacy().is_err() {
        app.notice = "旧密码删除失败，请检查 Windows 凭据管理器";
        app.shell.show();
    } else if app.prefs.remember
        && let Some((name, session)) = store::read()
    {
        app.shell.set(EDIT_USER, &name);
        app.submit(Request::Resume { name, session }, "正在自动登录…");
        if tray {
            app.shell.hide()
        } else {
            app.shell.show()
        }
    } else {
        app.shell.show()
    }
    app.draw();
    loop {
        let action = app.shell.next();
        if action == QUIT {
            break;
        }
        if action == NOTIFY {
            let mut changed = false;
            while let Ok(event) = app.worker.rx.try_recv() {
                changed |= app.event(event);
            }
            if !changed {
                continue;
            }
        } else {
            app.action(action);
        }
        app.draw();
    }
    app.stop_call();
    let _ = app.worker.tx.send(Request::Exit);
    app.shell.hide();
    if let Some(t) = app.worker.thread.take() {
        let start = Instant::now();
        while !t.is_finished() && start.elapsed() < Duration::from_secs(3) {
            std::thread::sleep(Duration::from_millis(15))
        }
        if t.is_finished() {
            let _ = t.join();
        }
    }
    Ok(())
}
impl App {
    fn draw(&self) {
        self.worker
            .visible
            .store(!self.shell.hidden, Ordering::Relaxed);
        if !self.shell.hidden {
            self.shell.display(self.scene())
        }
    }
    fn change(&mut self, page: Page) {
        self.mask_password();
        if self.page == Page::Login {
            self.shell.set(EDIT_PASS, "");
            self.shell.set(EDIT_CONFIRM, "");
        }
        self.creating = false;
        self.page = page;
        self.notice = "";
        self.busy = false;
        self.offset = 0;
        match page {
            Page::Login if self.registering => {
                self.shell.fields(&[EDIT_USER, EDIT_PASS, EDIT_CONFIRM])
            }
            Page::Login => self.shell.fields(&[EDIT_USER, EDIT_PASS]),
            Page::Lobby => self.shell.fields(&[EDIT_CODE]),
            Page::Settings => {
                self.devices = [devices(true), devices(false)];
                self.shell
                    .options(INPUT, &self.devices[0], &self.prefs.input);
                self.shell
                    .options(OUTPUT, &self.devices[1], &self.prefs.output);
                self.shell.fields(&[INPUT, OUTPUT]);
            }
            Page::Call => self.shell.fields(&[]),
        }
        self.update_tip();
    }
    fn update_tip(&mut self) {
        self.shell.tip(match self.page {
            Page::Call if !self.ready => "Puff · 正在连接",
            Page::Call if self.is_muted() => "Puff · 麦克风已静音",
            Page::Call => "Puff · 麦克风已开启",
            Page::Lobby => "Puff · 房间大厅",
            Page::Settings => "Puff · 设置",
            Page::Login if self.registering => "Puff · 注册",
            Page::Login => "Puff · 登录",
        })
    }
    fn save(&mut self) {
        if self.prefs.save().is_err() {
            self.notice = "设置保存失败，当前选择仅本次有效"
        }
    }
    fn submit(&mut self, request: Request, status: &'static str) {
        if self.worker.tx.send(request).is_err() {
            self.notice = "语音服务已停止，请重启 Puff";
            self.busy = false;
            return;
        }
        self.busy = true;
        self.notice = status;
    }
    fn stop_call(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        self.shell.hotkey(false);
        self.shortcut = false;
        self.ready = false;
        self.level = -127;
        self.controls = None;
        self.speaking = None;
        self.room = None;
        self.members.clear();
    }
    fn selected_devices(&self) -> Option<Devices> {
        let resolve = |input, name: &str| {
            if name.is_empty() {
                Some(None)
            } else {
                selection(&devices(input), name).map(Some)
            }
        };
        Some(Devices {
            input: resolve(true, &self.prefs.input)?,
            output: resolve(false, &self.prefs.output)?,
        })
    }
    fn save_devices(&mut self) {
        for (n, name) in [&mut self.prefs.input, &mut self.prefs.output]
            .into_iter()
            .enumerate()
        {
            let i = self.shell.index(INPUT + n);
            *name = if i == 0 {
                String::new()
            } else {
                self.devices[n].get(i).cloned().unwrap_or_default()
            };
        }
        self.save()
    }
    fn enter(&mut self, to: Destination, automatic: bool) {
        let Some(devices) = self.selected_devices() else {
            self.notice = "所选音频设备已断开，请在设置中重新选择";
            self.shell.show();
            return;
        };
        self.change(Page::Call);
        self.shell.set(EDIT_CODE, "");
        self.shell.set(EDIT_ROOM, "");
        let (tx, rx) = oneshot::channel();
        self.stop = Some(tx);
        self.submit(
            Request::Enter(
                to,
                devices,
                automatic || self.prefs.muted,
                self.prefs.denoise,
                self.prefs.aec,
                self.prefs.volume,
                rx,
            ),
            "正在连接语音…",
        );
    }
    fn is_muted(&self) -> bool {
        self.controls.as_ref().is_none_or(Controls::muted)
    }
    fn mask_password(&mut self) {
        if self.revealed {
            self.revealed = false;
            self.shell.reveal(false);
        }
    }
    fn action(&mut self, id: i32) {
        if id == HIDE {
            self.mask_password();
            self.shell.hide();
            return;
        }
        if self.page == Page::Call && (id == LEAVE || id == BACK) {
            self.stop_call();
            self.change(Page::Lobby);
            self.submit(Request::List, "正在更新房间…");
            return;
        }
        if self.busy {
            return;
        }
        if id == DENOISE && matches!(self.page, Page::Settings | Page::Call) {
            self.prefs.denoise = !self.prefs.denoise;
            if let Some(c) = &self.controls {
                c.set_denoise(self.prefs.denoise);
            }
            if self.notice == DENOISE_ERROR {
                self.notice = "";
            }
            self.save();
            return;
        }
        if id == SETTINGS && matches!(self.page, Page::Lobby | Page::Login) {
            self.change(Page::Settings);
            return;
        }
        match self.page {
            Page::Login => match id {
                REVEAL => {
                    self.revealed = !self.revealed;
                    self.shell.reveal(self.revealed);
                }
                REGISTER | BACK if id == REGISTER || self.registering => {
                    self.registering = !self.registering;
                    self.change(Page::Login);
                }
                LOGIN | ENTER => {
                    self.mask_password();
                    let name = self.shell.get(EDIT_USER).trim().to_string();
                    let password = self.shell.get(EDIT_PASS);
                    if name.is_empty() || password.is_empty() {
                        self.notice = "请填写用户名和密码";
                        return;
                    }
                    if self.registering
                        && (!(2..=32).contains(&name.chars().count())
                            || password.chars().count() < 6
                            || password.len() > 72)
                    {
                        self.notice = "用户名 2–32 字，密码至少 6 字且不超过 72 字节";
                        return;
                    }
                    if password.len() > 72 {
                        self.notice = "密码不能超过 72 字节";
                        return;
                    }
                    if self.registering && password != self.shell.get(EDIT_CONFIRM) {
                        self.notice = "两次输入的密码不一致";
                        return;
                    }
                    self.submit(
                        Request::Login {
                            name,
                            password,
                            register: self.registering,
                            remember: !self.registering && self.prefs.remember,
                        },
                        if self.registering {
                            "正在注册…"
                        } else {
                            "正在登录…"
                        },
                    );
                }
                REMEMBER if !self.registering => {
                    if self.prefs.remember && store::forget().is_err() {
                        self.notice = "无法移除本机凭据";
                        return;
                    }
                    self.prefs.remember = !self.prefs.remember;
                    if !self.prefs.remember {
                        self.prefs.autojoin = false;
                    }
                    self.save()
                }
                _ => {}
            },
            Page::Lobby => match id {
                SIGNOUT => self.submit(Request::Logout, "正在退出账号…"),
                REFRESH => self.submit(Request::List, "正在更新房间…"),
                PREVIOUS => self.offset = self.offset.saturating_sub(4),
                NEXT if self.offset + 4 < self.rooms.len() => self.offset += 4,
                NEW_ROOM | BACK | FOCUS_ROOM_FIELD => {
                    if id != FOCUS_ROOM_FIELD {
                        self.creating = id != BACK && !self.creating;
                    }
                    self.notice = "";
                    self.shell
                        .fields(&[if self.creating { EDIT_ROOM } else { EDIT_CODE }]);
                }
                JOIN | CREATE | ENTER => {
                    let invite = self.shell.get(EDIT_CODE);
                    let name = self.shell.get(EDIT_ROOM).trim().to_owned();
                    if self.creating {
                        if name.is_empty() {
                            self.notice = "请输入新房间名称";
                            return;
                        }
                        self.enter(Destination::Create(name), false)
                    } else if id == ENTER && invite.is_empty() && !self.rooms.is_empty() {
                        self.enter(Destination::Known(self.rooms[0].id.clone()), false)
                    } else if let Some(code) = code(&invite) {
                        self.enter(Destination::Code(code), false)
                    } else {
                        self.notice = "邀请码为四位英文字母或数字"
                    }
                }
                n if n >= ROOM_BASE => {
                    if let Some(room) = self.rooms.get((n - ROOM_BASE) as usize) {
                        self.enter(Destination::Known(room.id.clone()), false)
                    }
                }
                _ => {}
            },
            Page::Call => match id {
                COPY_INVITE => {
                    if let Some(room) = &self.room {
                        self.notice = if self.shell.copy_invite(&room.invite_code) {
                            "邀请码已复制"
                        } else {
                            "复制失败，请重试"
                        };
                    }
                }
                MUTE => {
                    if let Some(c) = &self.controls {
                        c.toggle_with_cue();
                        if self.notice == "音频已恢复，麦克风已静音" {
                            self.notice = ""
                        }
                        self.level = -127;
                        self.update_tip()
                    }
                }
                VOLUME_BASE..=VOLUME_END => {
                    self.prefs.volume = (id - VOLUME_BASE) as u8;
                    if let Some(c) = &self.controls {
                        c.set_volume(self.prefs.volume)
                    }
                }
                SAVE_VOLUME => self.save(),
                PREVIOUS => self.offset = self.offset.saturating_sub(5),
                NEXT if self.offset + 5 < self.members.len() => self.offset += 5,
                _ => {}
            },
            Page::Settings => {
                self.notice = "";
                match id {
                    BACK => {
                        self.save_devices();
                        self.change(if self.user.is_empty() {
                            Page::Login
                        } else {
                            Page::Lobby
                        })
                    }
                    START => {
                        if store::set_startup(!self.starting).is_ok() {
                            self.starting = !self.starting
                        } else {
                            self.notice = "系统未允许修改启动项"
                        }
                    }
                    AUTOJOIN => {
                        if self.prefs.remember {
                            self.prefs.autojoin = !self.prefs.autojoin
                        } else {
                            self.notice = "自动入房需要先开启自动登录"
                        }
                    }
                    AEC => self.prefs.aec = !self.prefs.aec,
                    MUTED => self.prefs.muted = !self.prefs.muted,
                    HOTKEY => self.prefs.hotkey = !self.prefs.hotkey,
                    CHECK => {
                        self.save_devices();
                        if let Some(d) = self.selected_devices() {
                            self.submit(Request::Check(d), "听到两声提示后，请对麦克风说话…")
                        } else {
                            self.notice = "设备已断开，请重新打开设置"
                        }
                    }
                    _ => return,
                }
                self.save()
            }
        }
    }
    fn event(&mut self, event: Event) -> bool {
        match event {
            Event::Logged(name, auto, saved) => {
                let failed = !self.registering && self.prefs.remember && !saved;
                self.registering = false;
                self.prefs.remember = saved;
                if !saved {
                    self.prefs.autojoin = false;
                }
                self.prefs.account(&name);
                self.user = name;
                self.auto = auto;
                self.change(Page::Lobby);
                self.save();
                self.submit(
                    Request::List,
                    if failed {
                        SESSION_ONLY
                    } else {
                        "正在获取房间…"
                    },
                );
                if failed {
                    self.shell.show()
                }
            }
            Event::Rooms(mut rows) => {
                worker::sorted(&mut rows, &self.prefs);
                self.rooms = rows;
                self.busy = false;
                self.offset = 0;
                if self.notice != SESSION_ONLY {
                    self.notice = ""
                }
                if std::mem::take(&mut self.auto)
                    && let Some(id) = self.prefs.automatic()
                {
                    if self.rooms.iter().any(|r| r.id == id) {
                        self.enter(Destination::Known(id.into()), true)
                    } else {
                        self.notice = "上次房间已不可用，请重新选择";
                        self.shell.show()
                    }
                }
            }
            Event::SignedOut(cleared) => {
                self.stop_call();
                self.rooms.clear();
                self.user.clear();
                self.shell.set(EDIT_USER, "");
                self.shell.set(EDIT_PASS, "");
                self.shell.set(EDIT_ROOM, "");
                self.shell.set(EDIT_CODE, "");
                self.change(Page::Login);
                self.shell.show();
                if !cleared {
                    self.prefs.remember = false;
                    self.save();
                    self.notice = "本机凭据删除失败，请检查 Windows 凭据管理器"
                }
            }
            Event::Checked => {
                self.busy = false;
                self.notice = "已检测到麦克风输入，请确认听到了两声提示"
            }
            Event::Error(msg) => {
                self.auto = false;
                if self.page == Page::Call {
                    self.stop_call();
                    self.change(Page::Lobby)
                }
                self.busy = false;
                self.notice = msg;
                self.shell.show()
            }
            Event::Left => return false,
            _ if self.page != Page::Call => return false,
            Event::Progress(room, c) => {
                self.room = Some(room);
                self.controls = Some(c);
                self.busy = false;
                self.shortcut = self.shell.hotkey(self.prefs.hotkey);
            }
            Event::Ready => {
                self.ready = true;
                self.notice = "";
                if let Some(r) = &self.room {
                    self.prefs.visit(&r.id);
                    self.save()
                }
                self.update_tip()
            }
            Event::DenoiseFailed => {
                self.prefs.denoise = false;
                self.notice = DENOISE_ERROR;
                self.save();
            }
            Event::DeviceState(recovering) => {
                self.level = -127;
                self.notice = if recovering {
                    "音频中断，正在重连设备…"
                } else {
                    "音频已恢复，麦克风已静音"
                };
                self.update_tip()
            }
            Event::Retry => {
                self.notice = "连接中断，正在重连…";
                self.ready = false;
                self.members.clear();
                self.speaking = None;
                self.level = -127;
                self.update_tip()
            }
            Event::Members(names) => {
                self.members = names;
                self.offset = 0
            }
            Event::Talking(name) => self.speaking = Some((name, Instant::now())),
            Event::Level(db) => {
                let expired = self
                    .speaking
                    .as_ref()
                    .is_some_and(|(_, t)| t.elapsed() > Duration::from_millis(1100));
                if expired {
                    self.speaking = None;
                }
                let level = if self.is_muted() { -127 } else { db };
                if self.level == level && !expired {
                    return false;
                }
                self.level = level
            }
        }
        true
    }
}

#[test]
fn join_code_and_device_mapping() {
    assert_eq!(code(" a2b3 ").as_deref(), Some("A2B3"));
    assert!(code("a/bc").is_none());
    assert_eq!(
        selection(&["default".into(), "mic".into()], "mic")
            .unwrap()
            .get(),
        1
    );
    assert!(selection(&[], "missing").is_none());
}
