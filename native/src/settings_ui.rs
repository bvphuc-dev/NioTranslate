//! Modeless native Win32 settings. Call only on the application's UI thread.
#![allow(unsafe_op_in_unsafe_fn)]

use crate::{quit_app, save_settings, settings_current};
use std::{
    cell::{Cell, RefCell},
    mem::{size_of, zeroed},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Controls::{
            DRAWITEMSTRUCT, EM_SETCUEBANNER, EM_SETLIMITTEXT, EM_SETMARGINS, ODS_FOCUS,
            ODS_SELECTED,
        },
        HiDpi::{GetDpiForSystem, GetDpiForWindow},
        Input::KeyboardAndMouse::{GetFocus, SetFocus, VK_ESCAPE},
        WindowsAndMessaging::*,
    },
};

const WIDTH: i32 = 526;
const HEIGHT: i32 = 530;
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
// The preview mock layers blue slate over navy. A solid, pre-composited
// slate keeps Win32 native control backgrounds seamless.
const BG: COLORREF = rgb(0x20, 0x30, 0x45);
const WELL: COLORREF = rgb(0x11, 0x21, 0x36);
const INK: COLORREF = rgb(0xf0, 0xf6, 0xfe);
const MUTED: COLORREF = rgb(0xc1, 0xd1, 0xe1);
const EDGE: COLORREF = rgb(0x69, 0x85, 0xa3);
const RIM: COLORREF = rgb(0xb3, 0xc9, 0xde);
const RIM_SOFT: COLORREF = rgb(0x77, 0x93, 0xaf);
const DIVIDER: COLORREF = rgb(0x4a, 0x63, 0x7e);
const ACCENT: COLORREF = rgb(0xa9, 0xd8, 0xff);
const ACCENT_INK: COLORREF = rgb(0x10, 0x22, 0x36);
const EXIT_ICON: COLORREF = rgb(0xd5, 0xe4, 0xf0);
const EXIT_EDGE: COLORREF = rgb(0x80, 0x99, 0xb4);
const EXIT_LABEL: &str = "Thoát ứng dụng";
const EXIT_HINT: &str = "Dừng hoàn toàn, không chạy ngầm";
const CLOSE_HINT: &str = "Dấu × chỉ đóng Cài đặt.";

const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    r as u32 | ((g as u32) << 8) | ((b as u32) << 16)
}

const FIELDS: [(i32, &str); 8] = [
    (ID_THEME, "Giao diện"),
    (ID_LOCALE, "Ngôn ngữ giao diện"),
    (ID_TARGET, "Ngôn ngữ đích"),
    (ID_EXPAND, "Phím mở/thu gọn"),
    (ID_TRANSLATE, "Phím mở dịch"),
    (ID_URL, "Địa chỉ API"),
    (ID_MODEL, "Mô hình dịch"),
    (ID_KEY, "Khóa API mới (không bắt buộc)"),
];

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
            children: Vec::with_capacity(21),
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
        place(
            hwnd,
            if dpi == 0 { GetDpiForSystem() } else { dpi },
            work,
            None,
        );
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        SetFocus(GetDlgItem(hwnd, ID_THEME));
    }
}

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
            if matches!(id, ID_SAVE | ID_EXIT | ID_CLOSE | ID_THEME) {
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
    let values = [
        theme_label(&s.theme).to_string(),
        s.locale,
        s.target_lang,
        s.hotkey_expand,
        s.hotkey_translate,
        s.api_base_url,
        s.api_model,
        String::new(), // Never send the stored key to any HWND or the accessibility tree.
    ];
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
        if id == ID_THEME {
            ok &= add(
                ui,
                instance,
                "BUTTON",
                value,
                id,
                BoxAt(x, y + 24, 230, 35),
                WS_TABSTOP | BS_OWNERDRAW as u32,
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
                    ID_TARGET => 16,
                    _ => 64,
                };
                SendMessageW(edit, EM_SETLIMITTEXT, limit, 0);
                SendMessageW(edit, EM_SETMARGINS, 3, 0);
                if id == ID_KEY {
                    let cue = wide("Để trống để giữ khóa cũ");
                    SendMessageW(edit, EM_SETCUEBANNER, 0, cue.as_ptr() as LPARAM);
                }
            }
        }
    }
    ok &= add(
        ui,
        instance,
        "STATIC",
        "Khởi động cùng Windows: tắt trong bản này.",
        0,
        BoxAt(24, 398, 478, 21),
        0,
    );
    ok &= add(
        ui,
        instance,
        "STATIC",
        "",
        ID_STATUS,
        BoxAt(24, 418, 478, 20),
        0,
    );
    ok &= add(
        ui,
        instance,
        "BUTTON",
        EXIT_LABEL,
        ID_EXIT,
        BoxAt(24, 456, 190, 42),
        WS_TABSTOP | BS_OWNERDRAW as u32,
    );
    ok &= add(
        ui,
        instance,
        "STATIC",
        EXIT_HINT,
        0,
        BoxAt(24, 502, 330, 20),
        0,
    );
    ok &= add(
        ui,
        instance,
        "BUTTON",
        "Lưu cài đặt",
        ID_SAVE,
        BoxAt(366, 456, 136, 42),
        WS_TABSTOP | BS_OWNERDRAW as u32,
    );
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

unsafe fn place(hwnd: HWND, dpi: u32, work: RECT, anchor: Option<(i32, i32)>) {
    let room_w = (work.right - work.left).max(1);
    let room_h = (work.bottom - work.top).max(1);
    let k = (dpi.max(96) as f32 / 96.)
        .min((room_w - 16).max(1) as f32 / WIDTH as f32)
        .min((room_h - 16).max(1) as f32 / HEIGHT as f32);
    let full = BoxAt(0, 0, WIDTH, HEIGHT).scale(k);
    let (w, h) = (full.right.max(1), full.bottom.max(1));
    let (x, y) = anchor.unwrap_or((work.left + (room_w - w) / 2, work.top + (room_h - h) / 2));
    let (x, y) = (
        x.clamp(work.left, (work.right - w).max(work.left)),
        y.clamp(work.top, (work.bottom - h).max(work.top)),
    );
    let face = wide("Segoe UI");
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
        return;
    };
    let radius = ((34. * k).round() as i32).max(2);
    let region = CreateRoundRectRgn(0, 0, w + 1, h + 1, radius, radius);
    if !region.is_null() && SetWindowRgn(hwnd, region, 0) == 0 {
        DeleteObject(region);
    }
    SetWindowPos(hwnd, null_mut(), x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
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
    InvalidateRect(hwnd, null(), 1);
}

fn scale(hwnd: HWND) -> f32 {
    LIVE.with(|cell| {
        cell.try_borrow()
            .ok()
            .and_then(|s| s.as_ref().filter(|u| u.hwnd == hwnd).map(|u| u.scale))
            .unwrap_or(1.)
    })
}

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

unsafe fn persist(hwnd: HWND) {
    let mut s = settings_current();
    let previous_base = s.api_base_url.clone();
    let value = |id| get_text(GetDlgItem(hwnd, id)).trim().to_owned();
    s.theme = match value(ID_THEME).as_str() {
        "Tối" => "dark".into(),
        "Sáng" => "light".into(),
        _ => s.theme,
    };
    s.locale = value(ID_LOCALE);
    s.target_lang = value(ID_TARGET);
    s.hotkey_expand = value(ID_EXPAND);
    s.hotkey_translate = value(ID_TRANSLATE);
    s.api_base_url = value(ID_URL);
    s.api_model = value(ID_MODEL);
    s.auto_launch = false;
    if s.locale.is_empty()
        || s.target_lang.is_empty()
        || s.hotkey_expand.is_empty()
        || s.hotkey_translate.is_empty()
    {
        alert(
            hwnd,
            "Điền ngôn ngữ giao diện, ngôn ngữ đích và hai phím tắt.",
            MB_OK | MB_ICONWARNING,
        );
        return;
    }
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
    let protected = s.api_key.clone();
    match save_settings(s) {
        Ok(()) => {
            set_text(hwnd, ID_KEY, "");
            if let Some(model) = filled_model.as_deref() {
                set_text(hwnd, ID_MODEL, model);
            }
            set_text(hwnd, ID_STATUS, "Đã lưu cài đặt.");
        }
        Err(e) => {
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
    line(dc, at(24), at(443), at(502), at(443), DIVIDER, 1);
    let focus = GetFocus();
    for (i, (id, _)) in FIELDS.iter().enumerate().skip(1) {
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
        "Giao diện, phím tắt và dịch vụ dịch.",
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

unsafe fn draw_button(parent: HWND, d: &DRAWITEMSTRUCT) {
    let dc = d.hDC;
    let id = d.CtlID as i32;
    let k = scale(parent);
    let at = |v: i32| (v as f32 * k).round() as i32;
    let r = d.rcItem;
    let b = CreateSolidBrush(BG);
    FillRect(dc, &r, b);
    DeleteObject(b);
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
    let font = SendMessageW(d.hwndItem, WM_GETFONT, 0, 0) as HFONT;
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
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_CLOSE => {
            DestroyWindow(hwnd);
            return 0;
        }
        WM_NCDESTROY => LIVE.with(|cell| {
            if let Ok(mut slot) = cell.try_borrow_mut() {
                if slot.as_ref().is_some_and(|ui| ui.hwnd == hwnd) {
                    slot.take();
                }
            }
        }),
        WM_PAINT => {
            paint(hwnd);
            return 0;
        }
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
            let field =
                msg == WM_CTLCOLOREDIT || matches!(GetDlgCtrlID(l as HWND), ID_LOCALE..=ID_KEY);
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
            draw_button(hwnd, &*(l as *const DRAWITEMSTRUCT));
            return 1;
        }
        WM_COMMAND => {
            let id = (w & 0xffff) as i32;
            let code = ((w >> 16) & 0xffff) as u32;
            if code == BN_CLICKED {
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

#[cfg(test)]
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
