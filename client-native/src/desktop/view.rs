use super::{paint::*, theme::*, *};

impl Scene {
    fn toggle(&mut self, y: i32, id: i32, label: &str, on: bool) {
        self.label([30, y, 250, 32], label, 14, INK);
        self.shape([341, y + 6, 33, 20], 10, if on { ACCENT } else { FIELD });
        self.shape(
            [if on { 356 } else { 343 }, y + 8, 16, 16],
            8,
            if on { BG } else { SECONDARY },
        );
        self.hits.push(([30, y, 344, 32], id));
    }
    fn divider(&mut self, y: i32) {
        self.shape([30, y, 344, 1], 0, LINE)
    }
    fn pages(&mut self, y: i32, offset: usize, count: usize, size: usize) {
        if offset > 0 {
            self.icon([223, y, 31, 32], PREVIOUS, "\u{e76b}")
        }
        if offset + size < count {
            self.icon([255, y, 31, 32], NEXT, "\u{e76c}")
        }
    }
}
impl App {
    pub(super) fn scene(&self) -> Scene {
        let mut s = Scene::default();
        s.shape([0, 58, WIDTH, 2], 0, LINE);
        s.brand([24, 10, 100, 40]);
        if matches!(self.page, Page::Login | Page::Lobby) {
            s.icon([282, 12, 34, 36], SETTINGS, "\u{e713}");
        }
        s.icon([318, 12, 34, 36], HIDE, "\u{e921}");
        s.icon([354, 12, 34, 36], QUIT, "\u{e8bb}");
        match self.page {
            Page::Login => self.login_view(&mut s),
            Page::Lobby => self.lobby_view(&mut s),
            Page::Call => self.call_view(&mut s),
            Page::Settings => self.settings_view(&mut s),
        }
        if !self.notice.is_empty() {
            let c = if self.notice == "邀请码已复制" {
                ACCENT
            } else if self.busy || self.notice.contains("正在") || self.notice.contains("已检测")
            {
                SECONDARY
            } else {
                ALERT
            };
            s.center([6, 486, 392, 31], self.notice, 12, c);
        } else if self.page == Page::Call
            && self.prefs.hotkey
            && !self.shortcut
            && self.controls.is_some()
        {
            s.center([6, 486, 392, 31], "快捷键占用 · 按 M 切换", 12, SECONDARY);
        }
        s
    }
    fn login_view(&self, s: &mut Scene) {
        s.label([40, 100, 320, 26], "用户名", 13, SECONDARY);
        s.field([40, 132, 324, 45]);
        s.label([40, 192, 320, 26], "密码", 13, SECONDARY);
        s.field([40, 224, 324, 45]);
        s.icon(
            [325, 229, 34, 35],
            REVEAL,
            if self.revealed {
                "\u{ed1a}"
            } else {
                "\u{e890}"
            },
        );
        if self.registering {
            s.label([40, 284, 320, 26], "确认密码", 13, SECONDARY);
            s.field([40, 316, 324, 45]);
            s.button(
                [40, 384, 324, 44],
                LOGIN,
                if self.busy { "请稍候…" } else { "注册" },
                ACCENT,
            );
            s.link(
                [102, 436, 200, 36],
                REGISTER,
                "已有账号，返回登录",
                SECONDARY,
            );
            return;
        }
        s.shape(
            [40, 291, 16, 16],
            4,
            if self.prefs.remember {
                ACCENT
            } else {
                SECONDARY
            },
        );
        if self.prefs.remember {
            s.glyph([40, 291, 16, 16], "\u{e73e}", 11, BG)
        } else {
            s.shape([41, 292, 14, 14], 3, BG)
        }
        s.label([64, 280, 118, 38], "自动登录", 13, INK);
        s.hits.push(([40, 280, 106, 38], REMEMBER));
        if self.prefs.remember {
            s.label([233, 280, 131, 38], "仅保存会话凭据", 12, SECONDARY)
        }
        s.button(
            [40, 342, 324, 44],
            LOGIN,
            if self.busy { "请稍候…" } else { "登录" },
            ACCENT,
        );
        s.link([142, 397, 120, 36], REGISTER, "注册账号", SECONDARY);
    }
    fn lobby_view(&self, s: &mut Scene) {
        let input = [30, 82, 266, 42];
        s.field(input);
        s.shape([116, 93, 1, 20], 0, EDGE);
        s.hits.push((input, FOCUS_ROOM_FIELD));
        s.center(
            [30, 82, 86, 42],
            if self.creating {
                "房间名"
            } else {
                "四位邀请码"
            },
            12,
            SECONDARY,
        );
        s.button(
            [306, 82, 68, 42],
            if self.creating { CREATE } else { JOIN },
            if self.creating { "创建" } else { "加入" },
            ACCENT,
        );
        s.heading([30, 155, 150, 36], "房间", 16);
        s.pages(157, self.offset, self.rooms.len(), 4);
        s.icon([186, 155, 32, 36], REFRESH, "\u{e72c}");
        s.link(
            [300, 155, 78, 36],
            NEW_ROOM,
            if self.creating {
                "取消"
            } else {
                "＋ 创建"
            },
            ACCENT,
        );
        s.divider(202);
        if self.rooms.is_empty() && !self.busy {
            s.center([30, 258, 344, 55], "暂无房间", 14, SECONDARY)
        }
        for (i, r) in self.rooms.iter().enumerate().skip(self.offset).take(4) {
            let y = 203 + 50 * (i - self.offset) as i32;
            s.label([34, y, 186, 49], &r.name, 14, INK);
            if self.prefs.recent.first() == Some(&r.id) {
                s.label([225, y, 41, 49], "上次", 12, SECONDARY)
            }
            s.label([290, y, 58, 49], &r.invite_code, 13, SECONDARY);
            s.glyph([354, y, 20, 49], "\u{e76c}", 12, SECONDARY);
            s.divider(y + 49);
            s.hits.push(([30, y, 344, 49], ROOM_BASE + i as i32))
        }
        s.link([22, 444, 74, 36], SIGNOUT, "切换账号", SECONDARY);
    }
    fn call_view(&self, s: &mut Scene) {
        let muted = self.is_muted();
        let name = self
            .room
            .as_ref()
            .map_or("正在加入房间", |r| r.name.as_str());
        s.label([30, 72, 344, 36], name, 19, INK);
        if let Some(r) = &self.room {
            let chip = [30, 108, 133, 26];
            s.field(chip);
            s.label([40, 108, 44, 26], "邀请码", 12, SECONDARY);
            s.label([86, 108, 48, 26], &r.invite_code, 13, INK);
            s.glyph([137, 108, 18, 26], "\u{e8c8}", 13, SECONDARY);
            s.hits.push((chip, COPY_INVITE));
        }
        let status = if self.ready {
            format!("在线 · {}", self.members.len())
        } else {
            "连接中…".into()
        };
        if self.ready {
            s.shape([30, 155, 7, 7], 3, 0x4cc38a);
        }
        s.label(
            [if self.ready { 44 } else { 30 }, 143, 175, 32],
            status,
            12,
            SECONDARY,
        );
        let enabled = self.controls.as_ref().is_some_and(Controls::denoise);
        s.link(
            [287, 143, 94, 32],
            DENOISE,
            if enabled {
                "增强已开"
            } else {
                "增强已关"
            },
            if enabled { ACCENT } else { SECONDARY },
        );
        s.pages(143, self.offset, self.members.len(), 5);
        s.divider(180);
        for (i, name) in self.members.iter().skip(self.offset).take(5).enumerate() {
            let y = 181 + 40 * i as i32;
            let me = name == &self.user;
            let active = if me {
                !muted && self.level > -50
            } else {
                self.speaking
                    .as_ref()
                    .is_some_and(|(n, t)| n == name && t.elapsed() < Duration::from_millis(1100))
            };
            s.label(
                [31, y, 235, 39],
                if me {
                    format!("{name}（我）")
                } else {
                    name.clone()
                },
                14,
                INK,
            );
            if me && !muted {
                let bars = (i32::from(self.level) + 65).clamp(0, 65);
                for i in 0..6 {
                    let height = 4 + 2 * i;
                    let color = if bars > 10 * i { ACCENT } else { LINE };
                    s.shape([288 + 5 * i, y + 20 - height / 2, 3, height], 1, color);
                }
            }
            if me && muted {
                s.label([325, y, 49, 39], "已静音", 13, SECONDARY)
            } else if active {
                if !me {
                    s.glyph([293, y, 24, 39], "\u{e995}", 14, ACCENT);
                }
                s.label([325, y, 49, 39], "说话中", 13, ACCENT)
            } else if me {
                s.label([325, y, 49, 39], "已开麦", 13, SECONDARY)
            }
            s.divider(y + 39);
        }
        s.label([30, 387, 47, 32], "音量", 13, SECONDARY);
        let level = (i32::from(self.prefs.volume).min(150) * VOLUME_WIDTH) / 150;
        s.shape([VOLUME_X, 401, VOLUME_WIDTH, 4], 2, LINE);
        if level > 0 {
            s.shape([VOLUME_X, 401, level, 4], 2, ACCENT)
        }
        s.shape([VOLUME_X + VOLUME_WIDTH * 2 / 3, 398, 2, 10], 1, 0x594f48);
        s.shape([VOLUME_X + level - 7, 396, 14, 14], 7, ACCENT);
        s.hits
            .push(([VOLUME_X - 7, 388, VOLUME_WIDTH + 14, 30], SLIDER));
        s.center(
            [328, 387, 50, 32],
            format!("{}%", self.prefs.volume),
            13,
            if self.prefs.volume > 100 {
                0xff5533
            } else {
                INK
            },
        );
        s.button(
            [30, 436, 186, 44],
            MUTE,
            if muted {
                "开启麦克风"
            } else {
                "静音麦克风"
            },
            ACCENT,
        );
        s.button([227, 436, 147, 44], LEAVE, "离开房间", FIELD);
    }
    fn settings_view(&self, s: &mut Scene) {
        s.heading([30, 62, 52, 37], "设置", 20);
        s.label(
            [86, 65, 200, 35],
            concat!("v", env!("CARGO_PKG_VERSION")),
            13,
            SECONDARY,
        );
        s.link([324, 63, 56, 35], BACK, "完成", ACCENT);
        s.label([30, 109, 310, 23], "麦克风", 13, SECONDARY);
        s.label([30, 178, 310, 23], "耳机与扬声器", 13, SECONDARY);
        s.button([30, 247, 344, 34], CHECK, "耳麦自检", FIELD);
        s.divider(288);
        for (i, (id, label, on)) in [
            (DENOISE, "智能语音增强", self.prefs.denoise),
            (AEC, "外放回声消除", self.prefs.aec),
            (START, "开机启动到托盘", self.starting),
            (AUTOJOIN, "自动加入上次房间（静音）", self.prefs.autojoin),
            (MUTED, "手动入房静音", self.prefs.muted),
            (HOTKEY, "全局开关麦", self.prefs.hotkey),
        ]
        .into_iter()
        .enumerate()
        {
            let y = 289 + 32 * i as i32;
            s.toggle(y, id, label, on);
            s.divider(y + 31)
        }
        s.label([224, 449, 112, 32], "Ctrl + Alt + M", 13, SECONDARY);
    }
}
