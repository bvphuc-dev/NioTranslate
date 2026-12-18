use crate::settings::AppSettings;
use std::str::FromStr;
use tauri::{AppHandle, Manager, PhysicalPosition, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut};

const OVERLAY_WIDTH: f64 = 390.0;
const OVERLAY_HEIGHT: f64 = 480.0;
const EDGE_GAP: f64 = 12.0;

pub fn create_overlay(
    app: &AppHandle,
    settings: &AppSettings,
) -> Result<(), Box<dyn std::error::Error>> {
    let window = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
        .title("NioTranslate")
        .inner_size(OVERLAY_WIDTH, OVERLAY_HEIGHT)
        .min_inner_size(OVERLAY_WIDTH, OVERLAY_HEIGHT)
        .max_inner_size(OVERLAY_WIDTH, OVERLAY_HEIGHT)
        .decorations(false)
        .transparent(true)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .visible(true)
        .build()?;
    position_window_right(&window)?;
    let _ = settings;
    Ok(())
}

pub fn place_overlay(app: &AppHandle, _settings: &AppSettings) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = position_window_right(&window);
    }
}

fn position_window_right(window: &tauri::WebviewWindow) -> tauri::Result<()> {
    let monitor = window.current_monitor()?.or(window.primary_monitor()?);
    if let Some(monitor) = monitor {
        let origin = monitor.position();
        let size = monitor.size();
        let scale = monitor.scale_factor();
        let width = (OVERLAY_WIDTH * scale) as i32;
        let height = (OVERLAY_HEIGHT * scale) as i32;
        let gap = (EDGE_GAP * scale) as i32;
        let x = origin.x + size.width as i32 - width - gap;
        let y = origin.y + (size.height as i32 - height) / 2;
        window.set_position(PhysicalPosition::new(x, y))?;
    }
    Ok(())
}

pub fn open_settings(app: &AppHandle) -> Result<(), String> {
    if let Some(window) = app.get_webview_window("settings") {
        window.show().map_err(|error| error.to_string())?;
        window.set_focus().map_err(|error| error.to_string())?;
        return Ok(());
    }
    let window = WebviewWindowBuilder::new(app, "settings", WebviewUrl::App("index.html".into()))
        .title("Cài đặt NioTranslate")
        .initialization_script("window.__AIDO_MODE__ = 'settings';")
        .inner_size(820.0, 680.0)
        .min_inner_size(680.0, 560.0)
        .center()
        .resizable(true)
        .build()
        .map_err(|error| error.to_string())?;
    window.set_focus().map_err(|error| error.to_string())
}

pub fn parse_hotkey(value: &str) -> Result<Option<Shortcut>, String> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    Shortcut::from_str(value)
        .map(Some)
        .map_err(|error| format!("Phím tắt không hợp lệ '{value}': {error}"))
}

pub fn update_hotkeys(
    app: &AppHandle,
    previous: Option<&AppSettings>,
    next: &AppSettings,
) -> Result<(), String> {
    let expand = parse_hotkey(&next.hotkey_expand)?;
    let translate = parse_hotkey(&next.hotkey_translate)?;
    if expand.is_some() && expand == translate {
        return Err("Hai phím tắt không được trùng nhau.".into());
    }

    let desired = [expand, translate]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
    let manager = app.global_shortcut();
    let old = previous
        .into_iter()
        .flat_map(|s| [&s.hotkey_expand, &s.hotkey_translate])
        .filter_map(|v| parse_hotkey(v).ok().flatten())
        .filter(|key| manager.is_registered(*key))
        .collect::<std::collections::HashSet<_>>();

    let mut added = Vec::new();
    let mut removed = Vec::new();
    let update = (|| -> Result<(), String> {
        for &key in &desired {
            if !manager.is_registered(key) {
                manager
                    .register(key)
                    .map_err(|error| format!("Không đăng ký được '{key}': {error}"))?;
                added.push(key);
            }
        }
        for &key in &old {
            if !desired.contains(&key) {
                manager
                    .unregister(key)
                    .map_err(|error| format!("Không gỡ được phím tắt '{key}': {error}"))?;
                removed.push(key);
            }
        }
        Ok(())
    })();
    if let Err(error) = update {
        let mut rollback_errors = Vec::new();
        for key in added {
            if let Err(rollback_error) = manager.unregister(key) {
                rollback_errors.push(rollback_error.to_string());
            }
        }
        for key in removed {
            if let Err(rollback_error) = manager.register(key) {
                rollback_errors.push(rollback_error.to_string());
            }
        }
        return if rollback_errors.is_empty() {
            Err(error)
        } else {
            Err(format!(
                "{error}; không khôi phục đủ phím tắt: {}",
                rollback_errors.join("; ")
            ))
        };
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::parse_hotkey;

    #[test]
    fn hotkeys_compare_by_parsed_identity() {
        assert_eq!(
            parse_hotkey("Alt+Shift+D").unwrap(),
            parse_hotkey("Shift+Alt+KeyD").unwrap()
        );
    }

    #[test]
    fn blank_disables_and_malformed_is_rejected() {
        assert_eq!(parse_hotkey("  ").unwrap(), None);
        assert!(parse_hotkey("Alt+NoSuchKey").is_err());
    }
}

#[cfg(windows)]
pub fn set_auto_launch(_app: &AppHandle, enabled: bool) -> Result<(), String> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
        KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
    };

    let key_path: Vec<u16> = "Software\\Microsoft\\Windows\\CurrentVersion\\Run\0"
        .encode_utf16()
        .collect();
    let value_name: Vec<u16> = "AidoNotchRust\0".encode_utf16().collect();
    let mut key: HKEY = null_mut();
    let mut disposition = 0;
    let open_status = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            key_path.as_ptr(),
            0,
            null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            null(),
            &mut key,
            &mut disposition,
        )
    };
    if open_status != 0 {
        return Err(format!(
            "Windows could not open the startup setting (error {open_status})."
        ));
    }
    let result = if enabled {
        let exe = std::env::current_exe().map_err(|error| error.to_string())?;
        let command = format!("\"{}\"", exe.display());
        let data: Vec<u16> = command.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            RegSetValueExW(
                key,
                value_name.as_ptr(),
                0,
                REG_SZ,
                data.as_ptr().cast(),
                (data.len() * 2) as u32,
            )
        }
    } else {
        let status = unsafe { RegDeleteValueW(key, value_name.as_ptr()) };
        if status == 2 {
            0
        } else {
            status
        }
    };
    unsafe {
        RegCloseKey(key);
    }
    if result == 0 {
        Ok(())
    } else {
        Err(format!(
            "Windows could not update the startup setting (error {result})."
        ))
    }
}

#[cfg(not(windows))]
pub fn set_auto_launch(_app: &AppHandle, enabled: bool) -> Result<(), String> {
    if enabled {
        Err("Auto-launch is currently supported on Windows only.".into())
    } else {
        Ok(())
    }
}
