use std::fs;
use std::path::PathBuf;
use std::ptr;

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::models::AppSettings;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct StoredState {
    encrypted_token_b64: Option<String>,
    device_id: String,
    settings: AppSettings,
}

pub struct Storage {
    path: PathBuf,
    state: StoredState,
}

impl Storage {
    pub fn load() -> Self {
        let dir = app_data_dir();
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("state.json");

        let mut state: StoredState = fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();

        if state.device_id.is_empty() {
            state.device_id = format!("volna-{}", Uuid::new_v4().simple());
            let storage = Self { path, state };
            let _ = storage.save();
            return storage;
        }

        Self { path, state }
    }

    pub fn device_id(&self) -> &str {
        &self.state.device_id
    }

    pub fn settings(&self) -> AppSettings {
        self.state.settings.clone()
    }

    pub fn set_settings(&mut self, settings: AppSettings) {
        self.state.settings = settings;
        let _ = self.save();
    }

    pub fn set_settings_in_memory(&mut self, settings: AppSettings) {
        self.state.settings = settings;
    }

    pub fn flush(&self) {
        let _ = self.save();
    }

    pub fn load_token(&self) -> Option<String> {
        let enc_b64 = self.state.encrypted_token_b64.as_deref()?;
        let enc = B64.decode(enc_b64).ok()?;
        let raw = dpapi_unprotect(&enc)?;
        String::from_utf8(raw).ok()
    }

    pub fn save_token(&mut self, token: &str) {
        if let Some(enc) = dpapi_protect(token.as_bytes()) {
            self.state.encrypted_token_b64 = Some(B64.encode(enc));
            let _ = self.save();
        }
    }

    pub fn clear_token(&mut self) {
        self.state.encrypted_token_b64 = None;
        let _ = self.save();
    }

    fn save(&self) -> std::io::Result<()> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(&self.state).unwrap_or_default();
        fs::write(&self.path, json)
    }
}

pub fn app_data_dir() -> PathBuf {
    if let Ok(appdata) = std::env::var("APPDATA") {
        PathBuf::from(appdata).join("Volna")
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(".volna")
    }
}

pub fn webview_data_dir() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        PathBuf::from(local).join("Volna").join("webview")
    } else {
        app_data_dir().join("webview")
    }
}

#[cfg(windows)]
fn dpapi_protect(data: &[u8]) -> Option<Vec<u8>> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    unsafe {
        let mut input = CRYPT_INTEGER_BLOB {
            cbData: data.len() as u32,
            pbData: data.as_ptr() as *mut u8,
        };
        let mut output = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: ptr::null_mut(),
        };
        let ok = CryptProtectData(
            &mut input,
            ptr::null(),
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        );
        if ok == 0 || output.pbData.is_null() {
            return None;
        }
        let slice = std::slice::from_raw_parts(output.pbData, output.cbData as usize);
        let result = slice.to_vec();
        LocalFree(output.pbData as _);
        Some(result)
    }
}

#[cfg(windows)]
fn dpapi_unprotect(data: &[u8]) -> Option<Vec<u8>> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    unsafe {
        let mut input = CRYPT_INTEGER_BLOB {
            cbData: data.len() as u32,
            pbData: data.as_ptr() as *mut u8,
        };
        let mut output = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: ptr::null_mut(),
        };
        let ok = CryptUnprotectData(
            &mut input,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        );
        if ok == 0 || output.pbData.is_null() {
            return None;
        }
        let slice = std::slice::from_raw_parts(output.pbData, output.cbData as usize);
        let result = slice.to_vec();
        LocalFree(output.pbData as _);
        Some(result)
    }
}

#[cfg(not(windows))]
fn dpapi_protect(data: &[u8]) -> Option<Vec<u8>> {
    Some(data.to_vec())
}

#[cfg(not(windows))]
fn dpapi_unprotect(data: &[u8]) -> Option<Vec<u8>> {
    Some(data.to_vec())
}
