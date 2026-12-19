use serde::Deserialize;
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{plugin, Manager, Runtime, WebviewWindow};

#[derive(Default)]
pub struct SettingsGate(AtomicBool);
impl SettingsGate {
    pub fn ready(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
    pub fn set_ready(&self, ready: bool) {
        self.0.store(ready, Ordering::Release);
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum CaptionAction {
    Ready,
    Minimize,
    Close,
    Drag,
    Quit,
}

fn quit_allowed(label: &str, ready: bool, visible: bool, minimized: bool) -> bool {
    label == "settings" && ready && visible && !minimized
}

pub fn use_native_fallback<R: Runtime>(window: &WebviewWindow<R>) -> tauri::Result<()> {
    if window.label() != "settings" {
        return Ok(());
    }
    let _ = window.eval("window.__NIO_NATIVE_SETTINGS__=false;window.dispatchEvent(new Event('nio-settings-fallback'));");
    window.set_decorations(true)?;
    window.state::<SettingsGate>().set_ready(true);
    window.show()?;
    window.set_focus()
}

#[tauri::command]
async fn window_action<R: Runtime>(
    window: WebviewWindow<R>,
    action: CaptionAction,
) -> Result<(), String> {
    if window.label() != "settings" {
        return Err("Window controls are available only in Settings.".into());
    }
    let result = match action {
        CaptionAction::Ready => {
            if window.state::<SettingsGate>().ready() {
                return Ok(());
            }
            match window.show().and_then(|_| window.set_focus()) {
                Ok(()) => {
                    window.state::<SettingsGate>().set_ready(true);
                    Ok(())
                }
                Err(error) => Err(error),
            }
        }
        CaptionAction::Minimize => window.minimize(),
        CaptionAction::Close => window.close(),
        CaptionAction::Drag => window.start_dragging(),
        CaptionAction::Quit => {
            // The Settings button confirms explicitly before invoking this
            // action. Readiness is shared by custom and native fallback chrome.
            if !quit_allowed(
                window.label(),
                window.state::<SettingsGate>().ready(),
                window.is_visible().unwrap_or(false),
                window.is_minimized().unwrap_or(true),
            ) {
                return Err("Không thể thoát ứng dụng từ cửa sổ này.".into());
            }
            window.app_handle().exit(0);
            return Ok(());
        }
    };
    result.map_err(|_| "Settings window action failed.".into())
}

pub fn init<R: Runtime>() -> plugin::TauriPlugin<R> {
    plugin::Builder::new("settings-chrome")
        .invoke_handler(tauri::generate_handler![window_action])
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quit_requires_live_ready_settings_window() {
        assert!(quit_allowed("settings", true, true, false));
        assert!(!quit_allowed("main", true, true, false));
        assert!(!quit_allowed("shot", true, true, false));
        assert!(!quit_allowed("settings", false, true, false));
        assert!(!quit_allowed("settings", true, false, false));
        assert!(!quit_allowed("settings", true, true, true));
    }

    #[test]
    fn quit_is_a_separate_explicit_action() {
        assert!(matches!(
            serde_json::from_str::<CaptionAction>("\"quit\""),
            Ok(CaptionAction::Quit)
        ));
        assert!(matches!(
            serde_json::from_str::<CaptionAction>("\"close\""),
            Ok(CaptionAction::Close)
        ));
        assert!(serde_json::from_str::<CaptionAction>("\"exit\"").is_err());
    }
}
