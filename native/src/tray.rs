//! Native notification-area icon; all calls occur on the existing UI thread.
use std::{
    cell::Cell,
    mem::{size_of, zeroed},
    ptr::null_mut,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{HINSTANCE, HWND, LPARAM, POINT, RECT, WPARAM},
    UI::{Shell::*, WindowsAndMessaging::*},
};

pub const CALLBACK: u32 = WM_APP + 48;
pub const ACTIVATE_EXISTING: u32 = WM_APP + 49;
const ICON_ID: u32 = 1; // HWND + icon ID; no install path or GUID needed.
const CAT_RESOURCE: usize = 1;
const RETRY: Duration = Duration::from_millis(1500);
const NIN_KEY_SELECT: u32 = NIN_SELECT | 1;
const MENU_SHOW: u32 = 1;
const MENU_SETTINGS: u32 = 2;
const MENU_QUIT: u32 = 3;
const MENU_SCREEN: u32 = 4;

#[derive(Clone, Copy)]
struct Tray {
    owner: HWND,
    icon: HICON,
    restart_msg: u32,
    version_four: bool,
    retry_at: Option<Instant>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    Show,
    Screen,
    Settings,
    Quit,
    Handled,
}

#[derive(Debug, PartialEq, Eq)]
enum Callback {
    Show,
    Menu,
    Ignore,
}

thread_local! {
    static STATE: Cell<Option<Tray>> = const { Cell::new(None) };
    static MENU_OPEN: Cell<bool> = const { Cell::new(false) };
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

impl Tray {
    fn data(self) -> NOTIFYICONDATAW {
        // NOTIFYICONDATAW accepts a zeroed GUID/unused balloon fields.
        let mut data: NOTIFYICONDATAW = unsafe { zeroed() };
        data.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        data.hWnd = self.owner;
        data.uID = ICON_ID;
        data
    }

    fn identifier(self) -> NOTIFYICONIDENTIFIER {
        let mut id: NOTIFYICONIDENTIFIER = unsafe { zeroed() };
        id.cbSize = size_of::<NOTIFYICONIDENTIFIER>() as u32;
        id.hWnd = self.owner;
        id.uID = ICON_ID;
        id
    }
}

/// Register once the hidden *top-level* controller exists. A message-only HWND
/// cannot receive the Explorer TaskbarCreated broadcast.
pub fn init(owner: HWND, instance: HINSTANCE) -> std::result::Result<(), String> {
    let icon = unsafe {
        LoadImageW(
            instance,
            CAT_RESOURCE as *const u16,
            IMAGE_ICON,
            GetSystemMetrics(SM_CXSMICON),
            GetSystemMetrics(SM_CYSMICON),
            LR_DEFAULTCOLOR,
        ) as HICON
    };
    if icon.is_null() {
        return Err("Không nạp được icon Mặt mèo từ file EXE.".to_owned());
    }
    let restart_msg = unsafe { RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()) };
    if restart_msg == 0 {
        unsafe {
            DestroyIcon(icon);
        }
        return Err("Windows không đăng ký được thông báo khay hệ thống.".to_owned());
    }
    let next = Tray {
        owner,
        icon,
        restart_msg,
        version_four: false,
        retry_at: None,
    };
    STATE.with(|s| s.set(Some(next)));
    install(next);
    Ok(())
}

fn install(mut tray: Tray) {
    let mut data = tray.data();
    data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
    data.uCallbackMessage = CALLBACK;
    data.hIcon = tray.icon;
    for (slot, unit) in data.szTip.iter_mut().zip("NioTranslate".encode_utf16()) {
        *slot = unit;
    }
    let added = unsafe {
        Shell_NotifyIconW(NIM_ADD, &data) != 0 || Shell_NotifyIconW(NIM_MODIFY, &data) != 0
    };
    if added {
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        tray.version_four = unsafe { Shell_NotifyIconW(NIM_SETVERSION, &data) } != 0;
        tray.retry_at = None;
    } else {
        tray.retry_at = Some(Instant::now() + RETRY);
    }
    STATE.with(|s| {
        if s.get().is_some_and(|current| current.owner == tray.owner) {
            s.set(Some(tray));
        }
    });
}

pub fn tick() {
    if let Some(tray) = STATE.with(Cell::get) {
        if tray.retry_at.is_some_and(|at| Instant::now() >= at) {
            install(tray);
        }
    }
}

pub fn dispose() {
    if let Some(tray) = STATE.with(Cell::take) {
        unsafe {
            Shell_NotifyIconW(NIM_DELETE, &tray.data());
            // LoadImageW was called without LR_SHARED.
            DestroyIcon(tray.icon);
        }
    }
}

fn decode(version_four: bool, w: WPARAM, l: LPARAM) -> Callback {
    let l = l as u32;
    let (id, event) = if version_four {
        ((l >> 16) & 0xffff, l & 0xffff)
    } else {
        (w as u32, l)
    };
    if id != ICON_ID {
        return Callback::Ignore;
    }
    match event {
        NIN_SELECT | NIN_KEY_SELECT | WM_LBUTTONUP | WM_LBUTTONDBLCLK => Callback::Show,
        WM_CONTEXTMENU if version_four => Callback::Menu,
        WM_RBUTTONUP if !version_four => Callback::Menu,
        _ => Callback::Ignore,
    }
}

pub fn handle(message: u32, w: WPARAM, l: LPARAM) -> Option<Action> {
    let tray = STATE.with(Cell::get)?;
    if message == tray.restart_msg {
        install(tray);
        return Some(Action::Handled);
    }
    if message != CALLBACK {
        return None;
    }
    Some(match decode(tray.version_four, w, l) {
        Callback::Show => Action::Show,
        Callback::Menu => menu(tray),
        Callback::Ignore => Action::Handled,
    })
}

fn menu(tray: Tray) -> Action {
    if MENU_OPEN.with(|open| open.replace(true)) {
        return Action::Handled;
    }
    struct MenuGuard;
    impl Drop for MenuGuard {
        fn drop(&mut self) {
            MENU_OPEN.with(|open| open.set(false));
        }
    }
    let _guard = MenuGuard;
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return Action::Handled;
        }
        let add = |id: u32, text: &str| {
            AppendMenuW(menu, MF_STRING, id as usize, wide(text).as_ptr()) != 0
        };
        if !add(MENU_SHOW, "Mở thanh dịch")
            || !add(MENU_SCREEN, "Dịch màn hình")
            || !add(MENU_SETTINGS, "Cài đặt")
            || AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null()) == 0
            || !add(MENU_QUIT, "Thoát app")
        {
            DestroyMenu(menu);
            return Action::Handled;
        }
        let mut rect: RECT = zeroed();
        let mut anchor: POINT = zeroed();
        if Shell_NotifyIconGetRect(&tray.identifier(), &mut rect) >= 0 && rect.right > rect.left {
            anchor.x = rect.left + (rect.right - rect.left) / 2;
            anchor.y = rect.top;
        } else if GetCursorPos(&mut anchor) == 0 {
            DestroyMenu(menu);
            return Action::Handled;
        }
        // Foreground + a benign posted message prevent a stale context menu.
        SetForegroundWindow(tray.owner);
        let command = TrackPopupMenuEx(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
            anchor.x,
            anchor.y,
            tray.owner,
            null_mut(),
        ) as u32;
        DestroyMenu(menu);
        PostMessageW(tray.owner, WM_NULL, 0, 0);
        match command {
            MENU_SHOW => Action::Show,
            MENU_SCREEN => Action::Screen,
            MENU_SETTINGS => Action::Settings,
            MENU_QUIT => Action::Quit,
            _ => {
                Shell_NotifyIconW(NIM_SETFOCUS, &tray.data());
                Action::Handled
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn modern(event: u32, id: u32) -> LPARAM {
        ((id << 16) | event) as LPARAM
    }

    #[test]
    fn tray_callback_decodes_both_shell_notification_formats() {
        assert_eq!(
            decode(true, 0, modern(WM_LBUTTONUP, ICON_ID)),
            Callback::Show
        );
        assert_eq!(
            decode(true, 0, modern(NIN_KEY_SELECT, ICON_ID)),
            Callback::Show
        );
        assert_eq!(
            decode(true, 0, modern(WM_CONTEXTMENU, ICON_ID)),
            Callback::Menu
        );
        assert_eq!(
            decode(true, 0, modern(WM_RBUTTONUP, ICON_ID)),
            Callback::Ignore
        );
        assert_eq!(
            decode(false, ICON_ID as WPARAM, WM_LBUTTONUP as LPARAM),
            Callback::Show
        );
        assert_eq!(
            decode(false, ICON_ID as WPARAM, WM_RBUTTONUP as LPARAM),
            Callback::Menu
        );
    }

    #[test]
    fn tray_callback_ignores_other_icons_and_unmapped_messages() {
        assert_eq!(
            decode(true, 0, modern(NIN_SELECT, ICON_ID + 1)),
            Callback::Ignore
        );
        assert_eq!(
            decode(false, (ICON_ID + 1) as WPARAM, WM_LBUTTONUP as LPARAM),
            Callback::Ignore
        );
        assert_eq!(
            decode(true, 0, modern(WM_MOUSEMOVE, ICON_ID)),
            Callback::Ignore
        );
    }
}
