#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![cfg(windows)]

mod composer;
mod hotkeys;
mod rail;
mod settings;
mod settings_ui;
mod translator;
mod tray;

use settings::{AppSettings, SettingsStore};
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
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

const TICK: usize = 7;
const CONTROLLER_CLASS: &str = "NioTranslateNativePreviewController";
const INSTANCE_MUTEX: &str = "Local\\NioTranslate.Native.SingleInstance";
const PREVIEW_WINDOWS: [&str; 3] = [
    "NioTranslateRustNativeRail",
    "NioTranslate.NativeComposer.v1",
    "NioTranslate.Native.Settings",
];

type Reply = Result<String, String>;
static PIPE: OnceLock<mpsc::Sender<Reply>> = OnceLock::new();
thread_local! {
    static CONTROLLER: Cell<HWND> = const { Cell::new(null_mut()) };
    static STORE: RefCell<Option<SettingsStore>> = const { RefCell::new(None) };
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

fn show_existing_instance() {
    let class = wide(CONTROLLER_CLASS);
    unsafe {
        let existing = FindWindowW(class.as_ptr(), null());
        if !existing.is_null() {
            // Ask the existing session to show its rail, never toggle or close it.
            PostMessageW(existing, tray::ACTIVATE_EXISTING, 0, 0);
        }
    }
}

fn profile(base: PathBuf) -> PathBuf {
    base.join("NioTranslateNativePreview").join("settings.json")
}

pub fn settings_current() -> AppSettings {
    STORE.with(|s| {
        s.borrow()
            .as_ref()
            .map(|s| s.settings().clone())
            .unwrap_or_default()
    })
}

pub fn save_settings(mut next: AppSettings) -> Result<(), String> {
    let prev = settings_current();
    let hwnd = CONTROLLER.with(Cell::get);
    if hwnd.is_null() {
        return Err("Không tìm thấy cửa sổ quản lý.".into());
    }
    // This candidate does not register itself for login.
    next.auto_launch = false;
    let bindings_changed =
        prev.hotkey_expand != next.hotkey_expand || prev.hotkey_translate != next.hotkey_translate;
    if bindings_changed {
        if let Err(e) = hotkeys::register(hwnd, &next.hotkey_expand, &next.hotkey_translate) {
            let _ = hotkeys::register(hwnd, &prev.hotkey_expand, &prev.hotkey_translate);
            return Err(e);
        }
    }
    let persisted = STORE.with(|s| {
        s.borrow_mut()
            .as_mut()
            .ok_or("Không tìm thấy hồ sơ cài đặt thử.".to_owned())?
            .save(next)
    });
    if persisted.is_err() && bindings_changed {
        let _ = hotkeys::register(hwnd, &prev.hotkey_expand, &prev.hotkey_translate);
    }
    persisted
}

pub fn show_composer() {
    if !STOPPING.with(Cell::get) {
        composer::show();
    }
}

pub fn show_settings() {
    if !STOPPING.with(Cell::get) {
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

unsafe fn is_preview_window(window: HWND) -> bool {
    let mut name = [0u16; 64];
    let len = GetClassNameW(window, name.as_mut_ptr(), name.len() as i32);
    len > 0 && preview_class(&name[..len as usize])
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
                tray::Action::Show if !STOPPING.with(Cell::get) => rail::show(),
                tray::Action::Settings => show_settings(),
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
        tray::ACTIVATE_EXISTING if !STOPPING.with(Cell::get) => {
            rail::show();
            0
        }
        WM_HOTKEY if !STOPPING.with(Cell::get) => {
            let id = w as i32;
            if id == hotkeys::SHOW_RAIL_ID {
                rail::toggle();
            } else if id == hotkeys::SHOW_COMPOSER_ID {
                show_composer();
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
            rail::tick();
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
    let _instance = match InstanceGuard::acquire() {
        Ok(Some(instance)) => instance,
        Ok(None) => {
            show_existing_instance();
            return;
        }
        Err(code) => {
            message(&format!(
                "Không kiểm tra được NioTranslate đang chạy (lỗi Windows {code})."
            ));
            return;
        }
    };
    let Some(appdata) = std::env::var_os("LOCALAPPDATA") else {
        message("Không tìm thấy thư mục hồ sơ người dùng Windows.");
        return;
    };
    STORE.with(|s| s.replace(Some(SettingsStore::load(profile(appdata.into())))));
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
        let _ = hotkeys::register(hwnd, &cfg.hotkey_expand, &cfg.hotkey_translate);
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
        rail::show();
        let mut msg = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            if settings_ui::pretranslate_message(&msg) {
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
    fn preview_store_is_separate_from_current_install() {
        assert!(
            profile(PathBuf::from("C:/test")).ends_with("NioTranslateNativePreview/settings.json")
        );
    }
}
