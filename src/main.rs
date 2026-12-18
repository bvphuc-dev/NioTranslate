#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod settings;
mod translator;
mod windows;

use settings::{AppSettings, SettingsStore};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_global_shortcut::ShortcutState;

struct RuntimeState {
    settings: Mutex<SettingsStore>,
    expanded: Mutex<bool>,
}

#[tauri::command]
fn get_settings(state: State<'_, RuntimeState>) -> AppSettings {
    state
        .settings
        .lock()
        .expect("settings lock poisoned")
        .settings()
        .clone()
}

#[tauri::command]
async fn save_settings(
    app: AppHandle,
    state: State<'_, RuntimeState>,
    settings: AppSettings,
) -> Result<AppSettings, String> {
    let mut store = state
        .settings
        .lock()
        .map_err(|_| "Settings are unavailable".to_string())?;
    let previous = store.settings().clone();
    windows::update_hotkeys(&app, Some(&previous), &settings)?;
    if settings.auto_launch != previous.auto_launch {
        if let Err(error) = windows::set_auto_launch(&app, settings.auto_launch) {
            return match windows::update_hotkeys(&app, Some(&settings), &previous) {
                Ok(()) => Err(error),
                Err(rollback) => Err(format!("{error}; {rollback}")),
            };
        }
    }
    if let Err(error) = store.save(settings.clone()) {
        let mut errors = vec![error];
        if settings.auto_launch != previous.auto_launch {
            if let Err(error) = windows::set_auto_launch(&app, previous.auto_launch) {
                errors.push(error);
            }
        }
        if let Err(error) = windows::update_hotkeys(&app, Some(&settings), &previous) {
            errors.push(error);
        }
        return Err(errors.join("; "));
    }
    let next = store.settings().clone();
    drop(store);
    windows::place_overlay(&app, &next);
    let _ = app.emit("settings-updated", next.clone());
    Ok(next)
}

#[tauri::command]
async fn translate_text(
    state: State<'_, RuntimeState>,
    text: String,
    target_lang: Option<String>,
) -> Result<String, String> {
    let settings = state
        .settings
        .lock()
        .map_err(|_| "Settings are unavailable".to_string())?
        .settings()
        .clone();
    translator::translate(&settings, &text, target_lang.as_deref()).await
}

#[tauri::command]
async fn open_settings(app: AppHandle) -> Result<(), String> {
    windows::open_settings(&app)
}

#[tauri::command]
fn toggle_expanded(app: AppHandle, state: State<'_, RuntimeState>) -> bool {
    let mut expanded = state.expanded.lock().expect("expanded lock poisoned");
    *expanded = !*expanded;
    let _ = app.emit("overlay-expanded", *expanded);
    *expanded
}

fn main() {
    tauri::Builder::default()
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    if event.state() != ShortcutState::Pressed {
                        return;
                    }
                    let state = app.state::<RuntimeState>();
                    let Ok(settings) = state.settings.try_lock() else {
                        return;
                    };
                    let settings = settings.settings();
                    let expand = windows::parse_hotkey(&settings.hotkey_expand)
                        .ok()
                        .flatten();
                    let translate = windows::parse_hotkey(&settings.hotkey_translate)
                        .ok()
                        .flatten();
                    if expand.as_ref() == Some(shortcut) {
                        let _ = app.emit("open-command-palette", ());
                    } else if translate.as_ref() == Some(shortcut) {
                        let _ = app.emit("open-translator", ());
                    }
                })
                .build(),
        )
        .invoke_handler(tauri::generate_handler![
            get_settings,
            save_settings,
            translate_text,
            open_settings,
            toggle_expanded
        ])
        .setup(|app| {
            let config_path = app.path().app_config_dir()?.join("settings.json");
            let store = SettingsStore::load(config_path);
            let settings = store.settings().clone();
            app.manage(RuntimeState {
                settings: Mutex::new(store),
                expanded: Mutex::new(false),
            });

            windows::create_overlay(app.handle(), &settings)?;
            if let Err(error) = windows::update_hotkeys(app.handle(), None, &settings) {
                eprintln!("Không đăng ký được phím tắt khi khởi động: {error}");
            }
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running NioTranslate");
}
