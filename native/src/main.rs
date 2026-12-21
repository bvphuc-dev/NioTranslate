#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![cfg(windows)]

mod capture_select;
mod ocr_language_chooser;
mod ocr_page;
mod composer;
mod glass_windows;
mod hotkeys;
mod rail;
mod screen_flow;
mod screen_image_viewer;
mod screen_ocr;
#[cfg(not(feature = "public-prototype"))]
mod settings;
#[cfg(feature = "public-prototype")]
#[path = "settings_public.rs"]
mod settings;
mod settings_ui;
#[cfg(not(feature = "public-prototype"))]
mod translator;
#[cfg(feature = "public-prototype")]
#[path = "translator_public.rs"]
mod translator;
#[cfg(feature = "public-prototype")]
mod startup;
mod tray;

use settings::AppSettings;
use std::{
    cell::{Cell, RefCell},
    ptr::{null, null_mut},
    sync::{mpsc, OnceLock},
};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HWND, LPARAM, LRESULT, WPARAM,
    },
    System::{LibraryLoader::GetModuleHandleW, Threading::CreateMutexW},
    UI::{
        HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2},
        WindowsAndMessaging::*,
    },
};
#[cfg(not(feature = "public-prototype"))]
use {settings::SettingsStore, std::path::PathBuf};

const TICK: usize = 7;
#[cfg(not(feature = "public-prototype"))]
const CONTROLLER_CLASS: &str = "NioTranslateNativePreviewController";
#[cfg(feature = "public-prototype")]
const CONTROLLER_CLASS: &str = "NioTranslatePublicPrototypeController";
#[cfg(feature = "public-prototype")]
const SHOW_PUBLIC_SETTINGS: u32 = WM_APP + 50;
#[cfg(not(feature = "public-prototype"))]
const INSTANCE_MUTEX: &str = "Local\\NioTranslate.Native.SingleInstance";
#[cfg(feature = "public-prototype")]
const INSTANCE_MUTEX: &str = "Local\\NioTranslate.Public.Prototype.SingleInstance";
const CAPTURE_PAUSED_WINDOWS: [&str; 2] = [
    "NioTranslate.NativeComposer.v1",
    "NioTranslate.Native.Settings",
];
const PREVIEW_WINDOWS: [&str; 3] = [
    "NioTranslateRustNativeRail",
    CAPTURE_PAUSED_WINDOWS[0],
    CAPTURE_PAUSED_WINDOWS[1],
];

type Reply = Result<String, String>;
static PIPE: OnceLock<mpsc::Sender<Reply>> = OnceLock::new();
thread_local! {
    static CONTROLLER: Cell<HWND> = const { Cell::new(null_mut()) };
    #[cfg(not(feature = "public-prototype"))]
    static STORE: RefCell<Option<SettingsStore>> = const { RefCell::new(None) };
    #[cfg(feature = "public-prototype")]
    static PUBLIC_PREFERENCES: RefCell<Option<settings::PublicPreferences>> = const {RefCell::new(None)};
    static INCOMING: RefCell<Option<mpsc::Receiver<Reply>>> = const { RefCell::new(None) };
    static PENDING: Cell<bool> = const { Cell::new(false) };
    static STOPPING: Cell<bool> = const { Cell::new(false) };
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn message(s: &str) {
    unsafe {
        MessageBoxW(
            null_mut(),
            wide(s).as_ptr(),
            wide("NioTranslate Native - Bản thử").as_ptr(),
            MB_OK | MB_ICONWARNING,
        );
    }
}

struct InstanceGuard(HANDLE);

impl InstanceGuard {
    fn acquire() -> Result<Option<Self>, u32> {
        let name = wide(INSTANCE_MUTEX);
        unsafe {
            // Existence, not ownership, gates startup within this Windows session.
            let handle = CreateMutexW(null(), 0, name.as_ptr());
            let status = GetLastError();
            if handle.is_null() {
                return Err(status);
            }
            if status == ERROR_ALREADY_EXISTS {
                CloseHandle(handle);
                return Ok(None);
            }
            Ok(Some(Self(handle)))
        }
    }
}

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

#[cfg(feature = "public-prototype")]
fn public_startup_message(args: impl IntoIterator<Item = std::ffi::OsString>) -> u32 {
    if args.into_iter().any(|arg| arg == "--show-settings") {
        SHOW_PUBLIC_SETTINGS
    } else {
        tray::ACTIVATE_EXISTING
    }
}

fn show_existing_instance(wake: u32) {
    let class = wide(CONTROLLER_CLASS);
    unsafe {
        let existing = FindWindowW(class.as_ptr(), null());
        if !existing.is_null() {
            // Use only this build's controller class. Neither wake can close or toggle it.
            PostMessageW(existing, wake, 0, 0);
        }
    }
}

#[cfg(not(feature = "public-prototype"))]
fn profile(base: PathBuf) -> PathBuf {
    base.join("NioTranslateNativePreview").join("settings.json")
}

#[cfg(feature = "public-prototype")]
pub fn settings_current() -> AppSettings {
    PUBLIC_PREFERENCES.with(|s| {
        s.borrow()
            .as_ref()
            .map(|p| p.settings().clone())
            .unwrap_or_default()
    })
}

#[cfg(not(feature = "public-prototype"))]
pub fn settings_current() -> AppSettings {
    STORE.with(|s| {
        s.borrow()
            .as_ref()
            .map(|s| s.settings().clone())
            .unwrap_or_default()
    })
}

#[cfg(feature = "public-prototype")]
pub(crate) fn public_preferences_error() -> Option<String> {
    PUBLIC_PREFERENCES.with(|cell| {
        let p = cell.borrow();
        match p.as_ref() {
            Some(store) => store.error().map(str::to_owned),
            None => Some("Không tìm thấy thư mục cài đặt. Thay đổi chưa thể lưu.".into()),
        }
    })
}

#[cfg(feature = "public-prototype")]
fn persist_public_settings(next: AppSettings) -> Result<(), String> {
    PUBLIC_PREFERENCES.with(|slot| {
        slot.borrow_mut()
            .as_mut()
            .ok_or_else(|| "Không tìm thấy hồ sơ cài đặt public.".to_owned())?
            .save(next)
    })
}

#[cfg(feature = "public-prototype")]
pub(crate) fn save_recorded_hotkey(
    field: hotkeys::ShortcutField,
    chord: &str,
) -> Result<(), String> {
    let mut next = settings_current();
    field.set(&mut next, chord.to_owned());
    let hwnd = CONTROLLER.with(Cell::get);
    hotkeys::save_recorded(hwnd, field, &next, || persist_public_settings(next.clone()))
}

#[cfg(feature = "public-prototype")]
pub fn save_settings(next: AppSettings) -> Result<(), String> {
    let prev = settings_current();
    let hwnd = CONTROLLER.with(Cell::get);
    if hwnd.is_null() {
        return Err("Không tìm thấy cửa sổ quản lý phím tắt.".into());
    }
    if prev.hotkey_expand != next.hotkey_expand
        || prev.hotkey_translate != next.hotkey_translate
        || prev.hotkey_ocr != next.hotkey_ocr
    {
        return Err("Bấm trực tiếp ô phím tắt để đổi tổ hợp.".into());
    }
    persist_public_settings(next)?;
    Ok(())
}

#[cfg(not(feature = "public-prototype"))]
pub fn save_settings(mut next: AppSettings) -> Result<(), String> {
    let prev = settings_current();
    let hwnd = CONTROLLER.with(Cell::get);
    if hwnd.is_null() {
        return Err("Không tìm thấy cửa sổ quản lý.".into());
    }
    // This candidate does not register itself for login.
    next.auto_launch = false;
    let bindings_changed = prev.hotkey_expand != next.hotkey_expand
        || prev.hotkey_translate != next.hotkey_translate
        || screen_hotkey(&prev) != screen_hotkey(&next);
    if bindings_changed {
        if let Err(e) = hotkeys::register(
            hwnd,
            &next.hotkey_expand,
            &next.hotkey_translate,
            screen_hotkey(&next),
        ) {
            let _ = hotkeys::register(
                hwnd,
                &prev.hotkey_expand,
                &prev.hotkey_translate,
                screen_hotkey(&prev),
            );
            return Err(e);
        }
    }
    let persisted = STORE.with(|s| {
        s.borrow_mut()
            .as_mut()
            .ok_or("Không tìm thấy hồ sơ cài đặt thử.".to_owned())?
            .save(next)
    });
    if persisted.is_ok() && prev.ocr_enabled && !settings_current().ocr_enabled {
        screen_flow::stop();
    }
    if persisted.is_err() && bindings_changed {
        let _ = hotkeys::register(
            hwnd,
            &prev.hotkey_expand,
            &prev.hotkey_translate,
            screen_hotkey(&prev),
        );
    }
    persisted
}

#[cfg(feature = "public-prototype")]
fn screen_hotkey(settings: &AppSettings) -> &str {
    &settings.hotkey_ocr
}

#[cfg(not(feature = "public-prototype"))]
fn screen_hotkey(settings: &AppSettings) -> &str {
    if settings.ocr_enabled {
        &settings.hotkey_ocr
    } else {
        ""
    }
}

pub fn show_screen_capture() {
    if !STOPPING.with(Cell::get) {
        screen_flow::open();
    }
}

pub fn show_composer() {
    if !STOPPING.with(Cell::get) && !screen_flow::is_selecting() {
        composer::show();
    }
}

pub fn show_settings() {
    if !STOPPING.with(Cell::get) && !screen_flow::is_selecting() {
        settings_ui::show();
    }
}

/// Call on the native UI thread after the confirmed "Thoát app" action.
/// Unlike closing a panel, this ends the app's message loop.
pub fn quit_app() {
    let hwnd = CONTROLLER.with(Cell::get);
    if hwnd.is_null() || STOPPING.with(Cell::get) {
        return;
    }
    unsafe {
        if DestroyWindow(hwnd) == 0 {
            // Failure destroying the controller must not leave the preview running invisibly.
            finish_shutdown(hwnd);
        }
    }
}

fn preview_class(name: &[u16]) -> bool {
    PREVIEW_WINDOWS
        .iter()
        .any(|class| class.encode_utf16().eq(name.iter().copied()))
}

fn capture_panel_class(name: &[u16]) -> bool {
    CAPTURE_PAUSED_WINDOWS
        .iter()
        .any(|class| class.encode_utf16().eq(name.iter().copied()))
}

unsafe fn window_class_matches(window: HWND, predicate: fn(&[u16]) -> bool) -> bool {
    let mut name = [0u16; 64];
    let len = GetClassNameW(window, name.as_mut_ptr(), name.len() as i32);
    len > 0 && predicate(&name[..len as usize])
}

unsafe fn is_preview_window(window: HWND) -> bool {
    window_class_matches(window, preview_class)
}

unsafe extern "system" fn collect_visible_capture_panels(window: HWND, owner: LPARAM) -> i32 {
    if IsWindowVisible(window) != 0 && window_class_matches(window, capture_panel_class) {
        (&mut *(owner as *mut Vec<HWND>)).push(window);
    }
    1
}

const CAPTURE_PANEL_FLAGS: u32 =
    SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_NOACTIVATE;

pub(crate) struct HiddenCapturePanels {
    thread: u32,
    windows: Vec<HWND>,
}

impl Drop for HiddenCapturePanels {
    fn drop(&mut self) {
        if STOPPING.with(Cell::get) {
            return;
        }
        // Restore only the exact same visible-before-capture panels; our HWNDs
        // remain alive, so the draft, focus preference and form fields survive.
        for &window in &self.windows {
            unsafe {
                if GetWindowThreadProcessId(window, null_mut()) == self.thread
                    && IsWindowVisible(window) == 0
                    && window_class_matches(window, capture_panel_class)
                {
                    SetWindowPos(
                        window,
                        null_mut(),
                        0,
                        0,
                        0,
                        0,
                        CAPTURE_PANEL_FLAGS | SWP_SHOWWINDOW,
                    );
                }
            }
        }
    }
}

/// Temporarily hide this application's visible composer/settings without activating,
/// moving or closing any window. Call on the UI thread around a single capture.
pub(crate) fn hide_panels_for_capture() -> Result<HiddenCapturePanels, String> {
    let controller = CONTROLLER.with(Cell::get);
    let mut hidden = HiddenCapturePanels {
        thread: 0,
        windows: Vec::new(),
    };
    if controller.is_null() {
        return Err("Không tìm thấy cửa sổ quản lý để chuẩn bị OCR.".into());
    }
    unsafe {
        hidden.thread = GetWindowThreadProcessId(controller, null_mut());
        let mut visible = Vec::with_capacity(CAPTURE_PAUSED_WINDOWS.len());
        if hidden.thread == 0
            || EnumThreadWindows(
                hidden.thread,
                Some(collect_visible_capture_panels),
                (&mut visible as *mut Vec<HWND>) as LPARAM,
            ) == 0
        {
            return Err("Không kiểm tra được các cửa sổ trước khi chụp OCR.".into());
        }
        for window in visible {
            if GetWindowThreadProcessId(window, null_mut()) != hidden.thread
                || !window_class_matches(window, capture_panel_class)
                || IsWindowVisible(window) == 0
            {
                continue;
            }
            let succeeded = SetWindowPos(
                window,
                null_mut(),
                0,
                0,
                0,
                0,
                CAPTURE_PANEL_FLAGS | SWP_HIDEWINDOW,
            );
            let still_visible = IsWindowVisible(window) != 0;
            if !still_visible {
                hidden.windows.push(window);
            }
            if succeeded == 0 || still_visible {
                // Drop restores earlier windows, and we do not take any screenshot.
                return Err("Không thể tạm ẩn khung NioTranslate trước khi chụp.".into());
            }
        }
    }
    Ok(hidden)
}

unsafe extern "system" fn collect_preview_window(window: HWND, owner: LPARAM) -> i32 {
    if is_preview_window(window) {
        // EnumThreadWindows is synchronous; owner points to the live, local vector.
        (&mut *(owner as *mut Vec<HWND>)).push(window);
    }
    1
}

unsafe fn finish_shutdown(controller: HWND) {
    if STOPPING.with(|flag| flag.replace(true)) {
        return;
    }
    screen_flow::stop();
    tray::dispose();
    hotkeys::unregister(controller);
    KillTimer(controller, TICK);
    CONTROLLER.with(|h| h.set(null_mut()));
    INCOMING.with(|receiver| {
        let _ = receiver.take();
    });
    PENDING.with(|p| p.set(false));

    // The hidden controller does not own these top-level windows.
    // Destroy only preview classes, and only on this controller's thread.
    let owner_thread = GetWindowThreadProcessId(controller, null_mut());
    if owner_thread != 0 {
        let mut owned: Vec<HWND> = Vec::with_capacity(PREVIEW_WINDOWS.len());
        EnumThreadWindows(
            owner_thread,
            Some(collect_preview_window),
            (&mut owned as *mut Vec<HWND>) as LPARAM,
        );
        for window in owned {
            if GetWindowThreadProcessId(window, null_mut()) == owner_thread
                && is_preview_window(window)
            {
                let _ = DestroyWindow(window);
            }
        }
    }
    PostQuitMessage(0);
}

pub fn submit_translate(text: String, target: String) {
    if STOPPING.with(Cell::get) {
        return;
    }
    if text.trim().is_empty() {
        composer::update_result(Err("Nhập văn bản cần dịch.".into()));
        return;
    }
    if PENDING.with(|p| p.replace(true)) {
        return;
    }
    let input = settings_current();
    let Some(tx) = PIPE.get().cloned() else {
        PENDING.with(|p| p.set(false));
        composer::update_result(Err("Luồng dịch chưa sẵn sàng.".into()));
        return;
    };
    let thread = std::thread::Builder::new()
        .name("nio-translate".into())
        .spawn(move || {
            let reply = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => {
                    runtime.block_on(translator::translate(&input, &text, Some(&target)))
                }
                Err(_) => Err("Không khởi động được bộ dịch.".into()),
            };
            // A worker never retains or posts to a GUI handle that could be reused.
            // The existing UI timer receives replies; shutdown drops the receiver.
            let _ = tx.send(reply);
        });
    if thread.is_err() {
        PENDING.with(|p| p.set(false));
        composer::update_result(Err("Không khởi động được bộ dịch.".into()));
    }
}

unsafe extern "system" fn controller(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if !STOPPING.with(Cell::get) {
        if let Some(action) = tray::handle(msg, w, l) {
            match action {
                tray::Action::Show if !STOPPING.with(Cell::get) && !screen_flow::is_selecting() => rail::show(),
                tray::Action::Settings => show_settings(),
                tray::Action::Screen => show_screen_capture(),
                tray::Action::Quit if !STOPPING.with(Cell::get) => {
                    if settings_ui::confirm_quit(null_mut()) {
                        quit_app();
                    }
                }
                _ => {}
            }
            return 0;
        }
    }
    match msg {
        #[cfg(feature = "public-prototype")]
        SHOW_PUBLIC_SETTINGS => {
            // Identical UI-thread/capture guards to using the Settings gear or tray.
            show_settings();
            0
        }
        tray::ACTIVATE_EXISTING if !STOPPING.with(Cell::get) && !screen_flow::is_selecting() => {
            rail::show();
            0
        }
        WM_HOTKEY if !STOPPING.with(Cell::get) => {
            // A modal capture chooser can pump controller messages; leave the
            // rail, composer and capture shortcut inert until that scope exits.
            if screen_flow::is_selecting() { return 0; }
            let Some(id) = hotkeys::logical_hotkey(w as i32, l) else {
                return 0;
            };
            #[cfg(feature = "public-prototype")]
            if settings_ui::consume_recording_hotkey(l) {
                return 0;
            }
            if id == hotkeys::SHOW_RAIL_ID {
                rail::toggle();
            } else if id == hotkeys::SHOW_COMPOSER_ID {
                show_composer();
            } else if id == hotkeys::SHOW_SCREEN_CAPTURE_ID {
                show_screen_capture();
            }
            0
        }
        WM_TIMER if w == TICK && !STOPPING.with(Cell::get) => {
            if PENDING.with(Cell::get) {
                let reply = INCOMING.with(|c| c.borrow().as_ref().and_then(|r| r.try_recv().ok()));
                if let Some(result) = reply {
                    PENDING.with(|p| p.set(false));
                    composer::update_result(result);
                }
            }
            tray::tick();
            if !screen_flow::is_selecting() {
                rail::tick();
                screen_flow::tick();
            }
            0
        }
        WM_DESTROY => {
            finish_shutdown(hwnd);
            0
        }
        _ => DefWindowProcW(hwnd, msg, w, l),
    }
}

fn main() {
    #[cfg(feature = "public-prototype")]
    let wake = public_startup_message(std::env::args_os().skip(1));
    #[cfg(not(feature = "public-prototype"))]
    let wake = tray::ACTIVATE_EXISTING;
    let _instance = match InstanceGuard::acquire() {
        Ok(Some(instance)) => instance,
        Ok(None) => {
            show_existing_instance(wake);
            return;
        }
        Err(code) => {
            message(&format!(
                "Không kiểm tra được NioTranslate đang chạy (lỗi Windows {code})."
            ));
            return;
        }
    };
    #[cfg(not(feature = "public-prototype"))]
    {
        let Some(appdata) = std::env::var_os("LOCALAPPDATA") else {
            message("Không tìm thấy thư mục hồ sơ người dùng Windows.");
            return;
        };
        STORE.with(|s| s.replace(Some(SettingsStore::load(profile(appdata.into())))));
    }
    #[cfg(feature = "public-prototype")]
    if let Some(path) = std::env::current_exe()
        .ok()
        .and_then(|exe| settings::installed_preferences_path(&exe))
    {
        PUBLIC_PREFERENCES.with(|p| p.replace(Some(settings::PublicPreferences::load(path))));
    }
    let (tx, rx) = mpsc::channel();
    let _ = PIPE.set(tx);
    INCOMING.with(|s| s.replace(Some(rx)));
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let class = wide(CONTROLLER_CLASS);
        let instance = GetModuleHandleW(null());
        let wc = WNDCLASSW {
            lpfnWndProc: Some(controller),
            hInstance: instance,
            lpszClassName: class.as_ptr(),
            ..std::mem::zeroed()
        };
        if RegisterClassW(&wc) == 0 {
            message("Không tạo được lớp cửa sổ native.");
            return;
        }
        // Hidden top-level owner: Explorer broadcasts TaskbarCreated only to top-level windows.
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class.as_ptr(),
            null(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if hwnd.is_null() {
            message("Không khởi động được NioTranslate Native.");
            return;
        }
        CONTROLLER.with(|h| h.set(hwnd));
        if let Err(e) = rail::init() {
            DestroyWindow(hwnd);
            message(&e);
            return;
        }
        let cfg = settings_current();
        // Another running version can own the hotkeys; rail still opens.
        let _ = hotkeys::register_startup(
            hwnd,
            &cfg.hotkey_expand,
            &cfg.hotkey_translate,
            screen_hotkey(&cfg),
        );
        if SetTimer(hwnd, TICK, 30, None) == 0 {
            DestroyWindow(hwnd);
            message("Không khởi động được bộ theo dõi menu nổi.");
            return;
        }
        if let Err(error) = tray::init(hwnd, instance) {
            DestroyWindow(hwnd);
            message(&error);
            return;
        }
        rail::show_tab();
        #[cfg(feature = "public-prototype")]
        if wake == SHOW_PUBLIC_SETTINGS {
            show_settings();
        }
        let mut msg = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            if settings_ui::pretranslate_message(&msg) || composer::pretranslate_message(&msg) {
                continue;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        // Covers a GetMessage error or WM_QUIT posted outside our destruction path.
        quit_app();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "public-prototype")]
    #[test]
    fn public_show_settings_flag_is_explicit_and_not_the_normal_rail_wake() {
        use std::ffi::OsString;

        let check = |args: &[&str]| public_startup_message(args.iter().map(OsString::from));
        assert_eq!(check(&[]), tray::ACTIVATE_EXISTING);
        assert_eq!(
            check(&["--unknown", "--show-settings=no"]),
            tray::ACTIVATE_EXISTING
        );
        assert_eq!(
            check(&["--SHOW-SETTINGS", "show-settings"]),
            tray::ACTIVATE_EXISTING
        );
        assert_eq!(check(&["--show-settings"]), SHOW_PUBLIC_SETTINGS);
        assert_eq!(check(&["--extra", "--show-settings"]), SHOW_PUBLIC_SETTINGS);
        assert_ne!(SHOW_PUBLIC_SETTINGS, tray::ACTIVATE_EXISTING);
        assert_ne!(SHOW_PUBLIC_SETTINGS, tray::CALLBACK);
    }

    #[test]
    fn shutdown_only_accepts_this_previews_ui_classes() {
        for class in PREVIEW_WINDOWS {
            assert!(preview_class(&class.encode_utf16().collect::<Vec<_>>()));
        }
        for other in [
            "NioTranslate",
            "Chrome_WidgetWin_1",
            "NioTranslate.NativeComposer.v1.copy",
            "#32770",
        ] {
            assert!(!preview_class(&other.encode_utf16().collect::<Vec<_>>()));
        }
    }

    #[test]
    fn screen_picker_only_hides_our_content_panels() {
        for class in CAPTURE_PAUSED_WINDOWS {
            assert!(capture_panel_class(
                &class.encode_utf16().collect::<Vec<_>>()
            ));
        }
        for other in [
            PREVIEW_WINDOWS[0],
            "NioTranslate.Native.OneShotCapture",
            "NioTranslate.Native.ScreenResult.v1",
            "NioTranslate.NativeComposer.v1.copy",
            "Chrome_WidgetWin_1",
        ] {
            assert!(!capture_panel_class(
                &other.encode_utf16().collect::<Vec<_>>()
            ));
        }
    }

    #[test]
    #[cfg(not(feature = "public-prototype"))]
    fn preview_store_is_separate_from_current_install() {
        assert!(
            profile(PathBuf::from("C:/test")).ends_with("NioTranslateNativePreview/settings.json")
        );
    }
}
