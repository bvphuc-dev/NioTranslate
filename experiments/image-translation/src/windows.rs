use crate::hover::{Layout, Rect, View, CORNER_RADIUS, HOST_H, HOST_W, RAIL_H, RAIL_W};
use crate::settings::AppSettings;
use std::str::FromStr;
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut};

pub fn create_overlay(
    app: &AppHandle,
    _settings: &AppSettings,
) -> Result<(), Box<dyn std::error::Error>> {
    let panel = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
        .title("NioTranslate")
        .disable_drag_drop_handler()
        .inner_size(HOST_W, HOST_H)
        .decorations(false)
        .shadow(false)
        .transparent(true)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .focused(false)
        .visible(false)
        .build()?;
    panel.set_decorations(false)?;
    if !ensure_overlay_caption_free(&panel) { return Err(std::io::Error::other("Overlay native caption could not be disabled").into()); }
    panel.set_ignore_cursor_events(true)?;
    refresh_layout(app);
    let event_app = app.clone();
    let event_panel = panel.clone();
    panel.on_window_event(move |event| match event {
        WindowEvent::Focused(active) => {
            if *active && !ensure_overlay_caption_free(&event_panel) { crate::hover::invalidate_layout(&event_app, &event_panel); }
            else { crate::hover::window_focus(&event_app, *active); }
        }
        _ => {}
    });
    #[cfg(windows)]
    crate::hover::start_native_gate(app);
    Ok(())
}

pub fn refresh_layout(app: &AppHandle) {
    let Some(panel) = app.get_webview_window("main") else { return; };
    let Ok(Some(display)) = panel.primary_monitor() else {
        crate::hover::invalidate_layout(app, &panel);
        return;
    };
    let origin = display.position();
    let size = display.size();
    let work = display.work_area();
    let rect = |x: i32, y: i32, w: u32, h: u32| Rect {
        left: x, top: y, right: x.saturating_add(w as i32), bottom: y.saturating_add(h as i32)
    };
    let Some(layout) = Layout::new(
        rect(origin.x, origin.y, size.width, size.height),
        rect(work.position.x, work.position.y, work.size.width, work.size.height),
        display.scale_factor(),
    ) else { crate::hover::invalidate_layout(app, &panel); return; };
    if !crate::hover::needs_layout(app, layout) { return; }
    let was_focused = panel.is_focused().unwrap_or(false);
    let _ = panel.set_ignore_cursor_events(true);
    set_visibility(&panel, false);
    if !place_host(&panel, layout) { crate::hover::invalidate_layout(app, &panel); return; }
    crate::hover::install_layout(app, layout, was_focused);
}

#[cfg(windows)]
fn place_host(panel: &WebviewWindow, layout: Layout) -> bool {
    use windows_sys::Win32::{Foundation::{RECT,POINT},Graphics::Gdi::ClientToScreen,
        UI::WindowsAndMessaging::{GetClientRect,SetWindowPos,SWP_NOACTIVATE,SWP_NOOWNERZORDER,SWP_NOZORDER}};
    let Ok(handle) = panel.hwnd() else { return false; };
    let hwnd = handle.0 as _;
    let r = layout.host;
    let mut pos = POINT{x:0,y:0};
    let mut client = RECT{left:0,top:0,right:0,bottom:0};
    unsafe {
        SetWindowPos(hwnd,std::ptr::null_mut(),r.left,r.top,r.width(),r.height(),SWP_NOACTIVATE|SWP_NOOWNERZORDER|SWP_NOZORDER)!=0
            && ClientToScreen(hwnd,&mut pos)!=0 && GetClientRect(hwnd,&mut client)!=0
            && pos.x==r.left && pos.y==r.top && client.right-client.left==r.width() && client.bottom-client.top==r.height()
    }
}
#[cfg(not(windows))]
fn place_host(_panel: &WebviewWindow, _layout: Layout) -> bool { false }


#[cfg(windows)]
pub fn clip_to_surface(window: &WebviewWindow, layout: Layout, view: View) -> bool {
    if !ensure_overlay_caption_free(window) { return false; }
    use windows_sys::Win32::{
        Foundation::{POINT, RECT},
        Graphics::Gdi::{ClientToScreen, CombineRgn, CreateRectRgn, CreateRoundRectRgn, DeleteObject, SetWindowRgn, RGN_OR},
        UI::WindowsAndMessaging::{GetClientRect, GetWindowRect},
    };
    let Ok(handle) = window.hwnd() else { return false; };
    let hwnd = handle.0 as windows_sys::Win32::Foundation::HWND;
    let mut client = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    let mut outer = client;
    let mut origin = POINT { x: 0, y: 0 };
    unsafe {
        if GetClientRect(hwnd, &mut client) == 0 || GetWindowRect(hwnd, &mut outer) == 0
            || ClientToScreen(hwnd, &mut origin) == 0 { return false; }
        let w = client.right - client.left;
        let h = client.bottom - client.top;
        if w < 1 || h < 1 || origin.x != outer.left || origin.y != outer.top || w != outer.right - outer.left || h != outer.bottom - outer.top { return false; }
        let (surface_w, surface_h) = match view {
            View::Hidden => return false,
            View::Rail => (layout.px(RAIL_W).min(w), layout.px(RAIL_H).min(h)),
            View::Composer => (w, h),
        };
        let left = origin.x - outer.left + w - surface_w;
        let top = origin.y - outer.top;
        let diameter = (layout.px(CORNER_RADIUS) * 2).min(surface_w).min(surface_h);
        let right = left + surface_w;
        let bottom = top + surface_h;
        let region = CreateRoundRectRgn(left, top, right, bottom, diameter, diameter);
        if region.is_null() { return false; }
        // Only the exposed (left) corners are rounded. The other side is
        // flush with the monitor edge; no focusable transparent corner.
        let cap = CreateRectRgn(left + surface_w / 2, top, right, bottom);
        if cap.is_null() { let _ = DeleteObject(region); return false; }
        let merged = CombineRgn(region, region, cap, RGN_OR);
        let _ = DeleteObject(cap);
        if merged == 0 { let _ = DeleteObject(region); return false; }

        // On success Windows owns the region handle; on failure we must release it.
        if SetWindowRgn(hwnd, region, 1) != 0 { return true; }
        let _ = DeleteObject(region);
    }
    false
}

#[cfg(not(windows))]
pub fn clip_to_surface(_window: &WebviewWindow, _layout: Layout, _view: View) -> bool { false }

pub fn set_visibility(window: &WebviewWindow, visible: bool) -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            IsWindowVisible, SetWindowPos, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER,
            SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW,
        };
        let Ok(handle) = window.hwnd() else { return false; };
        if visible && window.label() == "main" && !ensure_overlay_caption_free(window) {
            return false;
        }
        let flags = SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOOWNERZORDER
            | if visible { SWP_SHOWWINDOW } else { SWP_HIDEWINDOW };
        unsafe { SetWindowPos(handle.0 as _, std::ptr::null_mut(), 0, 0, 0, 0, flags) != 0 && (IsWindowVisible(handle.0 as _) != 0) == visible }
    }
    #[cfg(not(windows))]
    {
        if visible { window.show().is_ok() } else { window.hide().is_ok() }
    }
}

#[cfg(windows)]
pub fn has_passthrough(window: &WebviewWindow) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowLongPtrW, GWL_EXSTYLE, WS_EX_LAYERED, WS_EX_TRANSPARENT};
    let Ok(handle) = window.hwnd() else { return false; };
    let mask = (WS_EX_LAYERED | WS_EX_TRANSPARENT) as isize;
    // Read only our own HWND flags; verify the cursor-ignoring mode actually took effect.
    unsafe { GetWindowLongPtrW(handle.0 as _, GWL_EXSTYLE) & mask == mask }
}

#[cfg(not(windows))]
pub fn has_passthrough(_window: &WebviewWindow) -> bool { false }


#[cfg(windows)]
pub fn accepts_pointer(window: &WebviewWindow) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowLongPtrW,GWL_EXSTYLE,WS_EX_TRANSPARENT};
    let Ok(handle) = window.hwnd() else { return false; };
    unsafe { GetWindowLongPtrW(handle.0 as _, GWL_EXSTYLE) & WS_EX_TRANSPARENT as isize == 0 }
}
#[cfg(not(windows))]
pub fn accepts_pointer(_window: &WebviewWindow) -> bool { false }

#[cfg(windows)]
pub fn ensure_overlay_caption_free(panel: &WebviewWindow) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, SetWindowLongPtrW, SetWindowPos, GWL_STYLE, SWP_FRAMECHANGED,
        SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER, WS_CAPTION,
        WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_SYSMENU, WS_THICKFRAME,
    };
    if panel.label() != "main" {
        return false;
    }
    let Ok(handle) = panel.hwnd() else { return false; };
    let hwnd = handle.0 as _;
    // Repair the native HWND rather than relying on a cached decorations flag.
    // Only this custom overlay is frameless; leave Settings and every extended
    // style (including click-through) untouched.
    let frame_bits =
        (WS_CAPTION | WS_THICKFRAME | WS_SYSMENU | WS_MINIMIZEBOX | WS_MAXIMIZEBOX) as isize;
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        if style == 0 {
            return false;
        }
        if style & frame_bits == 0 {
            return true;
        }
        let _ = SetWindowLongPtrW(hwnd, GWL_STYLE, style & !frame_bits);
        let updated = SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOOWNERZORDER | SWP_NOSIZE | SWP_NOZORDER,
        );
        let observed = GetWindowLongPtrW(hwnd, GWL_STYLE);
        updated != 0 && observed != 0 && observed & frame_bits == 0
    }
}
#[cfg(not(windows))]
pub fn ensure_overlay_caption_free(panel: &WebviewWindow) -> bool {
    panel.label() == "main" && !panel.is_decorated().unwrap_or(true)
}


pub fn open_settings(app: &AppHandle) -> Result<(), String> {
    use crate::settings_chrome::SettingsGate;
    let gate = app.state::<SettingsGate>();
    if let Some(window) = app.get_webview_window("settings") {
        if window.is_minimized().unwrap_or(false) {
            window.unminimize().map_err(|error| error.to_string())?;
        }
        if gate.ready() {
            window.show().map_err(|error| error.to_string())?;
            window.set_focus().map_err(|error| error.to_string())?;
        }
        return Ok(());
    }
    gate.set_ready(false);
    let builder = || WebviewWindowBuilder::new(app, "settings", WebviewUrl::App("index.html".into()))
        .title("Cài đặt NioTranslate")
        .inner_size(820.0, 680.0)
        .min_inner_size(680.0, 560.0)
        .center()
        .resizable(true)
        .visible(false);
    let window = if cfg!(windows) {
        match builder()
            .decorations(false)
            .shadow(false)
            .transparent(true)
            .initialization_script("window.__AIDO_MODE__='settings';window.__NIO_NATIVE_SETTINGS__=true;")
            .build()
        {
            Ok(settings) if settings.is_decorated().unwrap_or(true) => {
                // Never show both Windows chrome and the custom caption.
                crate::settings_chrome::use_native_fallback(&settings).map_err(|e| e.to_string())?;
                return Ok(());
            }
            Ok(settings) => settings,
            Err(error) if app.get_webview_window("settings").is_some() => return Err(error.to_string()),
            Err(_) => builder().initialization_script("window.__AIDO_MODE__='settings';").build().map_err(|e| e.to_string())?,
        }
    } else {
        builder().initialization_script("window.__AIDO_MODE__='settings';").build().map_err(|e| e.to_string())?
    };
    // Keep the first visible paint themed. Recover with a single standard
    // caption if the local renderer cannot complete its ready handshake.
    let watch_app = app.clone();
    let watch_window = window.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(4)).await;
        let main_app = watch_app.clone();
        let _ = watch_app.run_on_main_thread(move || {
            if !watch_window.is_visible().unwrap_or(false)
                && !main_app.state::<SettingsGate>().ready()
            {
                let _ = crate::settings_chrome::use_native_fallback(&watch_window);
            }
        });
    });
    Ok(())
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
    let value_name: Vec<u16> = "NioTranslateSettingsNativePreview\0".encode_utf16().collect();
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
