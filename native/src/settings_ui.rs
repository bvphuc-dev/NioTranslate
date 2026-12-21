//! Modeless native Win32 settings. Call only on the application's UI thread.
#![allow(unsafe_op_in_unsafe_fn)]

#[cfg(not(feature = "public-prototype"))]
use crate::settings::DEFAULT_OCR_HOTKEY;
#[cfg(feature = "public-prototype")]
use crate::{
    hotkeys::{self, ShortcutField},
    save_recorded_hotkey,
    settings::AppSettings,
};
use crate::{quit_app, save_settings, settings_current};
use std::{
    cell::{Cell, RefCell},
    mem::{size_of, zeroed},
    ptr::{null, null_mut},
};
#[cfg(feature = "public-prototype")]
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN, VK_CONTROL, VK_LCONTROL, VK_LMENU,
    VK_LSHIFT, VK_LWIN, VK_MENU, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SHIFT, VK_TAB,
};
use windows_sys::Win32::{
    Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Controls::{DRAWITEMSTRUCT, EM_SETLIMITTEXT, EM_SETMARGINS, ODS_FOCUS, ODS_SELECTED},
        HiDpi::{GetDpiForSystem, GetDpiForWindow},
        Input::KeyboardAndMouse::{GetFocus, SetFocus, VK_ESCAPE},
        WindowsAndMessaging::*,
    },
};

const WIDTH: i32 = 526;
#[cfg(not(feature = "public-prototype"))]
const HEIGHT: i32 = 626;
#[cfg(feature = "public-prototype")]
const HEIGHT: i32 = 505;
const ID_CLOSE: i32 = 100;
const ID_SAVE: i32 = 101;
const ID_EXIT: i32 = 102;
const ID_STATUS: i32 = 103;
const ID_THEME: i32 = 110;
const ID_LOCALE: i32 = 111;
const ID_TARGET: i32 = 112;
const ID_EXPAND: i32 = 113;
const ID_TRANSLATE: i32 = 114;
const ID_URL: i32 = 115;
const ID_MODEL: i32 = 116;
const ID_KEY: i32 = 117;
const ID_OCR_ENABLED: i32 = 118;
const ID_OCR_HOTKEY: i32 = 119;
const ID_STARTUP_SWITCH: i32 = 120;
const OCR_ON_LABEL: &str = "OCR màn hình: Bật";
const OCR_OFF_LABEL: &str = "OCR màn hình: Tắt";
// The preview mock layers blue slate over navy. A solid, pre-composited
// slate keeps Win32 native control backgrounds seamless.
#[cfg(not(feature = "public-prototype"))]
const BG: COLORREF = rgb(0x20, 0x30, 0x45);
#[cfg(feature = "public-prototype")]
const BG: COLORREF = crate::glass_windows::colorref(crate::glass_windows::FALLBACK_BG_RGB);
#[cfg(not(feature = "public-prototype"))]
const WELL: COLORREF = rgb(0x11, 0x21, 0x36);
#[cfg(feature = "public-prototype")]
const WELL: COLORREF = crate::glass_windows::colorref(crate::glass_windows::TEXT_WELL_RGB);
#[cfg(not(feature = "public-prototype"))]
const INK: COLORREF = rgb(0xf0, 0xf6, 0xfe);
#[cfg(feature = "public-prototype")]
const INK: COLORREF = crate::glass_windows::colorref(crate::glass_windows::TEXT_RGB);
#[cfg(not(feature = "public-prototype"))]
const MUTED: COLORREF = rgb(0xc1, 0xd1, 0xe1);
#[cfg(feature = "public-prototype")]
const MUTED: COLORREF = crate::glass_windows::colorref(crate::glass_windows::PANEL_MUTED_RGB);
const EDGE: COLORREF = rgb(0x69, 0x85, 0xa3);
#[cfg(not(feature = "public-prototype"))]
const RIM: COLORREF = rgb(0xb3, 0xc9, 0xde);
#[cfg(not(feature = "public-prototype"))]
const RIM_SOFT: COLORREF = rgb(0x77, 0x93, 0xaf);
#[cfg(not(feature = "public-prototype"))]
const DIVIDER: COLORREF = rgb(0x4a, 0x63, 0x7e);
#[cfg(not(feature = "public-prototype"))]
const ACCENT: COLORREF = rgb(0xa9, 0xd8, 0xff);
#[cfg(feature = "public-prototype")]
const ACCENT: COLORREF = crate::glass_windows::colorref(crate::glass_windows::ACCENT_RGB);
const ACCENT_INK: COLORREF = rgb(0x10, 0x22, 0x36);
const EXIT_ICON: COLORREF = rgb(0xd5, 0xe4, 0xf0);
const EXIT_EDGE: COLORREF = rgb(0x80, 0x99, 0xb4);
const EXIT_LABEL: &str = "Thoát ứng dụng";
const EXIT_HINT: &str = "Dừng hoàn toàn, không chạy ngầm";
const CLOSE_HINT: &str = "Dấu × chỉ đóng Cài đặt.";

const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    r as u32 | ((g as u32) << 8) | ((b as u32) << 16)
}

#[cfg(not(feature = "public-prototype"))]
const FIELDS: [(i32, &str); 10] = [
    (ID_THEME, "Giao diện"),
    (ID_LOCALE, "Ngôn ngữ giao diện"),
    (ID_TARGET, "Ngôn ngữ đích"),
    (ID_EXPAND, "Phím mở/thu gọn"),
    (ID_TRANSLATE, "Phím mở dịch"),
    (ID_URL, "Địa chỉ API"),
    (ID_MODEL, "Mô hình dịch"),
    (ID_KEY, "Khóa API mới (không bắt buộc)"),
    (ID_OCR_ENABLED, "OCR màn hình"),
    (ID_OCR_HOTKEY, "Phím chụp OCR (khi bật)"),
];

#[cfg(feature = "public-prototype")]
const FIELDS: [(i32, &str); 4] = [
    (ID_TARGET, "Ngôn ngữ dịch"),
    (ID_EXPAND, "Phím mở/thu gọn"),
    (ID_TRANSLATE, "Phím mở dịch"),
    (ID_OCR_HOTKEY, "Phím chụp OCR"),
];

// Translation destinations, not OCR languages. The optional final item preserves
// an existing valid BCP-47 destination that is not in this curated list.
#[cfg(feature = "public-prototype")]
const TARGETS: &[(&str, &str)] = &[
    ("vi", "Tiếng Việt"), ("en", "Tiếng Anh"), ("zh", "Tiếng Trung"),
    ("zh-Hans", "Tiếng Trung giản thể"), ("zh-Hant", "Tiếng Trung phồn thể"),
    ("ja", "Tiếng Nhật"), ("ko", "Tiếng Hàn"), ("ru", "Tiếng Nga"),
    ("fr", "Tiếng Pháp"), ("es", "Tiếng Tây Ban Nha"), ("de", "Tiếng Đức"),
    ("it", "Tiếng Ý"), ("pt", "Tiếng Bồ Đào Nha"), ("th", "Tiếng Thái"),
    ("id", "Tiếng Indonesia"), ("ms", "Tiếng Mã Lai"),
];

#[cfg(feature = "public-prototype")]
unsafe fn init_target_combo(combo: HWND, saved: &str) -> bool {
    if combo.is_null() { return false; }
    let mut selected = None;
    for &(code, label) in TARGETS {
        let idx = SendMessageW(combo, CB_ADDSTRING, 0, wide(label).as_ptr() as LPARAM);
        if idx < 0 { return false; }
        if code == saved { selected = Some(idx); }
    }
    if selected.is_none() {
        if crate::translator::normalize_target(saved).is_err() { return false; }
        let label = wide(&format!("Ngôn ngữ đã lưu ({saved})"));
        let idx = SendMessageW(combo, CB_ADDSTRING, 0, label.as_ptr() as LPARAM);
        if idx < 0 { return false; }
        selected = Some(idx);
    }
    SendMessageW(combo, CB_SETCURSEL, selected.unwrap() as WPARAM, 0) >= 0
}

#[cfg(feature = "public-prototype")]
unsafe fn selected_target(hwnd: HWND, saved: &str) -> String {
    let combo = GetDlgItem(hwnd, ID_TARGET);
    if combo.is_null() { return String::new(); }
    let index = SendMessageW(combo, CB_GETCURSEL, 0, 0);
    if index < 0 { return String::new(); }
    if let Some(&(code, _)) = TARGETS.get(index as usize) { return code.to_owned(); }
    if index as usize == TARGETS.len() && crate::translator::normalize_target(saved).is_ok() {
        return saved.to_owned();
    }
    String::new()
}

#[derive(Clone, Copy)]
struct BoxAt(i32, i32, i32, i32);

impl BoxAt {
    fn scale(self, k: f32) -> RECT {
        let at = |v| (v as f32 * k).round() as i32;
        RECT {
            left: at(self.0),
            top: at(self.1),
            right: at(self.0 + self.2),
            bottom: at(self.1 + self.3),
        }
    }
}

#[derive(Clone, Copy)]
struct Child {
    hwnd: HWND,
    at: BoxAt,
}

struct Ui {
    hwnd: HWND,
    children: Vec<Child>,
    scale: f32,
    font: HFONT,
}

impl Drop for Ui {
    fn drop(&mut self) {
        unsafe {
            if !self.font.is_null() {
                DeleteObject(self.font);
            }
        }
    }
}

// WM_CTLCOLOR is synchronous and can arrive during native window creation,
// before LIVE is populated, or during teardown. Keep its solid brushes on
// the UI thread independently of any Settings HWND or RefCell borrow.
struct ControlBrushes {
    panel: HBRUSH,
    field: HBRUSH,
}

impl ControlBrushes {
    fn new() -> Self {
        unsafe {
            Self {
                panel: CreateSolidBrush(BG),
                field: CreateSolidBrush(WELL),
            }
        }
    }
}

impl Drop for ControlBrushes {
    fn drop(&mut self) {
        unsafe {
            if !self.panel.is_null() {
                DeleteObject(self.panel);
            }
            if !self.field.is_null() {
                DeleteObject(self.field);
            }
        }
    }
}

thread_local! {
    static LIVE: RefCell<Option<Ui>> = const { RefCell::new(None) };
    #[cfg(feature = "public-prototype")]
    static RECORDING: Cell<Option<recorder::HotkeyRecording>> = const { Cell::new(None) };
    static CONTROL_BRUSHES: ControlBrushes = ControlBrushes::new();
    static QUIT_CONFIRMATION_OPEN: Cell<bool> = const { Cell::new(false) };
}

fn control_brush(field: bool) -> HBRUSH {
    CONTROL_BRUSHES
        .try_with(|brushes| if field { brushes.field } else { brushes.panel })
        .unwrap_or(null_mut())
}

fn current_hwnd() -> HWND {
    LIVE.with(|cell| {
        cell.try_borrow()
            .ok()
            .and_then(|s| s.as_ref().map(|s| s.hwnd))
            .unwrap_or(null_mut())
    })
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

pub fn show() {
    unsafe {
        let existing = current_hwnd();
        if !existing.is_null() && IsWindow(existing) != 0 {
            #[cfg(feature = "public-prototype")]
            if IsWindowVisible(existing) == 0 && !public_skin::refresh(existing) {
                DestroyWindow(existing);
                return;
            }
            ShowWindow(existing, SW_SHOW);
            SetForegroundWindow(existing);
            return;
        }
        if control_brush(false).is_null() || control_brush(true).is_null() {
            alert(
                null_mut(),
                "Không tạo được màu nền cho Cài đặt.",
                MB_OK | MB_ICONERROR,
            );
            return;
        }
        let instance = GetModuleHandleW(null());
        if instance.is_null() {
            return;
        }
        let class = wide("NioTranslate.Native.Settings");
        let wx = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            lpszClassName: class.as_ptr(),
            ..zeroed()
        };
        // Reopening after destroy reuses this process-local registered class.
        RegisterClassW(&wx);
        let title = wide("Cài đặt NioTranslate");
        let mut point = POINT { x: 0, y: 0 };
        GetCursorPos(&mut point);
        let work = monitor_work(MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST));
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_CONTROLPARENT,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP | WS_CLIPCHILDREN,
            work.left,
            work.top,
            WIDTH,
            HEIGHT,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if hwnd.is_null() {
            alert(
                null_mut(),
                "Không mở được cửa sổ Cài đặt.",
                MB_OK | MB_ICONERROR,
            );
            return;
        }
        let mut ui = Ui {
            hwnd,
            children: Vec::with_capacity(29),
            scale: 1.,
            font: null_mut(),
        };
        if !populate(&mut ui, instance) {
            DestroyWindow(hwnd);
            alert(
                null_mut(),
                "Không tạo được các trường Cài đặt.",
                MB_OK | MB_ICONERROR,
            );
            return;
        }
        LIVE.with(|cell| *cell.borrow_mut() = Some(ui));
        let dpi = GetDpiForWindow(hwnd);
        if !place(
            hwnd,
            if dpi == 0 { GetDpiForSystem() } else { dpi },
            work,
            None,
        ) {
            alert(
                null_mut(),
                "Không tạo được khung cửa sổ Cài đặt.",
                MB_OK | MB_ICONERROR,
            );
            return;
        }
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        #[cfg(not(feature = "public-prototype"))]
        SetFocus(GetDlgItem(hwnd, ID_THEME));
        #[cfg(feature = "public-prototype")]
        SetFocus(GetDlgItem(
            hwnd,
            if crate::glass_windows::settings_physical_alpha_requested() {
                ID_CLOSE
            } else {
                ID_TARGET
            },
        ));
    }
}

#[cfg(feature = "public-prototype")]
mod startup_form {
    use super::*;
    use crate::startup::StartupState;

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum Draft {
        Selected { saved: bool, shown: bool },
        Conflict,
        Unavailable,
    }
    impl Draft {
        fn from_status(state: Result<StartupState, String>) -> Self {
            match state {
                Ok(StartupState::Off) => Self::Selected {
                    saved: false,
                    shown: false,
                },
                Ok(StartupState::On) => Self::Selected {
                    saved: true,
                    shown: true,
                },
                Ok(StartupState::Conflict) => Self::Conflict,
                Err(_) => Self::Unavailable,
            }
        }
        fn active(self) -> bool {
            matches!(self, Self::Selected { .. })
        }
        fn on(self) -> bool {
            matches!(self, Self::Selected { shown: true, .. })
        }
        fn click(self) -> Self {
            match self {
                Self::Selected { saved, shown } => Self::Selected {
                    saved,
                    shown: !shown,
                },
                v => v,
            }
        }
        fn choice(self) -> Option<bool> {
            match self {
                Self::Selected { saved, shown } if saved != shown => Some(shown),
                _ => None,
            }
        }
        fn badge(self) -> &'static str {
            match self {
                Self::Selected { shown: true, .. } => "Bật",
                Self::Selected { shown: false, .. } => "Tắt",
                Self::Conflict => "Đã có bản khác",
                Self::Unavailable => "Không khả dụng",
            }
        }
    }
    thread_local! {
        static DRAFT: Cell<(HWND, Draft)> = const { Cell::new((null_mut(), Draft::Unavailable)) };
    }
    fn current(owner: HWND) -> Draft {
        let (hwnd, draft) = DRAFT.with(Cell::get);
        if !owner.is_null() && owner == hwnd {
            draft
        } else {
            Draft::Unavailable
        }
    }
    pub(super) fn forget(owner: HWND) {
        if DRAFT.with(Cell::get).0 == owner {
            DRAFT.with(|v| v.set((null_mut(), Draft::Unavailable)));
        }
    }
    pub(super) fn state(owner: HWND) -> (bool, &'static str, bool) {
        let draft = current(owner);
        (draft.on(), draft.badge(), draft.active())
    }
    fn caption(draft: Draft) -> String {
        format!("Khởi động cùng Windows: {}", draft.badge())
    }
    pub(super) unsafe fn populate(ui: &mut Ui, instance: HINSTANCE) -> bool {
        // Registry is read here only in real UI; startup::status() is synthetic
        // by construction in the test harness. Never infer Off on a conflict.
        let draft = Draft::from_status(crate::startup::status());
        let (x, y) = field_origin(FIELDS.len());
        DRAFT.with(|d| d.set((ui.hwnd, draft)));
        let label = add(
            ui,
            instance,
            "STATIC",
            "Khởi động cùng Windows",
            0,
            BoxAt(x, y, 230, 20),
            0,
        );
        let flags = BS_OWNERDRAW as u32
            | if draft.active() {
                WS_TABSTOP
            } else {
                WS_DISABLED
            };
        let control = add(
            ui,
            instance,
            "BUTTON",
            &caption(draft),
            ID_STARTUP_SWITCH,
            BoxAt(x, y + 24, 230, 35),
            flags,
        );
        label && control
    }
    pub(super) unsafe fn click(owner: HWND) {
        let previous = current(owner);
        if !previous.active() {
            return;
        }
        let next = previous.click();
        DRAFT.with(|d| d.set((owner, next)));
        set_text(owner, ID_STARTUP_SWITCH, &caption(next));
        let child = GetDlgItem(owner, ID_STARTUP_SWITCH);
        InvalidateRect(child, null(), 0);
    }
    pub(super) fn save_manually(
        owner: HWND,
        save: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        crate::startup::save_with_choice(current(owner).choice(), save)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn startup_draft_defaults_off_and_only_a_net_explicit_change_commits() {
            let off = Draft::from_status(Ok(StartupState::Off));
            let on = Draft::from_status(Ok(StartupState::On));
            assert_eq!(off.choice(), None);
            assert_eq!(on.choice(), None);
            assert_eq!(off.click().choice(), Some(true));
            assert_eq!(on.click().choice(), Some(false));
            assert_eq!(off.click().click().choice(), None);
            assert_eq!(on.click().click().choice(), None);
            for state in [Ok(StartupState::Conflict), Err("test".into())] {
                let locked = Draft::from_status(state);
                assert!(!locked.active());
                assert_eq!(locked.click().choice(), None);
            }
            let (x, y) = field_origin(FIELDS.len());
            assert!(x + 230 < WIDTH && y + 24 + 35 < footer_y(445));
        }

        #[test]
        fn manual_save_with_untouched_switch_never_needs_registry_in_test_or_production() {
            let owner = 1usize as HWND;
            let unrelated = 2usize as HWND;
            let called = Cell::new(0);
            let save = || {
                called.set(called.get() + 1);
                Ok(())
            };
            DRAFT.with(|d| d.set((owner, Draft::from_status(Ok(StartupState::Off)))));
            assert!(save_manually(owner, save).is_ok());
            let changed = current(owner).click();
            DRAFT.with(|d| d.set((owner, changed)));
            assert!(save_manually(unrelated, save).is_ok());
            // For this deliberate opt-in the test-only startup layer blocks all
            // actual registry operations and does not invoke the save closure.
            assert!(save_manually(owner, save).is_err());
            assert_eq!(called.get(), 2);
            forget(owner);
            assert_eq!(current(owner).choice(), None);
        }
    }
}

#[cfg(feature = "public-prototype")]
mod recorder {
    use super::*;
    const RECORD_INSTRUCTIONS: &str = "Giữ Ctrl, Alt, Shift hoặc Win rồi nhấn phím. Esc để hủy.";

    pub(super) fn hotkey_field(id: i32) -> Option<ShortcutField> {
        match id {
            ID_EXPAND => Some(ShortcutField::Rail),
            ID_TRANSLATE => Some(ShortcutField::Composer),
            ID_OCR_HOTKEY => Some(ShortcutField::Ocr),
            _ => None,
        }
    }

    pub(super) fn hotkey_title(id: i32, value: &str) -> String {
        let label = FIELDS
            .iter()
            .find(|(key, _)| *key == id)
            .map(|(_, title)| *title)
            .unwrap_or("Phím tắt");
        format!("{label}: {value}")
    }

    pub(super) fn recording_field_matches(r: HotkeyRecording, id: i32) -> bool {
        r.id == id
    }
    #[derive(Clone, Copy)]
    pub(super) struct HotkeyRecording {
        owner: HWND,
        child: HWND,
        id: i32,
        pending: Option<(u32, u32)>,
    }

    enum RecordStep {
        Consume,
        Cancel,
        LeaveByTab,
        Invalid(&'static str),
        Commit(String),
    }

    fn modifier_key(key: u32) -> bool {
        [
            VK_MENU,
            VK_LMENU,
            VK_RMENU,
            VK_CONTROL,
            VK_LCONTROL,
            VK_RCONTROL,
            VK_SHIFT,
            VK_LSHIFT,
            VK_RSHIFT,
            VK_LWIN,
            VK_RWIN,
        ]
        .into_iter()
        .any(|vk| key == u32::from(vk))
    }

    impl HotkeyRecording {
        fn step(&mut self, key: u32, modifiers: u32, down: bool, repeated: bool) -> RecordStep {
            if down {
                if key == u32::from(VK_ESCAPE) {
                    return RecordStep::Cancel;
                }
                if key == u32::from(VK_TAB) && modifiers & !MOD_SHIFT == 0 {
                    return RecordStep::LeaveByTab;
                }
                if modifier_key(key) || repeated || self.pending.is_some() {
                    return RecordStep::Consume;
                }
                match hotkeys::recorded_text(modifiers, key) {
                    Ok(_) => self.pending = Some((key, modifiers)),
                    Err(error) => return RecordStep::Invalid(error),
                }
            } else if let Some((pending, held)) = self.pending {
                if key == pending {
                    match hotkeys::recorded_text(held, key) {
                        Ok(text) => return RecordStep::Commit(text),
                        Err(error) => return RecordStep::Invalid(error),
                    }
                }
            }
            RecordStep::Consume
        }
    }

    unsafe fn modifiers_at(lparam: LPARAM) -> u32 {
        let pressed = |vk| GetKeyState(vk as i32) < 0;
        let mut mask = 0;
        if pressed(VK_CONTROL) {
            mask |= MOD_CONTROL;
        }
        if pressed(VK_MENU) || lparam & (1 << 29) != 0 {
            mask |= MOD_ALT;
        }
        if pressed(VK_SHIFT) {
            mask |= MOD_SHIFT;
        }
        if pressed(VK_LWIN) || pressed(VK_RWIN) {
            mask |= MOD_WIN;
        }
        mask
    }

    unsafe fn set_hotkey_button(owner: HWND, id: i32, text: &str) {
        let child = GetDlgItem(owner, id);
        if !child.is_null() {
            set_text(owner, id, &hotkey_title(id, text));
            InvalidateRect(child, null(), 1);
        }
    }

    unsafe fn finish_recording_status(record: HotkeyRecording, status: &str) {
        if let Some(field) = hotkey_field(record.id) {
            if IsWindow(record.owner) != 0 {
                set_hotkey_button(record.owner, record.id, field.get(&settings_current()));
                set_text(record.owner, ID_STATUS, status);
            }
        }
    }

    pub(super) unsafe fn cancel_recording(owner: HWND) {
        if let Some(record) = RECORDING
            .with(Cell::get)
            .filter(|record| record.owner == owner)
        {
            RECORDING.with(|slot| slot.set(None));
            finish_recording_status(record, "Đã hủy. Phím tắt cũ vẫn được giữ.");
        }
    }

    pub(super) unsafe fn begin_recording(owner: HWND, id: i32) {
        if RECORDING
            .with(Cell::get)
            .is_some_and(|r| r.owner == owner && r.id == id)
        {
            return;
        }
        cancel_recording(owner);
        let child = GetDlgItem(owner, id);
        if hotkey_field(id).is_none() || child.is_null() {
            return;
        }
        RECORDING.with(|capture| {
            capture.set(Some(HotkeyRecording {
                owner,
                child,
                id,
                pending: None,
            }))
        });
        set_hotkey_button(owner, id, "Nhấn tổ hợp phím…");
        set_text(owner, ID_STATUS, RECORD_INSTRUCTIONS);
    }

    fn short_record_error(error: &str) -> &'static str {
        if error.contains("không được dùng cùng") {
            "Trùng phím khác của NioTranslate. Giữ phím cũ."
        } else if error.contains("đang được Windows") {
            "Windows hoặc ứng dụng khác đang dùng. Giữ phím cũ."
        } else if error.contains("trên đĩa đã thay đổi") {
            "Hồ sơ đã đổi. Mở lại app; phím cũ vẫn được giữ."
        } else if error.contains("hồ sơ") {
            "Không lưu được hồ sơ. Phím tắt cũ vẫn được giữ."
        } else {
            "Không đổi được phím tắt. Phím cũ vẫn được giữ."
        }
    }

    unsafe fn commit_recorded(record: HotkeyRecording, chord: &str) {
        RECORDING.with(|slot| slot.set(None));
        let Some(field) = hotkey_field(record.id) else {
            return;
        };
        let status = match save_recorded_hotkey(field, chord) {
            Ok(()) => format!("Đã lưu phím mới: {chord}"),
            Err(error) => short_record_error(&error).into(),
        };
        finish_recording_status(record, &status);
    }

    /// Win32 delivers the app's already registered chord as WM_HOTKEY, not
    /// necessarily as a keydown for the focused child. It must never run while
    /// the user is choosing it. No keyboard hook and no external hotkey capture.
    pub(crate) fn consume_recording_hotkey(lparam: LPARAM) -> bool {
        let Some(record) = RECORDING.with(Cell::get) else {
            return false;
        };
        unsafe {
            if GetFocus() != record.child || record.owner != current_hwnd() {
                cancel_recording(record.owner);
            } else if record.pending.is_none() {
                match hotkeys::recorded_message(lparam) {
                    Ok(text) => commit_recorded(record, &text),
                    Err(error) => {
                        RECORDING.with(|slot| slot.set(None));
                        finish_recording_status(record, error);
                    }
                }
            }
        }
        true
    }

    unsafe fn capture_key_message(msg: &MSG) -> bool {
        let Some(mut record) = RECORDING.with(Cell::get) else {
            return false;
        };
        if record.child != msg.hwnd || GetFocus() != record.child {
            return false;
        }
        let is_down = matches!(msg.message, WM_KEYDOWN | WM_SYSKEYDOWN);
        if !is_down && !matches!(msg.message, WM_KEYUP | WM_SYSKEYUP) {
            return false;
        }
        let repeated = msg.lParam & (1 << 30) != 0;
        match record.step(
            msg.wParam as u32,
            if is_down { modifiers_at(msg.lParam) } else { 0 },
            is_down,
            repeated,
        ) {
            RecordStep::Consume => RECORDING.with(|slot| slot.set(Some(record))),
            RecordStep::Cancel => cancel_recording(record.owner),
            RecordStep::LeaveByTab => {
                cancel_recording(record.owner);
                return false;
            }
            RecordStep::Invalid(error) => {
                RECORDING.with(|slot| slot.set(None));
                finish_recording_status(record, error);
            }
            RecordStep::Commit(chord) => commit_recorded(record, &chord),
        }
        true
    }

    /// In the root message pump, call before TranslateMessage/DispatchMessage for
    /// normal Tab/Shift+Tab navigation and Escape closing only this popup.
    pub fn pretranslate_message(msg: &MSG) -> bool {
        unsafe {
            if let Some(r) = RECORDING.with(Cell::get) {
                if GetFocus() != r.child
                    || matches!(
                        msg.message,
                        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_NCLBUTTONDOWN
                    ) && msg.hwnd != r.child
                {
                    cancel_recording(r.owner);
                }
            }
            let hwnd = current_hwnd();
            if hwnd.is_null() || (msg.hwnd != hwnd && IsChild(hwnd, msg.hwnd) == 0) {
                return false;
            }
            if capture_key_message(msg) {
                return true;
            }
            if msg.message == WM_KEYDOWN && (msg.wParam == VK_ESCAPE as WPARAM || msg.wParam == 13) {
                let combo = GetDlgItem(hwnd, ID_TARGET);
                if !combo.is_null() && GetFocus() == combo && SendMessageW(combo, CB_GETDROPPEDSTATE, 0, 0) != 0 {
                    return false; // Native combo closes its own popup on Escape/Enter.
                }
            }
            if msg.message == WM_KEYDOWN && msg.wParam == VK_ESCAPE as WPARAM {
                SendMessageW(hwnd, WM_CLOSE, 0, 0);
                return true;
            }
            // Let ENTER trigger only the actually focused native button. Explicit
            // confirmation remains mandatory even when the exit button has focus.
            if msg.message == WM_KEYDOWN && msg.wParam == 13 {
                let id = GetDlgCtrlID(GetFocus());
                if matches!(
                    id,
                    ID_SAVE | ID_EXIT | ID_CLOSE | ID_OCR_ENABLED | ID_STARTUP_SWITCH
                ) || hotkey_field(id).is_some()
                {
                    SendMessageW(hwnd, WM_COMMAND, id as usize, 0);
                    return true;
                }
                return false;
            }
            IsDialogMessageW(hwnd, msg) != 0
        }
    }

    #[cfg(test)]
    mod shortcut_fields_tests {
        use super::*;

        fn state(id: i32) -> HotkeyRecording {
            HotkeyRecording {
                owner: null_mut(),
                child: null_mut(),
                id,
                pending: None,
            }
        }

        #[test]
        fn recorder_covers_three_fields_key_release_and_original_modifier_state() {
            for (id, field) in [
                (ID_EXPAND, ShortcutField::Rail),
                (ID_TRANSLATE, ShortcutField::Composer),
                (ID_OCR_HOTKEY, ShortcutField::Ocr),
            ] {
                assert_eq!(hotkey_field(id), Some(field));
                let mut state = state(id);
                assert!(matches!(
                    state.step(u32::from(VK_CONTROL), MOD_CONTROL, true, false),
                    RecordStep::Consume
                ));
                assert!(matches!(
                    state.step(u32::from(b'J'), MOD_CONTROL, true, false),
                    RecordStep::Consume
                ));
                assert!(matches!(
                    state.step(u32::from(b'J'), MOD_CONTROL, true, true),
                    RecordStep::Consume
                ));
                assert!(matches!(
                    state.step(u32::from(VK_CONTROL), 0, false, false),
                    RecordStep::Consume
                ));
                assert!(
                    matches!(state.step(u32::from(b'J'), 0, false, false), RecordStep::Commit(s) if s == "Ctrl+J")
                );
            }
        }

        #[test]
        fn recorder_escape_and_tab_cancel_and_invalid_key_does_not_commit() {
            let mut state = state(ID_EXPAND);
            assert!(matches!(
                state.step(u32::from(VK_ESCAPE), 0, true, false),
                RecordStep::Cancel
            ));
            assert!(matches!(
                state.step(u32::from(VK_TAB), MOD_SHIFT, true, false),
                RecordStep::LeaveByTab
            ));
            assert!(matches!(
                state.step(u32::from(b'A'), 0, true, false),
                RecordStep::Invalid(_)
            ));
            assert!(state.pending.is_none());
        }

        #[test]
        fn hidden_real_button_shows_capture_prompt_then_restores_old_chord_without_modal() {
            unsafe {
                let owner = CreateWindowExW(
                    0,
                    wide("STATIC").as_ptr(),
                    wide("Synthetic hotkey fixture").as_ptr(),
                    WS_POPUP,
                    5,
                    5,
                    250,
                    110,
                    null_mut(),
                    null_mut(),
                    GetModuleHandleW(null()),
                    null(),
                );
                assert!(!owner.is_null());
                let child = CreateWindowExW(
                    0,
                    wide("BUTTON").as_ptr(),
                    wide("Phím: Alt+K").as_ptr(),
                    WS_CHILD | WS_VISIBLE | BS_OWNERDRAW as u32,
                    4,
                    4,
                    230,
                    35,
                    owner,
                    ID_EXPAND as isize as HMENU,
                    GetModuleHandleW(null()),
                    null(),
                );
                assert!(!child.is_null());
                assert_eq!(IsWindowVisible(owner), 0);
                begin_recording(owner, ID_EXPAND);
                assert!(get_text(child).contains("Nhấn tổ hợp phím"));
                cancel_recording(owner);
                assert!(get_text(child).ends_with(&*settings_current().hotkey_expand));
                assert!(RECORDING.with(Cell::get).is_none());
                assert_eq!(IsWindowVisible(owner), 0);
                DestroyWindow(owner);
            }
        }
    }
}
#[cfg(feature = "public-prototype")]
pub(crate) use recorder::consume_recording_hotkey;
#[cfg(feature = "public-prototype")]
pub use recorder::pretranslate_message;
#[cfg(not(feature = "public-prototype"))]
/// In the root message pump, call before TranslateMessage/DispatchMessage for
/// normal Tab/Shift+Tab navigation and Escape closing only this popup.
pub fn pretranslate_message(msg: &MSG) -> bool {
    unsafe {
        let hwnd = current_hwnd();
        if hwnd.is_null() || (msg.hwnd != hwnd && IsChild(hwnd, msg.hwnd) == 0) {
            return false;
        }
        if msg.message == WM_KEYDOWN && msg.wParam == VK_ESCAPE as WPARAM {
            SendMessageW(hwnd, WM_CLOSE, 0, 0);
            return true;
        }
        // Let ENTER trigger only the actually focused native button. Explicit
        // confirmation remains mandatory even when the exit button has focus.
        if msg.message == WM_KEYDOWN && msg.wParam == 13 {
            let id = GetDlgCtrlID(GetFocus());
            if matches!(id, ID_SAVE | ID_EXIT | ID_CLOSE | ID_THEME | ID_OCR_ENABLED) {
                SendMessageW(hwnd, WM_COMMAND, id as usize, 0);
                return true;
            }
            return false;
        }
        IsDialogMessageW(hwnd, msg) != 0
    }
}

unsafe fn populate(ui: &mut Ui, instance: HINSTANCE) -> bool {
    let s = settings_current();
    #[cfg(not(feature = "public-prototype"))]
    let values = [
        theme_label(&s.theme).to_string(),
        s.locale,
        s.target_lang,
        s.hotkey_expand,
        s.hotkey_translate,
        s.api_base_url,
        s.api_model,
        String::new(), // Never send the stored key to any HWND or the accessibility tree.
        if s.ocr_enabled {
            OCR_ON_LABEL.into()
        } else {
            OCR_OFF_LABEL.into()
        },
        s.hotkey_ocr,
    ];
    #[cfg(feature = "public-prototype")]
    let values = [s.target_lang, s.hotkey_expand, s.hotkey_translate, s.hotkey_ocr];
    let mut ok = add(
        ui,
        instance,
        "BUTTON",
        "Chỉ đóng cửa sổ Cài đặt",
        ID_CLOSE,
        BoxAt(469, 23, 33, 32),
        WS_TABSTOP | BS_OWNERDRAW as u32,
    );
    for (index, ((id, label), value)) in FIELDS.iter().zip(values.iter()).enumerate() {
        let (id, label) = (*id, *label);
        let (x, y) = field_origin(index);
        ok &= add(ui, instance, "STATIC", label, 0, BoxAt(x, y, 230, 20), 0);
        #[cfg(feature = "public-prototype")]
        if id == ID_TARGET {
            ok &= add(ui, instance, "COMBOBOX", "", id, BoxAt(x, y + 24, 230, 240),
                WS_TABSTOP | WS_VSCROLL | CBS_DROPDOWNLIST as u32 | CBS_HASSTRINGS as u32);
            ok &= init_target_combo(GetDlgItem(ui.hwnd, id), value);
            continue;
        }
        let recordable = {
            #[cfg(feature = "public-prototype")]
            {
                recorder::hotkey_field(id).is_some()
            }
            #[cfg(not(feature = "public-prototype"))]
            {
                false
            }
        };
        if matches!(id, ID_THEME | ID_OCR_ENABLED) || recordable {
            #[cfg(feature = "public-prototype")]
            let caption = if recordable {
                recorder::hotkey_title(id, value)
            } else {
                value.to_string()
            };
            #[cfg(not(feature = "public-prototype"))]
            let caption = value.to_string();
            ok &= add(
                ui,
                instance,
                "BUTTON",
                &caption,
                id,
                BoxAt(x, y + 24, 230, 35),
                WS_TABSTOP | BS_OWNERDRAW as u32 | if recordable { BS_NOTIFY as u32 } else { 0 },
            );
        } else {
            let style = WS_TABSTOP
                | ES_AUTOHSCROLL as u32
                | if id == ID_KEY { ES_PASSWORD as u32 } else { 0 };
            ok &= add(
                ui,
                instance,
                "EDIT",
                value,
                id,
                BoxAt(x + 10, y + 31, 210, 22),
                style,
            );
            let edit = GetDlgItem(ui.hwnd, id);
            if !edit.is_null() {
                let limit = match id {
                    ID_URL => 512,
                    ID_KEY => 4096,
                    ID_MODEL => 128,
                    ID_TARGET => {
                        if cfg!(feature = "public-prototype") {
                            35
                        } else {
                            16
                        }
                    }
                    _ => 64,
                };
                SendMessageW(edit, EM_SETLIMITTEXT, limit, 0);
                SendMessageW(edit, EM_SETMARGINS, 3, 0);
                #[cfg(feature = "public-prototype")]
                if id == ID_TARGET {
                    // Fail open only if common-control subclass allocation fails.
                    let _ = public_skin::keep_target_opaque(edit);
                }
                #[cfg(not(feature = "public-prototype"))]
                if id == ID_KEY {
                    let cue = wide("Để trống để giữ khóa cũ");
                    SendMessageW(
                        edit,
                        windows_sys::Win32::UI::Controls::EM_SETCUEBANNER,
                        0,
                        cue.as_ptr() as LPARAM,
                    );
                }
            }
        }
    }
    #[cfg(feature = "public-prototype")]
    {
        ok &= startup_form::populate(ui, instance);
    }
    ok &= add(
        ui,
        instance,
        "STATIC",
        "Chọn vùng bằng phím tắt. OCR trên máy, không chụp nền.",
        0,
        BoxAt(24, footer_y(445), 478, 21),
        0,
    );
    ok &= add(
        ui,
        instance,
        "STATIC",
        if cfg!(feature = "public-prototype") {
            "Khi dịch, chỉ gửi chữ nhận diện tới dịch vụ dịch."
        } else {
            "Khi dịch, chỉ gửi chữ nhận diện tới dịch vụ đã cấu hình."
        },
        0,
        BoxAt(24, footer_y(465), 478, 21),
        0,
    );
    ok &= add(
        ui,
        instance,
        "STATIC",
        if cfg!(feature = "public-prototype") {
            "Bấm vào phím tắt để đổi. Phím mới tự lưu."
        } else {
            "Khởi động cùng Windows: tắt trong bản này."
        },
        0,
        BoxAt(24, footer_y(490), 478, 21),
        0,
    );
    ok &= add(
        ui,
        instance,
        "STATIC",
        "",
        ID_STATUS,
        BoxAt(24, footer_y(511), 478, 20),
        0,
    );
    ok &= add(
        ui,
        instance,
        "BUTTON",
        EXIT_LABEL,
        ID_EXIT,
        BoxAt(24, footer_y(547), 190, 42),
        WS_TABSTOP | BS_OWNERDRAW as u32,
    );
    ok &= add(
        ui,
        instance,
        "STATIC",
        EXIT_HINT,
        0,
        BoxAt(24, footer_y(595), 330, 20),
        0,
    );
    ok &= add(
        ui,
        instance,
        "BUTTON",
        "Lưu cài đặt",
        ID_SAVE,
        BoxAt(366, footer_y(547), 136, 42),
        WS_TABSTOP | BS_OWNERDRAW as u32,
    );
    #[cfg(feature = "public-prototype")]
    if let Some(problem) = crate::public_preferences_error() {
        // Use a compact in-window status; never render arbitrary file content.
        let _ = problem;
        set_text(
            ui.hwnd,
            ID_STATUS,
            "Không đọc được cài đặt. File cũ vẫn được giữ.",
        );
    }
    ok
}

unsafe fn add(
    ui: &mut Ui,
    instance: HINSTANCE,
    class: &str,
    text: &str,
    id: i32,
    at: BoxAt,
    style: u32,
) -> bool {
    let (ct, t) = (wide(class), wide(text));
    // Preserve Win32 accessibility names while painting labels into the same
    // translucent material rather than rectangular WM_CTLCOLOR backplates.
    let style = if cfg!(feature = "public-prototype") && class == "STATIC" {
        style | 0x0000_000d // SS_OWNERDRAW
    } else {
        style
    };
    let h = CreateWindowExW(
        0,
        ct.as_ptr(),
        t.as_ptr(),
        WS_CHILD | WS_VISIBLE | style,
        0,
        0,
        1,
        1,
        ui.hwnd,
        id as isize as HMENU,
        instance,
        null(),
    );
    if h.is_null() {
        return false;
    }
    ui.children.push(Child { hwnd: h, at });
    true
}

fn footer_y(y: i32) -> i32 {
    // Public has one fewer row and a shorter disclosure gap than Private.
    #[cfg(feature = "public-prototype")]
    {
        y - 121
    }
    #[cfg(not(feature = "public-prototype"))]
    {
        y
    }
}

fn field_origin(index: usize) -> (i32, i32) {
    (
        if index % 2 == 0 { 24 } else { 272 },
        112 + (index / 2) as i32 * 67,
    )
}

unsafe fn monitor_work(monitor: HMONITOR) -> RECT {
    let mut info: MONITORINFO = zeroed();
    info.cbSize = size_of::<MONITORINFO>() as u32;
    if GetMonitorInfoW(monitor, &mut info) != 0 {
        info.rcWork
    } else {
        RECT {
            left: 0,
            top: 0,
            right: GetSystemMetrics(SM_CXSCREEN),
            bottom: GetSystemMetrics(SM_CYSCREEN),
        }
    }
}

fn placement(dpi: u32, work: RECT, anchor: Option<(i32, i32)>) -> (f32, i32, i32, i32, i32) {
    let room_w = (work.right - work.left).max(1);
    let room_h = (work.bottom - work.top).max(1);
    let physical = dpi.max(96) as f32 / 96.;
    // Keep equivalent visible margin across monitors, including a taskbar
    // which changes work area independently from per-monitor DPI.
    let margin = if cfg!(feature = "public-prototype") {
        (8. * physical).round() as i32 * 2
    } else {
        16
    };
    let k = physical
        .min((room_w - margin).max(1) as f32 / WIDTH as f32)
        .min((room_h - margin).max(1) as f32 / HEIGHT as f32);
    let full = BoxAt(0, 0, WIDTH, HEIGHT).scale(k);
    let (w, h) = (full.right.max(1), full.bottom.max(1));
    let (x, y) = anchor.unwrap_or((work.left + (room_w - w) / 2, work.top + (room_h - h) / 2));
    (
        k,
        w,
        h,
        x.clamp(work.left, (work.right - w).max(work.left)),
        y.clamp(work.top, (work.bottom - h).max(work.top)),
    )
}

unsafe fn place(hwnd: HWND, dpi: u32, work: RECT, anchor: Option<(i32, i32)>) -> bool {
    let (k, w, h, x, y) = placement(dpi, work, anchor);
    let face = wide(if cfg!(feature = "public-prototype") {
        crate::glass_windows::ui_face()
    } else {
        "Segoe UI"
    });
    let font = CreateFontW(
        -((14. * k).round().max(1.) as i32),
        0,
        0,
        0,
        400,
        0,
        0,
        0,
        u32::from(DEFAULT_CHARSET),
        0,
        0,
        u32::from(CLEARTYPE_QUALITY),
        0,
        face.as_ptr(),
    );
    let exchange = LIVE.with(|cell| {
        let mut slot = cell.try_borrow_mut().ok()?;
        let ui = slot.as_mut()?;
        if ui.hwnd != hwnd {
            return None;
        }
        ui.scale = k;
        let old = std::mem::replace(&mut ui.font, font);
        Some((old, ui.children.clone()))
    });
    let Some((old_font, children)) = exchange else {
        if !font.is_null() {
            DeleteObject(font);
        }
        return false;
    };
    #[cfg(feature = "public-prototype")]
    let standard = !crate::glass_windows::settings_physical_alpha_requested();
    #[cfg(feature = "public-prototype")]
    if !standard {
        public_skin::place_region(hwnd, w, h, k);
    }
    #[cfg(not(feature = "public-prototype"))]
    {
        let radius = ((34. * k).round() as i32).max(2);
        let region = CreateRoundRectRgn(0, 0, w + 1, h + 1, radius, radius);
        if !region.is_null() && SetWindowRgn(hwnd, region, 0) == 0 {
            DeleteObject(region);
        }
    }
    let flags = SWP_NOZORDER | SWP_NOACTIVATE;
    #[cfg(feature = "public-prototype")]
    let flags = if standard {
        // Install the final-sized contour before painting the replacement
        // surface. In particular, don't copy an old-DPI rectangular backing.
        flags | SWP_NOREDRAW | SWP_NOCOPYBITS
    } else {
        flags
    };
    let positioned = SetWindowPos(hwnd, null_mut(), x, y, w, h, flags);
    #[cfg(feature = "public-prototype")]
    if standard && positioned == 0 {
        DestroyWindow(hwnd);
        // Destroying the children releases their use of the old font; LIVE
        // respectively owns the new one until Settings is destroyed.
        if !old_font.is_null() {
            DeleteObject(old_font);
        }
        return false;
    }
    #[cfg(not(feature = "public-prototype"))]
    let _ = positioned;
    let child_font = if font.is_null() {
        GetStockObject(DEFAULT_GUI_FONT)
    } else {
        font
    };
    for child in children {
        let r = child.at.scale(k);
        MoveWindow(
            child.hwnd,
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
            0,
        );
        SendMessageW(child.hwnd, WM_SETFONT, child_font as WPARAM, 0);
    }
    if !old_font.is_null() {
        DeleteObject(old_font);
    }
    #[cfg(feature = "public-prototype")]
    if !public_skin::refresh(hwnd) {
        DestroyWindow(hwnd);
        return false;
    }
    InvalidateRect(hwnd, null(), 1);
    true
}

fn scale(hwnd: HWND) -> f32 {
    LIVE.with(|cell| {
        cell.try_borrow()
            .ok()
            .and_then(|s| s.as_ref().filter(|u| u.hwnd == hwnd).map(|u| u.scale))
            .unwrap_or(1.)
    })
}

#[cfg(not(feature = "public-prototype"))]
fn theme_label(s: &str) -> &'static str {
    match s {
        "light" => "Sáng",
        "dark" => "Tối",
        _ => "Theo cài đặt hiện tại",
    }
}

unsafe fn get_text(h: HWND) -> String {
    let len = GetWindowTextLengthW(h).clamp(0, 4096);
    let mut buf = vec![0_u16; len as usize + 1];
    let got = GetWindowTextW(h, buf.as_mut_ptr(), len + 1).clamp(0, len);
    let result = String::from_utf16_lossy(&buf[..got as usize]);
    buf.fill(0);
    result
}

unsafe fn set_text(hwnd: HWND, id: i32, s: &str) {
    let child = GetDlgItem(hwnd, id);
    SetWindowTextW(child, wide(s).as_ptr());
    if id == ID_STATUS && !child.is_null() {
        InvalidateRect(child, null(), 1);
    }
}

#[cfg(not(feature = "public-prototype"))]
fn provider_change_requires_key(
    previous: &str,
    next: &str,
    has_saved_key: bool,
    has_typed_key: bool,
) -> bool {
    let previous = previous.trim();
    let next = next.trim();
    if !has_saved_key || has_typed_key || next.is_empty() || previous == next {
        return false;
    }

    let origin = |value: &str| {
        let url = reqwest::Url::parse(value).ok()?;
        if !matches!(url.scheme(), "https" | "http") || url.host().is_none() {
            return None;
        }
        Some(url.origin())
    };
    match (origin(previous), origin(next)) {
        (Some(before), Some(after)) => before != after,
        // Refuse to carry saved credentials to an unverified active destination.
        _ => true,
    }
}

#[cfg(feature = "public-prototype")]
fn apply_public_controls(
    mut current: AppSettings,
    mut value: impl FnMut(i32) -> String,
) -> AppSettings {
    // The hidden appearance/locale preferences remain in the typed disk schema.
    // Reading only visible HWND values preserves the previously loaded settings.
    current.target_lang = value(ID_TARGET);
    current.ocr_enabled = true;
    current
}

unsafe fn persist(hwnd: HWND) {
    let value = |id| {
        #[cfg(feature = "public-prototype")]
        if id == ID_TARGET { return selected_target(hwnd, &settings_current().target_lang); }
        get_text(GetDlgItem(hwnd, id)).trim().to_owned()
    };
    #[cfg(feature = "public-prototype")]
    let mut s = apply_public_controls(settings_current(), value);
    #[cfg(not(feature = "public-prototype"))]
    let mut s = settings_current();
    #[cfg(not(feature = "public-prototype"))]
    let previous_base = s.api_base_url.clone();
    #[cfg(not(feature = "public-prototype"))]
    {
        s.theme = match value(ID_THEME).as_str() {
            "Tối" => "dark".into(),
            "Sáng" => "light".into(),
            _ => s.theme,
        };
        s.locale = value(ID_LOCALE);
        s.target_lang = value(ID_TARGET);
        s.hotkey_expand = value(ID_EXPAND);
        s.hotkey_translate = value(ID_TRANSLATE);
        s.hotkey_ocr = value(ID_OCR_HOTKEY);
        s.ocr_enabled = value(ID_OCR_ENABLED) == OCR_ON_LABEL;
        s.api_base_url = value(ID_URL);
        s.api_model = value(ID_MODEL);
    }
    s.auto_launch = false;
    let missing =
        s.target_lang.is_empty() || s.hotkey_expand.is_empty() || s.hotkey_translate.is_empty();
    #[cfg(not(feature = "public-prototype"))]
    let missing = missing || s.locale.is_empty();
    if missing {
        let hint = if cfg!(feature = "public-prototype") {
            "Điền ngôn ngữ dịch và kiểm tra hai phím tắt."
        } else {
            "Điền ngôn ngữ giao diện, ngôn ngữ đích và hai phím tắt."
        };
        alert(hwnd, hint, MB_OK | MB_ICONWARNING);
        return;
    }
    if s.ocr_enabled && s.hotkey_ocr.is_empty() {
        alert(
            hwnd,
            "Nhập phím chụp OCR trước khi bật.",
            MB_OK | MB_ICONWARNING,
        );
        return;
    }
    #[cfg(not(feature = "public-prototype"))]
    let restore_ocr_hotkey = !s.ocr_enabled && s.hotkey_ocr.is_empty();
    #[cfg(not(feature = "public-prototype"))]
    if restore_ocr_hotkey {
        s.hotkey_ocr = DEFAULT_OCR_HOTKEY.into();
    }

    #[cfg(feature = "public-prototype")]
    match crate::translator::normalize_target(&s.target_lang) {
        Ok(target) => s.target_lang = target,
        Err(err) => {
            alert(hwnd, err, MB_OK | MB_ICONWARNING);
            return;
        }
    }
    #[cfg(not(feature = "public-prototype"))]
    let (filled_model, protected) = {
        // Resolve a blank model only through the shared verified provider preset.
        let filled_model = s
            .apply_provider_model_default()
            .then(|| s.api_model.clone());
        if s.api_base_url.is_empty() != s.api_model.is_empty() {
            alert(
                hwnd,
                "Điền cả địa chỉ API và mô hình, hoặc để trống cả hai nếu chưa cấu hình dịch vụ.",
                MB_OK | MB_ICONWARNING,
            );
            return;
        }
        let typed = value(ID_KEY);
        if provider_change_requires_key(
            &previous_base,
            &s.api_base_url,
            !s.api_key.trim().is_empty(),
            !typed.is_empty(),
        ) {
            alert(
                hwnd,
                "Đổi máy chủ API cần nhập khóa của máy chủ mới. Khóa cũ vẫn được giữ.",
                MB_OK | MB_ICONWARNING,
            );
            return;
        }
        if !typed.is_empty() {
            s.api_key = typed;
        }
        (filled_model, s.api_key.clone())
    };
    #[cfg(feature = "public-prototype")]
    let result = startup_form::save_manually(hwnd, || save_settings(s));
    #[cfg(not(feature = "public-prototype"))]
    let result = save_settings(s);
    match result {
        Ok(()) => {
            #[cfg(not(feature = "public-prototype"))]
            {
                set_text(hwnd, ID_KEY, "");
                if let Some(model) = filled_model.as_deref() {
                    set_text(hwnd, ID_MODEL, model);
                }
            }
            #[cfg(not(feature = "public-prototype"))]
            if restore_ocr_hotkey {
                set_text(hwnd, ID_OCR_HOTKEY, DEFAULT_OCR_HOTKEY);
            }
            #[cfg(feature = "public-prototype")]
            public_skin::after_save(hwnd, true, true);
            #[cfg(not(feature = "public-prototype"))]
            set_text(hwnd, ID_STATUS, "Đã lưu cài đặt.");
        }
        Err(e) => {
            #[cfg(feature = "public-prototype")]
            let safe = e;
            #[cfg(not(feature = "public-prototype"))]
            let safe = if protected.is_empty() {
                e
            } else {
                e.replace(&protected, "[đã ẩn khóa API]")
            };
            set_text(hwnd, ID_STATUS, "Chưa lưu được cài đặt.");
            alert(hwnd, &safe, MB_OK | MB_ICONERROR);
        }
    }
}

/// UI-thread confirmation used by both the Settings door and the tray exit.
/// It does not save edits or stop the app; the caller acts only on explicit Yes.
pub fn confirm_quit(owner: HWND) -> bool {
    if QUIT_CONFIRMATION_OPEN.with(|open| open.replace(true)) {
        return false;
    }
    let from_tray = owner.is_null();
    let owner = if from_tray { current_hwnd() } else { owner };
    let flags =
        MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2 | if from_tray { MB_SETFOREGROUND } else { 0 };
    let answer = unsafe {
        alert(
            owner,
            "Thoát hẳn NioTranslate? Ứng dụng sẽ dừng hoàn toàn và không chạy ngầm. Thay đổi chưa lưu sẽ bị bỏ.",
            flags,
        )
    };
    QUIT_CONFIRMATION_OPEN.with(|open| open.set(false));
    answer == IDYES
}

unsafe fn alert(hwnd: HWND, text: &str, flags: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    MessageBoxW(
        hwnd,
        wide(text).as_ptr(),
        wide("NioTranslate").as_ptr(),
        flags,
    )
}

unsafe fn text(hdc: HDC, mut rc: RECT, value: &str, color: COLORREF, flags: DRAW_TEXT_FORMAT) {
    let t = wide(value);
    SetBkMode(hdc, TRANSPARENT as i32);
    SetTextColor(hdc, color);
    DrawTextW(
        hdc,
        t.as_ptr(),
        (t.len() - 1) as i32,
        &mut rc,
        flags | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
    );
}

unsafe fn line(hdc: HDC, x1: i32, y1: i32, x2: i32, y2: i32, color: COLORREF, width: i32) {
    let p = CreatePen(PS_SOLID, width, color);
    if p.is_null() {
        return;
    }
    let old = SelectObject(hdc, p);
    MoveToEx(hdc, x1, y1, null_mut());
    LineTo(hdc, x2, y2);
    SelectObject(hdc, old);
    DeleteObject(p);
}

unsafe fn rounded(hdc: HDC, rc: RECT, radius: i32, color: Option<COLORREF>, edge: COLORREF) {
    let pen = CreatePen(PS_SOLID, 1, edge);
    let b = color
        .map(|v| CreateSolidBrush(v))
        .unwrap_or_else(|| GetStockObject(HOLLOW_BRUSH));
    if pen.is_null() || b.is_null() {
        if !pen.is_null() {
            DeleteObject(pen);
        }
        if color.is_some() && !b.is_null() {
            DeleteObject(b);
        }
        return;
    }
    let p0 = SelectObject(hdc, pen);
    let b0 = SelectObject(hdc, b);
    RoundRect(hdc, rc.left, rc.top, rc.right, rc.bottom, radius, radius);
    SelectObject(hdc, b0);
    SelectObject(hdc, p0);
    if color.is_some() {
        DeleteObject(b);
    }
    DeleteObject(pen);
}

#[cfg(feature = "public-prototype")]
mod public_skin {
    use super::*;
    use crate::glass_windows::{self, colorref};

    pub(super) const CORNER_DIP: f32 = 24.0;
    const ODT_STATIC_ID: u32 = 5; // WinUser.h
    const MAX_PIXELS: usize = 4_000_000;

    thread_local! {
        static BACKDROP: Cell<bool> = const { Cell::new(false) };
        static REFRESHING: Cell<bool> = const { Cell::new(false) };
        static MAIN_MATTES: RefCell<Option<(Dib, Dib)>> = const { RefCell::new(None) };
    }

    // Browse under proven attr39. A focused stock EDIT owns all native
    // selection/caret/IME drawing, so keep the whole sheet solid until blur.
    pub(super) const PHYSICAL_RESTORE: u32 = WM_APP + 93;
    pub(super) const REFLOW_SETTINGS: u32 = WM_APP + 95;

    thread_local! {
        static REFLOW_PENDING: Cell<HWND> = const { Cell::new(null_mut()) };
    }

    pub(super) unsafe fn request_reflow(hwnd: HWND) {
        if current_hwnd() != hwnd || REFLOW_PENDING.with(Cell::get) == hwnd {
            return;
        }
        REFLOW_PENDING.with(|v| v.set(hwnd));
        if PostMessageW(hwnd, REFLOW_SETTINGS, 0, 0) == 0 {
            REFLOW_PENDING.with(|v| v.set(null_mut()));
        }
    }

    pub(super) unsafe fn reflow_if_needed(hwnd: HWND) {
        if REFLOW_PENDING.with(Cell::get) != hwnd || current_hwnd() != hwnd {
            return;
        }
        REFLOW_PENDING.with(|v| v.set(null_mut()));
        let mut current: RECT = zeroed();
        if IsWindowVisible(hwnd) == 0 || GetWindowRect(hwnd, &mut current) == 0 {
            return;
        }
        let work = monitor_work(MonitorFromRect(&current, MONITOR_DEFAULTTONEAREST));
        let anchor = Some((current.left, current.top));
        let dpi = GetDpiForWindow(hwnd);
        let (k, w, h, x, y) = placement(dpi, work, anchor);
        if (x, y, w, h)
            != (
                current.left,
                current.top,
                current.right - current.left,
                current.bottom - current.top,
            )
            || k != scale(hwnd)
        {
            place(hwnd, dpi, work, anchor);
        }
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum PhysicalPhase {
        Solid,
        Enabling,
        Live,
        Resetting,
        Latched,
        Closing,
    }

    #[derive(Clone, Copy)]
    struct PhysicalPaint {
        owner: HWND,
        phase: PhysicalPhase,
        restore_pending: bool,
    }

    impl PhysicalPaint {
        const fn new(owner: HWND) -> Self {
            Self {
                owner,
                phase: PhysicalPhase::Solid,
                restore_pending: false,
            }
        }

        fn may_restore(
            self,
            hwnd: HWND,
            protected: bool,
            edit_focused: bool,
            composing: bool,
        ) -> bool {
            !hwnd.is_null()
                && self.owner == hwnd
                && self.phase == PhysicalPhase::Solid
                && protected
                && !edit_focused
                && !composing
        }
    }

    thread_local! {
        static PHYSICAL: Cell<PhysicalPaint> = const { Cell::new(PhysicalPaint::new(null_mut())) };
        static TARGET_PRINT_DIB_DC: Cell<HDC> = const { Cell::new(null_mut()) };
        static PROTECTED_TARGET: Cell<HWND> = const { Cell::new(null_mut()) };
    }

    pub(super) fn physical_alpha_active(hwnd: HWND) -> bool {
        let p = PHYSICAL.with(Cell::get);
        !hwnd.is_null() && p.owner == hwnd && p.phase == PhysicalPhase::Live
    }

    fn set_physical_phase(hwnd: HWND, phase: PhysicalPhase) {
        PHYSICAL.with(|cell| {
            let mut p = cell.get();
            if p.owner == hwnd {
                p.phase = phase;
                if phase != PhysicalPhase::Solid {
                    p.restore_pending = false;
                }
                cell.set(p);
                BACKDROP.with(|v| v.set(phase == PhysicalPhase::Live));
            }
        });
    }

    unsafe fn dirty_all(hwnd: HWND) {
        RedrawWindow(hwnd, null(), null_mut(), RDW_INVALIDATE | RDW_ALLCHILDREN);
    }

    unsafe fn before_native_owner(hwnd: HWND, hard: bool) -> bool {
        let p = PHYSICAL.with(Cell::get);
        if hwnd.is_null() || p.owner != hwnd {
            return true;
        }
        match p.phase {
            PhysicalPhase::Enabling | PhysicalPhase::Resetting | PhysicalPhase::Closing => false,
            PhysicalPhase::Live => {
                set_physical_phase(hwnd, PhysicalPhase::Resetting);
                // Restore the proven solid mask BEFORE native/opaque drawing.
                // Otherwise the enlarged AA envelope could briefly paint a dark halo.
                if !region_for_current_window(hwnd, false)
                    || !glass_windows::set_settings_physical_alpha(hwnd, false)
                {
                    set_physical_phase(hwnd, PhysicalPhase::Closing);
                    PostMessageW(hwnd, WM_CLOSE, 0, 0);
                    return false;
                }
                set_physical_phase(
                    hwnd,
                    if hard {
                        PhysicalPhase::Latched
                    } else {
                        PhysicalPhase::Solid
                    },
                );
                dirty_all(hwnd);
                true
            }
            _ => true,
        }
    }

    unsafe fn try_physical(hwnd: HWND) {
        let p = PHYSICAL.with(Cell::get);
        let target = GetDlgItem(hwnd, ID_TARGET);
        if !p.may_restore(
            hwnd,
            !target.is_null() && PROTECTED_TARGET.with(Cell::get) == target,
            GetFocus() == target,
            !COMPOSING_TARGET.with(Cell::get).is_null(),
        ) {
            return;
        }
        // Same order as the measured cold-start diagnostic: enable with no
        // acrylic/margins, then paint the premultiplied owner and children.
        // No reliance on a count of WM_DRAWITEM callbacks for visible controls.
        set_physical_phase(hwnd, PhysicalPhase::Enabling);
        if glass_windows::set_settings_physical_alpha(hwnd, true) {
            if !region_for_current_window(hwnd, true) {
                if glass_windows::set_settings_physical_alpha(hwnd, false) {
                    set_physical_phase(hwnd, PhysicalPhase::Latched);
                    dirty_all(hwnd);
                } else {
                    set_physical_phase(hwnd, PhysicalPhase::Closing);
                    PostMessageW(hwnd, WM_CLOSE, 0, 0);
                }
                return;
            }
            set_physical_phase(hwnd, PhysicalPhase::Live);
            let flags = RDW_INVALIDATE
                | RDW_ALLCHILDREN
                | if IsWindowVisible(hwnd) != 0 {
                    RDW_UPDATENOW
                } else {
                    0
                };
            if RedrawWindow(hwnd, null(), null_mut(), flags) == 0 {
                let _ = before_native_owner(hwnd, true);
            }
        } else {
            set_physical_phase(hwnd, PhysicalPhase::Latched);
            dirty_all(hwnd);
        }
    }

    unsafe fn physical_refresh(hwnd: HWND) {
        let p = PHYSICAL.with(Cell::get);
        if p.owner != hwnd {
            PHYSICAL.with(|cell| cell.set(PhysicalPaint::new(hwnd)));
            BACKDROP.with(|b| b.set(false));
        } else if p.phase == PhysicalPhase::Live {
            if !glass_windows::allow_translucency() {
                let _ = before_native_owner(hwnd, false);
            }
            return;
        }
        try_physical(hwnd);
    }

    fn native_blur_restore_message(msg: u32, was_live: bool) -> bool {
        // Programmatic stock mutations may occur while browsing and must not
        // strand it solid. True focus loss also gets one deferred recheck.
        was_live || matches!(msg, WM_KILLFOCUS | WM_IME_ENDCOMPOSITION)
    }

    unsafe fn request_physical_restore(hwnd: HWND) {
        let pending = PHYSICAL.with(|cell| {
            let mut p = cell.get();
            if hwnd.is_null()
                || p.owner != hwnd
                || p.phase != PhysicalPhase::Solid
                || p.restore_pending
            {
                return false;
            }
            p.restore_pending = true;
            cell.set(p);
            true
        });
        if pending && PostMessageW(hwnd, PHYSICAL_RESTORE, 0, 0) == 0 {
            PHYSICAL.with(|cell| {
                let mut p = cell.get();
                if p.owner == hwnd {
                    p.restore_pending = false;
                    cell.set(p);
                }
            });
        }
    }

    pub(super) unsafe fn physical_restore(hwnd: HWND) {
        let pending = PHYSICAL.with(|cell| {
            let mut p = cell.get();
            if p.owner != hwnd || !p.restore_pending {
                return false;
            }
            p.restore_pending = false;
            cell.set(p);
            true
        });
        if pending && IsWindowVisible(hwnd) != 0 {
            // Read the actual focus after the stock EDIT has completed blur.
            // A stale posted message while new text/IME has focus does nothing.
            try_physical(hwnd);
        }
    }

    fn native_to_owned_target_dib(msg: u32, dc: HDC) -> bool {
        !dc.is_null()
            && TARGET_PRINT_DIB_DC.with(Cell::get) == dc
            && matches!(msg, WM_PRINT | WM_PRINTCLIENT | WM_ERASEBKGND)
    }

    fn raw_target_message(msg: u32, w: WPARAM) -> bool {
        use windows_sys::Win32::UI::Controls::{EM_REPLACESEL, EM_SETSEL};
        matches!(
            msg,
            WM_SETFOCUS
                | WM_KILLFOCUS
                | WM_SETTEXT
                | WM_SETFONT
                | EM_SETSEL
                | EM_REPLACESEL
                | WM_CHAR
                | WM_SYSCHAR
                | WM_KEYDOWN
                | WM_KEYUP
                | WM_SYSKEYDOWN
                | WM_SYSKEYUP
                | WM_CUT
                | WM_PASTE
                | WM_CLEAR
                | WM_UNDO
                | WM_CONTEXTMENU
                | WM_LBUTTONDOWN
                | WM_LBUTTONUP
                | WM_LBUTTONDBLCLK
                | WM_RBUTTONDOWN
                | WM_RBUTTONUP
                | WM_IME_SETCONTEXT
                | WM_IME_STARTCOMPOSITION
                | WM_IME_COMPOSITION
                | WM_IME_ENDCOMPOSITION
                | WM_IME_CHAR
        ) || (msg == WM_MOUSEMOVE && w & 1 != 0)
    }

    pub(super) fn forget() {
        PHYSICAL.with(|v| v.set(PhysicalPaint::new(null_mut())));
        PROTECTED_TARGET.with(|v| v.set(null_mut()));
        REFLOW_PENDING.with(|v| v.set(null_mut()));
        BACKDROP.with(|v| v.set(false));
        MAIN_MATTES.with(|v| {
            v.take();
        });
    }

    pub(super) unsafe fn refresh(hwnd: HWND) -> bool {
        if current_hwnd() != hwnd || REFRESHING.with(|v| v.replace(true)) {
            return true;
        }
        let physical = glass_windows::settings_physical_alpha_requested();
        let clipped = if physical {
            physical_refresh(hwnd);
            true
        } else {
            BACKDROP.with(|v| v.set(glass_windows::apply_acrylic(hwnd)));
            // Apply the shape to the actual window after the backdrop is
            // configured. A colored/acrylic square is not a safe fallback.
            attach_standard_contour(hwnd)
        };
        REFRESHING.with(|v| v.set(false));
        if clipped {
            let frame = if physical { 0 } else { RDW_FRAME };
            RedrawWindow(
                hwnd,
                null(),
                null_mut(),
                RDW_INVALIDATE | RDW_ALLCHILDREN | frame,
            );
        }
        clipped
    }

    fn has_backdrop() -> bool {
        BACKDROP.with(Cell::get)
    }

    fn pbgra(rgb: u32, opacity: f32) -> u32 {
        let a = (opacity.clamp(0.0, 1.0) * 255.0).round() as u32;
        [16, 8, 0].into_iter().fold(a << 24, |p, shift| {
            p | (((((rgb >> shift) & 255) * a + 127) / 255) << shift)
        })
    }

    fn over(front: u32, back: u32) -> u32 {
        let inv = 255 - (front >> 24);
        [24, 16, 8, 0].into_iter().fold(0, |p, shift| {
            let f = (front >> shift) & 255;
            let b = (back >> shift) & 255;
            p | ((f + (b * inv + 127) / 255).min(255) << shift)
        })
    }

    fn matte(black: u32, white: u32, base: u32) -> u32 {
        let black = black & 0x00ff_ffff;
        let white = white & 0x00ff_ffff;
        if black == 0 && white == 0x00ff_ffff {
            return base;
        }
        let uncovered = [16, 8, 0]
            .into_iter()
            .map(|shift| ((white >> shift) & 255).saturating_sub((black >> shift) & 255))
            .min()
            .unwrap_or(255);
        over(((255 - uncovered) << 24) | black, base)
    }

    // The source rail's cool silver family; focus is the same contour, not a
    // second stroke. The stock Edit uses the exact same opaque face RGB.
    const TARGET_RIM_RGB: u32 = 0x7892AC;
    const TARGET_FOCUSED_RIM_RGB: u32 = 0xB7D6F2;
    #[derive(Clone, Copy)]
    struct TargetWell {
        rect: RECT,
        radius: f32,
        width: f32,
        ink: u32,
    }
    impl TargetWell {
        fn at(k: f32, focused: bool) -> Option<Self> {
            let i = FIELDS.iter().position(|(id, _)| *id == ID_TARGET)?;
            let (x, y) = field_origin(i);
            let rect = BoxAt(x, y + 24, 230, 35).scale(k);
            Some(Self {
                rect,
                radius: (8.0 * k).min((rect.bottom - rect.top) as f32 / 2.0),
                width: if focused { 1.35 * k } else { 1.0 * k },
                ink: if focused {
                    TARGET_FOCUSED_RIM_RGB
                } else {
                    TARGET_RIM_RGB
                },
            })
        }

        fn onto(self, x: i32, y: i32, backdrop: u32) -> u32 {
            let r = self.rect;
            if x < r.left || x >= r.right || y < r.top || y >= r.bottom {
                return backdrop;
            }
            let dx = self.radius - ((x - r.left).min(r.right - 1 - x) as f32 + 0.5);
            let dy = self.radius - ((y - r.top).min(r.bottom - 1 - y) as f32 + 0.5);
            let depth = self.radius - (dx.max(0.).hypot(dy.max(0.)) + dx.max(dy).min(0.));
            let total = (depth + 0.5).clamp(0., 1.);
            if total == 0. {
                return backdrop;
            }
            let face = (depth + 0.5 - self.width).clamp(0., total);
            if face == 1. {
                return 0xff00_0000 | glass_windows::TEXT_WELL_RGB;
            }
            let rgb = glass_windows::mix_rgb(self.ink, glass_windows::TEXT_WELL_RGB, face / total);
            over(pbgra(rgb, total), backdrop)
        }

        unsafe fn classic(self, dc: HDC) {
            rounded(
                dc,
                self.rect,
                (self.radius * 2.).round().max(2.) as i32,
                Some(WELL),
                colorref(self.ink),
            );
        }
    }

    // Some native target prints contribute a themed edge despite our parent
    // colors. Accept a native interior only if its entire boundary meets the
    // (same opaque) face; otherwise use the already tested stock-Edit fallback.
    fn target_perimeter_is_well(pixels: &[u32], w: usize, h: usize) -> bool {
        if w < 3 || h < 3 || w.checked_mul(h) != Some(pixels.len()) {
            return false;
        }
        let well = |v: u32| v & 0x00ff_ffff == glass_windows::TEXT_WELL_RGB;
        let (top, bottom) = (&pixels[..w], &pixels[(h - 1) * w..]);
        top.iter().chain(bottom).all(|v| well(*v))
            && pixels
                .chunks_exact(w)
                .all(|row| well(row[0]) && well(row[w - 1]))
    }

    #[derive(Clone, Copy)]
    struct Shell {
        w: i32,
        h: i32,
        radius: f32,
        dpi_scale: f32,
        translucent: bool,
        target: Option<TargetWell>,
    }
    impl Shell {
        fn new(w: i32, h: i32, k: f32, translucent: bool) -> Self {
            Self {
                w,
                h,
                radius: (CORNER_DIP * k).min(w.min(h) as f32 / 2.0),
                dpi_scale: k,
                translucent,
                target: None,
            }
        }
        fn depth(self, x: i32, y: i32) -> f32 {
            let edge_x = x.min(self.w - 1 - x) as f32 + 0.5;
            let edge_y = y.min(self.h - 1 - y) as f32 + 0.5;
            let qx = self.radius - edge_x;
            let qy = self.radius - edge_y;
            self.radius - (qx.max(0.).hypot(qy.max(0.)) + qx.max(qy).min(0.))
        }

        fn pane_pixel(self, x: i32, y: i32) -> u32 {
            if x < 0 || y < 0 || x >= self.w || y >= self.h {
                return 0;
            }
            let depth = self.depth(x, y);
            let fill = (depth + 0.5).clamp(0., 1.);
            if fill == 0. {
                return 0;
            }
            let t = y as f32 / (self.h - 1).max(1) as f32;
            let face = glass_windows::panel_body_at(t);
            let tint = |rgb| glass_windows::mix_rgb(rgb, 0x0D1726, 0.24);
            let base = if self.translucent {
                // Shade only the translucent pigment, not its opacity.
                // Leave the complete original rim and glint untouched.
                let k = self.dpi_scale;
                let feather = ((depth - 2.75 * k) / (6. * k).max(f32::EPSILON)).clamp(0., 1.);
                let smoke = glass_windows::mix_rgb(tint(face.rgb), 0x090D15, 0.11 * feather);
                pbgra(smoke, face.alpha * fill)
            } else {
                pbgra(tint(glass_windows::panel_fallback_at(t)), fill)
            };
            let line = (self.dpi_scale + 0.5 - depth).clamp(0., 1.) * fill;
            let pane = if line == 0. {
                base
            } else {
                let rim = glass_windows::rail_rim_at(t);
                over(pbgra(rim.rgb, 0.62 * rim.alpha * line), base)
            };
            self.upper_left_glint(x, y, depth, pane)
        }

        fn upper_left_glint(self, x: i32, y: i32, depth: f32, pane: u32) -> u32 {
            let k = self.dpi_scale;
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            // A stationary blue-silver reflection on this arc alone. Keep
            // the rest of the panel, the opaque palette and coverage intact.
            if !self.translucent || px >= 58. * k || py >= 27. * k || depth >= 2.75 * k {
                return pane;
            }
            let alpha = pane >> 24;
            if alpha == 0 {
                return pane;
            }
            let ox = (px / k - 24.) / 34.;
            let oy = (py / k - 4.) / 23.;
            let spot = (1. - ox * ox - oy * oy).max(0.);
            let rim = 1. - depth.max(0.) / (2.75 * k);
            let strength = 0.24 * spot * spot * rim * rim;
            let silver = pbgra(0xD4E8FC, alpha as f32 / 255.);
            (pane & 0xff00_0000) | glass_windows::mix_rgb(pane, silver, strength)
        }

        fn pixel(self, x: i32, y: i32) -> u32 {
            let pane = self.pane_pixel(x, y);
            self.target.map_or(pane, |well| well.onto(x, y, pane))
        }

        // PBGRA coverage itself determines the HWND shape while DWM accepts
        // it. A hard independent ellipse used to discard up to 99.5% coverage.
        fn visible_span(self, y: i32) -> Option<(i32, i32)> {
            if y < 0 || y >= self.h || self.w <= 0 {
                return None;
            }
            if self.pane_pixel(0, y) >> 24 != 0 {
                return Some((0, self.w));
            }
            let mut lo = 1;
            let mut hi = (self.w - 1) / 2;
            if lo > hi || self.pane_pixel(hi, y) >> 24 == 0 {
                return None;
            }
            while lo < hi {
                let mid = lo + (hi - lo) / 2;
                if self.pane_pixel(mid, y) >> 24 == 0 {
                    lo = mid + 1;
                } else {
                    hi = mid;
                }
            }
            Some((lo, self.w - lo))
        }
    }

    unsafe fn physical_region(shell: Shell) -> HRGN {
        // All span bands are disjoint and sorted top-to-bottom, as required
        // by ExtCreateRegion. Adjacent identical spans become one rectangle.
        let mut spans: Vec<RECT> = Vec::with_capacity(2 * (shell.radius.ceil() as usize) + 1);
        for y in 0..shell.h {
            let Some((left, right)) = shell.visible_span(y) else {
                continue;
            };
            if let Some(last) = spans.last_mut() {
                if last.left == left && last.right == right && last.bottom == y {
                    last.bottom += 1;
                    continue;
                }
            }
            spans.push(RECT {
                left,
                top: y,
                right,
                bottom: y + 1,
            });
        }
        let (Some(first), Some(last)) = (spans.first(), spans.last()) else {
            return null_mut();
        };
        let data_len = (spans.len() * size_of::<RECT>()) as u32;
        let header_len = size_of::<RGNDATAHEADER>();
        // RGNDATAHEADER and RECT are 32-bit aligned on the supported ABI;
        // storage stays live and initialized for the duration of the API call.
        let mut storage = vec![0_u32; (header_len + data_len as usize) / size_of::<u32>()];
        let header = RGNDATAHEADER {
            dwSize: header_len as u32,
            iType: RDH_RECTANGLES,
            nCount: spans.len() as u32,
            nRgnSize: data_len,
            rcBound: RECT {
                left: spans.iter().map(|r| r.left).min().unwrap_or(0),
                top: first.top,
                right: spans.iter().map(|r| r.right).max().unwrap_or(shell.w),
                bottom: last.bottom,
            },
        };
        storage.as_mut_ptr().cast::<RGNDATAHEADER>().write(header);
        std::ptr::copy_nonoverlapping(
            spans.as_ptr(),
            storage
                .as_mut_ptr()
                .cast::<u8>()
                .add(header_len)
                .cast::<RECT>(),
            spans.len(),
        );
        ExtCreateRegion(
            null(),
            (header_len as u32) + data_len,
            storage.as_ptr().cast(),
        )
    }

    unsafe fn install_region(hwnd: HWND, w: i32, h: i32, k: f32, physical: bool) -> bool {
        if w <= 0 || h <= 0 {
            return false;
        }
        let region = if physical {
            physical_region(Shell::new(w, h, k, true))
        } else {
            let ellipse = ((CORNER_DIP * 2.0 * k).round() as i32).max(2);
            CreateRoundRectRgn(0, 0, w + 1, h + 1, ellipse, ellipse)
        };
        if region.is_null() {
            return false;
        }
        if SetWindowRgn(hwnd, region, 0) != 0 {
            true // USER now owns the region.
        } else {
            DeleteObject(region);
            false
        }
    }

    unsafe fn attach_standard_contour(hwnd: HWND) -> bool {
        let mut client: RECT = zeroed();
        let mut window: RECT = zeroed();
        let mut origin = POINT { x: 0, y: 0 };
        if GetClientRect(hwnd, &mut client) == 0
            || GetWindowRect(hwnd, &mut window) == 0
            || ClientToScreen(hwnd, &mut origin) == 0
        {
            return false;
        }
        let w = client.right - client.left;
        let h = client.bottom - client.top;
        if w <= 0 || h <= 0 {
            return false;
        }
        // The ordinary Settings surface may choose translucent or solid
        // paint after accessibility/OS changes. The translucent support is
        // the smaller one: never admit an unpainted acrylic corner pixel.
        let region = physical_region(Shell::new(w, h, scale(hwnd), true));
        if region.is_null() {
            return false;
        }
        // The paint coordinates are client-relative; USER expects
        // window-relative clipping coordinates. The normal popup offset is zero.
        let dx = origin.x - window.left;
        let dy = origin.y - window.top;
        if ((dx != 0 || dy != 0) && OffsetRgn(region, dx, dy) == 0)
            || SetWindowRgn(hwnd, region, IsWindowVisible(hwnd)) == 0
        {
            DeleteObject(region); // ownership never transferred on failure.
            return false;
        }
        true
    }

    unsafe fn region_for_current_window(hwnd: HWND, physical: bool) -> bool {
        let mut rect: RECT = zeroed();
        GetClientRect(hwnd, &mut rect) != 0
            && install_region(hwnd, rect.right, rect.bottom, scale(hwnd), physical)
    }

    pub(super) unsafe fn place_region(hwnd: HWND, w: i32, h: i32, k: f32) {
        let physical = physical_alpha_active(hwnd);
        if install_region(hwnd, w, h, k, physical) {
            return;
        }
        if physical && before_native_owner(hwnd, true) {
            let _ = install_region(hwnd, w, h, k, false);
        }
    }

    fn bitmap_info(w: i32, h: i32) -> BITMAPINFO {
        BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..unsafe { zeroed() }
            },
            ..unsafe { zeroed() }
        }
    }

    struct Dib {
        dc: HDC,
        bitmap: HBITMAP,
        previous: HGDIOBJ,
        bits: *mut u32,
        w: i32,
        h: i32,
    }
    impl Dib {
        unsafe fn allocate(w: i32, h: i32) -> Option<Self> {
            if w <= 0 || h <= 0 || (w as usize).checked_mul(h as usize)? > MAX_PIXELS {
                return None;
            }
            let dc = CreateCompatibleDC(null_mut());
            if dc.is_null() {
                return None;
            }
            let mut bits = null_mut();
            let bitmap = CreateDIBSection(
                dc,
                &bitmap_info(w, h),
                DIB_RGB_COLORS,
                &mut bits,
                null_mut(),
                0,
            );
            if bitmap.is_null() || bits.is_null() {
                if !bitmap.is_null() {
                    DeleteObject(bitmap);
                }
                DeleteDC(dc);
                return None;
            }
            let previous = SelectObject(dc, bitmap);
            if previous.is_null() || previous as isize == -1 {
                DeleteDC(dc);
                DeleteObject(bitmap);
                return None;
            }
            bits.cast::<u32>().write_bytes(0, w as usize * h as usize);
            Some(Self {
                dc,
                bitmap,
                previous,
                bits: bits.cast(),
                w,
                h,
            })
        }
        unsafe fn pixels(&mut self) -> &mut [u32] {
            std::slice::from_raw_parts_mut(self.bits, self.w as usize * self.h as usize)
        }
    }
    impl Drop for Dib {
        fn drop(&mut self) {
            unsafe {
                SelectObject(self.dc, self.previous);
                DeleteDC(self.dc);
                DeleteObject(self.bitmap);
            }
        }
    }

    // The classic EDIT remains the accessible editor. Only the drawing path
    // is reinforced: GDI output under extended DWM margins is not reliably
    // opaque, and a native print can be blank or painted with the white theme.
    const TARGET_PAINT_SUBCLASS: usize = 0x4e54;
    const SELECT_RGB: u32 = 0x31618D;
    thread_local! {
        static FOCUSED_TARGET: Cell<HWND> = const { Cell::new(null_mut()) };
        static COMPOSING_TARGET: Cell<HWND> = const { Cell::new(null_mut()) };
    }

    fn ime_target_after(current: HWND, edit: HWND, message: u32) -> HWND {
        match message {
            WM_IME_STARTCOMPOSITION => edit,
            WM_IME_ENDCOMPOSITION | WM_KILLFOCUS | WM_NCDESTROY if current == edit => null_mut(),
            _ => current,
        }
    }

    fn finish_target_blit(opaque_drawn: bool, draw_native: impl FnOnce()) {
        if !opaque_drawn {
            draw_native();
        }
    }

    pub(super) unsafe fn keep_target_opaque(edit: HWND) -> bool {
        use windows_sys::Win32::UI::Shell::SetWindowSubclass;
        let installed = SetWindowSubclass(edit, Some(target_proc), TARGET_PAINT_SUBCLASS, 0) != 0;
        if installed {
            PROTECTED_TARGET.with(|v| v.set(edit));
        }
        installed
    }

    fn acceptable_target_print(pixels: &[u32], needs_ink: bool) -> bool {
        let bg = glass_windows::TEXT_WELL_RGB;
        let mut flat_bg = 0;
        let mut bright_ink = 0;
        for &pixel in pixels {
            let rgb = pixel & 0x00ff_ffff;
            flat_bg += usize::from(rgb == bg);
            bright_ink +=
                usize::from(rgb != bg && [0, 8, 16].into_iter().all(|s| ((rgb >> s) & 255) >= 156));
        }
        !pixels.is_empty()
            && flat_bg >= pixels.len() / 4
            && bright_ink < pixels.len() / 4
            && (!needs_ink || bright_ink > 0)
    }

    unsafe fn width_of(dc: HDC, slice: &[u16]) -> i32 {
        let mut s: windows_sys::Win32::Foundation::SIZE = zeroed();
        if !slice.is_empty() {
            GetTextExtentPoint32W(dc, slice.as_ptr(), slice.len() as i32, &mut s);
        }
        s.cx
    }

    // Deterministic paint fallback for only the single-line target language
    // edit. Read the native font, text, selection and horizontal viewport;
    // native EDIT still handles caret, key/IME, mouse and accessibility.
    unsafe fn target_fallback(
        edit: HWND,
        dc: HDC,
        w: i32,
        h: i32,
        value: &[u16],
        sel: (usize, usize),
    ) {
        use windows_sys::Win32::UI::Controls::{EM_GETRECT, EM_POSFROMCHAR};
        let mut format = RECT {
            left: 0,
            top: 0,
            right: w,
            bottom: h,
        };
        SendMessageW(edit, EM_GETRECT, 0, (&mut format as *mut RECT) as LPARAM);
        let left = format.left.clamp(0, w - 1);
        let right = format.right.clamp(left + 1, w);
        let at = SendMessageW(edit, EM_POSFROMCHAR, 0, 0);
        let first_left =
            if at == -1 || !((i16::MIN as i32)..=right).contains(&((at & 0xffff) as i16 as i32)) {
                left
            } else {
                (at & 0xffff) as i16 as i32
            };
        let native_font = SendMessageW(edit, WM_GETFONT, 0, 0) as HFONT;
        let old_font = set_face(dc, native_font);
        let mut tm: TEXTMETRICW = zeroed();
        GetTextMetricsW(dc, &mut tm);
        let y = (h - tm.tmHeight).max(0) / 2;
        let saved = SaveDC(dc);
        IntersectClipRect(dc, left, 0, right, h);
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, INK);
        if !value.is_empty() {
            TextOutW(dc, first_left, y, value.as_ptr(), value.len() as i32);
        }
        let (a, b) = sel;
        if a < b && b <= value.len() {
            let x1 = (first_left + width_of(dc, &value[..a])).clamp(left, right);
            let x2 = (first_left + width_of(dc, &value[..b])).clamp(left, right);
            if x2 > x1 {
                let selection = RECT {
                    left: x1,
                    top: y,
                    right: x2,
                    bottom: (y + tm.tmHeight).min(h),
                };
                let brush = CreateSolidBrush(colorref(SELECT_RGB));
                if !brush.is_null() {
                    FillRect(dc, &selection, brush);
                    DeleteObject(brush);
                    IntersectClipRect(
                        dc,
                        selection.left,
                        selection.top,
                        selection.right,
                        selection.bottom,
                    );
                    TextOutW(dc, first_left, y, value.as_ptr(), value.len() as i32);
                }
            }
        }
        if saved != 0 {
            RestoreDC(dc, saved);
        }
        SelectObject(dc, old_font);
    }

    unsafe fn target_raster(edit: HWND) -> Option<Dib> {
        use windows_sys::Win32::UI::{Controls::EM_GETSEL, Shell::DefSubclassProc};
        let mut rc: RECT = zeroed();
        if GetClientRect(edit, &mut rc) == 0 {
            return None;
        }
        let mut dib = Dib::allocate(rc.right - rc.left, rc.bottom - rc.top)?;
        let rgba = 0xff00_0000 | glass_windows::TEXT_WELL_RGB;
        dib.pixels().fill(rgba);
        let value: Vec<u16> = get_text(edit).encode_utf16().collect();
        let focus = FOCUSED_TARGET.with(Cell::get) == edit;
        let mut a = 0u32;
        let mut b = 0u32;
        if focus {
            SendMessageW(
                edit,
                EM_GETSEL,
                (&mut a as *mut u32) as WPARAM,
                (&mut b as *mut u32) as LPARAM,
            );
        }
        let sel = (a as usize, b as usize);
        if a == b {
            let previous = TARGET_PRINT_DIB_DC.with(|v| v.replace(dib.dc));
            DefSubclassProc(
                edit,
                WM_PRINTCLIENT,
                dib.dc as WPARAM,
                (PRF_CLIENT | PRF_ERASEBKGND) as LPARAM,
            );
            TARGET_PRINT_DIB_DC.with(|v| v.set(previous));
            GdiFlush();
        }
        let (w, h) = (dib.w as usize, dib.h as usize);
        if a != b
            || !acceptable_target_print(dib.pixels(), !value.is_empty())
            || !target_perimeter_is_well(dib.pixels(), w, h)
        {
            dib.pixels().fill(rgba);
            target_fallback(edit, dib.dc, dib.w, dib.h, &value, sel);
            GdiFlush();
        }
        for px in dib.pixels() {
            *px |= 0xff00_0000;
        }
        Some(dib)
    }

    unsafe fn blit_target(dst: HDC, src: &Dib) -> bool {
        !dst.is_null()
            && StretchDIBits(
                dst,
                0,
                0,
                src.w,
                src.h,
                0,
                0,
                src.w,
                src.h,
                src.bits.cast(),
                &bitmap_info(src.w, src.h),
                DIB_RGB_COLORS,
                SRCCOPY,
            ) > 0
    }

    unsafe extern "system" fn target_proc(
        edit: HWND,
        msg: u32,
        w: WPARAM,
        l: LPARAM,
        _: usize,
        _: usize,
    ) -> LRESULT {
        use windows_sys::Win32::UI::{
            Controls::EM_SETSEL,
            Shell::{DefSubclassProc, RemoveWindowSubclass},
        };
        let owner = GetParent(edit);
        if native_to_owned_target_dib(msg, w as HDC) {
            return DefSubclassProc(edit, msg, w, l);
        }
        if physical_alpha_active(owner) {
            if msg == WM_ERASEBKGND {
                return 1;
            }
            if msg == WM_NCPAINT {
                return 0;
            }
        }
        let native = raw_target_message(msg, w);
        let was_live = native && physical_alpha_active(owner);
        if native && !before_native_owner(owner, false) {
            return 0;
        }
        let composing = COMPOSING_TARGET.with(|v| {
            let current = ime_target_after(v.get(), edit, msg);
            v.set(current);
            current == edit
        });
        match msg {
            WM_SETFOCUS => FOCUSED_TARGET.with(|v| v.set(edit)),
            WM_KILLFOCUS | WM_NCDESTROY => FOCUSED_TARGET.with(|v| {
                if v.get() == edit {
                    v.set(null_mut());
                }
            }),
            WM_PAINT if !composing => {
                // Prepare before consuming the update region. Native painting
                // remains available if allocating the backing raster fails.
                if let Some(pixels) = target_raster(edit) {
                    let mut ps: PAINTSTRUCT = zeroed();
                    let dc = BeginPaint(edit, &mut ps);
                    if !dc.is_null() {
                        // The rectangle has already been validated. On a failed
                        // GDI upload, let Edit paint this same DC once rather
                        // than scheduling a potentially endless new WM_PAINT.
                        let stamped = blit_target(dc, &pixels);

                        if stamped || before_native_owner(owner, true) {
                            finish_target_blit(stamped, || {
                                DefSubclassProc(
                                    edit,
                                    WM_PRINTCLIENT,
                                    dc as WPARAM,
                                    (PRF_CLIENT | PRF_ERASEBKGND) as LPARAM,
                                );
                            });
                        }
                    }
                    EndPaint(edit, &ps);
                    if !dc.is_null() {
                        return 0;
                    }
                }
            }
            // The fallback reads committed text only. During composition keep
            // native pre-edit drawing and IME candidate/caret behavior intact.
            WM_PRINTCLIENT | WM_PRINT
                if !composing && (msg == WM_PRINTCLIENT || l & PRF_CLIENT as LPARAM != 0) =>
            {
                if let Some(pixels) = target_raster(edit) {
                    if blit_target(w as HDC, &pixels) {
                        return 0;
                    }
                }
            }
            _ => {}
        }
        if msg == WM_NCDESTROY {
            RemoveWindowSubclass(edit, Some(target_proc), TARGET_PAINT_SUBCLASS);
            PROTECTED_TARGET.with(|v| {
                if v.get() == edit {
                    v.set(null_mut());
                }
            });
        }
        if matches!(
            msg,
            WM_PAINT | WM_PRINTCLIENT | WM_PRINT | WM_ERASEBKGND | WM_NCPAINT
        ) && !before_native_owner(owner, true)
        {
            return 0;
        }
        let result = DefSubclassProc(edit, msg, w, l);
        if !owner.is_null() && matches!(msg, WM_SETFOCUS | WM_KILLFOCUS) {
            InvalidateRect(owner, null(), 0);
        }
        if native && native_blur_restore_message(msg, was_live) {
            request_physical_restore(owner);
        }
        // Record no keyboard/IME state here: the underlying Edit still
        // processes each input message and owns the selection/caret.
        if matches!(
            msg,
            WM_SETFOCUS
                | WM_KILLFOCUS
                | WM_SETTEXT
                | EM_SETSEL
                | WM_CHAR
                | WM_KEYUP
                | WM_CUT
                | WM_PASTE
                | WM_CLEAR
                | WM_UNDO
                | WM_LBUTTONDOWN
                | WM_LBUTTONUP
                | WM_IME_COMPOSITION
                | WM_IME_ENDCOMPOSITION
        ) {
            InvalidateRect(edit, null(), 0);
        }
        result
    }

    /// Reconstruct premultiplied glyphs from black and white GDI mattes. This
    /// keeps actual desktop backdrop visible instead of painting a solid card.
    unsafe fn compose(
        dc: HDC,
        output: RECT,
        shell: Shell,
        origin: POINT,
        cache: bool,
        content: impl Fn(HDC),
    ) -> bool {
        let w = output.right - output.left;
        let h = output.bottom - output.top;
        let remembered = if cache {
            MAIN_MATTES.with(RefCell::take)
        } else {
            None
        };
        let (mut black, mut white) = match remembered {
            Some((a, b)) if a.w == w && a.h == h => (a, b),
            _ => match (Dib::allocate(w, h), Dib::allocate(w, h)) {
                (Some(a), Some(b)) => (a, b),
                _ => return false,
            },
        };
        black.pixels().fill(0);
        white.pixels().fill(0x00ff_ffff);
        for dc in [black.dc, white.dc] {
            SetViewportOrgEx(dc, -output.left, -output.top, null_mut());
            content(dc);
        }
        GdiFlush();
        for (i, (dark, &light)) in black
            .pixels()
            .iter_mut()
            .zip(white.pixels().iter())
            .enumerate()
        {
            let x = origin.x + (i as i32 % w);
            let y = origin.y + (i as i32 / w);
            *dark = matte(*dark, light, shell.pixel(x, y));
        }
        let painted = StretchDIBits(
            dc,
            output.left,
            output.top,
            w,
            h,
            0,
            0,
            w,
            h,
            black.bits.cast(),
            &bitmap_info(w, h),
            DIB_RGB_COLORS,
            SRCCOPY,
        ) > 0;
        if cache {
            MAIN_MATTES.with(|v| {
                v.replace(Some((black, white)));
            });
        }
        painted
    }

    fn shell_of(hwnd: HWND, k: f32) -> Option<Shell> {
        let mut rc: RECT = unsafe { zeroed() };
        if unsafe { GetClientRect(hwnd, &mut rc) } == 0 {
            return None;
        }
        let (w, h) = (rc.right - rc.left, rc.bottom - rc.top);
        (w > 0 && h > 0).then(|| Shell::new(w, h, k, has_backdrop()))
    }

    #[cfg(test)]
    thread_local! { static OLD_SAVE_FONT: Cell<bool> = const { Cell::new(false) }; }

    pub(super) unsafe fn save_caption_face(k: f32) -> HFONT {
        #[cfg(test)]
        if OLD_SAVE_FONT.with(Cell::get) {
            return null_mut();
        }
        // One grayscale face in compositor and direct opaque fallback.
        chrome_face(k, 15, 600)
    }

    unsafe fn chrome_face(k: f32, dip: i32, weight: i32) -> HFONT {
        let face = wide(glass_windows::ui_face());
        CreateFontW(
            -(dip as f32 * k).round().max(1.) as i32,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            u32::from(DEFAULT_CHARSET),
            0,
            0,
            u32::from(ANTIALIASED_QUALITY),
            0,
            face.as_ptr(),
        )
    }

    unsafe fn set_face(dc: HDC, f: HFONT) -> HGDIOBJ {
        SelectObject(
            dc,
            if f.is_null() {
                GetStockObject(DEFAULT_GUI_FONT)
            } else {
                f
            },
        )
    }

    unsafe fn paint_header(dc: HDC, k: f32, bold: HFONT, body: HFONT) {
        let box_at = |x, y, w, h| BoxAt(x, y, w, h).scale(k);
        let old = set_face(dc, bold);
        text(dc, box_at(24, 23, 390, 34), "Cài đặt", INK, DT_LEFT);
        set_face(dc, body);
        text(
            dc,
            box_at(24, 59, 310, 25),
            "Phím tắt, ngôn ngữ dịch và OCR.",
            MUTED,
            DT_LEFT,
        );
        text(dc, box_at(334, 59, 168, 25), CLOSE_HINT, MUTED, DT_RIGHT);
        SelectObject(dc, old);
    }

    pub(super) unsafe fn paint_main(hwnd: HWND) {
        let mut ps: PAINTSTRUCT = zeroed();
        let dc = BeginPaint(hwnd, &mut ps);
        if dc.is_null() {
            return;
        }
        let k = scale(hwnd);
        if let Some(mut shell) = shell_of(hwnd, k) {
            shell.target = TargetWell::at(k, GetFocus() == GetDlgItem(hwnd, ID_TARGET));
            let bounds = RECT {
                left: 0,
                top: 0,
                right: shell.w,
                bottom: shell.h,
            };
            let a = chrome_face(k, 22, 650);
            let b = chrome_face(k, 14, 400);
            let art = |temp| paint_header(temp, k, a, b);
            if !compose(dc, bounds, shell, POINT { x: 0, y: 0 }, true, art)
                && before_native_owner(hwnd, true)
            {
                // Only opaque fallback passes unqualified GDI to the screen.
                if !glass_windows::settings_physical_alpha_requested() {
                    let _ = glass_windows::apply(hwnd, [0; 4]);
                }
                BACKDROP.with(|v| v.set(false));
                FillRect(dc, &ps.rcPaint, control_brush(false));
                if let Some(well) = shell.target {
                    well.classic(dc);
                }
                art(dc);
            }
            for f in [a, b] {
                if !f.is_null() {
                    DeleteObject(f);
                }
            }
        }
        EndPaint(hwnd, &ps);
    }

    fn child_origin(parent: HWND, child: HWND, local: RECT) -> Option<POINT> {
        let mut p = POINT {
            x: local.left,
            y: local.top,
        };
        if unsafe { ClientToScreen(child, &mut p) } == 0
            || unsafe { ScreenToClient(parent, &mut p) } == 0
        {
            None
        } else {
            Some(p)
        }
    }

    pub(super) unsafe fn draw_item(hwnd: HWND, item: &DRAWITEMSTRUCT) {
        let r = item.rcItem;
        let k = scale(hwnd);
        let Some((shell, origin)) = shell_of(hwnd, k).zip(child_origin(hwnd, item.hwndItem, r))
        else {
            if item.CtlType != ODT_STATIC_ID && before_native_owner(hwnd, true) {
                draw_button(hwnd, item, item.hDC, true);
            }
            return;
        };
        if item.CtlType == ODT_STATIC_ID {
            let title = get_text(item.hwndItem);
            let f = chrome_face(k, 14, 400);
            let art = |dc| {
                let previous = set_face(dc, f);
                text(dc, r, &title, MUTED, DT_LEFT);
                SelectObject(dc, previous);
            };
            if !compose(item.hDC, r, shell, origin, false, art) && before_native_owner(hwnd, true) {
                FillRect(item.hDC, &r, control_brush(false));
                art(item.hDC);
            }
            if !f.is_null() {
                DeleteObject(f);
            }
        } else {
            let f = chrome_face(k, 14, 500);
            let art = |dc| draw_button_with_font(hwnd, item, dc, false, f);
            if !compose(item.hDC, r, shell, origin, false, art) && before_native_owner(hwnd, true) {
                draw_button(hwnd, item, item.hDC, true);
            }
            if !f.is_null() {
                DeleteObject(f);
            }
        }
    }

    pub(super) fn after_save(hwnd: HWND, explicit: bool, successful: bool) {
        if explicit && successful && !hwnd.is_null() {
            unsafe {
                DestroyWindow(hwnd);
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn target_blt_failure_uses_exactly_one_native_fallback() {
            let fallback_count = Cell::new(0);
            finish_target_blit(true, || fallback_count.set(fallback_count.get() + 1));
            assert_eq!(fallback_count.get(), 0);
            let lost_dc = unsafe { Dib::allocate(4, 4).unwrap() };
            let uploaded = unsafe { blit_target(null_mut(), &lost_dc) };
            assert!(!uploaded);
            finish_target_blit(uploaded, || fallback_count.set(fallback_count.get() + 1));
            assert_eq!(fallback_count.get(), 1);
        }

        #[test]
        fn target_native_ime_owns_preedit_until_only_that_editor_ends() {
            let own = 1usize as HWND;
            let other = 2usize as HWND;
            assert_eq!(
                ime_target_after(null_mut(), own, WM_IME_STARTCOMPOSITION),
                own
            );
            assert_eq!(ime_target_after(own, own, WM_IME_COMPOSITION), own);
            assert_eq!(ime_target_after(own, other, WM_KILLFOCUS), own);
            assert!(ime_target_after(own, own, WM_IME_ENDCOMPOSITION).is_null());
            assert!(ime_target_after(own, own, WM_KILLFOCUS).is_null());
            assert!(ime_target_after(own, own, WM_NCDESTROY).is_null());
        }

        #[test]
        fn target_native_raster_rejects_white_plate_even_with_a_dark_margin() {
            let bg = glass_windows::TEXT_WELL_RGB;
            assert!(!acceptable_target_print(&[bg; 16], true));
            assert!(!acceptable_target_print(&[0xffff_ffff; 16], true));
            let mut with_white_strip = [bg; 100];
            with_white_strip[20..80].fill(0xffff_ffff);
            assert!(!acceptable_target_print(&with_white_strip, true));
            let mut ink = [bg; 100];
            ink[18] = glass_windows::TEXT_RGB;
            assert!(acceptable_target_print(&ink, true));
        }

        #[test]
        fn target_edit_print_stays_opaque_legible_with_real_hidden_focus_blur_and_editing() {
            use windows_sys::Win32::UI::Controls::{EM_GETSEL, EM_REPLACESEL, EM_SETSEL};
            unsafe {
                // A hidden real stock Win32 EDIT under a stock parent deliberately
                // offers no custom dark WM_CTLCOLOREDIT for the first print.
                let root = CreateWindowExW(
                    0,
                    wide("STATIC").as_ptr(),
                    wide("Hidden settings paint fixture").as_ptr(),
                    WS_POPUP,
                    0,
                    0,
                    270,
                    60,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    null(),
                );
                assert!(!root.is_null());
                let edit = CreateWindowExW(
                    0,
                    wide("EDIT").as_ptr(),
                    wide("vi-VN").as_ptr(),
                    WS_CHILD | WS_VISIBLE | WS_TABSTOP | ES_AUTOHSCROLL as u32,
                    10,
                    10,
                    210,
                    22,
                    root,
                    ID_TARGET as isize as HMENU,
                    null_mut(),
                    null(),
                );
                assert!(!edit.is_null());
                assert_eq!(IsWindowVisible(root), 0);
                let mut class = [0u16; 16];
                let count = GetClassNameW(edit, class.as_mut_ptr(), class.len() as i32);
                assert_eq!(
                    String::from_utf16_lossy(&class[..count as usize]).to_ascii_lowercase(),
                    "edit"
                );
                let font = chrome_face(1., 14, 400);
                assert!(!font.is_null());
                SendMessageW(edit, WM_SETFONT, font as WPARAM, 0);
                assert!(keep_target_opaque(edit));
                let check = |selected: bool| {
                    let mut destination = Dib::allocate(210, 22).unwrap();
                    destination.pixels().fill(0xffff_ffff);
                    SendMessageW(
                        edit,
                        WM_PRINTCLIENT,
                        destination.dc as WPARAM,
                        (PRF_CLIENT | PRF_ERASEBKGND) as LPARAM,
                    );
                    GdiFlush();
                    let p = destination.pixels();
                    assert!(p.iter().all(|p| p >> 24 == 255));
                    assert!(acceptable_target_print(p, true));
                    assert_eq!(p.iter().any(|v| *v & 0x00ff_ffff == SELECT_RGB), selected);
                };
                check(false);
                SendMessageW(edit, WM_SETFOCUS, 0, 0);
                assert_eq!(FOCUSED_TARGET.with(Cell::get), edit);
                SendMessageW(edit, EM_SETSEL, 0, 2);
                check(true);
                assert_eq!(SendMessageW(edit, EM_GETSEL, 0, 0) as u32, 2 << 16);
                let replacement = wide("en");
                SendMessageW(edit, EM_REPLACESEL, 1, replacement.as_ptr() as LPARAM);
                assert_eq!(get_text(edit), "en-VN");
                SendMessageW(edit, EM_SETSEL, 0, 2);
                SendMessageW(edit, WM_KILLFOCUS, 0, 0);
                assert!(FOCUSED_TARGET.with(Cell::get).is_null());
                check(false);
                assert_eq!(get_text(edit), "en-VN");
                assert_eq!(IsWindowVisible(root), 0);
                DestroyWindow(root);
                DeleteObject(font);
            }
        }

        #[test]
        fn target_has_one_silver_contour_and_no_seam_under_the_native_edit() {
            use crate::glass_windows::{PANEL_MUTED_RGB, TEXT_WELL_RGB};
            let dark = pbgra(0x151C27, 1.);
            let light = pbgra(0xEDF3FA, 1.);
            for k in [1., 1.25, 1.5, 2.] {
                let plain = TargetWell::at(k, false).unwrap();
                let active = TargetWell::at(k, true).unwrap();
                let r = plain.rect;
                let y = (r.top + r.bottom) / 2;
                let x = (r.left + r.right) / 2;
                let watch = [
                    r.left - 1,
                    r.left,
                    r.left + 1,
                    r.left + 2,
                    r.left + 3,
                    r.left + 4,
                    r.left + 5,
                ];
                let line: Vec<_> = watch.into_iter().map(|q| active.onto(q, y, dark)).collect();
                assert_eq!(line[0], dark);
                assert_eq!(line[1], 0xff00_0000 | TARGET_FOCUSED_RIM_RGB);
                let fg = 0xff00_0000 | TEXT_WELL_RGB;
                let first_face = line.iter().position(|&c| c == fg).unwrap();
                assert!(first_face > 1 && first_face <= 5);
                assert!(
                    line[first_face..].iter().all(|&c| c == fg),
                    "second contour or native seam"
                );
                assert_eq!(plain.onto(r.left, y, dark), 0xff00_0000 | TARGET_RIM_RGB);
                assert_eq!(
                    plain.onto(r.right - 1, y, dark),
                    0xff00_0000 | TARGET_RIM_RGB
                );
                assert_eq!(plain.onto(x, y, dark), fg);
                assert_eq!(plain.onto(x, y, light), fg);
                assert_eq!(active.onto(x, y, light), fg);
                assert_eq!(plain.onto(r.left, r.top, dark), dark);
                assert!(contrast(PANEL_MUTED_RGB, TEXT_WELL_RGB) > 9.);
                assert!(contrast(TARGET_RIM_RGB, TEXT_WELL_RGB) > 3.5);
                assert!(contrast(TARGET_FOCUSED_RIM_RGB, TEXT_WELL_RGB) > 8.);
            }
        }

        fn contrast(a: u32, b: u32) -> f64 {
            fn linear(p: u32) -> f64 {
                let c = p as f64 / 255.;
                if c <= 0.04045 {
                    c / 12.92
                } else {
                    ((c + 0.055) / 1.055).powf(2.4)
                }
            }
            let y = |p: u32| {
                0.2126 * linear((p >> 16) & 255)
                    + 0.7152 * linear((p >> 8) & 255)
                    + 0.0722 * linear(p & 255)
            };
            let (x, y) = (y(a), y(b));
            (x.max(y) + 0.05) / (x.min(y) + 0.05)
        }

        #[test]
        fn target_perimeter_rejects_native_second_outline() {
            let face = glass_windows::TEXT_WELL_RGB;
            let mut sample = [0xff00_0000 | face; 20 * 8];
            sample[45] = 0xff00_0000 | glass_windows::TEXT_RGB;
            assert!(target_perimeter_is_well(&sample, 20, 8));
            assert!(acceptable_target_print(&sample, true));
            sample[20] = 0xff70_8dab;
            assert!(acceptable_target_print(&sample, true));
            assert!(!target_perimeter_is_well(&sample, 20, 8));
            assert!(!target_perimeter_is_well(&sample, 19, 8));
        }

        #[test]
        fn calibrated_backings_change_only_the_glass_not_the_target_inner_face() {
            let shape = TargetWell::at(1., false).unwrap();
            let r = shape.rect;
            let display = |k: u32, x: i32, y: i32| {
                let mut shell = Shell::new(526, 505, 1., true);
                shell.target = Some(shape);
                over(shell.pixel(x, y), pbgra(k, 1.)) & 0xff_ffff
            };
            for (x, y) in [(260, 100), (276, 220), (400, 337)] {
                let a = display(0x151C27, x, y);
                let b = display(0xEDF3FA, x, y);
                assert_ne!(a, b);
                eprintln!("SHELL ({x},{y}) DARK #{a:06X} LIGHT #{b:06X}");
            }
            let (x, y) = (r.left + 180, (r.top + r.bottom) / 2);
            let a = display(0x151C27, x, y);
            let b = display(0xEDF3FA, x, y);
            assert_eq!(a, glass_windows::TEXT_WELL_RGB);
            assert_eq!(a, b);
            eprintln!("EMPTY TARGET ({x},{y}) DARK #{a:06X} LIGHT #{b:06X}");
        }

        #[test]
        fn physical_alpha_stays_solid_for_focused_edit_or_ime_and_rejects_unprotected_target() {
            let owner = 1usize as HWND;
            let p = PhysicalPaint::new(owner);
            assert!(p.may_restore(owner, true, false, false));
            assert!(!p.may_restore(owner, true, true, false));
            assert!(!p.may_restore(owner, true, false, true));
            assert!(!p.may_restore(owner, false, false, false));
            assert!(!p.may_restore(2usize as HWND, true, false, false));
            for phase in [
                PhysicalPhase::Live,
                PhysicalPhase::Enabling,
                PhysicalPhase::Resetting,
                PhysicalPhase::Latched,
                PhysicalPhase::Closing,
            ] {
                assert!(!PhysicalPaint { phase, ..p }.may_restore(owner, true, false, false));
            }
        }

        #[test]
        fn physical_restore_only_follows_blur_ime_end_or_suspending_live_stock_draw() {
            assert!(native_blur_restore_message(WM_KILLFOCUS, false));
            assert!(native_blur_restore_message(WM_IME_ENDCOMPOSITION, false));
            assert!(native_blur_restore_message(WM_SETTEXT, true));
            assert!(!native_blur_restore_message(WM_SETFOCUS, false));
            assert!(!native_blur_restore_message(WM_CHAR, false));
            assert!(!native_blur_restore_message(WM_KEYUP, false));
        }

        #[test]
        fn physical_raw_native_routes_are_bracketed_but_certified_dib_is_not() {
            use windows_sys::Win32::UI::Controls::EM_REPLACESEL;
            for msg in [
                WM_SETFOCUS,
                WM_KILLFOCUS,
                WM_KEYDOWN,
                WM_PASTE,
                WM_IME_STARTCOMPOSITION,
                WM_IME_ENDCOMPOSITION,
                EM_REPLACESEL,
                WM_CONTEXTMENU,
            ] {
                assert!(raw_target_message(msg, 0));
            }
            assert!(raw_target_message(WM_MOUSEMOVE, 1));
            assert!(!raw_target_message(WM_MOUSEMOVE, 0));
            assert!(!raw_target_message(WM_PAINT, 0));
            assert!(!raw_target_message(WM_PRINTCLIENT, 0));
            let dc = 7usize as HDC;
            TARGET_PRINT_DIB_DC.with(|v| v.set(dc));
            assert!(native_to_owned_target_dib(WM_ERASEBKGND, dc));
            assert!(native_to_owned_target_dib(WM_PRINTCLIENT, dc));
            assert!(!native_to_owned_target_dib(WM_PAINT, dc));
            assert!(!native_to_owned_target_dib(WM_PRINTCLIENT, 8usize as HDC));
            TARGET_PRINT_DIB_DC.with(|v| v.set(null_mut()));
        }

        fn save_proof_write(
            path: &std::path::Path,
            name: &str,
            w: i32,
            h: i32,
            p: &[u32],
            back: u32,
        ) {
            let stride = ((w * 3 + 3) & !3) as usize;
            let size = (stride * h as usize) as u32;
            let mut bmp = Vec::<u8>::with_capacity(size as usize + 54);
            bmp.extend_from_slice(b"BM");
            bmp.extend((54 + size).to_le_bytes());
            bmp.extend(0u32.to_le_bytes());
            bmp.extend(54u32.to_le_bytes());
            bmp.extend(40u32.to_le_bytes());
            bmp.extend(w.to_le_bytes());
            bmp.extend(h.to_le_bytes());
            bmp.extend(1u16.to_le_bytes());
            bmp.extend(24u16.to_le_bytes());
            bmp.extend(0u32.to_le_bytes());
            bmp.extend(size.to_le_bytes());
            bmp.extend(3780u32.to_le_bytes());
            bmp.extend(3780u32.to_le_bytes());
            bmp.extend(0u32.to_le_bytes());
            bmp.extend(0u32.to_le_bytes());
            for y in (0..h as usize).rev() {
                let at = bmp.len();
                for pixel in &p[y * w as usize..(y + 1) * w as usize] {
                    let out = over(*pixel, back);
                    bmp.extend([out as u8, (out >> 8) as u8, (out >> 16) as u8]);
                }
                bmp.resize(at + stride, 0);
            }
            std::fs::write(path.join(format!("{name}.bmp")), bmp).unwrap();
        }

        #[test]
        fn save_caption_adds_dark_core_without_changing_one_nonink_pixel() {
            for c in ['\u{01b0}', '\u{00e0}', '\u{0111}', '\u{1eb7}'] {
                assert!("Lưu cài đặt".contains(c));
            }
            let root = std::env::var_os("NIO_SAVE_GLYPH_PROOF").map(std::path::PathBuf::from);
            unsafe {
                let parent = CreateWindowExW(
                    0,
                    wide("STATIC").as_ptr(),
                    wide("Hidden glyph proof").as_ptr(),
                    WS_POPUP,
                    0,
                    0,
                    250,
                    120,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    null(),
                );
                assert!(!parent.is_null());
                let child = CreateWindowExW(
                    0,
                    wide("BUTTON").as_ptr(),
                    wide("Lưu cài đặt").as_ptr(),
                    WS_CHILD | WS_VISIBLE | BS_OWNERDRAW as u32,
                    0,
                    0,
                    136,
                    42,
                    parent,
                    ID_SAVE as isize as HMENU,
                    null_mut(),
                    null(),
                );
                assert!(!child.is_null());
                for dpi in [96, 120, 144, 192] {
                    let k = dpi as f32 / 96.;
                    LIVE.with(|v| {
                        *v.borrow_mut() = Some(Ui {
                            hwnd: parent,
                            children: Vec::new(),
                            scale: k,
                            font: null_mut(),
                        })
                    });
                    let bounds = BoxAt(0, 0, 136, 42).scale(k);
                    let label_clip = BoxAt(14, 7, 108, 28).scale(k);
                    let oldmatte = chrome_face(k, 14, 500);
                    // The ordinary stock fallback retrieves the child's own font,
                    // not the old 500-weight owner-draw override.
                    let face = wide(glass_windows::ui_face());
                    let oldfallback = CreateFontW(
                        -(14. * k).round() as i32,
                        0,
                        0,
                        0,
                        400,
                        0,
                        0,
                        0,
                        u32::from(DEFAULT_CHARSET),
                        0,
                        0,
                        u32::from(CLEARTYPE_QUALITY),
                        0,
                        face.as_ptr(),
                    );
                    assert!(!oldmatte.is_null() && !oldfallback.is_null());
                    SendMessageW(child, WM_SETFONT, oldfallback as WPARAM, 0);
                    let origin = BoxAt(366, footer_y(547), 0, 0).scale(k);
                    let paint = |old: bool, path: u8, state: u32| {
                        OLD_SAVE_FONT.with(|v| v.set(old));
                        let mut surface = Dib::allocate(bounds.right, bounds.bottom).unwrap();
                        let meta = DRAWITEMSTRUCT {
                            CtlID: ID_SAVE as u32,
                            CtlType: 4,
                            hwndItem: child,
                            itemState: state,
                            rcItem: bounds,
                            hDC: surface.dc,
                            ..zeroed()
                        };
                        if path < 2 {
                            let shell = Shell::new(
                                (WIDTH as f32 * k).round() as i32,
                                (HEIGHT as f32 * k).round() as i32,
                                k,
                                path == 0,
                            );
                            assert!(compose(
                                surface.dc,
                                bounds,
                                shell,
                                POINT {
                                    x: origin.left,
                                    y: origin.top
                                },
                                false,
                                |dc| draw_button_with_font(parent, &meta, dc, false, oldmatte)
                            ));
                        } else {
                            draw_button(parent, &meta, surface.dc, true);
                        }
                        GdiFlush();
                        surface.pixels().to_vec()
                    };
                    for state in [0u32, ODS_FOCUS, ODS_SELECTED] {
                        for p in [0u8, 1, 2] {
                            let (old, new) = (paint(true, p, state), paint(false, p, state));
                            let mut morph = 0usize;
                            let (mut old_core, mut new_core) = (0usize, 0usize);
                            let (mut ax, mut ay, mut zx, mut zy) = (i32::MAX, i32::MAX, 0, 0);
                            let core = |raw: u32| {
                                ((raw >> 16) & 255) < 70
                                    && ((raw >> 8) & 255) < 90
                                    && (raw & 255) < 110
                            };
                            for (i, (&a, &b)) in old.iter().zip(&new).enumerate() {
                                let x = (i % bounds.right as usize) as i32;
                                let y = (i / bounds.right as usize) as i32;
                                if a != b {
                                    assert!(
                                        x >= label_clip.left
                                            && x < label_clip.right
                                            && y >= label_clip.top
                                            && y < label_clip.bottom,
                                        "off-label pixel changed at {dpi} path {p} x{x} y{y}"
                                    );
                                    if p < 2 {
                                        assert_eq!(
                                            (a >> 24, b >> 24),
                                            (255, 255),
                                            "opaque glyph area"
                                        );
                                    }
                                    morph += 1;
                                    ax = ax.min(x);
                                    ay = ay.min(y);
                                    zx = zx.max(x);
                                    zy = zy.max(y);
                                }
                                if x >= label_clip.left
                                    && x < label_clip.right
                                    && y >= label_clip.top
                                    && y < label_clip.bottom
                                {
                                    old_core += usize::from(core(a));
                                    new_core += usize::from(core(b));
                                }
                            }
                            assert!(morph>20&&new_core>old_core, "dpi {dpi}, path {p}, state {state}, new/old dark {new_core}/{old_core}");
                            eprintln!("SAVE dpi={dpi} path={p} state={state} ink_delta={morph} core={old_core}->{new_core} diff_box={ax},{ay},{zx},{zy}");
                            if state == 0 {
                                if let Some(path) = root.as_deref() {
                                    let label = ["glass", "solid", "native-fallback"][p as usize];
                                    for (name, bg) in [
                                        ("dark", pbgra(0x121823, 1.)),
                                        ("light", pbgra(0x96AFCE, 1.)),
                                    ] {
                                        save_proof_write(
                                            path,
                                            &format!("save-{dpi}-{label}-{name}-old"),
                                            bounds.right,
                                            bounds.bottom,
                                            &old,
                                            bg,
                                        );
                                        save_proof_write(
                                            path,
                                            &format!("save-{dpi}-{label}-{name}-new"),
                                            bounds.right,
                                            bounds.bottom,
                                            &new,
                                            bg,
                                        );
                                    }
                                    for (tag, data) in [("old", &old), ("new", &new)] {
                                        let pixels: Vec<u8> = data
                                            .iter()
                                            .flat_map(|pixel| pixel.to_le_bytes())
                                            .collect();
                                        std::fs::write(
                                            path.join(format!("save-{dpi}-{label}-{tag}.bgra")),
                                            pixels,
                                        )
                                        .unwrap();
                                    }
                                }
                            }
                        }
                    }
                    SendMessageW(child, WM_SETFONT, 0, 0);
                    DeleteObject(oldmatte);
                    DeleteObject(oldfallback);
                }
                OLD_SAVE_FONT.with(|v| v.set(false));
                LIVE.with(|v| v.borrow_mut().take());
                assert_eq!(IsWindowVisible(parent), 0);
                DestroyWindow(parent);
            }
        }

        #[test]
        fn physical_rim_region_matches_quantized_coverage_on_both_axes_and_all_corners() {
            unsafe {
                for k in [0.72_f32, 1., 1.25, 1.5, 1.75, 2.] {
                    let w = (WIDTH as f32 * k).round() as i32;
                    let h = (HEIGHT as f32 * k).round() as i32;
                    let shell = Shell::new(w, h, k, true);
                    let aa = physical_region(shell);
                    assert!(
                        !aa.is_null(),
                        "Win32 must accept the exact support at k={k}"
                    );
                    let radius = (48. * k).round() as i32;
                    let classic = CreateRoundRectRgn(0, 0, w + 1, h + 1, radius, radius);
                    assert!(!classic.is_null());
                    let clip = shell.radius.ceil() as i32 + 2;
                    let mut reclaimed = 0;
                    for y in (0..clip).chain(h - clip..h) {
                        for x in (0..clip).chain(w - clip..w) {
                            let intended = shell.pane_pixel(x, y) >> 24 != 0;
                            assert_eq!(PtInRegion(aa, x, y) != 0, intended, "k={k} at {x},{y}");
                            reclaimed += u32::from(intended && PtInRegion(classic, x, y) == 0);
                        }
                    }
                    for (x, y) in [(w / 2, 0), (w / 2, h - 1), (0, h / 2), (w - 1, h / 2)] {
                        assert_ne!(PtInRegion(aa, x, y), 0, "straight edge must not break");
                    }
                    for (x, y) in [(-1, h / 2), (w, h / 2), (w / 2, -1), (w / 2, h)] {
                        assert_eq!(PtInRegion(aa, x, y), 0, "do not extend HWND bounds");
                    }
                    if k == 1. {
                        assert!(reclaimed >= 100);
                        assert_ne!(PtInRegion(aa, 12, 3), 0);
                        assert_eq!(PtInRegion(classic, 12, 3), 0);
                    }
                    eprintln!("Settings geometry scale {k:.2}: new antialiased support recovers {reclaimed} covered corner pixels");
                    DeleteObject(classic);
                    DeleteObject(aa);
                }
            }
        }

        #[test]
        fn rim_material_is_darker_but_keeps_centre_transmission() {
            let mut shell = Shell::new(WIDTH, HEIGHT, 1., true);
            let backs = [0x121823, 0x96AFCE];
            let composite = |pixel, back| over(pixel, pbgra(back, 1.)) & 0x00ff_ffff;
            for y in [38, 54, 264, 400, 460] {
                let t = y as f32 / (HEIGHT - 1) as f32;
                let old = glass_windows::panel_body_at(t);
                let old = pbgra(old.rgb, old.alpha);
                let new = shell.pane_pixel(250, y);
                assert_eq!(new >> 24, old >> 24);
                for back in backs {
                    let x = composite(old, back);
                    let z = composite(new, back);
                    for shift in [0, 8, 16] {
                        assert!((z >> shift & 255) <= (x >> shift & 255));
                    }
                    assert_ne!(x, z);
                }
                assert_ne!(composite(new, backs[0]), composite(new, backs[1]));
                let rim = glass_windows::rail_rim_at(t);
                let old_edge = over(pbgra(rim.rgb, rim.alpha), old);
                let new_edge = shell.pane_pixel(0, y);
                assert!(new_edge >> 24 < old_edge >> 24);
            }
            shell.target = TargetWell::at(1., false);
            let r = shell.target.unwrap().rect;
            let solid = (r.left + 85, (r.top + r.bottom) / 2);
            assert_eq!(
                shell.pixel(solid.0, solid.1),
                0xff00_0000 | glass_windows::TEXT_WELL_RGB
            );
        }

        #[test]
        fn adaptive_layout_keeps_all_controls_inside_signed_work_areas() {
            for (dpi, width, height) in [
                (96, 1920, 1040),
                (120, 1280, 680),
                (144, 1280, 720),
                (168, 1024, 728),
                (192, 800, 600),
            ] {
                let work = RECT {
                    left: -width - 300,
                    top: -90,
                    right: -300,
                    bottom: height - 90,
                };
                let (k, w, h, x, y) = placement(dpi, work, Some((work.right - 4, work.bottom - 5)));
                let margin = (8. * (dpi as f32 / 96.)).round() as i32 * 2;
                assert!(x >= work.left && y >= work.top);
                assert!(x + w <= work.right && y + h <= work.bottom);
                assert!(w <= width - margin && h <= height - margin);
                assert!(k > 1. && k <= dpi as f32 / 96. || dpi == 96 && k == 1.);
                assert!(BoxAt(24, footer_y(595), 330, 20).scale(k).bottom < h);
            }
        }

        #[test]
        fn exact_renderer_corner_backing_proof_when_requested() {
            let Some(path) = std::env::var_os("NIO_SETTINGS_RIM_PROOF_DIR") else {
                return;
            };
            let path = std::path::Path::new(&path);
            assert!(path.is_dir());
            for dpi in [96, 120, 144, 192] {
                let k = dpi as f32 / 96.;
                let (w, h) = (
                    (WIDTH as f32 * k).round() as i32,
                    (HEIGHT as f32 * k).round() as i32,
                );
                let mut shell = Shell::new(w, h, k, true);
                shell.target = TargetWell::at(k, false);
                let pixels: Vec<u32> = (0..h)
                    .flat_map(|y| (0..w).map(move |x| shell.pixel(x, y)))
                    .collect();
                for (tag, rgb) in [("dark", 0x121823), ("light", 0x96AFCE)] {
                    save_proof_write(
                        path,
                        &format!("settings-rim-{dpi}-{tag}"),
                        w,
                        h,
                        &pixels,
                        rgb,
                    );
                }
            }
        }

        #[test]
        fn mask_leaves_glass_partially_translucent_and_text_opaque() {
            let shell = Shell::new(WIDTH, HEIGHT, 1., true);
            let base = shell.pixel(260, 280);
            assert!((1..255).contains(&(base >> 24)));
            assert_eq!(shell.pixel(0, 0), 0);
            assert_eq!(matte(0, 0x00ff_ffff, base), base);
            assert_eq!(matte(0x00ab_cdef, 0x00ab_cdef, base), 0xffab_cdef);
            assert_eq!(
                Shell::new(WIDTH, HEIGHT, 1., false).pixel(260, 280) >> 24,
                255
            );
        }
        #[test]
        fn public_settings_have_only_real_controls_and_keep_saved_legacy_fields() {
            assert_eq!(
                FIELDS.map(|(id, _)| id),
                [
                    ID_TARGET,
                    ID_EXPAND,
                    ID_TRANSLATE,
                    ID_OCR_HOTKEY
                ]
            );
            let mut visited = Vec::new();
            let settings = AppSettings {
                theme: "light".into(),
                locale: "en-US".into(),
                ..Default::default()
            };
            let next = apply_public_controls(settings.clone(), |id| {
                visited.push(id);
                (if id == ID_TARGET { "en" } else { OCR_ON_LABEL }).into()
            });
            assert_eq!(visited, [ID_TARGET]);
            assert_eq!((next.theme, next.locale), (settings.theme, settings.locale));
            assert_eq!(next.target_lang, "en");
            assert!(next.ocr_enabled);
            assert_eq!(next.hotkey_ocr, settings.hotkey_ocr);
            for dpi in [96, 120, 144, 192, 384] {
                let k = dpi as f32 / 96.;
                let (_, y) = field_origin(FIELDS.len() - 1);
                let last_control = BoxAt(24, y + 24, 230, 35).scale(k);
                let first_hint = BoxAt(24, footer_y(445), 478, 21).scale(k);
                let exit_hint = BoxAt(24, footer_y(595), 330, 20).scale(k);
                let outer = BoxAt(0, 0, WIDTH, HEIGHT).scale(k);
                assert!(last_control.bottom < first_hint.top && exit_hint.bottom < outer.bottom);
            }
            unsafe {
                let instance = GetModuleHandleW(null());
                let hwnd = CreateWindowExW(
                    0,
                    wide("STATIC").as_ptr(),
                    wide("").as_ptr(),
                    WS_POPUP,
                    0,
                    0,
                    WIDTH,
                    HEIGHT,
                    null_mut(),
                    null_mut(),
                    instance,
                    null(),
                );
                assert!(!hwnd.is_null());
                let mut ui = Ui {
                    hwnd,
                    children: Vec::new(),
                    scale: 1.,
                    font: null_mut(),
                };
                assert!(populate(&mut ui, instance));
                for id in [ID_THEME, ID_LOCALE, ID_URL, ID_MODEL, ID_KEY, ID_OCR_ENABLED] {
                    assert!(GetDlgItem(hwnd, id).is_null(), "unexpected child id {id}");
                }
                for id in FIELDS.map(|(id, _)| id).into_iter().chain([
                    ID_SAVE,
                    ID_CLOSE,
                    ID_EXIT,
                    ID_STARTUP_SWITCH,
                ]) {
                    assert!(!GetDlgItem(hwnd, id).is_null(), "missing child id {id}");
                }
                let combo = GetDlgItem(hwnd, ID_TARGET);
                assert_eq!((GetWindowLongPtrW(combo, GWL_STYLE) as u32) & 3, CBS_DROPDOWNLIST as u32);
                assert_eq!(selected_target(hwnd, "vi"), "vi");
                SendMessageW(combo, CB_SETCURSEL, 6, 0);
                assert_eq!(selected_target(hwnd, "vi"), "ko");
                SendMessageW(combo, CB_RESETCONTENT, 0, 0);
                assert!(init_target_combo(combo, "sr-Latn-RS"));
                assert_eq!(selected_target(hwnd, "sr-Latn-RS"), "sr-Latn-RS");
                let startup = GetDlgItem(hwnd, ID_STARTUP_SWITCH);
                assert_eq!(get_text(startup), "Khởi động cùng Windows: Tắt");
                startup_form::click(hwnd);
                assert_eq!(get_text(startup), "Khởi động cùng Windows: Bật");
                startup_form::click(hwnd);
                assert_eq!(get_text(startup), "Khởi động cùng Windows: Tắt");
                startup_form::forget(hwnd);
                assert_eq!(IsWindowVisible(hwnd), 0);
                DestroyWindow(hwnd);
            }
        }

        #[test]
        fn explicit_success_closes_only_its_hidden_settings_window() {
            unsafe {
                let make = || {
                    CreateWindowExW(
                        0,
                        wide("STATIC").as_ptr(),
                        wide("Synthetic").as_ptr(),
                        WS_POPUP,
                        0,
                        0,
                        24,
                        24,
                        null_mut(),
                        null_mut(),
                        GetModuleHandleW(null()),
                        null(),
                    )
                };
                let settings = make();
                let other = make();
                assert!(!settings.is_null() && !other.is_null());
                assert_eq!(IsWindowVisible(settings), 0);
                after_save(settings, false, true);
                assert_ne!(IsWindow(settings), 0);
                after_save(settings, true, false);
                assert_ne!(IsWindow(settings), 0);
                after_save(settings, true, true);
                assert_eq!(IsWindow(settings), 0);
                assert_ne!(IsWindow(other), 0);
                DestroyWindow(other);
            }
        }
    }
}

#[cfg(not(feature = "public-prototype"))]
unsafe fn paint(hwnd: HWND) {
    let mut ps: PAINTSTRUCT = zeroed();
    let dc = BeginPaint(hwnd, &mut ps);
    if dc.is_null() {
        return;
    }
    let k = scale(hwnd);
    let at = |v: i32| (v as f32 * k).round() as i32;
    let r = |x, y, w, h| BoxAt(x, y, w, h).scale(k);
    let b = CreateSolidBrush(BG);
    FillRect(dc, &ps.rcPaint, b);
    DeleteObject(b);
    rounded(dc, r(0, 0, WIDTH, HEIGHT), at(34), None, EDGE);
    line(dc, at(19), at(1), at(248), at(1), RIM, 1);
    line(dc, at(23), at(2), at(138), at(2), RIM_SOFT, 1);
    line(dc, at(2), at(23), at(2), at(57), RIM_SOFT, 1);
    line(dc, at(24), at(94), at(502), at(94), DIVIDER, 1);
    line(dc, at(24), at(535), at(502), at(535), DIVIDER, 1);
    let focus = GetFocus();
    for (i, (id, _)) in FIELDS.iter().enumerate() {
        if matches!(*id, ID_THEME | ID_OCR_ENABLED) {
            continue;
        }
        let (x, y) = field_origin(i);
        let edge = if focus == GetDlgItem(hwnd, *id) {
            ACCENT
        } else {
            EDGE
        };
        rounded(dc, r(x, y + 24, 230, 35), at(16), Some(WELL), edge);
    }
    let face = wide("Segoe UI");
    let bold = CreateFontW(
        -at(23).max(1),
        0,
        0,
        0,
        650,
        0,
        0,
        0,
        1,
        0,
        0,
        5,
        0,
        face.as_ptr(),
    );
    let body = CreateFontW(
        -at(14).max(1),
        0,
        0,
        0,
        400,
        0,
        0,
        0,
        1,
        0,
        0,
        5,
        0,
        face.as_ptr(),
    );
    let old = SelectObject(
        dc,
        if bold.is_null() {
            GetStockObject(DEFAULT_GUI_FONT)
        } else {
            bold
        },
    );
    text(dc, r(24, 23, 382, 34), "Cài đặt", INK, DT_LEFT);
    if !body.is_null() {
        SelectObject(dc, body);
    }
    text(
        dc,
        r(24, 59, 310, 25),
        if cfg!(feature = "public-prototype") {
            "Giao diện, phím tắt và ngôn ngữ dịch."
        } else {
            "Giao diện, phím tắt và dịch vụ dịch."
        },
        MUTED,
        DT_LEFT,
    );
    text(dc, r(334, 59, 168, 25), CLOSE_HINT, MUTED, DT_RIGHT);
    SelectObject(dc, old);
    if !bold.is_null() {
        DeleteObject(bold);
    }
    if !body.is_null() {
        DeleteObject(body);
    }
    EndPaint(hwnd, &ps);
}

unsafe fn draw_button(parent: HWND, d: &DRAWITEMSTRUCT, dc: HDC, background: bool) {
    draw_button_with_font(parent, d, dc, background, null_mut());
}
unsafe fn draw_button_with_font(
    parent: HWND,
    d: &DRAWITEMSTRUCT,
    dc: HDC,
    background: bool,
    override_font: HFONT,
) {
    let id = d.CtlID as i32;
    let k = scale(parent);
    let at = |v: i32| (v as f32 * k).round() as i32;
    let r = d.rcItem;
    if background {
        let b = CreateSolidBrush(BG);
        FillRect(dc, &r, b);
        DeleteObject(b);
    }
    let down = d.itemState & ODS_SELECTED != 0;
    let focused = d.itemState & ODS_FOCUS != 0;
    let fill = if id == ID_SAVE {
        if down {
            rgb(0x87, 0xbe, 0xe7)
        } else {
            ACCENT
        }
    } else if down {
        rgb(0x29, 0x3e, 0x54)
    } else {
        WELL
    };
    rounded(
        dc,
        r,
        at(16),
        Some(fill),
        if focused {
            ACCENT
        } else if id == ID_EXIT {
            EXIT_EDGE
        } else {
            EDGE
        },
    );
    let font = if override_font.is_null() {
        SendMessageW(d.hwndItem, WM_GETFONT, 0, 0) as HFONT
    } else {
        override_font
    };
    #[cfg(feature = "public-prototype")]
    let save_face = if id == ID_SAVE {
        public_skin::save_caption_face(k)
    } else {
        null_mut()
    };
    #[cfg(feature = "public-prototype")]
    let font = if save_face.is_null() { font } else { save_face };
    let old = SelectObject(
        dc,
        if font.is_null() {
            GetStockObject(DEFAULT_GUI_FONT)
        } else {
            font
        },
    );
    let (cx, cy) = ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
    let sw = at(1).max(1);
    match id {
        ID_CLOSE => {
            let q = at(4).max(2);
            line(dc, cx - q, cy - q, cx + q + 1, cy + q + 1, INK, sw);
            line(dc, cx + q, cy - q, cx - q - 1, cy + q + 1, INK, sw);
        }
        #[cfg(feature = "public-prototype")]
        ID_EXPAND | ID_TRANSLATE | ID_OCR_HOTKEY => {
            let caption = get_text(d.hwndItem);
            let current = caption
                .split_once(": ")
                .map(|(_, value)| value)
                .unwrap_or(&caption);
            text(
                dc,
                RECT {
                    left: r.left + at(10),
                    top: r.top,
                    right: r.right - at(22),
                    bottom: r.bottom,
                },
                current,
                INK,
                DT_LEFT | DT_END_ELLIPSIS,
            );
            let (x, y) = (r.right - at(15), cy);
            line(dc, x - at(3), y + at(3), x + at(3), y - at(3), MUTED, sw);
            line(dc, x + at(3), y - at(3), x - at(1), y - at(3), MUTED, sw);
            line(dc, x + at(3), y - at(3), x + at(3), y + at(1), MUTED, sw);
        }
        #[cfg(not(feature = "public-prototype"))]
        ID_THEME => {
            let x = r.right - at(21);
            line(dc, x - at(3), cy - at(3), x + at(3), cy - at(3), MUTED, sw);
            line(dc, x - at(3), cy + at(3), x + at(3), cy + at(3), MUTED, sw);
            text(
                dc,
                RECT {
                    left: r.left + at(10),
                    right: r.right - at(36),
                    ..r
                },
                &get_text(d.hwndItem),
                INK,
                DT_LEFT,
            );
        }
        ID_OCR_ENABLED | ID_STARTUP_SWITCH => {
            let enabled = get_text(d.hwndItem) == OCR_ON_LABEL;
            let default = (enabled, if enabled { "Bật" } else { "Tắt" }, true);
            #[cfg(feature = "public-prototype")]
            let (enabled, badge, active) = if id == ID_STARTUP_SWITCH {
                startup_form::state(parent)
            } else {
                default
            };
            #[cfg(not(feature = "public-prototype"))]
            let (enabled, badge, active) = default;
            if !active {
                text(
                    dc,
                    RECT {
                        left: r.left + at(10),
                        ..r
                    },
                    badge,
                    MUTED,
                    DT_LEFT,
                );
                SelectObject(dc, old);
                return;
            }
            let track = RECT {
                left: r.right - at(48),
                top: cy - at(8),
                right: r.right - at(12),
                bottom: cy + at(8),
            };
            rounded(
                dc,
                track,
                at(16),
                Some(if enabled { rgb(0x3a, 0x64, 0x8c) } else { WELL }),
                if enabled { ACCENT } else { EDGE },
            );
            let knob_x = if enabled {
                track.right - at(16)
            } else {
                track.left + at(4)
            };
            rounded(
                dc,
                RECT {
                    left: knob_x,
                    top: cy - at(5),
                    right: knob_x + at(11),
                    bottom: cy + at(6),
                },
                at(11),
                Some(if enabled { ACCENT } else { MUTED }),
                if enabled { ACCENT } else { MUTED },
            );
            text(
                dc,
                RECT {
                    left: r.left + at(10),
                    right: track.left - at(4),
                    ..r
                },
                badge,
                INK,
                DT_LEFT,
            );
        }
        ID_EXIT => {
            // Door frame opens to the right; the arrow visibly passes beyond it.
            let l = r.left + at(15);
            let a = cy - at(9);
            let z = cy + at(9);
            let e = l + at(11);
            let tip = l + at(24);
            let weight = at(2).max(1);
            line(dc, l, a, e, a, EXIT_ICON, weight);
            line(dc, l, a, l, z, EXIT_ICON, weight);
            line(dc, l, z, e, z, EXIT_ICON, weight);
            line(dc, e, a, e, cy - at(4), EXIT_ICON, weight);
            line(dc, e, cy + at(4), e, z, EXIT_ICON, weight);
            line(dc, l + at(5), cy, tip, cy, EXIT_ICON, weight);
            line(dc, tip - at(5), cy - at(5), tip, cy, EXIT_ICON, weight);
            line(dc, tip - at(5), cy + at(5), tip, cy, EXIT_ICON, weight);
            text(
                dc,
                RECT {
                    left: r.left + at(51),
                    ..r
                },
                EXIT_LABEL,
                INK,
                DT_LEFT,
            );
        }
        ID_SAVE => text(dc, r, "Lưu cài đặt", ACCENT_INK, DT_CENTER),
        _ => {}
    }
    if focused {
        let inset = at(4).max(1);
        DrawFocusRect(
            dc,
            &RECT {
                left: r.left + inset,
                top: r.top + inset,
                right: r.right - inset,
                bottom: r.bottom - inset,
            },
        );
    }
    SelectObject(dc, old);
    #[cfg(feature = "public-prototype")]
    if !save_face.is_null() {
        DeleteObject(save_face);
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_CLOSE => {
            DestroyWindow(hwnd);
            return 0;
        }
        #[cfg(feature = "public-prototype")]
        WM_ACTIVATE if w & 0xffff == WA_INACTIVE as usize => recorder::cancel_recording(hwnd),
        #[cfg(feature = "public-prototype")]
        WM_CANCELMODE | WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_NCLBUTTONDOWN => {
            recorder::cancel_recording(hwnd)
        }
        WM_NCDESTROY => LIVE.with(|cell| {
            #[cfg(feature = "public-prototype")]
            {
                RECORDING.with(|slot| slot.set(None));
                startup_form::forget(hwnd);
            }
            if let Ok(mut slot) = cell.try_borrow_mut() {
                if slot.as_ref().is_some_and(|ui| ui.hwnd == hwnd) {
                    slot.take();
                    #[cfg(feature = "public-prototype")]
                    public_skin::forget();
                }
            }
        }),
        WM_PAINT => {
            #[cfg(feature = "public-prototype")]
            public_skin::paint_main(hwnd);
            #[cfg(not(feature = "public-prototype"))]
            paint(hwnd);
            return 0;
        }
        #[cfg(feature = "public-prototype")]
        WM_THEMECHANGED | WM_SETTINGCHANGE | WM_DWMCOMPOSITIONCHANGED => {
            if msg == WM_SETTINGCHANGE && w as u32 == SPI_SETWORKAREA {
                public_skin::request_reflow(hwnd);
            }
            if !public_skin::refresh(hwnd) {
                DestroyWindow(hwnd);
            }
            return 0;
        }
        #[cfg(feature = "public-prototype")]
        WM_DISPLAYCHANGE | WM_EXITSIZEMOVE => public_skin::request_reflow(hwnd),
        #[cfg(feature = "public-prototype")]
        public_skin::REFLOW_SETTINGS => {
            public_skin::reflow_if_needed(hwnd);
            return 0;
        }
        #[cfg(feature = "public-prototype")]
        public_skin::PHYSICAL_RESTORE => {
            public_skin::physical_restore(hwnd);
            return 0;
        }
        #[cfg(feature = "public-prototype")]
        WM_NCPAINT if public_skin::physical_alpha_active(hwnd) => return 0,
        #[cfg(feature = "public-prototype")]
        WM_NCACTIVATE if public_skin::physical_alpha_active(hwnd) => return 1,
        WM_ERASEBKGND => return 1,
        WM_NCHITTEST => {
            let mut p = POINT {
                x: (l & 0xffff) as i16 as i32,
                y: ((l >> 16) & 0xffff) as i16 as i32,
            };
            if ScreenToClient(hwnd, &mut p) != 0 {
                let k = scale(hwnd);
                if p.x > (14. * k) as i32
                    && p.x < (461. * k) as i32
                    && p.y >= 0
                    && p.y < (52. * k) as i32
                {
                    return HTCAPTION as LRESULT;
                }
            }
        }
        WM_DPICHANGED if l != 0 => {
            let suggested = &*(l as *const RECT);
            #[cfg(feature = "public-prototype")]
            let work = monitor_work(MonitorFromRect(suggested, MONITOR_DEFAULTTONEAREST));
            #[cfg(not(feature = "public-prototype"))]
            let work = monitor_work(MonitorFromPoint(
                POINT {
                    x: suggested.left,
                    y: suggested.top,
                },
                MONITOR_DEFAULTTONEAREST,
            ));
            place(
                hwnd,
                (w & 0xffff) as u32,
                work,
                Some((suggested.left, suggested.top)),
            );
            return 0;
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT => {
            // A visible STATIC occupies a hole in the parent's WS_CLIPCHILDREN
            // client paint. HOLLOW_BRUSH cannot reveal pixels the parent never
            // painted there. Give the control a real brush matching that surface,
            // and match the DC's glyph background to prevent colored text cells.
            // Disabled/read-only EDIT can also send WM_CTLCOLORSTATIC.
            let field = msg == WM_CTLCOLOREDIT
                || matches!(GetDlgCtrlID(l as HWND), ID_LOCALE..=ID_KEY | ID_OCR_HOTKEY);
            let brush = control_brush(field);
            if !brush.is_null() {
                let dc = w as HDC;
                SetTextColor(dc, if field { INK } else { MUTED });
                SetBkColor(dc, if field { WELL } else { BG });
                SetBkMode(dc, OPAQUE as i32);
                return brush as LRESULT;
            }
        }
        WM_DRAWITEM if l != 0 => {
            let item = &*(l as *const DRAWITEMSTRUCT);
            #[cfg(feature = "public-prototype")]
            public_skin::draw_item(hwnd, item);
            #[cfg(not(feature = "public-prototype"))]
            draw_button(hwnd, item, item.hDC, true);
            return 1;
        }
        WM_COMMAND => {
            let id = (w & 0xffff) as i32;
            let code = ((w >> 16) & 0xffff) as u32;
            #[cfg(feature = "public-prototype")]
            if code == BN_KILLFOCUS && recorder::hotkey_field(id).is_some() {
                if RECORDING
                    .with(Cell::get)
                    .is_some_and(|r| recorder::recording_field_matches(r, id))
                {
                    recorder::cancel_recording(hwnd);
                }
            }
            if code == BN_CLICKED {
                #[cfg(feature = "public-prototype")]
                {
                    if recorder::hotkey_field(id).is_some() {
                        recorder::begin_recording(hwnd, id);
                        return 0;
                    }
                    recorder::cancel_recording(hwnd);
                }
                match id {
                    ID_CLOSE => {
                        DestroyWindow(hwnd);
                        return 0;
                    }
                    ID_SAVE => {
                        persist(hwnd);
                        return 0;
                    }
                    ID_EXIT => {
                        if confirm_quit(hwnd) {
                            DestroyWindow(hwnd);
                            quit_app();
                        }
                        return 0;
                    }
                    #[cfg(feature = "public-prototype")]
                    ID_STARTUP_SWITCH => {
                        startup_form::click(hwnd);
                        return 0;
                    }
                    ID_OCR_ENABLED => {
                        let button = GetDlgItem(hwnd, id);
                        let next = if get_text(button) == OCR_ON_LABEL {
                            OCR_OFF_LABEL
                        } else {
                            OCR_ON_LABEL
                        };
                        set_text(hwnd, id, next);
                        InvalidateRect(button, null(), 1);
                        return 0;
                    }
                    #[cfg(not(feature = "public-prototype"))]
                    ID_THEME => {
                        let next = if get_text(GetDlgItem(hwnd, id)) == "Tối" {
                            "Sáng"
                        } else {
                            "Tối"
                        };
                        set_text(hwnd, id, next);
                        InvalidateRect(GetDlgItem(hwnd, id), null(), 1);
                        return 0;
                    }
                    _ => {}
                }
            }
            if code == EN_SETFOCUS || code == EN_KILLFOCUS {
                InvalidateRect(hwnd, null(), 0);
            }
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, w, l)
}

#[cfg(all(test, not(feature = "public-prototype")))]
mod provider_key_guard_tests {
    use super::provider_change_requires_key;

    #[test]
    fn provider_key_guard_requires_replacement_for_a_changed_active_origin() {
        for (before, after) in [
            ("https://old.example/v1", "https://new.example/v1"),
            ("http://provider.example/v1", "https://provider.example/v1"),
            (
                "https://provider.example/v1",
                "https://provider.example:8443/v1",
            ),
            ("", "https://new.example/v1"),
            ("invalid previous endpoint", "https://new.example/v1"),
        ] {
            assert!(provider_change_requires_key(before, after, true, false));
            assert!(!provider_change_requires_key(before, after, true, true));
            assert!(!provider_change_requires_key(before, after, false, false));
        }
    }

    #[test]
    fn provider_key_guard_leaves_same_origin_and_inactive_updates_alone() {
        for (before, after) in [
            (
                "https://PROVIDER.example:443/v1",
                "https://provider.example/v2/",
            ),
            ("https://provider.example/v1", "   "),
            ("same invalid prior value", "same invalid prior value"),
        ] {
            assert!(!provider_change_requires_key(before, after, true, false));
        }
    }
}
