use super::wide;
use serde::{Deserialize, Serialize};
use std::io::{self, ErrorKind};
use windows_sys::Win32::{
    Foundation::{ERROR_NOT_FOUND, GetLastError},
    Security::Credentials::*,
};
use winreg::{RegKey, enums::*};

#[cfg(not(test))]
const KEY: &str = r"Software\Puff\Native";
#[cfg(not(test))]
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(not(test))]
const LEGACY: &str = "Puff.Native/https://dandelions.fun";

// Tests must never access the real startup key or account.
#[cfg(test)]
pub const KEY: &str = r"Software\Puff\Native_Test_89332c11";
#[cfg(test)]
const RUN: &str = KEY;
#[cfg(test)]
const LEGACY: &str = "Puff.UnitTest.89332c11/localhost";

#[cfg(not(test))]
const TARGET: &str = "Puff.Native/session-v1/https://dandelions.fun";
#[cfg(test)]
const TARGET: &str = "Puff.UnitTest.89332c11/session-v1/localhost";

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub remember: bool,
    pub autojoin: bool,
    pub muted: bool,
    // v0.6.0 persisted false even for untouched settings. Start the opt-out
    // preference once on upgrade and honor every subsequent choice.
    #[serde(rename = "rnnoise_enabled")]
    pub denoise: bool,
    pub aec: bool,
    pub hotkey: bool,
    pub volume: u8,
    pub input: String,
    pub output: String,
    pub owner: String,
    pub recent: Vec<String>,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            remember: true,
            autojoin: false,
            muted: true,
            denoise: true,
            aec: false,
            hotkey: true,
            volume: 100,
            input: String::new(),
            output: String::new(),
            owner: String::new(),
            recent: vec![],
        }
    }
}
impl Settings {
    pub fn load() -> Self {
        let raw: io::Result<String> = RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey(KEY)
            .and_then(|k| k.get_value("Preferences"));
        raw.ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }
    pub fn save(&self) -> io::Result<()> {
        let (key, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(KEY)?;
        key.set_value("Preferences", &serde_json::to_string(self)?)
    }
    pub fn account(&mut self, name: &str) {
        if self.owner != name {
            self.recent.clear();
            self.owner = name.to_owned();
        }
    }
    pub fn visit(&mut self, id: &str) {
        self.recent.retain(|s| s != id);
        self.recent.insert(0, id.to_owned());
        self.recent.truncate(16);
    }
    pub fn automatic(&self) -> Option<&str> {
        self.recent
            .first()
            .filter(|_| self.autojoin && self.remember)
            .map(String::as_str)
    }
}
pub fn startup() -> bool {
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(RUN)
        .and_then(|k| k.get_value::<String, _>("PuffNative"))
        .is_ok()
}
pub fn set_startup(enabled: bool) -> io::Result<()> {
    let (key, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(RUN)?;
    if enabled {
        let path = std::env::current_exe()?;
        let command = format!("\"{}\" --tray", path.display());
        if command.encode_utf16().count() >= 260 {
            return Err(io::Error::other("path too long"));
        }
        key.set_value("PuffNative", &command)
    } else {
        match key.delete_value("PuffNative") {
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
            r => r,
        }
    }
}

// Only the desktop client, bound to a fixed HTTPS origin, may read this entry.
// The password is never part of Settings, command-line arguments or log messages.
pub fn remember(name: &str, session: &str) -> io::Result<()> {
    write_credential(TARGET, name, session)
}
fn write_credential(key: &str, name: &str, session: &str) -> io::Result<()> {
    let mut target = wide(key);
    let mut user = wide(name);
    let mut blob = session.as_bytes().to_vec();
    let cred = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: target.as_mut_ptr(),
        UserName: user.as_mut_ptr(),
        CredentialBlob: blob.as_mut_ptr(),
        CredentialBlobSize: blob.len() as u32,
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        ..Default::default()
    };
    // SAFETY: all buffers live until the synchronous call returns.
    if unsafe { CredWriteW(&cred, 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
pub fn forget() -> io::Result<()> {
    delete(TARGET)
}
pub fn clear_legacy() -> io::Result<()> {
    delete(LEGACY)
}
fn delete(target: &str) -> io::Result<()> {
    // SAFETY: the temporary UTF-16 name is NUL terminated and valid for this call.
    unsafe {
        if CredDeleteW(wide(target).as_ptr(), CRED_TYPE_GENERIC, 0) == 0
            && GetLastError() != ERROR_NOT_FOUND
        {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}
pub fn read() -> Option<(String, String)> {
    let mut raw = std::ptr::null_mut();
    // SAFETY: the returned credential and its fields belong to CredRead until CredFree.
    unsafe {
        if CredReadW(wide(TARGET).as_ptr(), CRED_TYPE_GENERIC, 0, &mut raw) == 0 {
            return None;
        }
        let c = &*raw;
        let pair = (|| {
            if c.UserName.is_null() || c.CredentialBlob.is_null() || c.CredentialBlobSize == 0 {
                return None;
            }
            let name = windows::core::PCWSTR(c.UserName).to_string().ok()?;
            let pass = std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize);
            if pass.len() != 64 || !pass.iter().all(u8::is_ascii_hexdigit) {
                return None;
            }
            Some((name, std::str::from_utf8(pass).ok()?.to_owned()))
        })();
        CredFree(raw.cast());
        pair
    }
}

#[test]
#[ignore = "uses a disposable Windows credential"]
fn migrate_old_password() {
    fn exists() -> bool {
        let mut raw = std::ptr::null_mut();
        unsafe {
            if CredReadW(wide(LEGACY).as_ptr(), CRED_TYPE_GENERIC, 0, &mut raw) == 0 {
                assert_eq!(GetLastError(), ERROR_NOT_FOUND);
                return false;
            }
            CredFree(raw.cast());
            true
        }
    }
    assert!(!exists());
    write_credential(LEGACY, "demo", "test-only-123").unwrap();
    assert!(exists());
    clear_legacy().unwrap();
    assert!(!exists());
    clear_legacy().unwrap();
}

#[test]
fn history_is_scoped_and_automatic_join_is_opt_in() {
    let mut s = Settings::default();
    s.account("alpha");
    s.visit("1");
    s.visit("2");
    s.visit("1");
    assert_eq!(s.recent, ["1", "2"]);
    assert!(s.automatic().is_none());
    s.autojoin = true;
    assert_eq!(s.automatic(), Some("1"));
    s.remember = false;
    assert!(s.automatic().is_none());
    s.account("beta");
    assert!(s.recent.is_empty());
}

#[test]
fn upgrade_enables_noise_suppression_once() {
    assert!(Settings::default().denoise);
    let mut prefs: Settings =
        serde_json::from_str(r#"{"denoise":false,"volume":67,"muted":true}"#).unwrap();
    assert!(prefs.denoise && prefs.muted);
    assert_eq!(prefs.volume, 67);
    prefs.denoise = false;
    let saved: Settings = serde_json::from_str(&serde_json::to_string(&prefs).unwrap()).unwrap();
    assert!(!saved.denoise);
}
