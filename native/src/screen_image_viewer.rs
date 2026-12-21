//! Experimental, in-memory screenshot viewer for one explicit OCR generation.
use crate::glass_windows as material;
use std::{
    cell::RefCell,
    mem::{size_of, zeroed},
    ptr::{null, null_mut},
    sync::Arc,
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM},
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::{
            GetCapture, ReleaseCapture, SetCapture, VK_ADD, VK_ESCAPE, VK_F2, VK_HOME, VK_OEM_MINUS,
            VK_OEM_PLUS, VK_RETURN, VK_SPACE, VK_SUBTRACT, VK_TAB,
        },
        WindowsAndMessaging::*,
    },
};

const MAX_SIDE: u32 = 4096;
const MAX_PIXELS: usize = 8_000_000;
const MAX_LABELS: usize = 512;
const MIN_LABEL_DIP: i32 = 11;
const BACK: u32 = material::colorref(material::FALLBACK_BG_RGB);

const SILVER: u32 = material::colorref(material::TEXT_RGB);
const MUTE: u32 = material::colorref(material::PANEL_MUTED_RGB);
const BLUE: u32 = material::colorref(material::ACCENT_RGB);

/// Half-open rectangle in original image pixels. It never contains desktop coordinates.
pub struct OverlayLabel {
    pub rect: RECT,
    pub text: String,
}
struct Label {
    geometry: OverlayLabel,
    text_w: Vec<u16>,
    paper: u32,
    ink: u32,
}
enum Status {
    Loading,
    Labels { labels: Vec<Label>, omitted: usize },
    Error(String),
}

#[derive(Clone, Copy, Default)]
struct View {
    scale: f64,
    x: f64,
    y: f64,
}
impl View {
    fn fit(viewport: RECT, width: u32, height: u32) -> Self {
        let scale = (f64::from(rect_w(viewport)) / f64::from(width))
            .min(f64::from(rect_h(viewport)) / f64::from(height))
            .clamp(0.001, 1.0);
        Self {
            scale,
            x: (f64::from(viewport.left) + f64::from(viewport.right) - f64::from(width) * scale)
                / 2.0,
            y: (f64::from(viewport.top) + f64::from(viewport.bottom) - f64::from(height) * scale)
                / 2.0,
        }
    }

    fn at(self, x: f64, y: f64) -> (f64, f64) {
        ((x - self.x) / self.scale, (y - self.y) / self.scale)
    }

    fn zoom(self, viewport: RECT, width: u32, height: u32, px: f64, py: f64, detents: f64) -> Self {
        let lower = Self::fit(viewport, width, height).scale * 0.5;
        let scale = (self.scale * 1.20_f64.powf(detents)).clamp(lower, 8.0);
        if scale == self.scale {
            return self;
        }
        let (ix, iy) = self.at(px, py);
        Self {
            scale,
            x: px - ix * scale,
            y: py - iy * scale,
        }
        .bounded(viewport, width, height)
    }

    fn bounded(mut self, viewport: RECT, width: u32, height: u32) -> Self {
        // Permit anchored zoom/pan without imposing centering on a small image.
        // Prevent a drag from losing the image entirely.
        let w = (f64::from(width) * self.scale).max(1.0);
        let h = (f64::from(height) * self.scale).max(1.0);
        let retain_x = (f64::from(rect_w(viewport)) * 0.35)
            .min(w * 0.45)
            .min(40.0)
            .max(0.0);
        let retain_y = (f64::from(rect_h(viewport)) * 0.35)
            .min(h * 0.45)
            .min(40.0)
            .max(0.0);
        self.x = self.x.clamp(
            f64::from(viewport.left) + retain_x - w,
            f64::from(viewport.right) - retain_x,
        );
        self.y = self.y.clamp(
            f64::from(viewport.top) + retain_y - h,
            f64::from(viewport.bottom) - retain_y,
        );
        self
    }

    fn raster(self, width: u32, height: u32) -> RECT {
        let x = self.x.round() as i32;
        let y = self.y.round() as i32;
        let right = ((self.x + f64::from(width) * self.scale).round() as i32).max(x + 1);
        let bottom = ((self.y + f64::from(height) * self.scale).round() as i32).max(y + 1);
        rect(x, y, right, bottom)
    }
}
#[derive(Clone, Copy)]
struct Drag {
    start: POINT,
    previous: POINT,
    moved: bool,
}
struct Viewer {
    id: u64,
    hwnd: HWND,
    width: u32,
    height: u32,
    bgra: Arc<Vec<u8>>,
    close_callback: fn(u64),
    status: Status,
    viewport: RECT,
    view: View,
    fit: bool,
    original: bool,
    glass: bool,
    glass_failed: bool,
    close_down: bool,
    close_focus: bool,
    drag: Option<Drag>,
}
thread_local! {
    static ACTIVE: RefCell<Option<Viewer>> = const { RefCell::new(None) };
}

pub fn show_loading(
    id: u64,
    selection: RECT,
    width: u32,
    height: u32,
    bgra: Arc<Vec<u8>>,
    on_close: fn(u64),
) -> Result<(), String> {
    if !valid_bitmap(width, height, bgra.len())
        || i64::from(selection.right) - i64::from(selection.left) != i64::from(width)
        || i64::from(selection.bottom) - i64::from(selection.top) != i64::from(height)
    {
        return Err("Kích thước ảnh chụp không khớp vùng đã chọn.".into());
    }
    unsafe {
        let monitor = MonitorFromRect(&selection, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..zeroed()
        };
        let instance = GetModuleHandleW(null());
        if instance.is_null() || monitor.is_null() || GetMonitorInfoW(monitor, &mut mi) == 0 {
            return Err("Windows không tìm được màn hình cho ảnh đã chọn.".into());
        }
        let class = wide("NioTranslate.Native.ScreenImageViewer.Glass.v2");
        let title = wide("NioTranslate · Ảnh đã chọn");
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            lpszClassName: class.as_ptr(),
            ..zeroed()
        });
        let work = mi.rcWork;
        let ww = (width as i32 + 56)
            .max(520)
            .min((rect_w(work) - 32).max(1))
            .min(1280);
        let wh = (height as i32 + 108)
            .max(350)
            .min((rect_h(work) - 32).max(1))
            .min(960);
        let (x, y) = (
            work.left + (rect_w(work) - ww) / 2,
            work.top + (rect_h(work) - wh) / 2,
        );
        let glass = crate::glass_windows::allow_translucency();
        let hwnd = CreateWindowExW(
            WS_EX_APPWINDOW | if glass { WS_EX_LAYERED } else { 0 },
            class.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            x,
            y,
            ww,
            wh,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if hwnd.is_null() {
            return Err("Không mở được cửa sổ xem ảnh đã chọn.".into());
        }
        // Initial display is part of the deliberate capture interaction. Later async
        // results only invalidate the HWND; they never activate/newly show it.
        dismiss();
        SetWindowPos(
            hwnd,
            null_mut(),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
        let client = client_rect(hwnd);
        let viewport = viewport_rect(client, window_dpi(hwnd));
        let view = View::fit(viewport, width, height);
        ACTIVE.with(|slot| {
            *slot.borrow_mut() = Some(Viewer {
                id,
                hwnd,
                width,
                height,
                bgra,
                close_callback: on_close,
                status: Status::Loading,
                viewport,
                view,
                fit: true,
                original: false,
                glass,
                glass_failed: false,
                close_down: false,
                close_focus: false,
                drag: None,
            });
        });
        ShowWindow(hwnd, SW_SHOWNORMAL);
        InvalidateRect(hwnd, null(), 0);
    }
    Ok(())
}

pub fn show_labels(id: u64, labels: Vec<OverlayLabel>, omitted: usize) {
    update_id(id, |v| {
        let mut omitted = omitted;
        let mut mapped = Vec::with_capacity(labels.len().min(MAX_LABELS));
        for label in labels {
            if !valid_label_rect(label.rect, v.width, v.height)
                || label.text.trim().is_empty()
                || mapped.len() >= MAX_LABELS
            {
                omitted = omitted.saturating_add(1);
                continue;
            }
            let (paper, ink) = palette(&v.bgra, v.width, label.rect);
            let text_w = label
                .text
                .encode_utf16()
                .map(|c| if c == 0 { 0xfffd } else { c })
                .collect();
            mapped.push(Label {
                geometry: label,
                text_w,
                paper,
                ink,
            });
        }
        v.status = Status::Labels {
            labels: mapped,
            omitted,
        };
    });
}

pub fn show_error(id: u64, text: &str) {
    update_id(id, |v| v.status = Status::Error(text.to_string()));
}

pub fn is_visible(id: u64) -> bool {
    ACTIVE.with(|slot| slot.borrow().as_ref().is_some_and(|v| v.id == id))
}

pub fn dismiss() {
    if let Some(v) = ACTIVE.with(|slot| slot.borrow_mut().take()) {
        unsafe {
            DestroyWindow(v.hwnd);
        }
    }
}

fn update_id(id: u64, f: impl FnOnce(&mut Viewer)) {
    let hwnd = ACTIVE.with(|slot| {
        let mut slot = slot.borrow_mut();
        let v = slot.as_mut().filter(|v| v.id == id)?;
        f(v);
        Some(v.hwnd)
    });
    if let Some(hwnd) = hwnd {
        redraw(hwnd);
    }
}
fn with_window<R>(hwnd: HWND, f: impl FnOnce(&mut Viewer) -> R) -> Option<R> {
    ACTIVE.with(|slot| {
        let mut s = slot.borrow_mut();
        s.as_mut().filter(|v| v.hwnd == hwnd).map(f)
    })
}
fn close_user(hwnd: HWND) {
    let owned = ACTIVE.with(|slot| {
        let mut s = slot.borrow_mut();
        s.as_ref()
            .is_some_and(|v| v.hwnd == hwnd)
            .then(|| s.take())
            .flatten()
    });
    if let Some(v) = owned {
        let info = (v.close_callback, v.id);
        drop(v);
        unsafe {
            DestroyWindow(hwnd);
        }
        (info.0)(info.1);
    } else {
        unsafe {
            DestroyWindow(hwnd);
        }
    }
}

fn redraw(hwnd: HWND) {
    if !hwnd.is_null() {
        unsafe {
            InvalidateRect(hwnd, null(), 0);
        }
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match m {
        WM_NCCALCSIZE => {
            if w != 0 && l != 0 && IsZoomed(hwnd) != 0 {
                if let Some(mi) = monitor_info(hwnd) {
                    (*(l as *mut NCCALCSIZE_PARAMS)).rgrc[0] = mi.rcWork;
                }
            }
            0
        }
        WM_NCPAINT | WM_ERASEBKGND => 1,
        WM_NCACTIVATE => DefWindowProcW(hwnd, m, w, -1),
        WM_NCHITTEST => {
            let mut p = unpack_point(l);
            if ScreenToClient(hwnd, &mut p) == 0 {
                return DefWindowProcW(hwnd, m, w, l);
            }
            chrome_hit(client_rect(hwnd), window_dpi(hwnd), p, IsZoomed(hwnd) != 0) as LRESULT
        }
        WM_GETMINMAXINFO if l != 0 => {
            let v = &mut *(l as *mut MINMAXINFO);
            if let Some(i) = monitor_info(hwnd) {
                v.ptMaxPosition.x = i.rcWork.left - i.rcMonitor.left;
                v.ptMaxPosition.y = i.rcWork.top - i.rcMonitor.top;
                v.ptMaxSize.x = rect_w(i.rcWork);
                v.ptMaxSize.y = rect_h(i.rcWork);
                v.ptMinTrackSize.x = px(345, window_dpi(hwnd)).min(v.ptMaxSize.x);
                v.ptMinTrackSize.y = px(230, window_dpi(hwnd)).min(v.ptMaxSize.y);
            }
            0
        }
        WM_NCLBUTTONDBLCLK if w as u32 == HTCAPTION => {
            ShowWindow(
                hwnd,
                if IsZoomed(hwnd) != 0 {
                    SW_RESTORE
                } else {
                    SW_MAXIMIZE
                },
            );
            0
        }
        WM_SETTINGCHANGE | WM_THEMECHANGED => {
            sync_glass(hwnd);
            DefWindowProcW(hwnd, m, w, l)
        }
        WM_PAINT => {
            paint(hwnd);
            0
        }
        WM_CLOSE => {
            close_user(hwnd);
            0
        }
        WM_NCDESTROY => {
            ACTIVE.with(|slot| {
                let mut s = slot.borrow_mut();
                if s.as_ref().is_some_and(|v| v.hwnd == hwnd) {
                    s.take();
                }
            });
            DefWindowProcW(hwnd, m, w, l)
        }
        WM_DPICHANGED if l != 0 => {
            let fit = &*(l as *const RECT);
            SetWindowPos(
                hwnd,
                null_mut(),
                fit.left,
                fit.top,
                rect_w(*fit),
                rect_h(*fit),
                SWP_NOACTIVATE | SWP_NOZORDER,
            );
            resize(hwnd);
            0
        }
        WM_SIZE => {
            resize(hwnd);
            0
        }
        WM_KEYDOWN => {
            match w as u16 {
                VK_ESCAPE => close_user(hwnd),
                VK_F2 if l & (1 << 30) == 0 => {
                    // Don't hold the RefCell borrow during MessageBox's nested message loop.
                    let detail = with_window(hwnd, |v| match &v.status {
                        Status::Error(reason) => Some(wide(&format!("Chưa có bản dịch: {reason}"))),
                        _ => None,
                    }).flatten();
                    if let Some(detail) = detail {
                        MessageBoxW(hwnd, detail.as_ptr(), wide("NioTranslate · Chi tiết").as_ptr(), MB_OK | MB_ICONINFORMATION);
                    }
                }
                VK_TAB if l & (1 << 30) == 0 => {
                    with_window(hwnd, |v| v.close_focus = !v.close_focus);
                    redraw(hwnd);
                }
                VK_RETURN if with_window(hwnd, |v| v.close_focus).unwrap_or(false) => {
                    close_user(hwnd)
                }
                VK_SPACE if l & (1 << 30) == 0 => {
                    with_window(hwnd, |v| v.original = !v.original);
                    redraw(hwnd);
                }
                VK_HOME => {
                    with_window(hwnd, |v| {
                        v.fit = true;
                        v.view = View::fit(v.viewport, v.width, v.height);
                    });
                    redraw(hwnd);
                }
                VK_ADD | VK_OEM_PLUS | VK_SUBTRACT | VK_OEM_MINUS => {
                    let detents = if matches!(w as u16, VK_ADD | VK_OEM_PLUS) {
                        1.0
                    } else {
                        -1.0
                    };
                    with_window(hwnd, |v| {
                        let (cx, cy) = center(v.viewport);
                        apply_zoom(v, cx, cy, detents);
                    });
                    redraw(hwnd);
                }
                _ => return DefWindowProcW(hwnd, m, w, l),
            }
            0
        }
        WM_MOUSEWHEEL => {
            let mut p = unpack_point(l);
            if ScreenToClient(hwnd, &mut p) != 0 {
                let steps = signed_hi(w) as f64 / 120.0;
                with_window(hwnd, |v| {
                    if contains(v.viewport, p) {
                        apply_zoom(v, f64::from(p.x), f64::from(p.y), steps);
                    }
                });
                redraw(hwnd);
            }
            0
        }
        WM_LBUTTONDOWN => {
            let p = unpack_point(l);
            let client = client_rect(hwnd);
            let dpi = window_dpi(hwnd);
            let capture = with_window(hwnd, |v| {
                v.close_focus = false;
                if contains(close_rect(client, dpi), p) {
                    v.close_down = true;
                    return true;
                }
                if contains(toggle_rect(client, dpi), p) {
                    v.original = !v.original;
                } else if contains(v.viewport, p) {
                    v.drag = Some(Drag {
                        start: p,
                        previous: p,
                        moved: false,
                    });
                    return true;
                }
                false
            })
            .unwrap_or(false);
            if capture {
                SetCapture(hwnd);
            }
            redraw(hwnd);
            0
        }
        WM_MOUSEMOVE => {
            let p = unpack_point(l);
            let threshold = px(4, window_dpi(hwnd)) as u32;
            let moved = with_window(hwnd, |v| {
                let Some(drag) = v.drag.as_mut() else {
                    return false;
                };
                if !drag.moved
                    && drag.start.x.abs_diff(p.x).max(drag.start.y.abs_diff(p.y)) < threshold
                {
                    return false;
                }
                let dx = f64::from(p.x) - f64::from(drag.previous.x);
                let dy = f64::from(p.y) - f64::from(drag.previous.y);
                drag.previous = p;
                drag.moved = true;
                v.fit = false;
                v.view = View {
                    x: v.view.x + dx,
                    y: v.view.y + dy,
                    ..v.view
                }
                .bounded(v.viewport, v.width, v.height);
                true
            })
            .unwrap_or(false);
            if moved {
                redraw(hwnd);
            }
            0
        }
        WM_LBUTTONUP => {
            let p = unpack_point(l);
            let (client, dpi) = (client_rect(hwnd), window_dpi(hwnd));
            let (close, detail) = with_window(hwnd, |v| {
                if std::mem::take(&mut v.close_down) {
                    return (contains(close_rect(client, dpi), p), None);
                }
                let detail = v.drag.take().and_then(|drag| {
                    (!drag.moved && !v.original && contains(v.viewport, p))
                        .then(|| label_at(v, p))
                        .flatten()
                });
                (false, detail)
            })
            .unwrap_or_default();
            if GetCapture() == hwnd {
                ReleaseCapture();
            }
            if close {
                close_user(hwnd);
            } else {
                redraw(hwnd);
                if let Some(text) = detail {
                    let title = wide("NioTranslate · Bản dịch đầy đủ");
                    MessageBoxW(hwnd, text.as_ptr(), title.as_ptr(), MB_OK);
                }
            }
            0
        }
        WM_CAPTURECHANGED | WM_CANCELMODE | WM_KILLFOCUS => {
            let changed = with_window(hwnd, |v| {
                v.drag = None;
                let was = std::mem::take(&mut v.close_down);
                if m == WM_KILLFOCUS {
                    std::mem::take(&mut v.close_focus) || was
                } else {
                    was
                }
            })
            .unwrap_or(false);
            if m == WM_CANCELMODE && GetCapture() == hwnd {
                ReleaseCapture();
            }
            if changed {
                redraw(hwnd);
            }
            0
        }
        _ => DefWindowProcW(hwnd, m, w, l),
    }
}

unsafe fn monitor_info(hwnd: HWND) -> Option<MONITORINFO> {
    let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..zeroed()
    };
    (GetMonitorInfoW(monitor, &mut mi) != 0).then_some(mi)
}

fn close_rect(r: RECT, dpi: u32) -> RECT {
    rect(
        (r.right - px(57, dpi)).max(r.left),
        r.top + px(10, dpi),
        (r.right - px(13, dpi)).max(r.left),
        r.top + px(40, dpi),
    )
}

fn chrome_hit(r: RECT, dpi: u32, p: POINT, maximized: bool) -> u32 {
    if !contains(r, p) {
        return HTNOWHERE;
    }
    if contains(close_rect(r, dpi), p) {
        return HTCLIENT;
    }
    if !maximized {
        let thickness = px(8, dpi);
        let left = p.x < r.left + thickness;
        let right = p.x >= r.right - thickness;
        let top = p.y < r.top + thickness;
        let bottom = p.y >= r.bottom - thickness;
        match (left, right, top, bottom) {
            (true, _, true, _) => return HTTOPLEFT,
            (_, true, true, _) => return HTTOPRIGHT,
            (true, _, _, true) => return HTBOTTOMLEFT,
            (_, true, _, true) => return HTBOTTOMRIGHT,
            (true, _, _, _) => return HTLEFT,
            (_, true, _, _) => return HTRIGHT,
            (_, _, true, _) => return HTTOP,
            (_, _, _, true) => return HTBOTTOM,
            _ => {}
        }
    }
    if p.y < r.top + px(49, dpi) {
        HTCAPTION
    } else {
        HTCLIENT
    }
}

unsafe fn sync_glass(hwnd: HWND) {
    let allowed = crate::glass_windows::allow_translucency();
    let changed = with_window(hwnd, |v| {
        let next = allowed && !v.glass_failed;
        let old = std::mem::replace(&mut v.glass, next);
        (old != next).then_some(next)
    })
    .flatten();
    if let Some(use_glass) = changed {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let bit = WS_EX_LAYERED as isize;
        SetWindowLongPtrW(
            hwnd,
            GWL_EXSTYLE,
            if use_glass { ex | bit } else { ex & !bit },
        );
        SetWindowPos(
            hwnd,
            null_mut(),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
        redraw(hwnd);
    }
}

fn apply_zoom(v: &mut Viewer, x: f64, y: f64, detents: f64) {
    if detents != 0.0 {
        v.fit = false;
        v.view = v.view.zoom(v.viewport, v.width, v.height, x, y, detents);
    }
}
fn resize(hwnd: HWND) {
    let next = unsafe { viewport_rect(client_rect(hwnd), window_dpi(hwnd)) };
    if rect_w(next) < 1 || rect_h(next) < 1 {
        return;
    }
    with_window(hwnd, |v| {
        if v.fit {
            v.view = View::fit(next, v.width, v.height);
        } else {
            let ((old_x, old_y), (new_x, new_y)) = (center(v.viewport), center(next));
            v.view.x += new_x - old_x;
            v.view.y += new_y - old_y;
            v.view = v.view.bounded(next, v.width, v.height);
        }
        v.viewport = next;
    });
    redraw(hwnd);
}
fn label_at(v: &Viewer, p: POINT) -> Option<Vec<u16>> {
    let raster = v.view.raster(v.width, v.height);
    let Status::Labels { labels, .. } = &v.status else {
        return None;
    };
    let label = labels.iter().rev().find(|label| {
        contains(
            mapped_rect(raster, label.geometry.rect, v.width, v.height),
            p,
        )
    })?;
    // Keep the complete string; the small overlay may require an explicit ellipsis.
    let mut text = label.text_w.clone();
    text.push(0);
    Some(text)
}

struct FrameBuffer {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    bits: *mut u8,
    len: usize,
}

impl FrameBuffer {
    unsafe fn new(width: i32, height: i32) -> Option<Self> {
        let pixels = (width as usize).checked_mul(height as usize)?;
        if width < 1 || height < 1 || pixels > 20_000_000 {
            return None;
        }
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return None;
        }
        let mut bmi: BITMAPINFO = zeroed();
        bmi.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..zeroed()
        };
        let mut bits = null_mut();
        let bitmap = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if bitmap.is_null() || bits.is_null() {
            if !bitmap.is_null() {
                DeleteObject(bitmap);
            }
            DeleteDC(dc);
            return None;
        }
        let previous = SelectObject(dc, bitmap);
        if previous.is_null() || previous as isize == -1 {
            DeleteObject(bitmap);
            DeleteDC(dc);
            return None;
        }
        let len = pixels * 4;
        let bits = bits.cast::<u8>();
        bits.write_bytes(0, len);
        Some(Self {
            dc,
            bitmap,
            previous,
            bits,
            len,
        })
    }
}
impl Drop for FrameBuffer {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

unsafe fn paint(hwnd: HWND) {
    let mut ps: PAINTSTRUCT = zeroed();
    let dc = BeginPaint(hwnd, &mut ps);
    if dc.is_null() {
        return;
    }
    let client = client_rect(hwnd);
    let dpi = window_dpi(hwnd);
    let (width, height) = (rect_w(client), rect_h(client));
    let glass = ACTIVE.with(|slot| {
        slot.borrow()
            .as_ref()
            .is_some_and(|v| v.hwnd == hwnd && v.glass)
    });
    let mut failed = false;
    if let Some(frame) = FrameBuffer::new(width, height) {
        let photo = render_parts(frame.dc, client, dpi, hwnd);
        // Flush GDI before inspecting/modifying the memory it shares with this thread.
        GdiFlush();
        let bits = std::slice::from_raw_parts_mut(frame.bits, frame.len);
        blend_shell(bits, client, dpi, photo, glass);
        if glass {
            let size = SIZE {
                cx: width,
                cy: height,
            };
            let origin = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            // Both picture and mask pixels are explicitly alpha 255. Never fade the HWND.
            failed = UpdateLayeredWindow(
                hwnd,
                null_mut(),
                null(),
                &size,
                frame.dc,
                &origin,
                0,
                &blend,
                ULW_ALPHA,
            ) == 0;
        } else {
            BitBlt(dc, 0, 0, width, height, frame.dc, 0, 0, SRCCOPY);
        }
    } else if width > 0 && height > 0 {
        if glass {
            failed = true;
        }
        fill(dc, client, BACK);
        render_parts(dc, client, dpi, hwnd);
    }
    EndPaint(hwnd, &ps);
    if failed {
        with_window(hwnd, |v| v.glass_failed = true);
        sync_glass(hwnd);
    }
}

unsafe fn render_parts(hdc: HDC, client: RECT, dpi: u32, hwnd: HWND) -> Option<RECT> {
    ACTIVE.with(|slot| {
        if let Some(v) = slot.borrow().as_ref().filter(|v| v.hwnd == hwnd) {
            paint_header(hdc, client, dpi, v);
            paint_view(hdc, client, dpi, v)
        } else {
            None
        }
    })
}

unsafe fn paint_header(hdc: HDC, client: RECT, dpi: u32, v: &Viewer) {
    let close = close_rect(client, dpi);
    let title = chrome_plates(client, dpi).title;
    let inset = title.left + px(8, dpi);
    let x2 = (title.right - px(8, dpi)).max(inset);
    let brand = wide("NioTranslate");
    let subtitle = wide("Ảnh đã chọn · Dịch màn hình");
    draw_text_weighted(
        hdc,
        &brand[..brand.len() - 1],
        rect(inset, px(7, dpi), x2, px(28, dpi)),
        px(17, dpi),
        600,
        SILVER,
        DT_VCENTER | DT_END_ELLIPSIS,
    );
    draw_text(
        hdc,
        &subtitle[..subtitle.len() - 1],
        rect(inset, px(27, dpi), x2, px(44, dpi)),
        px(13, dpi),
        MUTE,
        DT_VCENTER | DT_END_ELLIPSIS,
    );
    let close_mark: [u16; 1] = [0x00d7];
    draw_text(
        hdc,
        &close_mark,
        close,
        px(22, dpi),
        SILVER,
        DT_VCENTER | DT_CENTER,
    );
    if v.close_focus || v.close_down {
        let pen = CreatePen(PS_SOLID, px(1, dpi), BLUE);
        if !pen.is_null() {
            let previous = SelectObject(hdc, pen);
            let null_brush = GetStockObject(NULL_BRUSH);
            let prev_brush = SelectObject(hdc, null_brush);
            RoundRect(
                hdc,
                close.left,
                close.top,
                close.right,
                close.bottom,
                px(11, dpi),
                px(11, dpi),
            );
            if !prev_brush.is_null() {
                SelectObject(hdc, prev_brush);
            }
            if !previous.is_null() {
                SelectObject(hdc, previous);
            }
            DeleteObject(pen);
        }
    }
}

fn intersect(a: RECT, b: RECT) -> Option<RECT> {
    let r = rect(
        a.left.max(b.left),
        a.top.max(b.top),
        a.right.min(b.right),
        a.bottom.min(b.bottom),
    );
    (rect_w(r) > 0 && rect_h(r) > 0).then_some(r)
}

// Same premultiplied BGRA shell as the rail. The photograph is not a
// translucent layer: only a narrow antialiased boundary clips its corners.
#[derive(Clone, Copy)]
struct Rounded {
    bounds: RECT,
    radius: i32,
}

impl Rounded {
    fn new(bounds: RECT, radius: i32) -> Self {
        let radius = radius
            .min(rect_w(bounds) / 2)
            .min(rect_h(bounds) / 2)
            .max(0);
        Self { bounds, radius }
    }

    fn coverage(self, x: i32, y: i32) -> u8 {
        let r = self.bounds;
        if x < r.left || y < r.top || x >= r.right || y >= r.bottom {
            return 0;
        }
        let dx = self.radius - (x - r.left).min(r.right - 1 - x);
        let dy = self.radius - (y - r.top).min(r.bottom - 1 - y);
        if dx <= 0 || dy <= 0 {
            return 255;
        }
        let dx = dx as f32 - 0.5;
        let dy = dy as f32 - 0.5;
        ((self.radius as f32 + 0.5 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0) * 255.0).round()
            as u8
    }
}

fn bb_inset(r: RECT, x: i32, y: i32) -> RECT {
    rect(r.left + x, r.top + y, r.right - x, r.bottom - y)
}

fn scaled(value: u8, alpha: u8) -> u8 {
    ((u16::from(value) * u16::from(alpha) + 127) / 255) as u8
}

// Source-over with an incoming premultiplied BGRA pixel.
fn over(dst: &mut [u8; 4], src: [u8; 4]) {
    for (i, channel) in dst.iter_mut().enumerate() {
        *channel = src[i].saturating_add(scaled(*channel, 255 - src[3]));
    }
}

fn opaque_color(bgr: [u8; 3], alpha: u8) -> [u8; 4] {
    [
        scaled(bgr[0], alpha),
        scaled(bgr[1], alpha),
        scaled(bgr[2], alpha),
        alpha,
    ]
}

fn bgr(rgb: u32) -> [u8; 3] {
    [rgb as u8, (rgb >> 8) as u8, (rgb >> 16) as u8]
}

fn material_alpha(alpha: f32) -> u8 {
    (alpha.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn panel_pixel(row_phase: f32, glass: bool) -> [u8; 4] {
    if glass {
        let body = material::panel_body_at(row_phase);
        opaque_color(bgr(body.rgb), material_alpha(body.alpha))
    } else {
        opaque_color(bgr(material::panel_fallback_at(row_phase)), 255)
    }
}

fn blend_shell(pixels: &mut [u8], client: RECT, dpi: u32, photo: Option<RECT>, glass: bool) {
    let (width, height) = (rect_w(client), rect_h(client));
    if width < 1 || height < 1 || pixels.len() != width as usize * height as usize * 4 {
        return;
    }
    let chrome = chrome_plates(client, dpi);
    let plates = [
        Rounded::new(chrome.title, px(11, dpi)),
        Rounded::new(close_rect(client, dpi), px(9, dpi)),
        Rounded::new(chrome.status, px(9, dpi)),
        Rounded::new(chrome.hint, px(8, dpi)),
        Rounded::new(toggle_rect(client, dpi), px(9, dpi)),
    ];
    let radius = px(20, dpi);
    let rim = px(1, dpi);
    let shell = Rounded::new(client, radius);
    let inner = Rounded::new(bb_inset(client, rim, rim), (radius - rim).max(0));
    let photo = photo.map(|r| Rounded::new(r, px(13, dpi)));
    for (y, row) in pixels.chunks_exact_mut(width as usize * 4).enumerate() {
        let y = y as i32 + client.top;
        let local_y = y - client.top;
        let row_phase = local_y as f32 / height.max(1) as f32;
        let body = panel_pixel(row_phase, glass);
        let shared_rim = material::rail_rim_at(row_phase);
        let rim_bgr = bgr(shared_rim.rgb);
        let rim_alpha = material_alpha(shared_rim.alpha);
        let outside = if glass {
            [0; 4]
        } else {
            opaque_color(bgr(material::FALLBACK_BG_RGB), 255)
        };
        for (x, pixel) in row.chunks_exact_mut(4).enumerate() {
            let x = x as i32 + client.left;
            let outer = shell.coverage(x, y);
            if outer == 0 {
                pixel.copy_from_slice(&outside);
                continue;
            }
            let in_photo = photo.is_some_and(|m| contains(m.bounds, POINT { x, y }));
            let pic_alpha = photo.map_or(0, |m| m.coverage(x, y));
            if pic_alpha == 255 && outer == 255 {
                // Includes pure black picture pixels and the opaque translated labels.
                pixel[3] = 255;
                continue;
            }
            let foreground = [pixel[0], pixel[1], pixel[2]];
            let mut out = body;
            let ink_plate = plates.iter().map(|p| p.coverage(x, y)).max().unwrap_or(0);
            if ink_plate > 0 {
                over(
                    &mut out,
                    opaque_color(bgr(material::TEXT_WELL_RGB), scaled(166, ink_plate)),
                );
            }
            let edge = outer.saturating_sub(inner.coverage(x, y));
            if edge > 0 {
                // A short blue-silver glint follows the same contour instead of
                // a detached straight separator across the whole title bar.
                let left = x - client.left;
                let light = if local_y < px(16, dpi) && left >= px(14, dpi) && left < width / 2 {
                    let span = (width / 2).max(1) as f32;
                    let offset = left as f32 / span;
                    (32.0
                        * (1.0 - (offset - 0.24).abs() * 1.45).max(0.0)
                        * (1.0 - local_y as f32 / px(16, dpi) as f32)) as u8
                } else {
                    0
                };
                over(
                    &mut out,
                    opaque_color(rim_bgr, scaled(rim_alpha.saturating_add(light), edge)),
                );
            }
            if in_photo {
                // Outside the rounded photo shape, discarded rectangular GDI
                // pixels must never be reused as text/foreground.
                over(&mut out, opaque_color(foreground, pic_alpha));
            } else {
                // GDI text is painted on black. Its largest intensity is a
                // conservative premultiplied-coverage channel, not a color key.
                let a = foreground[0].max(foreground[1]).max(foreground[2]);
                over(&mut out, [foreground[0], foreground[1], foreground[2], a]);
            }
            if outer < 255 {
                for value in &mut out {
                    *value = scaled(*value, outer);
                }
                if !glass {
                    let mut fallback = outside;
                    over(&mut fallback, out);
                    out = fallback;
                }
            }
            pixel.copy_from_slice(&out);
        }
    }
}

unsafe fn paint_view(hdc: HDC, client: RECT, dpi: u32, v: &Viewer) -> Option<RECT> {
    let mut photo = None;
    let old = SaveDC(hdc);
    let vr = v.viewport;
    if old != 0 {
        IntersectClipRect(hdc, vr.left, vr.top, vr.right, vr.bottom);
        let raster = v.view.raster(v.width, v.height);
        let mut bmi: BITMAPINFO = zeroed();
        bmi.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: v.width as i32,
            biHeight: -(v.height as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..zeroed()
        };
        if v.view.scale < 1.0 {
            SetStretchBltMode(hdc, HALFTONE as i32);
            SetBrushOrgEx(hdc, 0, 0, null_mut());
        } else {
            SetStretchBltMode(hdc, COLORONCOLOR as i32);
        }
        let lines = StretchDIBits(
            hdc,
            raster.left,
            raster.top,
            rect_w(raster),
            rect_h(raster),
            0,
            0,
            v.width as i32,
            v.height as i32,
            v.bgra.as_ptr().cast(),
            &bmi,
            DIB_RGB_COLORS,
            SRCCOPY,
        );
        if lines == 0 || lines == -1 {
            let text: Vec<u16> = "Windows không vẽ được ảnh xem trước."
                .encode_utf16()
                .collect();
            draw_text(hdc, &text, vr, px(16, dpi), SILVER, DT_CENTER | DT_VCENTER);
        } else {
            photo = intersect(raster, vr);
        }
        if photo.is_some() && !v.original {
            if let Status::Labels { labels, .. } = &v.status {
                for label in labels {
                    let cell = mapped_rect(raster, label.geometry.rect, v.width, v.height);
                    if overlap(cell, vr) {
                        paint_label(hdc, label, cell, dpi);
                    }
                }
            }
        }
        if !v.original {
            if let Status::Error(reason) = &v.status {
                if paint_error_card(hdc, vr, dpi, reason) { photo = Some(vr); }
            }
        }
        RestoreDC(hdc, old);
    }
    paint_footer(hdc, client, dpi, v);
    photo
}

/// On failure, the translation layer shows a real paragraph. The original
/// image remains available via the ordinary image toggle. F2 always opens the
/// entire reason, even if the viewport or font cannot fit it.
unsafe fn paint_error_card(hdc: HDC, viewport: RECT, dpi: u32, reason: &str) -> bool {
    if rect_w(viewport) < 1 || rect_h(viewport) < 1 { return false; }
    let text = format!("Chưa có bản dịch:\n{reason}");
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut area = bb_inset(viewport, px(14, dpi), px(12, dpi));
    if rect_w(area) < 1 || rect_h(area) < 1 { return false; }
    fill(hdc, viewport, BACK);
    let face = font(px(15, dpi), 400);
    let previous = if face.is_null() { std::ptr::null_mut() } else { SelectObject(hdc, face) };
    SetBkMode(hdc, TRANSPARENT as i32);
    SetTextColor(hdc, SILVER);
    let flags = DT_NOPREFIX | DT_WORDBREAK | DT_EDITCONTROL;
    let mut measure = area;
    let height = DrawTextW(hdc, units.as_ptr(), units.len() as i32, &mut measure, flags | DT_CALCRECT);
    if height > 0 && height <= rect_h(area) && rect_w(measure) <= rect_w(area) {
        DrawTextW(hdc, units.as_ptr(), units.len() as i32, &mut area, flags);
    } else {
        let hint: Vec<u16> = "Nhấn F2 để xem toàn bộ thông báo.".encode_utf16().collect();
        DrawTextW(hdc, hint.as_ptr(), hint.len() as i32, &mut area, flags);
    }
    if !previous.is_null() && previous as isize != -1 { SelectObject(hdc, previous); }
    if !face.is_null() { DeleteObject(face); }
    true
}

fn label_area(cell: RECT, dpi: u32) -> Option<RECT> {
    let pad = (rect_h(cell) / 10)
        .clamp(0, px(3, dpi))
        .min(rect_w(cell) / 6);
    let area = rect(cell.left + pad, cell.top, cell.right - pad, cell.bottom);
    let min = px(MIN_LABEL_DIP, dpi);
    (rect_w(area) >= min && rect_h(area) >= min).then_some(area)
}

unsafe fn paint_label(hdc: HDC, label: &Label, cell: RECT, dpi: u32) {
    let Some(area) = label_area(cell, dpi) else {
        return;
    };
    let min = px(MIN_LABEL_DIP, dpi);
    let old = SaveDC(hdc);
    if old == 0 {
        return;
    }
    IntersectClipRect(hdc, cell.left, cell.top, cell.right, cell.bottom);
    SetBkMode(hdc, TRANSPARENT as i32);
    SetTextColor(hdc, label.ink);
    let mut size = (rect_h(cell) * 3 / 4).min(px(72, dpi)).max(min);
    let wrap = DT_NOPREFIX | DT_WORDBREAK | DT_EDITCONTROL;
    loop {
        let font = font(size, 500);
        let mut shown = false;
        if !font.is_null() {
            let previous = SelectObject(hdc, font);
            if !previous.is_null() && previous as isize != -1 {
                let mut measured = area;
                let height = DrawTextW(
                    hdc,
                    label.text_w.as_ptr(),
                    label.text_w.len() as i32,
                    &mut measured,
                    wrap | DT_CALCRECT,
                );
                if height > 0
                    && rect_w(measured) <= rect_w(area)
                    && rect_h(measured) <= rect_h(area)
                {
                    let mut place = area;
                    place.top += (rect_h(area) - rect_h(measured)) / 2;
                    fill(hdc, cell, label.paper);
                    DrawTextW(
                        hdc,
                        label.text_w.as_ptr(),
                        label.text_w.len() as i32,
                        &mut place,
                        wrap,
                    );
                    shown = true;
                } else if size == min {
                    // Keep source pixels unless even a visible ellipsis fits. Every
                    // label can be clicked for the entire translated text.
                    let ellipsis: [u16; 1] = [0x2026];
                    let mut extent: SIZE = zeroed();
                    if GetTextExtentPoint32W(hdc, ellipsis.as_ptr(), 1, &mut extent) != 0
                        && extent.cx > 0
                        && extent.cy > 0
                        && extent.cx <= rect_w(area)
                        && extent.cy <= rect_h(area)
                    {
                        let mut overflow = area;
                        fill(hdc, cell, label.paper);
                        DrawTextW(
                            hdc,
                            label.text_w.as_ptr(),
                            label.text_w.len() as i32,
                            &mut overflow,
                            DT_NOPREFIX | DT_SINGLELINE | DT_END_ELLIPSIS | DT_VCENTER,
                        );
                        shown = true;
                    }
                }
                SelectObject(hdc, previous);
            }
            DeleteObject(font);
        }
        if shown || size <= min {
            break;
        }
        size = (size - (size / 5).max(1)).max(min);
    }
    RestoreDC(hdc, old);
}

unsafe fn paint_footer(hdc: HDC, client: RECT, dpi: u32, v: &Viewer) {
    let chrome = chrome_plates(client, dpi);
    let scale = (v.view.scale * 100.0).round() as u32;
    let summary = match &v.status {
        Status::Loading => "Đang nhận dạng và dịch…".into(),
        Status::Error(_) => "Chưa có bản dịch · F2: chi tiết".into(),
        Status::Labels { labels, omitted: 0 } if labels.is_empty() => {
            "Không có vùng cần chèn bản dịch.".into()
        }
        Status::Labels { labels, omitted: 0 } => {
            format!("Đã dịch {} vùng · Phóng to để xem chữ nhỏ.", labels.len())
        }
        Status::Labels { labels, omitted } => {
            format!("Đã dịch {} vùng · Giữ nguyên {omitted} vùng.", labels.len())
        }
    };
    let toggle = toggle_rect(client, dpi);
    let primary = bb_inset(chrome.status, px(8, dpi), px(1, dpi));
    let hint = bb_inset(chrome.hint, px(8, dpi), px(1, dpi));
    let toggle_text = if v.original {
        "Hiện bản dịch"
    } else {
        "Hiện ảnh gốc"
    };

    for (text, r, size, color, flags) in [
        (
            summary.as_str(),
            primary,
            15,
            SILVER,
            DT_END_ELLIPSIS | DT_VCENTER,
        ),
        (toggle_text, toggle, 14, BLUE, DT_CENTER | DT_VCENTER),
    ] {
        let utf16: Vec<_> = text.encode_utf16().collect();
        draw_text(hdc, &utf16, r, px(size, dpi), color, flags);
    }
    let controls: Vec<_> =
        format!("{scale}%  ·  Cuộn để phóng  ·  Kéo để di chuyển  ·  Space đổi lớp  ·  Esc đóng")
            .encode_utf16()
            .collect();
    draw_text(
        hdc,
        &controls,
        hint,
        px(13, dpi),
        MUTE,
        DT_END_ELLIPSIS | DT_VCENTER,
    );
}
unsafe fn font(height: i32, weight: i32) -> HFONT {
    let face = wide(material::ui_face());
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
        ANTIALIASED_QUALITY as u32,
        0,
        face.as_ptr(),
    )
}
unsafe fn draw_text(hdc: HDC, text: &[u16], r: RECT, size: i32, ink: u32, flags: u32) {
    draw_text_weighted(hdc, text, r, size, 400, ink, flags);
}

unsafe fn draw_text_weighted(
    hdc: HDC,
    text: &[u16],
    mut r: RECT,
    size: i32,
    weight: i32,
    ink: u32,
    flags: u32,
) {
    if text.is_empty() || rect_w(r) < 1 || rect_h(r) < 1 {
        return;
    }
    let font = font(size, weight);
    let previous = if !font.is_null() {
        SelectObject(hdc, font)
    } else {
        null_mut()
    };
    SetBkMode(hdc, TRANSPARENT as i32);
    SetTextColor(hdc, ink);
    DrawTextW(
        hdc,
        text.as_ptr(),
        text.len() as i32,
        &mut r,
        DT_NOPREFIX | DT_SINGLELINE | flags,
    );
    if !previous.is_null() && previous as isize != -1 {
        SelectObject(hdc, previous);
    }
    if !font.is_null() {
        DeleteObject(font);
    }
}
unsafe fn fill(hdc: HDC, r: RECT, color: u32) {
    if rect_w(r) < 1 || rect_h(r) < 1 {
        return;
    }
    let brush = CreateSolidBrush(color);
    if !brush.is_null() {
        FillRect(hdc, &r, brush);
        DeleteObject(brush);
    }
}
fn palette(raster: &[u8], width: u32, r: RECT) -> (u32, u32) {
    let mut lum = 0_u32;
    let mut samples = 0_u32;
    for i in 0..=8 {
        let x = r.left + (r.right - r.left - 1) * i / 8;
        let y = r.top + (r.bottom - r.top - 1) * i / 8;
        for (x, y) in [(x, r.top), (x, r.bottom - 1), (r.left, y), (r.right - 1, y)] {
            let p = (y as usize * width as usize + x as usize) * 4;
            // Top-down, packed BGRA.
            lum += (54 * raster[p + 2] as u32 + 183 * raster[p + 1] as u32 + 19 * raster[p] as u32)
                / 256;
            samples += 1;
        }
    }
    if lum / samples >= 140 {
        (
            material::colorref(material::LIGHT_PAPER_RGB),
            material::colorref(material::LIGHT_PAPER_INK_RGB),
        )
    } else {
        (
            material::colorref(material::DARK_PAPER_RGB),
            material::colorref(material::DARK_PAPER_INK_RGB),
        )
    }
}
fn valid_bitmap(w: u32, h: u32, len: usize) -> bool {
    if !(4..=MAX_SIDE).contains(&w) || !(4..=MAX_SIDE).contains(&h) {
        return false;
    }
    let pixels = w as usize * h as usize;
    pixels <= MAX_PIXELS && len == pixels * 4
}
fn valid_label_rect(r: RECT, width: u32, height: u32) -> bool {
    r.left >= 0
        && r.top >= 0
        && r.right > r.left
        && r.bottom > r.top
        && r.right <= width as i32
        && r.bottom <= height as i32
}
fn mapped_rect(raster: RECT, local: RECT, width: u32, height: u32) -> RECT {
    // Same integer image target as StretchDIBits: anchoring to the exact scaled
    // raster extents prevents a one-pixel mismatch as independent floats round.
    let map = |value: i32, min: i32, extent: i32, source: u32| {
        min + ((i64::from(value) * i64::from(extent) + i64::from(source) / 2) / i64::from(source))
            as i32
    };
    rect(
        map(local.left, raster.left, rect_w(raster), width),
        map(local.top, raster.top, rect_h(raster), height),
        map(local.right, raster.left, rect_w(raster), width),
        map(local.bottom, raster.top, rect_h(raster), height),
    )
}
unsafe fn client_rect(hwnd: HWND) -> RECT {
    let mut r: RECT = zeroed();
    GetClientRect(hwnd, &mut r);
    r
}
unsafe fn window_dpi(hwnd: HWND) -> u32 {
    let dpi = GetDpiForWindow(hwnd);
    if dpi == 0 {
        96
    } else {
        dpi
    }
}
fn viewport_rect(client: RECT, dpi: u32) -> RECT {
    let pad = px(14, dpi);
    rect(
        pad,
        px(53, dpi),
        (client.right - pad).max(pad),
        (client.bottom - footer_h(dpi) - pad).max(px(53, dpi)),
    )
}
fn toggle_rect(client: RECT, dpi: u32) -> RECT {
    let top = (client.bottom - footer_h(dpi) + px(5, dpi)).max(0);
    rect(
        (client.right - px(148, dpi)).max(0),
        top,
        client.right - px(21, dpi),
        top + px(25, dpi),
    )
}
fn footer_h(dpi: u32) -> i32 {
    px(56, dpi)
}
struct ChromePlates {
    title: RECT,
    status: RECT,
    hint: RECT,
}

fn chrome_plates(client: RECT, dpi: u32) -> ChromePlates {
    let x = client.left + px(14, dpi);
    let f = (client.bottom - footer_h(dpi)).max(client.top);
    let right = (client.right - px(14, dpi)).max(x);
    let title_right = (close_rect(client, dpi).left - px(6, dpi)).clamp(x, right);
    let status_right = (toggle_rect(client, dpi).left - px(5, dpi)).clamp(x, right);
    ChromePlates {
        title: rect(
            x,
            client.top + px(4, dpi),
            title_right.min(x + px(232, dpi)),
            client.top + px(46, dpi),
        ),
        status: rect(
            x,
            f + px(1, dpi),
            status_right.min(x + px(378, dpi)),
            f + px(26, dpi),
        ),
        hint: rect(
            x,
            f + px(29, dpi),
            right.min(x + px(490, dpi)),
            (client.bottom - px(8, dpi)).max(f + px(29, dpi)),
        ),
    }
}

fn px(logical: i32, dpi: u32) -> i32 {
    ((i64::from(logical) * i64::from(dpi.clamp(48, 768)) + 48) / 96).max(1) as i32
}
fn signed_hi(word: usize) -> i16 {
    ((word >> 16) & 0xffff) as u16 as i16
}
fn unpack_point(l: LPARAM) -> POINT {
    POINT {
        x: (l & 0xffff) as u16 as i16 as i32,
        y: i32::from(signed_hi(l as usize)),
    }
}
fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
    RECT {
        left,
        top,
        right,
        bottom,
    }
}
fn rect_w(r: RECT) -> i32 {
    r.right.saturating_sub(r.left).max(0)
}
fn rect_h(r: RECT) -> i32 {
    r.bottom.saturating_sub(r.top).max(0)
}
fn center(r: RECT) -> (f64, f64) {
    (
        (f64::from(r.left) + f64::from(r.right)) / 2.0,
        (f64::from(r.top) + f64::from(r.bottom)) / 2.0,
    )
}
fn contains(r: RECT, p: POINT) -> bool {
    r.left <= p.x && p.x < r.right && r.top <= p.y && p.y < r.bottom
}
fn overlap(a: RECT, b: RECT) -> bool {
    a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_viewer_uses_shared_glass_pixels_and_font_family() {
        let client = rect(0, 0, 640, 400);
        for glass in [false, true] {
            let mut pixels = vec![0; 640 * 400 * 4];
            blend_shell(&mut pixels, client, 96, None, glass);
            for y in [73usize, 141, 200, 302] {
                let i = (y * 640 + 310) * 4;
                let phase = y as f32 / 400.0;
                let expected = if glass {
                    let role = material::panel_body_at(phase);
                    let alpha = material_alpha(role.alpha);
                    assert!((1..255).contains(&alpha));
                    opaque_color(bgr(role.rgb), alpha)
                } else {
                    opaque_color(bgr(material::panel_fallback_at(phase)), 255)
                };
                assert_eq!(&pixels[i..i + 4], &expected);
            }
        }
        assert!(matches!(
            material::ui_face(),
            "Segoe UI Variable Text" | "Segoe UI"
        ));
        assert_eq!(bgr(0x123456), [0x56, 0x34, 0x12]);
    }

    #[test]
    fn custom_glass_preserves_capture_alpha_and_legible_chrome_plates() {
        let client = rect(0, 0, 600, 392);
        let photo = rect(120, 85, 490, 308);
        let mut pixels = vec![0; 600 * 392 * 4];
        let index = |x: usize, y: usize| (y * 600 + x) * 4;
        pixels[index(190, 130)..index(190, 130) + 4].copy_from_slice(&[93, 31, 18, 0]);
        blend_shell(&mut pixels, client, 96, Some(photo), true);
        let get = |x, y| &pixels[index(x, y)..index(x, y) + 4];
        assert_eq!(get(0, 0), &[0, 0, 0, 0]);
        assert!((1..255).contains(&get(90, 100)[3]));
        assert_eq!(get(191, 130), &[0, 0, 0, 255]);
        assert_eq!(get(190, 130), &[93, 31, 18, 255]);
        // Scrims improve contrast, never a hard full-width opaque slab.
        assert!((180..255).contains(&get(30, 28)[3]));
        assert!((180..255).contains(&get(50, 350)[3]));
        // Different rows can have different shared gradient alpha, but the
        // wide gap near the footer must be plain shell, not a detached plate.
        assert_eq!(get(430, 350), &panel_pixel(350.0 / 392.0, true));
        assert_eq!(get(535, 180), &panel_pixel(180.0 / 392.0, true));
        assert!(get(120, 85)[3] < 255);
        assert_eq!(get(140, 100)[3], 255);
        assert!(pixels
            .chunks_exact(4)
            .all(|p| p[..3].iter().all(|&c| c <= p[3])));
        pixels.fill(0);
        blend_shell(&mut pixels, client, 96, Some(photo), false);
        assert!(pixels.chunks_exact(4).all(|p| p[3] == 255));
    }

    #[test]
    fn clipped_picture_corners_do_not_leak_square_photo_or_fade_picture_interior() {
        let client = rect(0, 0, 410, 290);
        let index = |x: usize, y: usize| (y * 410 + x) * 4;
        for dpi in [96, 120, 144, 192] {
            let photo = rect(62, 81, 349, 206);
            let mut baseline = vec![0; 410 * 290 * 4];
            let mut source = baseline.clone();
            for y in 81..206 {
                for x in 62..349 {
                    let i = index(x, y);
                    source[i..i + 4].copy_from_slice(&[223, 55, 137, 17]);
                }
            }
            blend_shell(&mut baseline, client, dpi, None, true);
            blend_shell(&mut source, client, dpi, Some(photo), true);
            let corner = index(62, 81);
            let middle = index(210, 130);
            assert_eq!(&source[corner..corner + 4], &baseline[corner..corner + 4]);
            assert_eq!(&source[middle..middle + 4], &[223, 55, 137, 255]);
            assert!(source
                .chunks_exact(4)
                .all(|p| p[..3].iter().all(|c| *c <= p[3])));
        }
    }

    #[test]
    fn client_close_never_overlaps_drag_or_resize() {
        let r = rect(0, 0, 600, 480);
        for dpi in [96, 120, 144, 192] {
            let x = close_rect(r, dpi);
            let p = POINT {
                x: (x.left + x.right) / 2,
                y: (x.top + x.bottom) / 2,
            };
            assert_eq!(chrome_hit(r, dpi, p, false), HTCLIENT);
            assert_eq!(chrome_hit(r, dpi, POINT { x: 2, y: 2 }, false), HTTOPLEFT);
            assert_eq!(
                chrome_hit(r, dpi, POINT { x: 598, y: 478 }, false),
                HTBOTTOMRIGHT
            );
            assert_eq!(
                chrome_hit(
                    r,
                    dpi,
                    POINT {
                        x: 180,
                        y: px(22, dpi)
                    },
                    false
                ),
                HTCAPTION
            );
            assert_eq!(
                chrome_hit(
                    r,
                    dpi,
                    POINT {
                        x: 180,
                        y: px(75, dpi)
                    },
                    false
                ),
                HTCLIENT
            );
            assert_eq!(chrome_hit(r, dpi, POINT { x: 2, y: 2 }, true), HTCAPTION);
        }
    }

    #[test]
    fn closed_and_superseded_generations_cannot_replace_image_overlays() {
        show_error(9, "Phản hồi cũ");
        assert!(!is_visible(9));
        let viewport = rect(0, 0, 128, 80);
        ACTIVE.with(|slot| {
            *slot.borrow_mut() = Some(Viewer {
                id: 10,
                hwnd: null_mut(),
                width: 4,
                height: 4,
                bgra: Arc::new(vec![255; 4 * 4 * 4]),
                close_callback: |_| panic!("ignored"),
                status: Status::Loading,
                viewport,
                view: View::fit(viewport, 4, 4),
                fit: true,
                original: false,
                glass: false,
                glass_failed: false,
                close_down: false,
                close_focus: false,
                drag: None,
            });
        });
        show_labels(
            9,
            vec![OverlayLabel {
                rect: rect(0, 0, 4, 4),
                text: "Kết quả cũ".into(),
            }],
            0,
        );
        assert!(is_visible(10));
        ACTIVE.with(|slot| {
            assert!(matches!(
                slot.borrow().as_ref().map(|v| &v.status),
                Some(Status::Loading)
            ));
        });
        show_labels(
            10,
            vec![OverlayLabel {
                rect: rect(0, 0, 4, 4),
                text: "Kết quả mới".into(),
            }],
            0,
        );
        ACTIVE.with(|slot| {
            let mut slot = slot.borrow_mut();
            let current = slot.take().unwrap();
            let Status::Labels { labels, omitted: 0 } = current.status else {
                panic!("current update lost")
            };
            assert_eq!(labels[0].geometry.text, "Kết quả mới");
        });
        show_error(10, "Đến sau khi đóng");
        assert!(!is_visible(10));
    }

    #[test]
    fn signed_wheel_points_and_high_resolution_delta() {
        let p = unpack_point(
            ((u16::from_ne_bytes((-200_i16).to_ne_bytes()) as u32) << 16 | 64986) as isize,
        );
        assert_eq!((p.x, p.y), (-550, -200));
        assert_eq!(signed_hi(0xffc4_0000), -60);
    }
    #[test]
    fn zoom_keeps_preview_pixel_under_pointer_with_reversible_steps() {
        let viewport = rect(8, 8, 900, 650);
        let v = View::fit(viewport, 810, 620);
        let pointer = (396.25, 392.75);
        let before = v.at(pointer.0, pointer.1);
        let v2 = v.zoom(viewport, 810, 620, pointer.0, pointer.1, 0.5);
        let after = v2.at(pointer.0, pointer.1);
        assert!((before.0 - after.0).abs() < 1e-9 && (before.1 - after.1).abs() < 1e-9);
        let v3 = v2.zoom(viewport, 810, 620, pointer.0, pointer.1, -0.5);
        assert!((v3.x - v.x).abs() < 1e-9 && (v3.y - v.y).abs() < 1e-9);
    }
    #[test]
    fn image_and_labels_share_exact_integer_dest_edges_and_seams() {
        let raster = View {
            scale: 1.75,
            x: -13.3,
            y: 12.5,
        }
        .raster(367, 229);
        let mapped = mapped_rect(raster, rect(0, 0, 367, 229), 367, 229);
        assert_eq!(
            (mapped.left, mapped.top, mapped.right, mapped.bottom),
            (raster.left, raster.top, raster.right, raster.bottom)
        );
        let a = mapped_rect(raster, rect(25, 50, 210, 90), 367, 229);
        let b = mapped_rect(raster, rect(210, 50, 280, 90), 367, 229);
        assert_eq!((a.right, a.top, a.bottom), (b.left, b.top, b.bottom));
    }
    #[test]
    fn zoom_limits_and_pan_never_lose_entire_image() {
        let vp = rect(0, 0, 800, 600);
        let v = View::fit(vp, 2000, 1000);
        assert_eq!(v.zoom(vp, 2000, 1000, 0.0, 0.0, 100.0).scale, 8.0);
        let tiny = v.zoom(vp, 2000, 1000, 800.0, 600.0, -100.0);
        assert_eq!(tiny.scale, 0.2);
        let swung = View {
            scale: tiny.scale,
            x: 1e6,
            y: -1e6,
        }
        .bounded(vp, 2000, 1000);
        assert!(overlap(swung.raster(2000, 1000), vp));
    }
    #[test]
    fn capture_guards_validate_length_bounds_and_half_open_labels() {
        assert!(valid_bitmap(16, 7, 16 * 7 * 4));
        assert!(!valid_bitmap(16, 7, 16 * 7 * 4 + 1));
        assert!(!valid_bitmap(4096, 4096, 4096 * 4096 * 4));
        assert!(valid_label_rect(rect(0, 0, 16, 7), 16, 7));
        assert!(!valid_label_rect(rect(0, 0, 17, 7), 16, 7));
        assert!(!valid_label_rect(rect(-1, 0, 2, 7), 16, 7));
        assert!(!valid_label_rect(rect(0, 0, 0, 7), 16, 7));
    }
    #[test]
    fn tiny_masks_that_cannot_fit_text_leave_source_available() {
        // Nominal 11 px width would pass an outer size check, but not after padding.
        assert!(label_area(rect(0, 0, 11, 17), 96).is_none());
        assert!(label_area(rect(0, 0, 20, 10), 96).is_none());
        assert!(label_area(rect(0, 0, 18, 19), 144).is_none());
        let area = label_area(rect(10, 20, 23, 33), 96).unwrap();
        assert_eq!(
            (area.left, area.top, area.right, area.bottom),
            (11, 20, 22, 33)
        );
    }

    #[test]
    fn perimeter_palette_respects_original_local_light_or_dark_bg() {
        let bright = vec![239; 4 * 4 * 4];
        let dark = vec![22; 4 * 4 * 4];
        assert_eq!(
            palette(&bright, 4, rect(0, 0, 4, 4)),
            (
                material::colorref(material::LIGHT_PAPER_RGB),
                material::colorref(material::LIGHT_PAPER_INK_RGB)
            )
        );
        assert_eq!(
            palette(&dark, 4, rect(0, 0, 4, 4)),
            (
                material::colorref(material::DARK_PAPER_RGB),
                material::colorref(material::DARK_PAPER_INK_RGB)
            )
        );
    }
}
