#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod hover;
mod image_ocr;
mod image_translate;
mod settings;
mod settings_chrome;
mod translator;
mod windows;

use settings::{AppSettings, SettingsStore};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_global_shortcut::ShortcutState;

struct RuntimeState {
    settings: Mutex<SettingsStore>,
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
async fn image_ocr_png(window: tauri::WebviewWindow, request: tauri::ipc::Request<'_>) -> Result<Vec<image_ocr::OcrRegion>, String> {
    if window.label() != "main" { return Err("Chỉ khung dịch mới nhận ảnh.".into()); }
    match request.body() {
        tauri::ipc::InvokeBody::Raw(bytes) if bytes.len() <= 8 * 1024 * 1024 => image_ocr::recognize_png(bytes.to_vec()).await,
        _ => Err("Ảnh không hợp lệ hoặc quá 8 MB.".into()),
    }
}

#[tauri::command]
async fn translate_image_regions(window: tauri::WebviewWindow, state: State<'_, RuntimeState>, regions: Vec<image_translate::ImageSource>) -> Result<Vec<image_translate::ImageTranslation>, String> {
    if window.label() != "main" { return Err("Chỉ khung dịch mới dịch ảnh.".into()); }
    let settings = state.settings.lock().map_err(|_| "Không đọc được cài đặt dịch.".to_string())?.settings().clone();
    image_translate::translate_regions(&settings, regions).await
}

fn material_screenshot(mode: &'static str) {
    tauri::Builder::default()
        .setup(move |app| {
            let (width, height) = match mode {
                "settings" => (820.0, 680.0),
                "composer" => (hover::HOST_W, hover::HOST_H),
                _ => (610.0, 300.0),
            };
            tauri::WebviewWindowBuilder::new(app, "shot", tauri::WebviewUrl::App("index.html".into()))
                .title("NioTranslate — Xem trước")
                .inner_size(width, height)
                .decorations(false)
                .center()
                .resizable(false)
                .always_on_top(true)
                .focused(false)
                .initialization_script(format!("window.__NIO_SHOT__ = '{mode}';"))
                .build()?;
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("isolated NioTranslate material preview");
}

fn main() {
    if let Some(mode) = std::env::args_os().skip(1).find_map(|arg| match arg.to_str()? {
        "--preview-shot=rail" => Some("rail"),
        "--preview-shot=composer" => Some("composer"),
        "--preview-shot=settings" => Some("settings"),
        _ => None,
    }) {
        material_screenshot(mode);
        return;
    }

    tauri::Builder::default()
        .manage(settings_chrome::SettingsGate::default())
        .plugin(settings_chrome::init())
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
                        hover::dispatch(app, "pin");
                    } else if translate.as_ref() == Some(shortcut) {
                        hover::dispatch(app, "focus");
                    }
                })
                .build(),
        )
        .invoke_handler(tauri::generate_handler![
            get_settings,
            save_settings,
            translate_text,
            image_ocr_png,
            translate_image_regions,
            open_settings,
            hover::preview_hover
        ])
        .setup(|app| {
            let config_path = app.path().app_config_dir()?.join("settings.json");
            let store = SettingsStore::load(config_path);
            let settings = store.settings().clone();
            app.manage(RuntimeState {
                settings: Mutex::new(store),
            });

            app.manage(hover::HoverMenu::default());
            windows::create_overlay(app.handle(), &settings)?;
            if let Err(error) = windows::update_hotkeys(app.handle(), None, &settings) {
                eprintln!("Không đăng ký được phím tắt khi khởi động: {error}");
            }
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running NioTranslate");
}
