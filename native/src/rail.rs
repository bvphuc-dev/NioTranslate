//! Win32 rail: one captionless layered surface, no hooks or browser runtime.
#[path = "rail_render.rs"]
mod renderer;

use renderer::{dpi_in_range, hit, render, Pixels, Visual, FIRST_ACTION, LAST_ACTION};
use std::{
    cell::Cell,
    mem::size_of,
    ptr::{copy_nonoverlapping, null_mut},
    time::{Duration, Instant},
};
use windows::{
    core::{w, Error, Result},
    Win32::{
        Foundation::{
            COLORREF, E_FAIL, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
        },
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            HiDpi::GetDpiForWindow,
            Input::KeyboardAndMouse::{
                GetKeyState, SetFocus, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_SHIFT, VK_SPACE, VK_TAB,
                VK_UP,
            },
            WindowsAndMessaging::*,
        },
    },
};

const OPEN_DWELL: Duration = Duration::from_millis(140);
const EXIT_GRACE: Duration = Duration::from_millis(420);

#[derive(Clone, Copy, Default, Eq, PartialEq)]
enum Mode {
    #[default]
    Hidden,
    Hover,
    Manual,
}

#[derive(Clone, Copy, Default)]
struct Edge {
    since: Option<Instant>,
    require_departure: bool,
}
impl Edge {
    fn dismiss(&mut self) {
        self.since = None;
        self.require_departure = true;
    }
    fn update(&mut self, near: bool, now: Instant) -> bool {
        if !near {
            self.since = None;
            self.require_departure = false;
            return false;
        }
        if self.require_departure {
            return false;
        }
        now.duration_since(*self.since.get_or_insert(now)) >= OPEN_DWELL
    }
}

#[derive(Clone, Copy, Default)]
struct State {
    hwnd: HWND,
    mode: Mode,
    dpi: u32,
    visual: Visual,
    edge: Edge,
    outside_since: Option<Instant>,
    last_pointer: Option<(i32, i32)>,
}

thread_local! {
    static STATE: Cell<State> = Cell::new(State::default());
}

fn state() -> State {
    STATE.with(Cell::get)
}
fn change(f: impl FnOnce(&mut State)) {
    let mut s = state();
    f(&mut s);
    STATE.with(|v| v.set(s));
}

struct Dib(HBITMAP);
impl Drop for Dib {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(HGDIOBJ(self.0 .0));
        }
    }
}
struct MemoryDc(HDC);
impl Drop for MemoryDc {
    fn drop(&mut self) {
        if !self.0 .0.is_null() {
            unsafe {
                let _ = DeleteDC(self.0);
            }
        }
    }
}

fn fault(message: &str) -> Error {
    Error::new(E_FAIL, message)
}

fn work_area(monitor: HMONITOR) -> Result<RECT> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe { GetMonitorInfoW(monitor, &mut info) }.ok()?;
    Ok(info.rcWork)
}

fn mouse_point() -> Result<POINT> {
    let mut pt = POINT::default();
    unsafe { GetCursorPos(&mut pt) }?;
    Ok(pt)
}

fn work_at(pt: POINT) -> Result<RECT> {
    work_area(unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) })
}

fn near_edge(pt: POINT, work: RECT) -> bool {
    let height = work.bottom - work.top;
    let center = work.top + height / 2;
    let reach = (height / 8).clamp(85, 170);
    pt.x >= work.right - 3 && pt.x < work.right && pt.y.abs_diff(center) <= reach as u32
}

fn upload(hwnd: HWND, bitmap: &Pixels, position: Option<POINT>) -> Result<()> {
    let size = SIZE {
        cx: bitmap.width,
        cy: bitmap.height,
    };
    let header = BITMAPINFOHEADER {
        biSize: size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: size.cx,
        biHeight: -size.cy,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        ..Default::default()
    };
    let bmi = BITMAPINFO {
        bmiHeader: header,
        ..Default::default()
    };
    let mut bits = null_mut();
    unsafe {
        let dc = MemoryDc(CreateCompatibleDC(None));
        if dc.0 .0.is_null() {
            return Err(fault("Cannot create rail memory DC"));
        }
        let dib = Dib(CreateDIBSection(
            Some(dc.0),
            &bmi,
            DIB_RGB_COLORS,
            &mut bits,
            None,
            0,
        )?);
        if bits.is_null() {
            return Err(fault("Cannot access rail DIB pixels"));
        }
        let pixel_bytes = size.cx as usize * size.cy as usize * 4;
        if bitmap.bgra.len() != pixel_bytes {
            return Err(fault("Unexpected rail frame size"));
        }
        copy_nonoverlapping(bitmap.bgra.as_ptr(), bits.cast::<u8>(), pixel_bytes);
        let previous = SelectObject(dc.0, HGDIOBJ(dib.0 .0));
        if previous.0.is_null() || previous.0 as isize == -1 {
            return Err(fault("Cannot select rail DIB"));
        }
        let origin = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let result = UpdateLayeredWindow(
            hwnd,
            None,
            position.as_ref().map(|p| p as *const _),
            Some(&size),
            Some(dc.0),
            Some(&origin),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        );
        let restored = SelectObject(dc.0, previous);
        if restored.0.is_null() || restored.0 as isize == -1 {
            // If restoration failed, destroy the DC before releasing its selected bitmap.
            drop(dc);
            drop(dib);
        }
        result
    }
}

fn dock_position(work: RECT, width: i32, height: i32) -> POINT {
    POINT {
        x: (work.right - width).max(work.left),
        y: work.top + ((work.bottom - work.top - height) / 2).max(0),
    }
}

fn draw(hwnd: HWND, dpi: u32, dock: Option<RECT>) -> Result<()> {
    let bitmap = render(dpi, state().visual)?;
    let position = dock.map(|work| dock_position(work, bitmap.width, bitmap.height));
    upload(hwnd, &bitmap, position)?;
    change(|s| s.dpi = dpi_in_range(dpi));
    Ok(())
}

pub fn init() -> std::result::Result<(), String> {
    create().map_err(|error| error.to_string())
}

fn create() -> Result<()> {
    if !state().hwnd.0.is_null() {
        return Ok(());
    }
    unsafe {
        let instance = HINSTANCE(GetModuleHandleW(None)?.0);
        let name = w!("NioTranslateRustNativeRail");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: name,
            ..Default::default()
        };
        if RegisterClassW(&wc) == 0 {
            return Err(Error::from_thread());
        }
        let work = work_at(mouse_point()?)?;
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            name,
            w!("NioTranslate"),
            WS_POPUP,
            work.right - 4,
            work.top + (work.bottom - work.top) / 2,
            1,
            1,
            None,
            None,
            Some(instance),
            None,
        )?;
        change(|s| {
            s.hwnd = hwnd;
            s.dpi = dpi_in_range(GetDpiForWindow(hwnd));
        });
        Ok(())
    }
}

fn show_on(pt: POINT, mode: Mode) -> Result<()> {
    create()?;
    let hwnd = state().hwnd;
    let work = work_at(pt)?;
    unsafe {
        // The HWND chooses the correct monitor's DPI before we allocate/upload its first frame.
        SetWindowPos(
            hwnd,
            None,
            work.right - 4,
            work.top + (work.bottom - work.top) / 2,
            1,
            1,
            SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER,
        )?;
        let dpi = dpi_in_range(GetDpiForWindow(hwnd));
        change(|s| {
            s.visual = Visual::default();
            s.outside_since = None;
            s.last_pointer = Some((pt.x, pt.y));
        });
        draw(hwnd, dpi, Some(work))?;
        change(|s| {
            s.mode = mode;
            s.edge.since = None;
        });
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        if mode == Mode::Manual && SetForegroundWindow(hwnd).as_bool() {
            let _ = SetFocus(Some(hwnd));
        }
    }
    Ok(())
}

pub fn dismiss() {
    let hwnd = state().hwnd;
    change(|s| {
        s.mode = Mode::Hidden;
        s.visual = Visual::default();
        s.outside_since = None;
        s.edge.dismiss();
    });
    if !hwnd.0.is_null() {
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
}

fn repaint() {
    let s = state();
    if s.mode != Mode::Hidden {
        if let Err(error) = draw(s.hwnd, s.dpi, None) {
            eprintln!("NioTranslate rail paint failed: {error}");
            dismiss();
        }
    }
}

pub fn show() {
    if state().mode != Mode::Hidden {
        return;
    }
    if let Err(error) = mouse_point().and_then(|pt| show_on(pt, Mode::Manual)) {
        eprintln!("NioTranslate rail did not show: {error}");
        dismiss();
    }
}

pub fn toggle() {
    if state().mode == Mode::Hidden {
        show();
    } else {
        dismiss();
    }
}

pub fn tick() {
    let s = state();
    if s.hwnd.0.is_null() {
        return;
    }
    let Ok(pt) = mouse_point() else {
        return;
    };
    let now = Instant::now();
    if s.mode == Mode::Hidden {
        let mut edge = s.edge;
        if let Ok(work) = work_at(pt) {
            let open = edge.update(near_edge(pt, work), now);
            change(|s| s.edge = edge);
            if open {
                if let Err(error) = show_on(pt, Mode::Hover) {
                    eprintln!("NioTranslate edge rail did not show: {error}");
                    dismiss();
                }
            }
        }
        return;
    }
    let mut r = RECT::default();
    if unsafe { GetWindowRect(s.hwnd, &mut r) }.is_err() {
        dismiss();
        return;
    }
    let local_x = pt.x - r.left;
    let local_y = pt.y - r.top;
    let inside = pt.x >= r.left && pt.x < r.right && pt.y >= r.top && pt.y < r.bottom;
    let next_outside = if inside {
        None
    } else {
        Some(s.outside_since.unwrap_or(now))
    };
    if s.mode == Mode::Hover
        && next_outside.is_some_and(|since| now.duration_since(since) >= EXIT_GRACE)
    {
        dismiss();
        return;
    }
    let hover = hit(local_x, local_y, s.dpi);
    change(|s| {
        s.outside_since = next_outside;
        if s.last_pointer != Some((pt.x, pt.y)) && inside {
            s.visual.focus = None;
        }
        s.last_pointer = Some((pt.x, pt.y));
        s.visual.hover = hover;
        if !inside {
            s.visual.pressed = None;
        }
    });
    if state().visual != s.visual {
        repaint();
    }
}

fn click_hit(pos: LPARAM) -> Option<usize> {
    let xy = pos.0 as u32;
    let x = xy as u16 as i16 as i32;
    let y = (xy >> 16) as u16 as i16 as i32;
    hit(x, y, state().dpi)
}

fn invoke(item: usize) {
    match item {
        1 => {
            dismiss();
            crate::show_composer();
        }
        2 => {
            dismiss();
            crate::show_settings();
        }
        LAST_ACTION => dismiss(),
        _ => (),
    }
}

// This rail's bitmap is the entire surface. Do not call the system frame
// painter or return caption hit codes when activation or DPI changes.
fn frame_message(message: u32) -> Option<LRESULT> {
    match message {
        WM_NCCALCSIZE | WM_NCPAINT => Some(LRESULT(0)),
        WM_NCACTIVATE => Some(LRESULT(1)),
        WM_NCHITTEST => Some(LRESULT(HTCLIENT as isize)),
        _ => None,
    }
}

unsafe extern "system" fn proc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if let Some(result) = frame_message(message) {
        return result;
    }
    match message {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_CLOSE => dismiss(),
        WM_ERASEBKGND => return LRESULT(1),
        WM_DPICHANGED => {
            if state().mode != Mode::Hidden && l.0 != 0 {
                let suggested = &*(l.0 as *const RECT);
                let mid = POINT {
                    x: suggested.left + (suggested.right - suggested.left) / 2,
                    y: suggested.top + (suggested.bottom - suggested.top) / 2,
                };
                let dpi = (w.0 as u16 as u32).clamp(96, 384);
                if work_at(mid)
                    .and_then(|area| draw(hwnd, dpi, Some(area)))
                    .is_err()
                {
                    dismiss();
                }
            }
        }
        WM_DISPLAYCHANGE => {
            if state().mode != Mode::Hidden {
                let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
                if work_area(monitor)
                    .and_then(|area| draw(hwnd, GetDpiForWindow(hwnd), Some(area)))
                    .is_err()
                {
                    dismiss();
                }
            }
        }
        WM_LBUTTONDOWN => {
            let pressed = click_hit(l);
            if let Some(button) = pressed {
                change(|s| {
                    s.visual.hover = Some(button);
                    s.visual.pressed = pressed;
                });
                repaint();
            }
        }
        WM_LBUTTONUP => {
            let pressed = state().visual.pressed;
            let under_pointer = click_hit(l);
            if pressed.is_some() && pressed == under_pointer {
                if let Some(button) = pressed {
                    invoke(button);
                }
            } else if pressed.is_some() {
                change(|s| s.visual.pressed = None);
                repaint();
            }
        }
        WM_CANCELMODE | WM_KILLFOCUS => {
            let s = state();
            if s.visual.pressed.is_some() || s.visual.focus.is_some() {
                change(|s| {
                    s.visual.pressed = None;
                    s.visual.focus = None;
                });
                repaint();
            }
        }
        WM_KEYDOWN => match w.0 as u16 {
            k if k == VK_ESCAPE.0 => dismiss(),
            k if k == VK_RETURN.0 || k == VK_SPACE.0 => {
                if let Some(item) = state().visual.focus {
                    invoke(item);
                }
            }
            k if k == VK_TAB.0 || k == VK_UP.0 || k == VK_DOWN.0 => {
                let back = k == VK_UP.0 || (k == VK_TAB.0 && GetKeyState(VK_SHIFT.0 as i32) < 0);
                change(|s| {
                    s.visual.focus = Some(match (s.visual.focus, back) {
                        (Some(i), false) if i < LAST_ACTION => i + 1,
                        (Some(i), true) if i > FIRST_ACTION => i - 1,
                        (_, false) => FIRST_ACTION,
                        (_, true) => LAST_ACTION,
                    });
                });
                repaint();
            }
            _ => return DefWindowProcW(hwnd, message, w, l),
        },
        _ => return DefWindowProcW(hwnd, message, w, l),
    }
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_messages_stay_client_only() {
        assert_eq!(frame_message(WM_NCCALCSIZE).map(|r| r.0), Some(0));
        assert_eq!(frame_message(WM_NCPAINT).map(|r| r.0), Some(0));
        assert_eq!(frame_message(WM_NCACTIVATE).map(|r| r.0), Some(1));
        assert_eq!(
            frame_message(WM_NCHITTEST).map(|r| r.0),
            Some(HTCLIENT as isize)
        );
        assert!(frame_message(WM_LBUTTONDOWN).is_none());
        assert!(frame_message(WM_DPICHANGED).is_none());
    }

    #[test]
    fn right_edge_stays_fixed_when_bitmap_size_varies_with_dpi() {
        let work = RECT {
            left: -1490,
            top: -120,
            right: -40,
            bottom: 860,
        };
        for (w, h) in [(54, 158), (68, 198), (81, 237), (108, 316)] {
            let pos = dock_position(work, w, h);
            assert_eq!(pos.x + w, work.right);
            assert!((pos.y * 2 + h - work.top - work.bottom).abs() <= 1);
        }
    }

    #[test]
    fn hover_dwell_needs_a_new_edge_approach_after_close() {
        let t = Instant::now();
        let mut edge = Edge::default();
        assert!(!edge.update(true, t));
        assert!(!edge.update(true, t + OPEN_DWELL - Duration::from_millis(1)));
        assert!(edge.update(true, t + OPEN_DWELL));
        edge.dismiss();
        assert!(!edge.update(true, t + Duration::from_secs(1)));
        assert!(!edge.update(false, t + Duration::from_secs(2)));
        assert!(!edge.update(true, t + Duration::from_secs(3)));
        assert!(edge.update(true, t + Duration::from_secs(3) + OPEN_DWELL));
    }

    #[test]
    fn edge_band_is_limited_to_the_monitor_working_area() {
        let a = RECT {
            left: -1500,
            top: -30,
            right: -10,
            bottom: 950,
        };
        assert!(near_edge(POINT { x: -11, y: 460 }, a));
        assert!(!near_edge(POINT { x: -10, y: 460 }, a));
        assert!(!near_edge(POINT { x: -15, y: 460 }, a));
        assert!(!near_edge(POINT { x: -11, y: 800 }, a));
    }
}
