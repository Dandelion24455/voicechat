//! Windows-only process counters and optional system mute shortcut.
use crate::audio::Controls;
use anyhow::{Context, Result};
use std::{
    ptr::null_mut,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::FILETIME,
    System::{
        ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
        Threading::{GetCurrentProcess, GetProcessTimes},
    },
    UI::{
        Input::KeyboardAndMouse::{
            MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey, VK_M,
        },
        WindowsAndMessaging::{MSG, PM_REMOVE, PeekMessageW, WM_HOTKEY},
    },
};

const MUTE: i32 = 1;

// This must stay on the registering thread, including during Drop.
pub struct Hotkey(std::marker::PhantomData<*mut ()>);

impl Hotkey {
    pub fn register() -> Result<Self> {
        // SAFETY: a null HWND binds the shortcut to this thread's queue.
        let ok = unsafe {
            RegisterHotKey(
                null_mut(),
                MUTE,
                MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
                VK_M.into(),
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error())
                .context("cannot register Ctrl+Alt+M, retry without --hotkey");
        }
        eprintln!("已启用全局静音键 Ctrl+Alt+M");
        Ok(Self(std::marker::PhantomData))
    }
}

impl Drop for Hotkey {
    fn drop(&mut self) {
        // SAFETY: same current-thread runtime and ID used by register().
        unsafe {
            UnregisterHotKey(null_mut(), MUTE);
        }
    }
}

pub async fn listen(controls: &Controls) {
    let mut poll = tokio::time::interval(Duration::from_millis(40));
    poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        poll.tick().await;
        let mut msg = MSG::default();
        // SAFETY: msg is writable, and we request only registered shortcut messages.
        while unsafe { PeekMessageW(&mut msg, null_mut(), WM_HOTKEY, WM_HOTKEY, PM_REMOVE) } != 0 {
            if msg.message == WM_HOTKEY && msg.wParam == MUTE as usize {
                eprintln!("muted={}", controls.toggle());
            }
        }
    }
}

pub struct Usage {
    last: Option<(Instant, u64)>,
}

fn file_ticks(t: FILETIME) -> u64 {
    (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)
}

fn process_time() -> Option<(Instant, u64)> {
    let [mut created, mut exit, mut kernel, mut user] = [FILETIME::default(); 4];
    // SAFETY: the current-process pseudo-handle is valid and all output slots are distinct.
    let ok = unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut exit,
            &mut kernel,
            &mut user,
        )
    };
    (ok != 0).then(|| (Instant::now(), file_ticks(kernel) + file_ticks(user)))
}

impl Usage {
    pub fn new() -> Self {
        Self {
            last: process_time(),
        }
    }

    pub fn report(&mut self) {
        let Some((now, ticks)) = process_time() else {
            return;
        };
        let Some((prev, old)) = self.last.replace((now, ticks)) else {
            return;
        };
        let elapsed = now.duration_since(prev).as_secs_f64();
        if elapsed <= 0. {
            return;
        }
        // GetProcessTimes uses units of 100 ns. 100% means one full logical CPU.
        let percent = ticks.saturating_sub(old) as f64 / (100_000. * elapsed);
        let mut memory = PROCESS_MEMORY_COUNTERS::default();
        let size = std::mem::size_of_val(&memory) as u32;
        memory.cb = size;
        // SAFETY: the buffer and byte count describe exactly one writable counters struct.
        if unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut memory, size) } != 0 {
            eprintln!(
                "cpu_one_core={percent:.2}% working_set={:.2} MiB",
                memory.WorkingSetSize as f64 / 1048576.
            );
        }
    }
}

pub fn attach() {
    use windows_sys::Win32::System::Console::*;
    // GUI builds do not allocate a console on launch.
    unsafe {
        if AttachConsole(ATTACH_PARENT_PROCESS) == 0 && GetConsoleCP() == 0 {
            AllocConsole();
        }
    }
}

fn read(prompt: &str) -> Result<String> {
    use std::io::{self, Write};
    print!("{prompt}");
    io::stdout().flush()?;
    let mut line = String::new();
    anyhow::ensure!(io::stdin().read_line(&mut line)? > 0, "console closed");
    Ok(line.trim().to_owned())
}

pub fn prompt() -> Result<crate::cli::Command> {
    use crate::cli::{Command, parse};
    println!("Puff  |  Windows x64  |  WASAPI");
    let choice = read("回车 静音入房    1 列出设备    2 本地耳麦自检    q 退出 > ")?;
    match choice.as_str() {
        "1" => return Ok(Command::List),
        "q" => std::process::exit(0),
        "" | "2" => {}
        _ => anyhow::bail!("unknown choice"),
    }
    let mut args = if choice == "2" {
        vec![String::from("--check-audio")]
    } else {
        let user = read("用户名 > ")?;
        let code = read("四位邀请码 > ")?;
        let mut args = vec![user, code, String::from("--muted")];
        if read("启用智能语音增强？[Y/n] > ")?.eq_ignore_ascii_case("n") {
            args.push(String::from("--no-rnnoise"));
        }
        if read("启用外放回声消除？[y/N] > ")?.eq_ignore_ascii_case("y") {
            args.push("--aec".into());
        }
        if read("启用全局静音键 Ctrl+Alt+M？[y/N] > ")?.eq_ignore_ascii_case("y") {
            args.push(String::from("--hotkey"));
        }
        args
    };
    if read("手动选择麦克风和耳机？[y/N] > ")?.eq_ignore_ascii_case("y") {
        crate::audio::list_devices()?;
        for kind in ["--input", "--output"] {
            let number = read(&format!("{kind} 设备编号（回车使用默认设备）> "))?;
            if !number.is_empty() {
                let number = number.parse::<std::num::NonZeroUsize>()?;
                args.extend([kind.to_owned(), number.to_string()]);
            }
        }
    }
    parse(args)
}
