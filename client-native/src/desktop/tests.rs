use super::*;
use std::ptr::null_mut;
use tokio::sync::mpsc;
use windows_sys::Win32::Graphics::Gdi::*;
use winreg::{RegKey, enums::HKEY_CURRENT_USER};

#[test]
#[ignore = "needs a Windows desktop and a disposable preferences key"]
fn desktop_lifecycle() -> Result<()> {
    let root = RegKey::predef(HKEY_CURRENT_USER);
    assert!(root.open_subkey(store::KEY).is_err());
    struct Cleanup;
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = RegKey::predef(HKEY_CURRENT_USER).delete_subkey(store::KEY);
        }
    }
    let _cleanup = Cleanup;
    let shell = Shell::create()?.expect("test class available");
    let (tx, mut tasks) = mpsc::unbounded_channel();
    let worker = Worker {
        tx,
        rx: std::sync::mpsc::channel().1,
        visible: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
        thread: None,
    };
    let mut prefs = Settings {
        autojoin: true,
        muted: false,
        hotkey: false,
        ..Default::default()
    };
    prefs.account("Alice");
    prefs.visit("recent-1");
    let mut app = new_app(shell, worker, prefs, false);
    app.change(Page::Login);
    let scene = app.scene();
    assert_eq!(scene.hit(200, 365), Some(LOGIN));
    assert_eq!(scene.hit(297, 30), Some(SETTINGS));
    render(&scene, "login")?;
    app.action(REGISTER);
    assert!(app.registering && tasks.try_recv().is_err());
    assert_eq!(app.scene().hit(180, 405), Some(LOGIN));
    render(&app.scene(), "register")?;
    app.shell.set(EDIT_USER, " Alice ");
    app.shell.set(EDIT_PASS, "test-only-123");
    app.shell.set(EDIT_CONFIRM, "different");
    app.action(ENTER);
    assert!(tasks.try_recv().is_err() && app.notice.contains("不一致"));
    app.shell.set(EDIT_CONFIRM, "test-only-123");
    app.action(ENTER);
    assert!(
        matches!(tasks.try_recv(),Ok(Request::Login {name,register:true,remember:false,..}) if name=="Alice")
    );
    app.event(Event::Error("该用户名已注册，请直接登录"));
    assert_eq!(app.shell.get(EDIT_PASS), "test-only-123");
    app.action(BACK);
    assert!(
        !app.registering
            && app.shell.get(EDIT_CONFIRM).is_empty()
            && app.shell.get(EDIT_PASS).is_empty()
    );
    app.shell.set(EDIT_PASS, "test-only-123");
    app.action(ENTER);
    assert!(matches!(
        tasks.try_recv(),
        Ok(Request::Login {
            register: false,
            remember: true,
            ..
        })
    ));
    app.event(Event::Error("登录失败"));
    assert_eq!(app.shell.get(EDIT_PASS), "test-only-123");
    app.action(REVEAL);
    assert!(app.revealed);
    app.action(SETTINGS);
    assert!(!app.revealed);
    assert!(app.prefs.denoise);
    assert_eq!(app.scene().hit(355, 305), Some(DENOISE));
    app.action(DENOISE);
    assert!(!Settings::load().denoise);
    app.action(DENOISE);
    assert!(Settings::load().denoise);
    assert!(!app.prefs.aec);
    assert_eq!(app.scene().hit(355, 336), Some(AEC));
    app.action(AEC);
    assert!(Settings::load().aec);
    app.action(START);
    assert!(store::startup());
    app.action(START);
    assert!(!store::startup());
    render(&app.scene(), "settings")?;
    app.action(BACK);
    assert!(Settings::load().autojoin);
    let room = Room {
        id: "recent-1".into(),
        name: "今晚开黑".into(),
        invite_code: "H64N".into(),
    };
    app.event(Event::Logged("Alice".into(), true, true));
    assert!(matches!(tasks.try_recv(), Ok(Request::List)));
    app.event(Event::Rooms(vec![room.clone()]));
    let Request::Enter(Destination::Known(id), _, muted, denoise, aec, _, mut stop) =
        tasks.try_recv()?
    else {
        panic!("expected autojoin")
    };
    assert_eq!(id, room.id);
    assert!(muted);
    let ctrl = Controls::new(muted);
    assert!(denoise && aec);
    ctrl.set_denoise(denoise);
    app.event(Event::Progress(room, ctrl.clone()));
    app.event(Event::Ready);
    app.event(Event::Members(vec!["Alice".into(), "Bob".into()]));
    app.event(Event::Talking("Bob".into()));
    app.action(VOLUME_BASE + 75);
    assert_eq!(app.prefs.volume, 75);
    assert_eq!(app.scene().hit(180, 402), Some(SLIDER));
    app.action(MUTE);
    assert!(!ctrl.muted());
    app.event(Event::Level(-19));
    render(&app.scene(), "call")?;
    assert_eq!(app.scene().hit(110, 119), Some(COPY_INVITE));
    assert_eq!(app.scene().hit(320, 157), Some(DENOISE));
    app.action(DENOISE);
    assert!(!ctrl.denoise() && !Settings::load().denoise);
    app.action(DENOISE);
    assert!(ctrl.denoise());
    ctrl.set_denoise(false);
    app.event(Event::DenoiseFailed);
    assert!(!app.prefs.denoise && !ctrl.muted());
    assert_eq!(app.notice, DENOISE_ERROR);
    app.action(HIDE);
    app.draw();
    assert!(!app.worker.visible.load(Ordering::Relaxed));
    app.action(MUTE);
    assert!(ctrl.muted());
    app.event(Event::DeviceState(true));
    assert!(app.ready && app.notice.contains("重连设备"));
    app.event(Event::DeviceState(false));
    assert!(app.notice.contains("已恢复") && ctrl.muted());
    app.action(MUTE);
    assert!(app.notice.is_empty() && !ctrl.muted());
    app.action(LEAVE);
    assert!(stop.try_recv().is_ok());
    assert!(matches!(tasks.try_recv(), Ok(Request::List)));
    app.event(Event::Rooms(app.rooms.clone()));
    assert!(app.page == Page::Lobby);
    render(&app.scene(), "lobby")?;
    assert_eq!(app.scene().hit(60, 100), Some(FOCUS_ROOM_FIELD));
    assert_eq!(app.scene().hit(112, 86), Some(FOCUS_ROOM_FIELD));
    app.action(NEW_ROOM);
    app.action(FOCUS_ROOM_FIELD);
    render(&app.scene(), "create")?;
    assert_eq!(app.scene().hit(340, 100), Some(CREATE));
    app.action(BACK);
    assert_eq!(app.scene().hit(340, 100), Some(JOIN));
    assert!(tasks.try_recv().is_err());
    app.event(Event::SignedOut(true));
    assert!(app.rooms.is_empty());
    app.event(Event::Logged("Alice".into(), false, false));
    assert!(matches!(tasks.try_recv(), Ok(Request::List)));
    app.event(Event::Rooms(vec![]));
    assert_eq!(app.notice, SESSION_ONLY);
    Ok(())
}

fn render(scene: &paint::Scene, page: &str) -> Result<()> {
    let mut canvas = paint::Canvas::new()?;
    for dpi in [96, 120, 144, 192] {
        let (w, h) = (paint::WIDTH * dpi / 96, paint::HEIGHT * dpi / 96);
        for ([x, y, width, height], _) in &scene.hits {
            assert!(*x >= 0 && *y >= 0 && x + width <= paint::WIDTH && y + height <= paint::HEIGHT);
        }
        // Offscreen bitmap. Never capture the user's desktop.
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            let bitmap = CreateBitmap(w, h, 1, 32, std::ptr::null());
            let old = SelectObject(dc, bitmap);
            let painted = canvas.render(dc as _, w, h, dpi as f32, scene);
            let pixel = GetPixel(dc, 4, 4);
            SelectObject(dc, old);
            if dpi == 96
                && let Some(dir) = std::env::var_os("PUFF_TEST_RENDER_DIR")
            {
                // Optional offscreen snapshots of these synthetic fixtures only.
                let mut info = BITMAPINFO::default();
                let bytes = (w * h * 4) as usize;
                info.bmiHeader = BITMAPINFOHEADER {
                    biSize: 40,
                    biWidth: w,
                    biHeight: h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biSizeImage: bytes as u32,
                    ..Default::default()
                };
                let mut data = vec![0u8; 54 + bytes];
                data[..2].copy_from_slice(b"BM");
                data[2..6].copy_from_slice(&(54 + bytes as u32).to_le_bytes());
                data[10] = 54;
                let lines = GetDIBits(
                    dc,
                    bitmap,
                    0,
                    h as u32,
                    data[54..].as_mut_ptr().cast(),
                    &mut info,
                    DIB_RGB_COLORS,
                );
                assert_eq!(lines, h);
                data[14..54].copy_from_slice(std::slice::from_raw_parts(
                    (&info.bmiHeader as *const BITMAPINFOHEADER).cast(),
                    40,
                ));
                std::fs::write(
                    std::path::PathBuf::from(dir).join(format!("{page}.bmp")),
                    data,
                )?;
            }
            DeleteObject(bitmap);
            DeleteDC(dc);
            painted?;
            assert_eq!(pixel, theme::BG.swap_bytes() >> 8);
        }
    }
    Ok(())
}
