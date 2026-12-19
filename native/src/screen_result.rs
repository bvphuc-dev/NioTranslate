//! No-activation desktop panel for one OCR selection. UI-thread only.

use std::{
    cell::RefCell,
    mem::{size_of, zeroed},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, SIZE, WPARAM},
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE},
        WindowsAndMessaging::*,
    },
};

const ESC_TIMER: usize = 1;
const BODY_STYLE: u32 = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE;
const PAD: i32 = 14;
const ROW: i32 = 24;
const HEAD: i32 = 46;
const FOOT: i32 = 30;
const GUTTER: i32 = 34;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Loading,
    Ready,
    Error,
}

struct ResultPanel {
    body: HWND,
    actions: HWND,
    mode: Mode,
    dpi: u32,
    lines: Vec<String>,
    rows: usize,
    page: usize,
    esc_was_down: bool,
}

impl ResultPanel {
    fn page_count(&self) -> usize {
        self.lines.len().div_ceil(self.rows).max(1)
    }
    fn heading(&self) -> &'static str {
        match self.mode {
            Mode::Loading => "Đang nhận dạng và dịch…",
            Mode::Ready => "Bản dịch trên màn hình",
            Mode::Error => "Không thể dịch vùng này",
        }
    }
}

thread_local! {
    static PANEL: RefCell<Option<ResultPanel>> = const { RefCell::new(None) };
}

/// 'selection' uses physical virtual-desktop coordinates (negative values are valid).
pub fn show_loading(selection: RECT) {
    show(selection, Mode::Loading, "Đang xử lý vùng bạn vừa chọn.");
}

pub fn show_text(selection: RECT, text: &str) {
    if text.trim().is_empty() {
        show_error(selection, "Không tìm thấy văn bản để hiển thị.");
    } else {
        show(selection, Mode::Ready, text);
    }
}

pub fn show_error(selection: RECT, text: &str) {
    let text = if text.trim().is_empty() {
        "Không có bản dịch để hiển thị."
    } else {
        text
    };
    show(selection, Mode::Error, text);
}

pub fn is_visible() -> bool {
    PANEL.with(|panel| panel.borrow().is_some())
}

pub fn dismiss() {
    let old = PANEL.with(|panel| panel.borrow_mut().take());
    if let Some(old) = old {
        unsafe {
            KillTimer(old.body, ESC_TIMER);
            DestroyWindow(old.actions);
            DestroyWindow(old.body);
        }
    }
}

/// Only an explicit user/window close can cancel a capture generation; replacing
/// the panel or internal teardown must not signal cancellation here.
fn dismiss_from_user(hwnd: HWND) -> bool {
    let current = PANEL.with(|panel| {
        panel
            .borrow()
            .as_ref()
            .is_some_and(|p| hwnd == p.body || hwnd == p.actions)
    });
    if !current {
        return false;
    }
    crate::screen_flow::cancel_from_result();
    dismiss();
    true
}

fn show(selection: RECT, mode: Mode, text: &str) {
    if mode != Mode::Loading {
        // A result can arrive in the UI tick before the Escape timer runs.
        let old_body = PANEL.with(|panel| panel.borrow().as_ref().map(|p| p.body));
        if old_body.is_some_and(poll_escape) {
            return;
        }
    }
    dismiss();
    let selection = normalized(selection);
    unsafe {
        let monitor = MonitorFromRect(&selection, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..zeroed()
        };
        if monitor.is_null() || GetMonitorInfoW(monitor, &mut mi) == 0 {
            return;
        }
        let work = mi.rcWork;
        if width(work) == 0 || height(work) == 0 {
            return;
        }

        let class = wide("NioTranslate.Native.ScreenResult.v1");
        let actions_class = wide("NioTranslate.Native.ScreenResultActions.v1");
        let title = wide("NioTranslate – Bản dịch trên màn hình");
        let action_title = wide("NioTranslate – Đóng hoặc chuyển trang kết quả");
        let instance = GetModuleHandleW(null());
        if instance.is_null() {
            return;
        }
        let arrow = LoadCursorW(null_mut(), IDC_ARROW);
        // Both classes can already be registered after a prior selection.
        let wc = WNDCLASSW {
            lpfnWndProc: Some(body_proc),
            hInstance: instance,
            hCursor: arrow,
            lpszClassName: class.as_ptr(),
            ..zeroed()
        };
        RegisterClassW(&wc);
        let ac = WNDCLASSW {
            lpfnWndProc: Some(actions_proc),
            hInstance: instance,
            hCursor: LoadCursorW(null_mut(), IDC_HAND),
            lpszClassName: actions_class.as_ptr(),
            ..zeroed()
        };
        RegisterClassW(&ac);
        // Start on the intended monitor so GetDpiForWindow reports its DPI.
        let body = CreateWindowExW(
            BODY_STYLE | WS_EX_LAYERED | WS_EX_TRANSPARENT,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            work.left,
            work.top,
            1,
            1,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if body.is_null() {
            return;
        }
        if SetLayeredWindowAttributes(body, 0, 255, LWA_ALPHA) == 0 {
            DestroyWindow(body);
            return;
        }
        let dpi = match GetDpiForWindow(body) {
            0 => 96,
            d => d,
        };
        let win_w = px(440, dpi).min(width(work));
        let padding = px(PAD, dpi);
        let gutter = px(GUTTER, dpi).min(win_w);
        let head = px(HEAD, dpi);
        let foot = px(FOOT, dpi);
        let row = px(ROW, dpi);
        let content_width = win_w.saturating_sub(padding * 2 + gutter).max(1);
        let hdc = GetDC(body);
        let font = font(px(16, dpi), 400);
        let saved_font = if !font.is_null() && !hdc.is_null() {
            SelectObject(hdc, font)
        } else {
            null_mut()
        };
        let lines = wrap_lines(text, |part| {
            if hdc.is_null() || font.is_null() {
                return part.chars().count() <= (content_width / px(10, dpi)).max(1) as usize;
            }
            let mut size = SIZE { cx: 0, cy: 0 };
            let cells: Vec<_> = part.encode_utf16().collect();
            cells.is_empty()
                || (GetTextExtentPoint32W(hdc, cells.as_ptr(), cells.len() as i32, &mut size) != 0
                    && size.cx <= content_width)
        });
        if !saved_font.is_null() {
            SelectObject(hdc, saved_font);
        }
        if !font.is_null() {
            DeleteObject(font);
        }
        if !hdc.is_null() {
            ReleaseDC(body, hdc);
        }

        let max_height = px(340, dpi).min(height(work));
        let max_rows = (max_height.saturating_sub(head + foot) / row).max(1) as usize;
        let rows = lines.len().clamp(1, max_rows);
        let paged = lines.len() > rows;
        let win_h = (head + foot + rows as i32 * row).min(height(work));
        let rect = place(selection, work, win_w, win_h, px(10, dpi));
        let control_h = (gutter * if paged { 3 } else { 1 }).min(win_h);
        let actions = CreateWindowExW(
            BODY_STYLE,
            actions_class.as_ptr(),
            action_title.as_ptr(),
            WS_POPUP,
            rect.right - gutter,
            rect.top,
            gutter,
            control_h,
            body,
            null_mut(),
            instance,
            null(),
        );
        if actions.is_null() {
            DestroyWindow(body);
            return;
        }

        PANEL.with(|panel| {
            *panel.borrow_mut() = Some(ResultPanel {
                body,
                actions,
                mode,
                dpi,
                lines,
                rows,
                page: 0,
                esc_was_down: esc_down(),
            });
        });
        let body_ok = SetWindowPos(
            body,
            HWND_TOPMOST,
            rect.left,
            rect.top,
            win_w,
            win_h,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        let actions_ok = SetWindowPos(
            actions,
            HWND_TOPMOST,
            rect.right - gutter,
            rect.top,
            gutter,
            control_h,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        if body_ok == 0 || actions_ok == 0 {
            dismiss();
            return;
        }
        // No key registration or hook. Poll only while the result is shown.
        SetTimer(body, ESC_TIMER, 25, None);
    }
}

unsafe fn esc_down() -> bool {
    GetAsyncKeyState(VK_ESCAPE as i32) < 0
}

fn escape_pressed(was_down: &mut bool, down: bool) -> bool {
    let previous = std::mem::replace(was_down, down);
    down && !previous
}

fn poll_escape(hwnd: HWND) -> bool {
    let now = unsafe { esc_down() };
    let pressed = PANEL.with(|panel| {
        let mut panel = panel.borrow_mut();
        let Some(p) = panel.as_mut().filter(|p| p.body == hwnd) else {
            return false;
        };
        escape_pressed(&mut p.esc_was_down, now)
    });
    pressed && dismiss_from_user(hwnd)
}

unsafe extern "system" fn body_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_NCHITTEST => HTTRANSPARENT as LRESULT,
        WM_ERASEBKGND => 1,
        WM_TIMER if w == ESC_TIMER => {
            poll_escape(hwnd);
            0
        }
        WM_CLOSE => {
            dismiss_from_user(hwnd);
            0
        }
        WM_PAINT => {
            paint(hwnd, false);
            0
        }
        _ => DefWindowProcW(hwnd, msg, w, l),
    }
}

unsafe extern "system" fn actions_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_ERASEBKGND => 1,
        WM_LBUTTONUP => {
            let y = ((l as u32 >> 16) as u16 as i16) as i32;
            let (close, redraw) = PANEL.with(|panel| {
                let mut panel = panel.borrow_mut();
                let Some(p) = panel.as_mut() else {
                    return (false, None);
                };
                let cell = px(GUTTER, p.dpi);
                let old_page = p.page;
                match y.max(0) / cell {
                    0 => return (true, None),
                    1 => p.page = p.page.saturating_sub(1),
                    2 => p.page = (p.page + 1).min(p.page_count() - 1),
                    _ => {}
                };
                (false, (old_page != p.page).then_some((p.body, p.actions)))
            });
            if close {
                dismiss_from_user(hwnd);
            } else if let Some((body, actions)) = redraw {
                InvalidateRect(body, null(), 0);
                InvalidateRect(actions, null(), 0);
            }
            0
        }
        WM_CLOSE => {
            dismiss_from_user(hwnd);
            0
        }
        WM_PAINT => {
            paint(hwnd, true);
            0
        }
        _ => DefWindowProcW(hwnd, msg, w, l),
    }
}

unsafe fn paint(hwnd: HWND, actions: bool) {
    let mut ps: PAINTSTRUCT = zeroed();
    let hdc = BeginPaint(hwnd, &mut ps);
    if hdc.is_null() {
        return;
    }
    let mut r: RECT = zeroed();
    GetClientRect(hwnd, &mut r);
    fill(hdc, r, rgb(19, 31, 47));
    SetBkMode(hdc, TRANSPARENT as i32);
    PANEL.with(|panel| {
        let panel = panel.borrow();
        let Some(p) = panel.as_ref() else { return };
        let s = |n| px(n, p.dpi);
        let blue = rgb(160, 200, 247);
        let silver = rgb(227, 236, 247);
        let muted = rgb(159, 179, 202);
        let rule = rgb(65, 91, 124);
        let faint = rgb(102, 125, 154);
        if actions {
            fill(hdc, make_rect(0, 0, r.right, s(1)), rule);
            fill(hdc, make_rect(r.right - s(1), 0, r.right, r.bottom), rule);
            let font = font(s(18), 600);
            let old = if font.is_null() {
                null_mut()
            } else {
                SelectObject(hdc, font)
            };
            let count = p.page_count();
            for (i, (label, enabled)) in [("×", true), ("↑", p.page > 0), ("↓", p.page + 1 < count)]
                .into_iter()
                .enumerate()
            {
                if i > 0 && count == 1 {
                    break;
                }
                let top = i as i32 * s(GUTTER);
                if top >= r.bottom {
                    break;
                }
                draw(
                    hdc,
                    label,
                    make_rect(0, top, r.right, (top + s(GUTTER)).min(r.bottom)),
                    if enabled { silver } else { faint },
                    DT_CENTER | DT_VCENTER,
                );
            }
            if !old.is_null() {
                SelectObject(hdc, old);
            }
            if !font.is_null() {
                DeleteObject(font);
            }
        } else {
            let pad = s(PAD);
            let text_right = (r.right - s(GUTTER) - pad).max(pad);
            let header = s(HEAD);
            fill(hdc, make_rect(0, 0, r.right, s(1)), rule);
            fill(hdc, make_rect(0, r.bottom - s(1), r.right, r.bottom), rule);
            fill(hdc, make_rect(0, 0, s(1), r.bottom), rule);
            fill(hdc, make_rect(r.right - s(1), 0, r.right, r.bottom), rule);
            fill(
                hdc,
                make_rect(pad, header - s(6), text_right, header - s(5)),
                rule,
            );
            let head_font = font(s(17), 600);
            let body_font = font(s(16), 400);
            let foot_font = font(s(13), 400);
            let original = GetCurrentObject(hdc, OBJ_FONT as u32);
            if !head_font.is_null() {
                SelectObject(hdc, head_font);
            }
            draw(
                hdc,
                p.heading(),
                make_rect(pad, s(7), text_right, header - s(8)),
                blue,
                DT_VCENTER,
            );
            if !body_font.is_null() {
                SelectObject(hdc, body_font);
            }
            for (i, line) in p
                .lines
                .iter()
                .skip(p.page * p.rows)
                .take(p.rows)
                .enumerate()
            {
                let y = header + i as i32 * s(ROW);
                draw(
                    hdc,
                    line,
                    make_rect(pad, y, text_right, y + s(ROW)),
                    silver,
                    DT_VCENTER,
                );
            }
            if !foot_font.is_null() {
                SelectObject(hdc, foot_font);
            }
            let hint = if p.page_count() > 1 {
                format!("Trang {}/{}   ·   Esc để đóng", p.page + 1, p.page_count())
            } else {
                "Esc để đóng".to_string()
            };
            draw(
                hdc,
                &hint,
                make_rect(pad, r.bottom - s(FOOT), text_right, r.bottom),
                muted,
                DT_VCENTER,
            );
            if !original.is_null() {
                SelectObject(hdc, original);
            }
            for f in [head_font, body_font, foot_font] {
                if !f.is_null() {
                    DeleteObject(f);
                }
            }
        }
    });
    EndPaint(hwnd, &ps);
}

unsafe fn font(height: i32, weight: i32) -> HFONT {
    let face = wide("Segoe UI");
    CreateFontW(
        -height,
        0,
        0,
        0,
        weight,
        0,
        0,
        0,
        DEFAULT_CHARSET as u32,
        0,
        0,
        CLEARTYPE_QUALITY as u32,
        0,
        face.as_ptr(),
    )
}
unsafe fn draw(hdc: HDC, text: &str, mut r: RECT, color: u32, align: u32) {
    if r.right <= r.left || r.bottom <= r.top || text.is_empty() {
        return;
    }
    let text: Vec<_> = text.encode_utf16().collect();
    SetTextColor(hdc, color);
    DrawTextW(
        hdc,
        text.as_ptr(),
        text.len() as i32,
        &mut r,
        align | DT_SINGLELINE | DT_NOPREFIX,
    );
}
unsafe fn fill(hdc: HDC, r: RECT, color: u32) {
    if r.right <= r.left || r.bottom <= r.top {
        return;
    }
    let brush = CreateSolidBrush(color);
    if !brush.is_null() {
        FillRect(hdc, &r, brush);
        DeleteObject(brush);
    }
}

fn wrap_lines(text: &str, mut fits: impl FnMut(&str) -> bool) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let p = paragraph.trim_end_matches('\r');
        let mut rest = p;
        if p.is_empty() {
            lines.push(String::new());
            continue;
        }
        while !rest.is_empty() {
            let mut end = rest.len();
            let mut previous_end = 0;
            let mut space_end = 0;
            for (i, ch) in rest.char_indices() {
                // Measure at cluster starts; do not split Vietnamese combining marks,
                // variation selectors, emoji modifiers, or joined sequences.
                if i == 0 || continuation(ch) || rest[..i].ends_with('\u{200d}') {
                    continue;
                }
                if !fits(rest[..i].trim_end()) {
                    end = if space_end > 0 {
                        space_end
                    } else if previous_end > 0 {
                        previous_end
                    } else {
                        i
                    };
                    break;
                }
                if rest[..i].ends_with(char::is_whitespace) {
                    space_end = i;
                }
                previous_end = i;
            }
            if end == rest.len() && !fits(rest.trim_end()) {
                end = if space_end > 0 {
                    space_end
                } else if previous_end > 0 {
                    previous_end
                } else {
                    end
                };
            }
            let piece = rest[..end].trim_end();
            lines.push(piece.to_owned());
            rest = rest[end..].trim_start();
        }
    }
    lines
}

fn continuation(c: char) -> bool {
    matches!(c, '\u{0300}'..='\u{036f}' | '\u{1ab0}'..='\u{1aff}' |
        '\u{1dc0}'..='\u{1dff}' | '\u{20d0}'..='\u{20ff}' | '\u{fe20}'..='\u{fe2f}' |
        '\u{fe00}'..='\u{fe0f}' | '\u{1f3fb}'..='\u{1f3ff}' | '\u{200d}')
}

fn place(s: RECT, w: RECT, ww: i32, wh: i32, gap: i32) -> RECT {
    let gap = gap as i64;
    let bw = ww as i64;
    let bh = wh as i64;
    let l = w.left as i64;
    let t = w.top as i64;
    let r = w.right as i64;
    let b = w.bottom as i64;
    let (sl, st, sr, sb) = (s.left as i64, s.top as i64, s.right as i64, s.bottom as i64);
    let x = sl.clamp(l, r - bw);
    let y = st.clamp(t, b - bh);
    let (ox, oy) = if sb + gap + bh <= b {
        (x, (sb + gap).max(t))
    } else if st - gap - bh >= t {
        (x, (st - gap - bh).min(b - bh))
    } else if sr + gap + bw <= r {
        ((sr + gap).max(l), y)
    } else if sl - gap - bw >= l {
        ((sl - gap - bw).min(r - bw), y)
    } else if b - sb >= st - t {
        (x, b - bh)
    } else {
        (x, t)
    };
    make_rect(ox as i32, oy as i32, (ox + bw) as i32, (oy + bh) as i32)
}
fn normalized(r: RECT) -> RECT {
    make_rect(
        r.left.min(r.right),
        r.top.min(r.bottom),
        r.left.max(r.right),
        r.top.max(r.bottom),
    )
}
fn make_rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
    RECT {
        left,
        top,
        right,
        bottom,
    }
}
fn width(r: RECT) -> i32 {
    r.right.saturating_sub(r.left).max(0)
}
fn height(r: RECT) -> i32 {
    r.bottom.saturating_sub(r.top).max(0)
}
fn px(logical: i32, dpi: u32) -> i32 {
    ((logical as i64 * dpi.clamp(48, 768) as i64 + 48) / 96).max(1) as i32
}
fn rgb(r: u32, g: u32, b: u32) -> u32 {
    r | g << 8 | b << 16
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_held_when_shown_requires_release_and_repress() {
        let mut down = true;
        assert!(!escape_pressed(&mut down, true));
        assert!(!escape_pressed(&mut down, false));
        assert!(escape_pressed(&mut down, true));
        assert!(!escape_pressed(&mut down, true));
    }

    #[test]
    fn negative_secondary_monitor_below() {
        let work = make_rect(-1920, -240, 0, 840);
        let r = place(make_rect(-1520, -215, -1050, 100), work, 440, 180, 10);
        assert_eq!((r.left, r.top, r.right, r.bottom), (-1520, 110, -1080, 290));
    }
    #[test]
    fn opens_above_near_bottom_and_clamps_x() {
        let work = make_rect(100, 30, 900, 700);
        let r = place(make_rect(780, 540, 880, 680), work, 440, 180, 10);
        assert_eq!((r.left, r.top, r.right, r.bottom), (460, 350, 900, 530));
    }
    #[test]
    fn places_right_only_if_vertical_does_not_fit() {
        let work = make_rect(-1280, 0, 0, 850);
        let r = place(make_rect(-1200, 80, -950, 790), work, 440, 180, 10);
        assert_eq!((r.left, r.top), (-940, 80));
    }
    #[test]
    fn full_monitor_selection_still_fits_work_area() {
        let work = make_rect(-700, -900, 0, -100);
        let r = place(work, work, 440, 180, 10);
        assert!(
            r.left >= work.left
                && r.top >= work.top
                && r.right <= work.right
                && r.bottom <= work.bottom
        );
    }
    #[test]
    fn wraps_vietnamese_and_preserves_paragraphs() {
        assert_eq!(
            wrap_lines("Xin chào\r\n\r\nBạn khỏe không?", |s| s
                .chars()
                .count()
                <= 8),
            ["Xin chào", "", "Bạn khỏe", "không?"]
        );
    }
    #[test]
    fn unbroken_text_and_unicode_clusters_are_not_truncated() {
        assert_eq!(
            wrap_lines("天地玄黃宇宙洪荒", |s| s.chars().count() <= 3),
            ["天地玄", "黃宇宙", "洪荒"]
        );
        assert_eq!(
            wrap_lines("a\u{0301}c\u{0323}e", |s| s.chars().count() <= 2),
            ["a\u{0301}", "c\u{0323}", "e"]
        );
        assert_eq!(
            wrap_lines("a👩\u{200d}💻b", |s| s.chars().count() <= 1),
            ["a", "👩\u{200d}💻", "b"]
        );
    }
}
