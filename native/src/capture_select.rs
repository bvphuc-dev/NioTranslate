//! One-shot desktop region selection. No hook, background capture or image file.
use std::{
    cell::Cell,
    mem::{size_of, zeroed},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{
        GetLastError, ERROR_CLASS_ALREADY_EXISTS, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT,
        WPARAM,
    },
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture, VK_ESCAPE},
        WindowsAndMessaging::*,
    },
};

#[link(name = "dwmapi")]
extern "system" {
    fn DwmFlush() -> i32;
}

const CLASS: &str = "NioTranslate.Native.OneShotCapture";
const MIN_SIDE: i64 = 4;
const MAX_SIDE: i64 = 4096;
const MAX_PIXELS: i64 = 8_000_000;
const DIM_ALPHA: u8 = 115;

pub struct CapturedRegion {
    /// Selected rectangle in desktop physical pixels (origin may be negative).
    pub rect: RECT,
    pub width: u32,
    pub height: u32,
    /// Top-down tightly packed 32-bit BGRA, always opaque.
    pub bgra: Vec<u8>,
}

#[derive(Clone, Copy)]
enum Outcome {
    Waiting,
    Selected(RECT),
    Cancelled,
}

#[derive(Clone, Copy)]
struct Selection {
    hwnd: HWND,
    monitor: RECT,
    start: Option<POINT>,
    current: Option<POINT>,
    outcome: Outcome,
}

thread_local! {
    static PICK: Cell<Option<Selection>> = const { Cell::new(None) };
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

fn update(f: impl FnOnce(&mut Selection)) {
    PICK.with(|slot| {
        if let Some(mut state) = slot.get() {
            f(&mut state);
            slot.set(Some(state));
        }
    });
}

fn selected_rect(a: POINT, b: POINT, monitor: RECT) -> RECT {
    let x1 = a.x.clamp(monitor.left, monitor.right);
    let x2 = b.x.clamp(monitor.left, monitor.right);
    let y1 = a.y.clamp(monitor.top, monitor.bottom);
    let y2 = b.y.clamp(monitor.top, monitor.bottom);
    RECT {
        left: x1.min(x2),
        right: x1.max(x2),
        top: y1.min(y2),
        bottom: y1.max(y2),
    }
}

fn capture_size(r: RECT) -> Result<Option<(u32, u32, usize)>, String> {
    let width = i64::from(r.right) - i64::from(r.left);
    let height = i64::from(r.bottom) - i64::from(r.top);
    if width < MIN_SIDE || height < MIN_SIDE {
        return Ok(None);
    }
    if width > MAX_SIDE || height > MAX_SIDE || width * height > MAX_PIXELS {
        return Err(
            "Vùng chọn quá lớn. Hãy khoanh riêng hộp thoại hoặc đoạn chữ cần nhận dạng.".into(),
        );
    }
    Ok(Some((
        width as u32,
        height as u32,
        (width * height * 4) as usize,
    )))
}

fn mouse() -> Option<POINT> {
    let mut point: POINT = unsafe { zeroed() };
    (unsafe { GetCursorPos(&mut point) } != 0).then_some(point)
}

fn active(hwnd: HWND) -> Option<Selection> {
    PICK.with(Cell::get).filter(|s| s.hwnd == hwnd)
}

fn complete(hwnd: HWND, outcome: Outcome) {
    update(|s| {
        if s.hwnd == hwnd && matches!(s.outcome, Outcome::Waiting) {
            s.outcome = outcome;
        }
    });
    unsafe {
        if GetCapture() == hwnd {
            ReleaseCapture();
        }
    }
}

unsafe fn repaint(hwnd: HWND) {
    InvalidateRect(hwnd, null(), 0);
}

unsafe fn paint(hwnd: HWND) {
    let mut ps: PAINTSTRUCT = zeroed();
    let dc = BeginPaint(hwnd, &mut ps);
    if !dc.is_null() {
        let mut box_client: RECT = zeroed();
        GetClientRect(hwnd, &mut box_client);
        let navy = CreateSolidBrush(0x002b1d14);
        if !navy.is_null() {
            FillRect(dc, &box_client, navy);
            DeleteObject(navy as HGDIOBJ);
        } else {
            FillRect(dc, &box_client, GetStockObject(BLACK_BRUSH) as HBRUSH);
        }

        if let Some(s) = active(hwnd) {
            if let (Some(a), Some(b)) = (s.start, s.current) {
                let p = selected_rect(a, b, s.monitor);
                let outer = RECT {
                    left: p.left - s.monitor.left,
                    top: p.top - s.monitor.top,
                    right: p.right - s.monitor.left,
                    bottom: p.bottom - s.monitor.top,
                };
                if outer.right > outer.left && outer.bottom > outer.top {
                    FrameRect(dc, &outer, GetStockObject(BLACK_BRUSH) as HBRUSH);
                    let inner = RECT {
                        top: outer.top + 1,
                        left: outer.left + 1,
                        right: outer.right - 1,
                        bottom: outer.bottom - 1,
                    };
                    if inner.right > inner.left && inner.bottom > inner.top {
                        FrameRect(dc, &inner, GetStockObject(WHITE_BRUSH) as HBRUSH);
                    }
                }
            }
        }

        let help = wide("Kéo chọn vùng chữ. Nhấn Esc để hủy.");
        let mut help_rect = RECT {
            left: 16,
            top: 14,
            right: box_client.right.saturating_sub(16),
            bottom: 50,
        };
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, 0x00ffffff);
        DrawTextW(
            dc,
            help.as_ptr(),
            (help.len() - 1) as i32,
            &mut help_rect,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
    }
    EndPaint(hwnd, &ps);
}

fn escape_cancels(message: u32, key: WPARAM) -> bool {
    matches!(message, WM_KEYDOWN | WM_SYSKEYDOWN) && key as u16 == VK_ESCAPE
}

#[derive(Debug, PartialEq, Eq)]
enum MessageStep {
    Dispatch,
    RepostQuit(i32),
    Failed,
}

fn classify_message(status: i32, wparam: WPARAM) -> MessageStep {
    match status {
        -1 => MessageStep::Failed,
        0 => MessageStep::RepostQuit(wparam as i32),
        _ => MessageStep::Dispatch,
    }
}

unsafe extern "system" fn proc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match message {
        WM_PAINT => paint(hwnd),
        WM_ERASEBKGND => return 1,
        WM_NCHITTEST => return HTCLIENT as LRESULT,
        WM_LBUTTONDOWN => {
            if let Some(p) = mouse() {
                update(|s| {
                    if s.hwnd == hwnd && matches!(s.outcome, Outcome::Waiting) {
                        s.start = Some(p);
                        s.current = Some(p);
                    }
                });
                SetCapture(hwnd);
                if GetCapture() != hwnd {
                    complete(hwnd, Outcome::Cancelled);
                }
                repaint(hwnd);
            } else {
                complete(hwnd, Outcome::Cancelled);
            }
        }
        WM_MOUSEMOVE => {
            if let (Some(p), Some(s)) = (mouse(), active(hwnd)) {
                if s.start.is_some() && matches!(s.outcome, Outcome::Waiting) {
                    update(|s| s.current = Some(p));
                    repaint(hwnd);
                }
            }
        }
        WM_LBUTTONUP => {
            if let (Some(p), Some(s)) = (mouse(), active(hwnd)) {
                if let Some(start) = s.start {
                    complete(hwnd, Outcome::Selected(selected_rect(start, p, s.monitor)));
                }
            } else {
                complete(hwnd, Outcome::Cancelled);
            }
        }
        WM_KEYDOWN | WM_SYSKEYDOWN if escape_cancels(message, w) => {
            complete(hwnd, Outcome::Cancelled);
        }
        WM_RBUTTONDOWN | WM_CLOSE | WM_CANCELMODE | WM_DISPLAYCHANGE | WM_DPICHANGED => {
            complete(hwnd, Outcome::Cancelled);
        }
        WM_ACTIVATEAPP if w == 0 => {
            complete(hwnd, Outcome::Cancelled);
        }
        WM_CAPTURECHANGED => {
            if active(hwnd)
                .is_some_and(|s| s.start.is_some() && matches!(s.outcome, Outcome::Waiting))
            {
                complete(hwnd, Outcome::Cancelled);
            }
        }
        WM_DESTROY => {
            update(|s| {
                if s.hwnd == hwnd && matches!(s.outcome, Outcome::Waiting) {
                    s.outcome = Outcome::Cancelled;
                }
            });
        }
        _ => return DefWindowProcW(hwnd, message, w, l),
    }
    0
}

struct Overlay(HWND);
impl Drop for Overlay {
    fn drop(&mut self) {
        PICK.with(Cell::take);
        unsafe {
            if GetCapture() == self.0 {
                ReleaseCapture();
            }
            if IsWindow(self.0) != 0 {
                ShowWindow(self.0, SW_HIDE);
                DestroyWindow(self.0);
            }
        }
    }
}

unsafe fn overlay(instance: HINSTANCE, monitor: RECT) -> Result<Overlay, String> {
    let class = wide(CLASS);
    let wc = WNDCLASSW {
        lpfnWndProc: Some(proc),
        hInstance: instance,
        hCursor: LoadCursorW(null_mut(), IDC_CROSS),
        lpszClassName: class.as_ptr(),
        ..zeroed()
    };
    if RegisterClassW(&wc) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
        return Err("Không tạo được vùng chọn OCR.".into());
    }
    let hwnd = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
        class.as_ptr(),
        wide("NioTranslate: chọn vùng OCR").as_ptr(),
        WS_POPUP,
        monitor.left,
        monitor.top,
        monitor.right.saturating_sub(monitor.left),
        monitor.bottom.saturating_sub(monitor.top),
        null_mut(),
        null_mut(),
        instance,
        null(),
    );
    if hwnd.is_null() {
        return Err("Không mở được vùng chọn OCR.".into());
    }
    let window = Overlay(hwnd);
    if SetLayeredWindowAttributes(hwnd, 0, DIM_ALPHA, LWA_ALPHA) == 0 {
        return Err("Không hiển thị được vùng chọn OCR.".into());
    }
    PICK.with(|slot| {
        slot.set(Some(Selection {
            hwnd,
            monitor,
            start: None,
            current: None,
            outcome: Outcome::Waiting,
        }))
    });
    ShowWindow(hwnd, SW_SHOW);
    SetForegroundWindow(hwnd);
    Ok(window)
}

/// Invoke on the UI thread *only* from a user-initiated one-shot capture action.
/// Escape, closing, a tiny selection, or a display/focus change returns Ok(None).
pub fn pick_region() -> Result<Option<CapturedRegion>, String> {
    if PICK.with(Cell::get).is_some() {
        return Ok(None);
    }
    let cursor = mouse().ok_or("Không xác định được vị trí con trỏ trên màn hình.")?;
    unsafe {
        let monitor = MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST);
        let mut info: MONITORINFO = zeroed();
        info.cbSize = size_of::<MONITORINFO>() as u32;
        if monitor.is_null()
            || GetMonitorInfoW(monitor, &mut info) == 0
            || info.rcMonitor.right <= info.rcMonitor.left
            || info.rcMonitor.bottom <= info.rcMonitor.top
        {
            return Err("Không tìm được màn hình để chọn vùng OCR.".into());
        }

        let instance = GetModuleHandleW(null());
        let window = overlay(instance, info.rcMonitor)?;
        let hwnd = window.0;
        let selection = loop {
            match active(hwnd)
                .map(|s| s.outcome)
                .unwrap_or(Outcome::Cancelled)
            {
                Outcome::Selected(rect) => break Some(rect),
                Outcome::Cancelled => break None,
                Outcome::Waiting => {}
            }
            let mut msg: MSG = zeroed();
            let status = GetMessageW(&mut msg, null_mut(), 0, 0);
            match classify_message(status, msg.wParam) {
                MessageStep::Failed => return Err("Vùng chọn OCR bị gián đoạn.".into()),
                MessageStep::RepostQuit(code) => {
                    // We own only a nested UI loop: let the controller observe this shutdown.
                    PostQuitMessage(code);
                    break None;
                }
                MessageStep::Dispatch => {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        };
        drop(window); // Remove the picker before sampling user pixels.
        let Some(r) = selection else {
            return Ok(None);
        };
        let Some(dimensions) = capture_size(r)? else {
            return Ok(None);
        };
        if DwmFlush() < 0 {
            return Err(
                "Chưa thể làm mới màn hình sau khi đóng khung chọn. Hãy thử khoanh lại.".into(),
            );
        }
        copy_region(r, dimensions).map(Some)
    }
}

struct ScreenDc(HDC);
impl Drop for ScreenDc {
    fn drop(&mut self) {
        unsafe {
            if !self.0.is_null() {
                ReleaseDC(null_mut(), self.0);
            }
        }
    }
}

struct Dib {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
}
impl Drop for Dib {
    fn drop(&mut self) {
        unsafe {
            if !self.dc.is_null() {
                if !self.previous.is_null() {
                    SelectObject(self.dc, self.previous);
                }
                DeleteDC(self.dc);
            }
            if !self.bitmap.is_null() {
                DeleteObject(self.bitmap as HGDIOBJ);
            }
        }
    }
}

unsafe fn copy_region(
    r: RECT,
    (width, height, len): (u32, u32, usize),
) -> Result<CapturedRegion, String> {
    let src = ScreenDc(GetDC(null_mut()));
    if src.0.is_null() {
        return Err("Windows không cấp được ảnh của vùng chọn.".into());
    }
    let mut out = Dib {
        dc: CreateCompatibleDC(src.0),
        bitmap: null_mut(),
        previous: null_mut(),
    };
    if out.dc.is_null() {
        return Err("Không tạo được bộ đệm chụp OCR.".into());
    }
    let mut info: BITMAPINFO = zeroed();
    info.bmiHeader = BITMAPINFOHEADER {
        biSize: size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: width as i32,
        biHeight: -(height as i32),
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB,
        ..zeroed()
    };
    let mut bits = null_mut();
    out.bitmap = CreateDIBSection(out.dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    if out.bitmap.is_null() || bits.is_null() {
        return Err("Không tạo được ảnh vùng chọn.".into());
    }
    let previous = SelectObject(out.dc, out.bitmap as HGDIOBJ);
    if previous.is_null() || previous as isize == -1 {
        return Err("Không đặt được bộ đệm ảnh.".into());
    }
    out.previous = previous;
    // No CAPTUREBLT, alternate capture method, or attempt to override system protection.
    if BitBlt(
        out.dc,
        0,
        0,
        width as i32,
        height as i32,
        src.0,
        r.left,
        r.top,
        SRCCOPY,
    ) == 0
        || GdiFlush() == 0
    {
        return Err(
            "Windows không chụp được vùng này. Hãy thử vùng chữ còn nhìn thấy được.".into(),
        );
    }
    let mut bgra = std::slice::from_raw_parts(bits.cast::<u8>(), len).to_vec();
    let mut non_black = false;
    for pixel in bgra.chunks_exact_mut(4) {
        non_black |= pixel[0] != 0 || pixel[1] != 0 || pixel[2] != 0;
        pixel[3] = 255;
    }
    if !non_black {
        return Err("Ảnh chụp trống hoặc bị hệ thống chặn. NioTranslate không thử vượt bảo vệ chụp màn hình.".into());
    }
    Ok(CapturedRegion {
        rect: r,
        width,
        height,
        bgra,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_select_clamps_reversed_drags_to_the_selected_signed_monitor() {
        let display = RECT {
            left: -1920,
            top: -180,
            right: 0,
            bottom: 900,
        };
        let r = selected_rect(
            POINT { x: 30, y: 700 },
            POINT { x: -1200, y: -300 },
            display,
        );
        assert_eq!((r.left, r.top, r.right, r.bottom), (-1200, -180, 0, 700));
        assert_eq!(capture_size(r).unwrap(), Some((1200, 880, 4_224_000)));
    }

    #[test]
    fn capture_select_escape_cancels_without_treating_other_keys_as_escape() {
        assert!(escape_cancels(WM_KEYDOWN, VK_ESCAPE as WPARAM));
        assert!(escape_cancels(WM_SYSKEYDOWN, VK_ESCAPE as WPARAM));
        assert!(!escape_cancels(WM_KEYUP, VK_ESCAPE as WPARAM));
        assert!(!escape_cancels(WM_KEYDOWN, 65));
    }

    #[test]
    fn capture_select_nested_pump_keeps_the_parent_quit_code() {
        assert_eq!(classify_message(0, 23), MessageStep::RepostQuit(23));
        assert_eq!(
            classify_message(0, (-7i32) as WPARAM),
            MessageStep::RepostQuit(-7)
        );
        assert_eq!(classify_message(-1, 0), MessageStep::Failed);
        assert_eq!(classify_message(1, 0), MessageStep::Dispatch);
    }

    #[test]
    fn capture_select_caps_allocations_before_copying_desktop_pixels() {
        assert_eq!(
            capture_size(RECT {
                left: 0,
                top: 0,
                right: 3,
                bottom: 10
            })
            .unwrap(),
            None
        );
        assert!(capture_size(RECT {
            left: 0,
            top: 0,
            right: 4097,
            bottom: 10
        })
        .is_err());
        assert!(capture_size(RECT {
            left: 0,
            top: 0,
            right: 4000,
            bottom: 3000
        })
        .is_err());
        assert!(capture_size(RECT {
            left: i32::MIN,
            top: i32::MIN,
            right: i32::MAX,
            bottom: i32::MAX
        })
        .is_err());
    }
}
