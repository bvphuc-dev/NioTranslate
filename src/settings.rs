use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{fs, path::PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub placement: String,
    pub theme: String,
    pub locale: String,
    pub target_lang: String,
    pub hotkey_expand: String,
    pub hotkey_translate: String,
    pub api_base_url: String,
    pub api_model: String,
    pub api_key: String,
    pub auto_launch: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            placement: "edge-right".into(),
            theme: "dark".into(),
            locale: "vi".into(),
            target_lang: "vi".into(),
            hotkey_expand: "Alt+K".into(),
            hotkey_translate: "Alt+Shift+D".into(),
            api_base_url: "https://codex.fosta.app/v1".into(),
            api_model: "gpt-6.2-sol".into(),
            api_key: String::new(),
            auto_launch: false,
        }
    }
}

pub struct SettingsStore {
    path: PathBuf,
    settings: AppSettings,
}

impl SettingsStore {
    pub fn load(path: PathBuf) -> Self {
        let settings = fs::read(&path)
            .ok()
            .and_then(|bytes| {
                let mut value: Value = serde_json::from_slice(&bytes).ok()?;
                if let Some(key) = value
                    .get("api_key")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                {
                    if let Some(encrypted) = key.strip_prefix("dpapi:") {
                        let decrypted = unprotect_api_key(&decode_hex(encrypted)?).ok()?;
                        value["api_key"] = Value::String(String::from_utf8(decrypted).ok()?);
                    }
                }
                serde_json::from_value::<AppSettings>(value).ok()
            })
            .unwrap_or_default();
        Self { path, settings }
    }

    pub fn settings(&self) -> &AppSettings {
        &self.settings
    }

    pub fn save(&mut self, mut next: AppSettings) -> Result<(), String> {
        next.placement = if next.placement == "edge-right" {
            next.placement
        } else {
            "edge-right".into()
        };
        next.theme = if next.theme == "light" {
            "light".into()
        } else {
            "dark".into()
        };
        next.locale = if next.locale == "en" {
            "en".into()
        } else {
            "vi".into()
        };
        next.target_lang = next.target_lang.trim().chars().take(16).collect();
        next.api_base_url = next
            .api_base_url
            .trim()
            .trim_end_matches('/')
            .chars()
            .take(512)
            .collect();
        next.api_model = next.api_model.trim().chars().take(128).collect();
        next.api_key = next.api_key.trim().chars().take(4096).collect();

        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("Could not create settings directory: {error}"))?;
        }
        let mut persisted = serde_json::to_value(&next).map_err(|error| error.to_string())?;
        if !next.api_key.is_empty() {
            let protected = protect_api_key(next.api_key.as_bytes())?;
            persisted["api_key"] = Value::String(format!("dpapi:{}", encode_hex(&protected)));
        }
        let bytes = serde_json::to_vec_pretty(&persisted).map_err(|error| error.to_string())?;
        fs::write(&self.path, bytes)
            .map_err(|error| format!("Could not save settings: {error}"))?;
        self.settings = next;
        Ok(())
    }
}

fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        output.push(HEX[(byte >> 4) as usize] as char);
        output.push(HEX[(byte & 0x0f) as usize] as char);
    }
    output
}

fn decode_hex(value: &str) -> Option<Vec<u8>> {
    if value.len() % 2 != 0 {
        return None;
    }
    value
        .as_bytes()
        .chunks_exact(2)
        .map(|pair| {
            let digit = |byte: u8| match byte {
                b'0'..=b'9' => Some(byte - b'0'),
                b'a'..=b'f' => Some(byte - b'a' + 10),
                b'A'..=b'F' => Some(byte - b'A' + 10),
                _ => None,
            };
            Some(digit(pair[0])? * 16 + digit(pair[1])?)
        })
        .collect()
}

#[cfg(windows)]
fn protect_api_key(bytes: &[u8]) -> Result<Vec<u8>, String> {
    use windows_sys::Win32::Foundation::{GetLastError, LocalFree};
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };
    let input = CRYPT_INTEGER_BLOB {
        cbData: bytes.len() as u32,
        pbData: bytes.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    let ok = unsafe {
        CryptProtectData(
            &input,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };
    if ok == 0 {
        return Err(format!(
            "Windows could not protect the API key (error {}).",
            unsafe { GetLastError() }
        ));
    }
    let protected =
        unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec() };
    unsafe {
        LocalFree(output.pbData as _);
    }
    Ok(protected)
}

#[cfg(not(windows))]
fn protect_api_key(_bytes: &[u8]) -> Result<Vec<u8>, String> {
    Err("Secure API key storage is only enabled on Windows.".into())
}

#[cfg(windows)]
fn unprotect_api_key(bytes: &[u8]) -> Result<Vec<u8>, String> {
    use windows_sys::Win32::Foundation::{GetLastError, LocalFree};
    use windows_sys::Win32::Security::Cryptography::{
        CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };
    let input = CRYPT_INTEGER_BLOB {
        cbData: bytes.len() as u32,
        pbData: bytes.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    let ok = unsafe {
        CryptUnprotectData(
            &input,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };
    if ok == 0 {
        return Err(format!(
            "Windows could not read the protected API key (error {}).",
            unsafe { GetLastError() }
        ));
    }
    let cleartext =
        unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec() };
    unsafe {
        LocalFree(output.pbData as _);
    }
    Ok(cleartext)
}

#[cfg(not(windows))]
fn unprotect_api_key(_bytes: &[u8]) -> Result<Vec<u8>, String> {
    Err("Secure API key storage is only enabled on Windows.".into())
}
