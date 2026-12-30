use super::{
    paint::*,
    theme::{FIELD, INK},
    wide,
    worker::EVENTS,
};
use anyhow::{Result, ensure};
use std::{
    cell::RefCell,
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::{Dwm::DwmSetWindowAttribute, Gdi::*},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::{EM_SETLIMITTEXT, EM_SETPASSWORDCHAR, WM_MOUSELEAVE},
            HiDpi::*,
            Input::KeyboardAndMouse::{
                GetFocus, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, RegisterHotKey, ReleaseCapture,
                SetCapture, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
                UnregisterHotKey, VK_M,
            },
            Shell::*,
            WindowsAndMessaging::*,
        },
    },
    core::w,
};

#[cfg(not(test))]
const CLASS: *const u16 = w!("Puff.Native.Desktop");
#[cfg(test)]
const CLASS: *const u16 = w!("Puff.Native.Desktop.Test");
const TRAY: u32 = WM_APP + 1;
const ACTION: u32 = WM_APP + 2;
const RESTORE: u32 = WM_APP + 3;
pub const HIDE: i32 = 1;
pub const QUIT: i32 = 2;
pub const MUTE: i32 = 3;
pub const DRAW: i32 = 4;
pub const NOTIFY: i32 = 5;
pub const ENTER: i32 = 6;
pub const BACK: i32 = 7;
pub const PREVIOUS: i32 = 8;
pub const NEXT: i32 = 9;
pub const EDIT_USER: usize = 0;
pub const EDIT_PASS: usize = 1;
pub const EDIT_CONFIRM: usize = 2;
pub const EDIT_CODE: usize = 3;
pub const EDIT_ROOM: usize = 4;
pub const INPUT: usize = 5;
pub const OUTPUT: usize = 6;
pub const SLIDER: i32 = 27;
pub const SAVE_VOLUME: i32 = 28;
pub const VOLUME_BASE: i32 = 10000;
pub const VOLUME_END: i32 = VOLUME_BASE + 150;
pub const VOLUME_X: i32 = 73;
pub const VOLUME_WIDTH: i32 = 242;
const FIELDS: [Box2; 7] = [
    [53, 144, 298, 22],
    [53, 236, 269, 22],
    [53, 328, 298, 22],
    [129, 93, 152, 22],
    [129, 93, 152, 22],
    [30, 137, 344, 180],
    [30, 206, 344, 180],
];

#[derive(Default)]
struct Surface {
    canvas: Option<Canvas>,
    scene: Scene,
    dpi: i32,
    down: Option<i32>,
    taskbar: u32,
    hovering: bool,
}
thread_local! {static SURFACE:RefCell<Surface>=RefCell::new(Surface::default());}

fn hit(l: isize) -> Option<i32> {
    SURFACE.with_borrow(|s| {
        let dpi = s.dpi.max(1);
        s.scene.hit(
            (l as i16 as i32) * 96 / dpi,
            ((l >> 16) as i16 as i32) * 96 / dpi,
        )
    })
}
fn volume_at(lp: isize) -> i32 {
    let x = SURFACE.with_borrow(|s| (lp as i16 as i32) * 96 / s.dpi.max(1));
    VOLUME_BASE + ((x - VOLUME_X).clamp(0, VOLUME_WIDTH) * 150 + VOLUME_WIDTH / 2) / VOLUME_WIDTH
}
fn hover(hwnd: HWND, on: bool) {
    let changed = SURFACE.with_borrow_mut(|s| std::mem::replace(&mut s.hovering, on) != on);
    if changed {
        unsafe {
            if on {
                let mut track = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as _,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                TrackMouseEvent(&mut track);
            }
            SetTimer(hwnd, 1, 16, None);
        }
    }
}
fn bgr(rgb: u32) -> u32 {
    rgb.swap_bytes() >> 8
}
fn post(hwnd: HWND, id: i32) {
    unsafe {
        PostMessageW(hwnd, ACTION, id as _, 0);
    }
}
// No UI model pointer is stored in HWND. Reentrant window messages only access
// the thread-local immutable display list or post actions to the outer loop.
unsafe extern "system" fn wnd(hwnd: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    unsafe {
        match msg {
            WM_CLOSE => post(hwnd, QUIT),
            WM_SIZE if wp == SIZE_MINIMIZED as usize => post(hwnd, HIDE),
            WM_ERASEBKGND => return 1,
            WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX | WM_CTLCOLORSTATIC => {
                let dc = wp as HDC;
                SetTextColor(dc, bgr(INK));
                SetBkColor(dc, bgr(FIELD));
                SetDCBrushColor(dc, bgr(FIELD));
                return GetStockObject(DC_BRUSH) as isize;
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                let mut r = RECT::default();
                GetClientRect(hwnd, &mut r);
                if r.right > 0 && r.bottom > 0 {
                    SURFACE.with_borrow_mut(|s| {
                        if s.canvas.is_none() {
                            s.canvas = Canvas::new().ok()
                        }
                        if let Some(canvas) = &mut s.canvas
                            && canvas
                                .render(dc as _, r.right, r.bottom, s.dpi as f32, &s.scene)
                                .is_err()
                        {
                            s.canvas = None;
                        }
                    });
                }
                EndPaint(hwnd, &ps);
            }
            WM_LBUTTONDOWN => {
                let item = hit(lp);
                SURFACE.with_borrow_mut(|s| s.down = item);
                SetFocus(hwnd);
                if item == Some(SLIDER) {
                    SetCapture(hwnd);
                    post(hwnd, volume_at(lp));
                }
                if item.is_none()
                    && ((lp >> 16) as i16 as i32) < SURFACE.with_borrow(|s| s.dpi * 60 / 96)
                {
                    SendMessageW(hwnd, WM_NCLBUTTONDOWN, HTCAPTION as _, 0);
                }
            }
            WM_LBUTTONUP => {
                let down = SURFACE.with_borrow_mut(|s| s.down.take());
                if down == Some(SLIDER) {
                    ReleaseCapture();
                    post(hwnd, volume_at(lp));
                    post(hwnd, SAVE_VOLUME);
                } else if let Some(id) = down
                    && hit(lp) == Some(id)
                {
                    post(hwnd, id)
                }
            }
            WM_CAPTURECHANGED => {
                if SURFACE.with_borrow_mut(|s| s.down.take()) == Some(SLIDER) {
                    post(hwnd, SAVE_VOLUME);
                }
            }
            WM_MOUSEMOVE => {
                let id = hit(lp);
                let dragging = SURFACE.with_borrow(|s| s.down == Some(SLIDER));
                if id.is_some() || dragging {
                    SetCursor(LoadCursorW(null_mut(), IDC_HAND));
                }
                if dragging {
                    post(hwnd, volume_at(lp));
                }
                let over = SURFACE.with_borrow(|s| {
                    s.scene
                        .hits
                        .iter()
                        .any(|(b, i)| Some(*b) == s.scene.primary && Some(*i) == id)
                });
                hover(hwnd, over);
            }
            WM_MOUSELEAVE => hover(hwnd, false),
            WM_TIMER if wp == 1 => {
                let finished = SURFACE.with_borrow_mut(|s| {
                    let goal = if s.hovering { 100 } else { 0 };
                    let p = &mut s.scene.hover;
                    if *p < goal {
                        *p = (*p + 17).min(goal)
                    } else {
                        *p = p.saturating_sub(17).max(goal)
                    }
                    *p == goal
                });
                if finished {
                    KillTimer(hwnd, 1);
                }
                InvalidateRect(hwnd, null(), 0);
            }
            WM_MOUSEWHEEL => post(
                hwnd,
                if ((wp >> 16) as i16) > 0 {
                    PREVIOUS
                } else {
                    NEXT
                },
            ),
            WM_HOTKEY if wp == 1 => post(hwnd, MUTE),
            TRAY if lp as u32 == WM_LBUTTONUP => {
                PostMessageW(hwnd, RESTORE, 0, 0);
            }
            TRAY if lp as u32 == WM_RBUTTONUP => {
                SetForegroundWindow(hwnd);
                let menu = CreatePopupMenu();
                AppendMenuW(menu, MF_STRING, RESTORE as _, w!("打开 Puff"));
                AppendMenuW(menu, MF_STRING, MUTE as _, w!("切换麦克风"));
                AppendMenuW(menu, MF_SEPARATOR, 0, null());
                AppendMenuW(menu, MF_STRING, QUIT as _, w!("退出 Puff"));
                let mut pt = POINT::default();
                GetCursorPos(&mut pt);
                let choice = TrackPopupMenu(
                    menu,
                    TPM_RETURNCMD | TPM_RIGHTBUTTON,
                    pt.x,
                    pt.y,
                    0,
                    hwnd,
                    null(),
                );
                DestroyMenu(menu);
                if choice == RESTORE as i32 {
                    PostMessageW(hwnd, RESTORE, 0, 0);
                } else if choice != 0 {
                    post(hwnd, choice);
                }
                PostMessageW(hwnd, WM_NULL, 0, 0);
            }
            WM_DPICHANGED => {
                let r = *(lp as *const RECT);
                SetWindowPos(
                    hwnd,
                    null_mut(),
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                post(hwnd, DRAW);
            }
            _ if msg >= 0xc000 && SURFACE.with_borrow(|s| msg == s.taskbar) => {
                PostMessageW(hwnd, RESTORE, 1, 0);
            }
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
        0
    }
}

fn icon() -> HICON {
    let mut bits = [0_u32; 32 * 32];
    let heights = [5, 9, 6, 11, 5];
    for y in 0..32_i32 {
        for x in 0..32_i32 {
            let d = (x - 16).pow(2) + (y - 16).pow(2);
            if d <= 246 {
                let bar = (x - 5) / 5;
                let active = (5..28).contains(&x)
                    && (x - 5) % 5 < 3
                    && (y - 16).abs() <= heights[bar as usize];
                // Keep the v0.8.1 taskbar and tray artwork independent of the window theme.
                bits[(y * 32 + x) as usize] = if active { 0xff1a1a1a } else { 0xffff7910 };
            }
        }
    }
    unsafe {
        CreateIcon(
            null_mut(),
            32,
            32,
            1,
            32,
            [0u8; 128].as_ptr(),
            bits.as_ptr().cast(),
        )
    }
}
pub struct Shell {
    pub hwnd: HWND,
    pub hidden: bool,
    edits: [HWND; 7],
    font: HFONT,
    dpi: i32,
    tray: NOTIFYICONDATAW,
    has_tray: bool,
}
impl Shell {
    pub fn copy_invite(&self, code: &str) -> bool {
        use windows_sys::Win32::System::{DataExchange::*, Memory::*};
        let data = wide(code);
        // CF_UNICODETEXT requires movable memory. Windows owns it only on success.
        unsafe {
            let block = GlobalAlloc(GMEM_MOVEABLE, std::mem::size_of_val(data.as_slice()));
            if block.is_null() {
                return false;
            }
            let ptr = GlobalLock(block).cast::<u16>();
            if ptr.is_null() {
                GlobalFree(block);
                return false;
            }
            ptr.copy_from_nonoverlapping(data.as_ptr(), data.len());
            GlobalUnlock(block);
            let mut copied = false;
            if OpenClipboard(self.hwnd) != 0 {
                copied = EmptyClipboard() != 0 && !SetClipboardData(13, block).is_null();
                CloseClipboard();
            }
            if !copied {
                GlobalFree(block);
            }
            copied
        }
    }
    pub fn create() -> Result<Option<Self>> {
        unsafe {
            SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let prior = FindWindowW(CLASS, null());
            if !prior.is_null() {
                PostMessageW(prior, RESTORE, 0, 0);
                return Ok(None);
            }
            let inst = GetModuleHandleW(null());
            let logo = icon();
            let wc = WNDCLASSW {
                hInstance: inst,
                lpszClassName: CLASS,
                lpfnWndProc: Some(wnd),
                hIcon: logo,
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                ..Default::default()
            };
            ensure!(RegisterClassW(&wc) != 0, "window class");
            let mut area = RECT::default();
            SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut area as *mut RECT).cast(), 0);
            let dpi = (GetDpiForSystem() as i32)
                .min((area.bottom - area.top - 16) * 96 / HEIGHT)
                .max(72);
            let (w, h) = (WIDTH * dpi / 96, HEIGHT * dpi / 96);
            let hwnd = CreateWindowExW(
                WS_EX_APPWINDOW,
                CLASS,
                w!("Puff"),
                WS_POPUP | WS_MINIMIZEBOX | WS_SYSMENU | WS_CLIPCHILDREN,
                (area.left + area.right - w) / 2,
                (area.top + area.bottom - h) / 2,
                w,
                h,
                null_mut(),
                null_mut(),
                inst,
                null(),
            );
            ensure!(!hwnd.is_null(), "window creation");
            let round = 2u32;
            DwmSetWindowAttribute(hwnd, 33, (&round as *const u32).cast(), 4);
            let mut edits = [null_mut(); 7];
            for (i, field) in edits.iter_mut().enumerate() {
                let (class, style) = match i {
                    INPUT | OUTPUT => (w!("COMBOBOX"), CBS_DROPDOWNLIST as u32 | WS_VSCROLL),
                    EDIT_PASS | EDIT_CONFIRM => (w!("EDIT"), (ES_PASSWORD | ES_AUTOHSCROLL) as u32),
                    EDIT_CODE => (w!("EDIT"), (ES_UPPERCASE | ES_AUTOHSCROLL) as u32),
                    _ => (w!("EDIT"), ES_AUTOHSCROLL as u32),
                };
                *field = CreateWindowExW(
                    0,
                    class,
                    null(),
                    WS_CHILD | WS_TABSTOP | style,
                    0,
                    0,
                    0,
                    0,
                    hwnd,
                    null_mut(),
                    inst,
                    null(),
                );
                ensure!(!field.is_null(), "input field");
                if i < INPUT {
                    SendMessageW(*field, EM_SETLIMITTEXT, [64, 256, 256, 4, 64][i], 0);
                }
            }
            let mut shell = Self {
                hwnd,
                hidden: false,
                edits,
                font: null_mut(),
                dpi: 0,
                has_tray: false,
                tray: NOTIFYICONDATAW {
                    cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                    hWnd: hwnd,
                    uID: 1,
                    uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
                    uCallbackMessage: TRAY,
                    hIcon: logo,
                    ..Default::default()
                },
            };
            SURFACE.with_borrow_mut(|s| s.taskbar = RegisterWindowMessageW(w!("TaskbarCreated")));
            shell.layout();
            shell.tip("Puff");
            Ok(Some(shell))
        }
    }
    fn layout(&mut self) {
        unsafe {
            let mut r = RECT::default();
            GetClientRect(self.hwnd, &mut r);
            let dpi = (r.bottom * 96 / HEIGHT).max(72);
            if self.dpi == dpi {
                return;
            }
            self.dpi = dpi;
            SURFACE.with_borrow_mut(|s| s.dpi = dpi);
            let font = CreateFontW(
                -15 * dpi / 96,
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                1,
                0,
                0,
                5,
                0,
                message_face().as_ptr(),
            );
            for (e, [x, y, w, h]) in self.edits.iter().zip(FIELDS) {
                SendMessageW(*e, WM_SETFONT, font as _, 1);
                MoveWindow(
                    *e,
                    x * dpi / 96,
                    y * dpi / 96,
                    w * dpi / 96,
                    h * dpi / 96,
                    1,
                );
            }
            if !self.font.is_null() {
                DeleteObject(self.font);
            }
            self.font = font;
        }
    }
    pub fn tip(&mut self, text: &str) {
        self.tray.szTip.fill(0);
        for (d, c) in self
            .tray
            .szTip
            .iter_mut()
            .take(126)
            .zip(text.encode_utf16())
        {
            *d = c;
        }
        unsafe {
            self.has_tray = (self.has_tray && Shell_NotifyIconW(NIM_MODIFY, &self.tray) != 0)
                || Shell_NotifyIconW(NIM_ADD, &self.tray) != 0;
            if self.hidden && !self.has_tray {
                self.show()
            }
        }
    }
    pub fn hide(&mut self) {
        if !self.has_tray {
            self.show();
            return;
        }
        self.hidden = true;
        unsafe {
            ShowWindow(self.hwnd, SW_HIDE);
            KillTimer(self.hwnd, 1);
        }
        SURFACE.with_borrow_mut(|s| {
            s.canvas = None;
            s.hovering = false;
            s.scene.hover = 0;
        });
    }
    pub fn show(&mut self) {
        self.hidden = false;
        unsafe {
            ShowWindow(self.hwnd, SW_RESTORE);
            SetForegroundWindow(self.hwnd);
        }
    }
    pub fn fields(&self, fields: &[usize]) {
        unsafe {
            for (i, h) in self.edits.iter().enumerate() {
                ShowWindow(
                    *h,
                    if fields.contains(&i) {
                        SW_SHOWNA
                    } else {
                        SW_HIDE
                    },
                );
            }
            if let Some(&i) = fields.first() {
                SetFocus(self.edits[i]);
            } else {
                SetFocus(self.hwnd);
            }
        }
    }
    pub fn reveal(&self, on: bool) {
        unsafe {
            SendMessageW(
                self.edits[EDIT_PASS],
                EM_SETPASSWORDCHAR,
                if on { 0 } else { 0x25cf },
                0,
            );
            InvalidateRect(self.edits[EDIT_PASS], null(), 1);
        }
    }
    pub fn get(&self, field: usize) -> String {
        let mut s = [0u16; 512];
        let n = unsafe { GetWindowTextW(self.edits[field], s.as_mut_ptr(), s.len() as _) };
        String::from_utf16_lossy(&s[..n as usize])
    }
    pub fn set(&self, field: usize, s: &str) {
        unsafe {
            SetWindowTextW(self.edits[field], wide(s).as_ptr());
        }
    }
    pub fn options(&self, i: usize, items: &[String], chosen: &str) {
        unsafe {
            let h = self.edits[i];
            SendMessageW(h, CB_RESETCONTENT, 0, 0);
            for s in items {
                SendMessageW(h, CB_ADDSTRING, 0, wide(s).as_ptr() as _);
            }
            SendMessageW(
                h,
                CB_SETCURSEL,
                items.iter().position(|v| v == chosen).unwrap_or(0),
                0,
            );
        }
    }
    pub fn index(&self, i: usize) -> usize {
        unsafe { SendMessageW(self.edits[i], CB_GETCURSEL, 0, 0).max(0) as _ }
    }
    pub fn display(&self, mut scene: Scene) {
        SURFACE.with_borrow_mut(|s| {
            if scene.primary == s.scene.primary {
                scene.hover = s.scene.hover
            } else {
                s.hovering = false
            }
            s.scene = scene;
        });
        if !self.hidden {
            unsafe {
                InvalidateRect(self.hwnd, null(), 0);
            }
        }
    }
    pub fn hotkey(&self, on: bool) -> bool {
        unsafe {
            UnregisterHotKey(self.hwnd, 1);
            on && RegisterHotKey(
                self.hwnd,
                1,
                MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
                VK_M.into(),
            ) != 0
        }
    }
    pub fn next(&mut self) -> i32 {
        unsafe {
            loop {
                let mut msg = MSG::default();
                if GetMessageW(&mut msg, null_mut(), 0, 0) <= 0 {
                    return QUIT;
                }
                match msg.message {
                    ACTION => {
                        if msg.wParam == DRAW as usize {
                            self.layout();
                        }
                        return msg.wParam as i32;
                    }
                    RESTORE => {
                        if msg.wParam == 1 {
                            self.has_tray = false;
                            self.tip("Puff");
                            if self.has_tray {
                                continue;
                            }
                        }
                        self.show();
                        return DRAW;
                    }
                    EVENTS => return NOTIFY,
                    WM_KEYDOWN => match msg.wParam {
                        13 => {
                            if GetFocus() == self.edits[EDIT_USER] {
                                SetFocus(self.edits[EDIT_PASS]);
                                continue;
                            }
                            if GetFocus() == self.edits[EDIT_PASS]
                                && IsWindowVisible(self.edits[EDIT_CONFIRM]) != 0
                            {
                                SetFocus(self.edits[EDIT_CONFIRM]);
                                continue;
                            }
                            return ENTER;
                        }
                        27 => return BACK,
                        9 => {
                            let next = GetNextDlgTabItem(self.hwnd, GetFocus(), 0);
                            if !next.is_null() {
                                SetFocus(next);
                            }
                            continue;
                        }
                        77 if GetFocus() == self.hwnd && msg.lParam & (1 << 30) == 0 => {
                            return MUTE;
                        }
                        _ => {}
                    },
                    _ => {}
                }
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}
impl Drop for Shell {
    fn drop(&mut self) {
        unsafe {
            Shell_NotifyIconW(NIM_DELETE, &self.tray);
            UnregisterHotKey(self.hwnd, 1);
            DestroyWindow(self.hwnd);
            DeleteObject(self.font);
            DestroyIcon(self.tray.hIcon);
        }
    }
}
