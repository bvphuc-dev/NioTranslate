//! Win32 rail: one captionless layered surface, no hooks or browser runtime.
#[path = "rail_render.rs"]
mod renderer;

use renderer::{
    dpi_in_range, hit, render_morph, Pixels, Visual, LAST_ACTION, OCR_ACTION, SETTINGS_ACTION,
    TEXT_ACTION,
};
use std::{
    cell::Cell,
    mem::size_of,
    ptr::null_mut,
    time::{Duration, Instant},
};
use windows::{
    core::{w, Error, Result, BOOL},
    Win32::{
        Foundation::{
            COLORREF, E_FAIL, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
        },
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            HiDpi::GetDpiForWindow,
            Input::KeyboardAndMouse::{
                GetCapture, GetKeyState, ReleaseCapture, SetCapture, SetFocus, TrackMouseEvent,
                TME_LEAVE, TRACKMOUSEEVENT, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_SHIFT, VK_SPACE,
                VK_TAB, VK_UP,
            },
            WindowsAndMessaging::*,
        },
    },
};

use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;

const OPEN_DWELL: Duration = Duration::from_millis(95);
const EXIT_GRACE: Duration = Duration::from_millis(420);
const MORPH: Duration = Duration::from_millis(190);
const FRAME_MS: u32 = 16;
const ANIMATION_TIMER: usize = 1;
const RECOVERY_DELAY: Duration = Duration::from_millis(200);
const REDRAW_GEOMETRY: u32 = WM_APP + 17;

#[derive(Clone, Copy, Default, Eq, PartialEq)]
enum Mode {
    #[default]
    Hidden,
    Tab,
    Hover,
    Manual,
    Keyboard,
}

impl Mode {
    fn is_open(self) -> bool {
        matches!(self, Self::Hover | Self::Manual | Self::Keyboard)
    }
    fn requests_keyboard_focus(self) -> bool {
        self == Self::Keyboard
    }
    fn openness(self) -> f32 {
        if self.is_open() {
            1.0
        } else {
            0.0
        }
    }
}

#[derive(Clone, Copy)]
struct Motion {
    started: Instant,
    from: f32,
    target: Mode,
    duration: Duration,
}

impl Motion {
    fn sample(self, now: Instant) -> (f32, bool) {
        let t = (now.saturating_duration_since(self.started).as_secs_f32()
            / self.duration.as_secs_f32())
        .clamp(0.0, 1.0);
        // Start/end with zero velocity; a delayed first timer no longer produces
        // the large initial jump of ease-out cubic.
        let ease = t * t * (3.0 - 2.0 * t);
        (
            self.from + (self.target.openness() - self.from) * ease,
            t >= 1.0,
        )
    }
}

#[derive(Clone, Copy, Default)]
struct Edge {
    since: Option<Instant>,
    require_departure: bool,
    approach: Option<(i32, i32, i32, i32, u32)>,
}
impl Edge {
    fn dismiss(&mut self) {
        self.since = None;
        self.approach = None;
        self.require_departure = true;
    }
    // No monitor data is not evidence that a deliberately dismissed tab was left.
    fn forget_dwell(&mut self) {
        self.approach = None;
        self.since = None;
    }
    fn sample(&mut self, area: RECT, dpi: u32, point: POINT, t: Instant) -> bool {
        let key = (area.left, area.top, area.right, area.bottom, dpi);
        if self.approach != Some(key) {
            self.since = None;
            self.approach = Some(key);
        }
        self.update(contains_point(hover_aperture(area, dpi), point), t)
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
        now.saturating_duration_since(*self.since.get_or_insert(now)) >= OPEN_DWELL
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
    work: Option<RECT>,
    rect: Option<RECT>, // Exactly the last frame posted to the HWND.
    recover_after: Option<Instant>,
    openness: f32,
    motion: Option<Motion>,
    suspensions: u16,
    painting: bool,
    geometry_redraw_pending: bool,
}

impl State {
    fn accepts_input(self) -> bool {
        self.suspensions == 0
            && self.motion.is_none()
            && self.mode.is_open()
            && self.openness >= 1.0
    }
}

thread_local! {
    static STATE: Cell<State> = Cell::new(State::default());
    static UPLOADER: Cell<Option<UploadSurface>> = const { Cell::new(None) };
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

#[cfg(test)]
thread_local! {
    static TEST_INPUT: Cell<Option<(Instant, POINT)>> = const { Cell::new(None) };
}

fn now() -> Instant {
    #[cfg(test)]
    if let Some((clock, _)) = TEST_INPUT.with(Cell::get) {
        return clock;
    }
    Instant::now()
}

fn show_window_flag() -> SET_WINDOW_POS_FLAGS {
    #[cfg(test)]
    if TEST_INPUT.with(Cell::get).is_some() {
        return SET_WINDOW_POS_FLAGS(0);
    }
    SWP_SHOWWINDOW
}

fn mouse_point() -> Result<POINT> {
    #[cfg(test)]
    if let Some((_, point)) = TEST_INPUT.with(Cell::get) {
        return Ok(point);
    }
    let mut pt = POINT::default();
    unsafe { GetCursorPos(&mut pt) }?;
    Ok(pt)
}

fn work_at(pt: POINT) -> Result<RECT> {
    work_area(unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) })
}

fn contains_point(r: RECT, p: POINT) -> bool {
    p.x >= r.left && p.x < r.right && p.y >= r.top && p.y < r.bottom
}

// Keep the visible 8 x 66 DIP tab unchanged; use a slightly more forgiving,
// centred 16 x 90 DIP target without making the entire edge a hot zone.
fn hover_aperture(area: RECT, dpi: u32) -> RECT {
    let dip = |v: i32| (v * dpi_in_range(dpi) as i32 + 48) / 96;
    let w = dip(16).min(area.right.saturating_sub(area.left).max(0));
    let h = dip(90).min(area.bottom.saturating_sub(area.top).max(0));
    let pos = dock_position(area, w, h);
    RECT { left: pos.x, top: pos.y, right: area.right, bottom: pos.y.saturating_add(h) }
}

fn hover_monitor(s: State, point: POINT) -> Option<(RECT, u32)> {
    if let Some(area) = s.work.filter(|r| contains_point(*r, point)) {
        return Some((area, s.dpi));
    }
    let monitor = unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONULL) };
    if monitor.0.is_null() { return None; }
    let area = work_area(monitor).ok()?;
    if s.work.is_some_and(|r| rect_equal(r, area)) {
        return Some((area, s.dpi));
    }
    // The rail HWND still belongs to its old monitor. Do not consult a
    // foreign window's DPI or change the process's DPI context here: all
    // supported render scales are >= 96. Start with a conservative inner
    // target; dock_at_work reads the effective HWND DPI after the move.
    Some((area, renderer::BASE_DPI))
}

fn rect_equal(a: RECT, b: RECT) -> bool {
    a.left == b.left && a.top == b.top && a.right == b.right && a.bottom == b.bottom
}

struct UploadSurface {
    // Field order matters: destroy the DC before its selected DIB.
    dc: MemoryDc,
    _dib: Dib,
    bits: *mut u8,
    size: SIZE,
}

impl UploadSurface {
    fn new(size: SIZE) -> Result<Self> {
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size.cx,
                biHeight: -size.cy,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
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
            // Initialize the entire allocation before exposing it as a Rust slice.
            bits.cast::<u8>()
                .write_bytes(0, size.cx as usize * size.cy as usize * 4);
            let previous = SelectObject(dc.0, HGDIOBJ(dib.0 .0));
            if previous.0.is_null() || previous.0 as isize == -1 {
                return Err(fault("Cannot select rail DIB"));
            }
            Ok(Self {
                dc,
                _dib: dib,
                bits: bits.cast(),
                size,
            })
        }
    }

    fn update(&mut self, hwnd: HWND, bitmap: &Pixels, frame: Placement) -> Result<()> {
        // The caller owns an exclusive, top-down 32-bit DIB of this size.
        let bytes = self.size.cx as usize * self.size.cy as usize * 4;
        let canvas = unsafe { std::slice::from_raw_parts_mut(self.bits, bytes) };
        write_frame(canvas, bitmap, frame)?;
        let position = POINT {
            x: frame.painted.left,
            y: frame.painted.top,
        };
        let display_size = SIZE {
            cx: bitmap.width,
            cy: bitmap.height,
        };
        let origin = POINT::default();
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        // Present precisely the painted crop, with the known-good explicit position and size.
        unsafe {
            UpdateLayeredWindow(
                hwnd,
                None,
                Some(&position),
                Some(&display_size),
                Some(self.dc.0),
                Some(&origin),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
        }
    }
}

#[derive(Clone, Copy)]
struct Placement {
    capacity: SIZE,
    painted: RECT,
}

impl Placement {
    fn new(work: RECT, dpi: u32, width: i32, height: i32) -> Result<Self> {
        let px =
            |dip: f32| (dip * dpi_in_range(dpi) as f32 / renderer::BASE_DPI as f32).round() as i32;
        let full_width = px(renderer::WIDTH);
        let full_height = px(renderer::HEIGHT);
        if width <= 0 || width > full_width || height <= 0 || height > full_height {
            return Err(fault("Invalid rail frame dimensions"));
        }
        let bounds = |w, h| {
            let pos = dock_position(work, w, h);
            RECT {
                left: pos.x,
                top: pos.y,
                right: pos.x + w,
                bottom: pos.y + h,
            }
        };
        Ok(Self {
            capacity: SIZE {
                cx: full_width,
                cy: full_height,
            },
            painted: bounds(width, height),
        })
    }
}

fn write_frame(canvas: &mut [u8], bitmap: &Pixels, frame: Placement) -> Result<()> {
    let size = frame.capacity;
    let canvas_stride = size.cx as usize * 4;
    let bitmap_stride = bitmap.width as usize * 4;
    if canvas.len() != canvas_stride * size.cy as usize
        || bitmap.bgra.len() != bitmap_stride * bitmap.height as usize
    {
        return Err(fault("Unexpected rail frame size"));
    }
    if bitmap_stride == canvas_stride {
        canvas[..bitmap.bgra.len()].copy_from_slice(&bitmap.bgra);
        return Ok(());
    }
    // The source rectangle always starts at (0,0). Use the larger persistent
    // DIB row stride; User32 only sees the explicit frame width and height.
    for (source, destination) in bitmap
        .bgra
        .chunks_exact(bitmap_stride)
        .zip(canvas.chunks_exact_mut(canvas_stride))
    {
        destination[..bitmap_stride].copy_from_slice(source);
    }
    Ok(())
}

fn upload(hwnd: HWND, bitmap: &Pixels, frame: Placement) -> Result<()> {
    let size = frame.capacity;
    // Take ownership before calling User32 (it can reenter wndproc).
    let mut surface = UPLOADER.with(|slot| slot.take());
    if !surface
        .as_ref()
        .is_some_and(|current| (current.size.cx, current.size.cy) == (size.cx, size.cy))
    {
        surface = Some(UploadSurface::new(size)?);
    }
    let result = surface
        .as_mut()
        .expect("fresh rail upload surface")
        .update(hwnd, bitmap, frame);
    if state().hwnd == hwnd {
        UPLOADER.with(|slot| slot.set(surface));
    }
    result
}

fn dock_position(work: RECT, width: i32, height: i32) -> POINT {
    POINT {
        x: work.right.saturating_sub(width),
        y: work.top.saturating_add(
            (work.bottom.saturating_sub(work.top).saturating_sub(height) / 2).max(0),
        ),
    }
}

fn draw_at(openness: f32) -> Result<()> {
    let s = state();
    if s.painting {
        return Ok(());
    }
    let Some(work) = s.work else {
        return Err(fault("No rail work area"));
    };
    change(|s| s.painting = true);
    struct DrawGuard;
    impl Drop for DrawGuard {
        fn drop(&mut self) {
            change(|s| s.painting = false);
        }
    }
    let _guard = DrawGuard;
    let bitmap = render_morph(s.dpi, s.visual, openness)?;
    let frame = Placement::new(work, s.dpi, bitmap.width, bitmap.height)?;
    upload(s.hwnd, &bitmap, frame)?;
    change(|s| {
        s.openness = openness;
        s.rect = Some(frame.painted);
        s.recover_after = None;
    });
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
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
            name,
            w!("NioTranslate"),
            WS_POPUP,
            work.right - 2,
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
            s.work = Some(work);
            s.dpi = dpi_in_range(GetDpiForWindow(hwnd));
        });
        Ok(())
    }
}

fn stop_timer(hwnd: HWND) {
    if !hwnd.0.is_null() {
        unsafe {
            let _ = KillTimer(Some(hwnd), ANIMATION_TIMER);
        }
    }
}

// Layered-window WS_EX_TRANSPARENT passes pointer events through even when the
// windows beneath belong to a different thread; HTTRANSPARENT also guards local routing.
fn set_passthrough(hwnd: HWND, pass: bool) {
    if hwnd.0.is_null() {
        return;
    }
    unsafe {
        let was = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let bit = WS_EX_TRANSPARENT.0 as isize;
        let want = if pass { was | bit } else { was & !bit };
        if want != was {
            let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, want);
        }
    }
}

fn release_pointer(hwnd: HWND) {
    unsafe {
        if !hwnd.0.is_null() && GetCapture() == hwnd {
            let _ = ReleaseCapture();
        }
    }
}

enum PressEvent {
    Down(Option<usize>),
    Up(Option<usize>),
    Cancel,
}

fn press_event(pressed: &mut Option<usize>, event: PressEvent) -> Option<usize> {
    match event {
        PressEvent::Down(hit) => {
            *pressed = hit;
            None
        }
        PressEvent::Up(hit) => pressed.take().filter(|slot| Some(*slot) == hit),
        PressEvent::Cancel => {
            *pressed = None;
            None
        }
    }
}

fn cancel_pointer(hwnd: HWND, clear_focus: bool, release: bool) {
    let old = state().visual;
    change(|s| {
        press_event(&mut s.visual.pressed, PressEvent::Cancel);
        if clear_focus {
            s.visual.focus = None;
        }
    });
    if release {
        release_pointer(hwnd);
    }
    if state().visual != old {
        repaint();
    }
}

fn hide_now() {
    let hwnd = state().hwnd;
    stop_timer(hwnd);
    change(|s| {
        s.mode = Mode::Hidden;
        s.motion = None;
        s.openness = 0.0;
        s.rect = None;
        s.recover_after = None;
        s.visual = Visual::default();
        s.outside_since = None;
        s.edge.dismiss();
    });
    set_passthrough(hwnd, true);
    release_pointer(hwnd);
    if !hwnd.0.is_null() {
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
}

fn dock_at_mouse() -> Result<()> {
    create()?;
    dock_at_work(work_at(mouse_point()?)?)
}

fn dock_at_work(work: RECT) -> Result<()> {
    let old = state();
    if old.work.is_some_and(|r| rect_equal(r, work)) {
        return Ok(());
    }
    hide_now();
    unsafe {
        SetWindowPos(
            old.hwnd,
            None,
            work.right - 2,
            work.top + (work.bottom - work.top) / 2,
            1,
            1,
            SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER,
        )?;
        change(|s| {
            s.work = Some(work);
            s.dpi = dpi_in_range(GetDpiForWindow(old.hwnd));
        });
    }
    Ok(())
}

fn allow_motion() -> bool {
    #[cfg(test)]
    if TEST_INPUT.with(Cell::get).is_some() {
        return true;
    }
    let mut enabled = BOOL(0);
    unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&mut enabled as *mut BOOL).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_ok()
            && enabled.as_bool()
    }
}

fn settle(mode: Mode) -> Result<()> {
    let hwnd = state().hwnd;
    if hwnd.0.is_null() || state().suspensions != 0 {
        return Ok(());
    }
    stop_timer(hwnd);
    set_passthrough(hwnd, true);
    change(|s| {
        s.visual = Visual::default();
        s.outside_since = None;
    });
    release_pointer(hwnd);
    draw_at(mode.openness())?;
    change(|s| {
        s.mode = mode;
        s.motion = None;
        s.last_pointer = None;
    });
    set_passthrough(hwnd, !mode.is_open());
    // Hover, startup and tray Show are passive. Only the user pressing the
    // dedicated keyboard shortcut can request keyboard focus after expansion.
    unsafe {
        SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            show_window_flag()
                | SWP_NOACTIVATE
                | SWP_NOMOVE
                | SWP_NOSIZE
                | SWP_NOZORDER
                | SWP_NOOWNERZORDER,
        )?;
        if mode.requests_keyboard_focus() && SetForegroundWindow(hwnd).as_bool() {
            let _ = SetFocus(Some(hwnd));
        }
    }
    Ok(())
}

fn report(result: Result<()>) {
    if let Err(error) = result {
        eprintln!("NioTranslate rail: {error}");
        hide_now();
    }
}

fn recover_animation(result: Result<()>) {
    let Err(error) = result else {
        return;
    };
    eprintln!("NioTranslate rail animation: {error}");
    change(|s| s.edge.dismiss());
    if let Err(fallback) = settle(Mode::Tab) {
        // A transient renderer/GDI error should not permanently remove the tab.
        report(Err(fallback));
        change(|s| s.recover_after = Some(now() + RECOVERY_DELAY));
    }
}

fn animated_to(target: Mode) -> Result<()> {
    let s = state();
    if s.hwnd.0.is_null() || s.suspensions != 0 {
        return Ok(());
    }
    if s.motion.is_some_and(|m| m.target == target) {
        return Ok(());
    }
    let distance = (target.openness() - s.openness).abs();
    if distance <= 0.001 || !allow_motion() {
        return settle(target);
    }
    set_passthrough(s.hwnd, true);
    change(|s| {
        s.visual = Visual::default();
        s.outside_since = None;
        s.motion = Some(Motion {
            started: now(),
            from: s.openness,
            target,
            duration: Duration::from_secs_f32((MORPH.as_secs_f32() * distance).max(0.032)),
        });
    });
    release_pointer(s.hwnd);
    unsafe {
        if SetTimer(Some(s.hwnd), ANIMATION_TIMER, FRAME_MS, None) == 0 {
            return settle(target);
        }
    }
    Ok(())
}

fn animation_tick() {
    let s = state();
    if s.suspensions != 0 {
        return;
    }
    if let Some(m) = s.motion {
        if s.mode == Mode::Hover
            && m.target == Mode::Tab
            && mouse_point().is_ok_and(|point| can_reverse_hover(s, m, point))
        {
            // Use the last painted openness as the new base. Never jump ahead
            // to a closing position the pointer has not yet seen on screen.
            recover_animation(animated_to(Mode::Hover));
            return;
        }
        let (value, ended) = m.sample(now());
        if ended {
            recover_animation(settle(m.target));
        } else if value != s.openness {
            recover_animation(draw_at(value));
        }
    }
}

fn can_reverse_hover(s: State, motion: Motion, point: POINT) -> bool {
    s.mode == Mode::Hover
        && motion.target == Mode::Tab
        && !s.edge.require_departure
        && s.rect.is_some_and(|rect| contains_point(rect, point))
}

pub fn show_tab() {
    let s = state();
    if s.suspensions != 0 || s.mode != Mode::Hidden {
        return;
    }
    report(dock_at_mouse().and_then(|_| settle(Mode::Tab)));
}

pub fn dismiss() {
    let s = state();
    if s.suspensions != 0 || (s.mode == Mode::Hidden && s.motion.is_none()) {
        return;
    }
    change(|s| s.edge.dismiss());
    if s.mode == Mode::Tab && s.motion.is_none() {
        return;
    }
    report(animated_to(Mode::Tab));
}

fn repaint() {
    let s = state();
    if s.accepts_input() {
        report(draw_at(1.0));
    }
}

fn show_with(intent: Mode) {
    let s = state();
    if s.suspensions != 0 {
        return;
    }
    if s.motion.is_none()
        && (s.mode == intent || matches!((s.mode, intent), (Mode::Keyboard, Mode::Manual)))
    {
        return;
    }
    let result = (|| {
        if s.motion.is_none() && !s.mode.is_open() {
            dock_at_mouse()?;
            if state().mode == Mode::Hidden {
                settle(Mode::Tab)?;
            }
        }
        animated_to(intent)
    })();
    report(result);
}

pub fn show() {
    show_with(Mode::Manual);
}

/// Only called for the configured rail keyboard shortcut.
pub fn toggle() {
    let s = state();
    if s.motion.map(|m| m.target).unwrap_or(s.mode).is_open() {
        dismiss();
    } else {
        show_with(Mode::Keyboard);
    }
}

/// Temporarily remove *all* rail pixels and input during the explicit OCR capture.
pub fn suspend_for_capture() {
    let initial = state().suspensions;
    change(|s| s.suspensions = s.suspensions.saturating_add(1));
    if initial == 0 {
        hide_now();
    }
}

/// Restore only the dormant tab. Require the pointer to leave it before hover re-expands it.
pub fn resume_after_capture() {
    let s = state();
    if s.suspensions == 0 {
        return;
    }
    change(|s| s.suspensions -= 1);
    // A nested picker can also be interrupted by full app shutdown.
    if s.suspensions == 1 && !s.hwnd.0.is_null() && unsafe { IsWindow(Some(s.hwnd)) }.as_bool() {
        if let Err(error) = settle(Mode::Tab) {
            // The modal restoration can fail transiently, independently of any
            // animation. Allow exactly one deferred repaint via the controller.
            report(Err(error));
            change(|s| s.recover_after = Some(now() + RECOVERY_DELAY));
        }
    }
}

pub fn tick() {
    let s = state();
    if s.hwnd.0.is_null() || s.suspensions != 0 || s.motion.is_some() {
        return;
    }
    if s.mode == Mode::Hidden && s.recover_after.is_some_and(|retry| now() >= retry) {
        change(|s| s.recover_after = None);
        report(settle(Mode::Tab)); // bounded retry, no repeated render/log loop
        return;
    }
    let Ok(pt) = mouse_point() else {
        change(|s| s.edge.forget_dwell());
        return;
    };
    let now = now();
    if s.mode == Mode::Tab {
        let Some((area, dpi)) = hover_monitor(s, pt) else {
            change(|s| s.edge.forget_dwell());
            return;
        };
        let mut edge = s.edge;
        let open = edge.sample(area, dpi, pt, now);
        change(|s| s.edge = edge);
        if open {
            let result = (|| {
                if !s.work.is_some_and(|r| rect_equal(r, area)) {
                    dock_at_work(area)?;
                    settle(Mode::Tab)?;
                    // Moving the HWND hid its old pixels, which internally
                    // latched dismissal. This was a completed hover, not a close.
                    change(|s| s.edge = Edge::default());
                }
                animated_to(Mode::Hover)
            })();
            recover_animation(result);
        }
        return;
    }
    let Some(r) = s.rect else { return; };
    let inside = contains_point(r, pt);
    if !s.mode.is_open() {
        return;
    }
    let outside = if inside {
        None
    } else {
        Some(s.outside_since.unwrap_or(now))
    };
    if s.mode == Mode::Hover && outside.is_some_and(|since| now.duration_since(since) >= EXIT_GRACE)
    {
        // Only explicit dismiss sets the must-leave latch; automatic collapse
        // may reverse if the pointer comes back into the still-visible pill.
        recover_animation(animated_to(Mode::Tab));
        return;
    }
    let hover = if inside {
        hit(pt.x - r.left, pt.y - r.top, s.dpi)
    } else {
        None
    };
    change(|s| {
        s.outside_since = outside;
        if s.last_pointer != Some((pt.x, pt.y)) && inside {
            s.visual.focus = None;
        }
        s.last_pointer = Some((pt.x, pt.y));
        s.visual.hover = hover;
        if !inside {
            press_event(&mut s.visual.pressed, PressEvent::Cancel);
        }
    });
    if !inside && s.visual.pressed.is_some() {
        release_pointer(s.hwnd);
    }
    if state().visual != s.visual {
        repaint();
    }
}

fn click_hit(pos: LPARAM) -> Option<usize> {
    let s = state();
    if !s.accepts_input() {
        return None;
    }
    let xy = pos.0 as u32;
    hit(
        xy as u16 as i16 as i32,
        (xy >> 16) as u16 as i16 as i32,
        s.dpi,
    )
}

fn geometry_changed(area: RECT, dpi: u32) -> Result<()> {
    let s = state();
    change(|s| {
        s.work = Some(area);
        s.dpi = dpi_in_range(dpi);
    });
    if s.mode != Mode::Hidden && s.suspensions == 0 {
        if !s.painting {
            draw_at(s.openness)?;
        } else if !s.geometry_redraw_pending {
            // A synchronous DPI change during UpdateLayeredWindow must not be
            // lost to the paint guard; redraw once after that upload returns.
            unsafe { PostMessageW(Some(s.hwnd), REDRAW_GEOMETRY, WPARAM(0), LPARAM(0)) }?;
            change(|s| s.geometry_redraw_pending = true);
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RailAction {
    Translate,
    Capture,
    Settings,
    Collapse,
}

const ACTION_SLOTS: [usize; 4] = [TEXT_ACTION, OCR_ACTION, SETTINGS_ACTION, LAST_ACTION];

fn action_at(item: usize) -> Option<RailAction> {
    match item {
        TEXT_ACTION => Some(RailAction::Translate),
        OCR_ACTION => Some(RailAction::Capture),
        SETTINGS_ACTION => Some(RailAction::Settings),
        LAST_ACTION => Some(RailAction::Collapse),
        _ => None,
    }
}

fn next_action(focused: Option<usize>, back: bool) -> usize {
    let prior = focused.and_then(|id| ACTION_SLOTS.iter().position(|slot| *slot == id));
    let count = ACTION_SLOTS.len();
    let index = match (prior, back) {
        (Some(i), false) => (i + 1) % count,
        (Some(i), true) => (i + count - 1) % count,
        (None, false) => 0,
        (None, true) => count - 1,
    };
    ACTION_SLOTS[index]
}

fn invoke(item: usize) {
    if !state().accepts_input() {
        return;
    }
    let Some(action) = action_at(item) else {
        return;
    };
    dismiss();
    match action {
        RailAction::Translate => crate::show_composer(),
        RailAction::Capture => crate::show_screen_capture(),
        RailAction::Settings => crate::show_settings(),
        RailAction::Collapse => (),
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
    if message == WM_NCHITTEST && !state().accepts_input() {
        return LRESULT(HTTRANSPARENT as isize);
    }
    if let Some(result) = frame_message(message) {
        return result;
    }
    match message {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_CLOSE => dismiss(),
        WM_ERASEBKGND => return LRESULT(1),
        WM_TIMER if w.0 == ANIMATION_TIMER => animation_tick(),
        REDRAW_GEOMETRY => {
            let s = state();
            change(|s| s.geometry_redraw_pending = false);
            if s.mode != Mode::Hidden && s.suspensions == 0 {
                report(draw_at(s.openness));
            }
        }
        WM_DPICHANGED if l.0 != 0 => {
            let suggested = &*(l.0 as *const RECT);
            let mid = POINT {
                x: suggested.left + (suggested.right - suggested.left) / 2,
                y: suggested.top + (suggested.bottom - suggested.top) / 2,
            };
            report(work_at(mid).and_then(|area| geometry_changed(area, w.0 as u16 as u32)));
        }
        WM_DISPLAYCHANGE => {
            let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            report(
                work_area(monitor).and_then(|area| geometry_changed(area, GetDpiForWindow(hwnd))),
            );
        }
        WM_SETTINGCHANGE if w.0 == SPI_SETCLIENTAREAANIMATION.0 as usize => {
            if let Some(motion) = state().motion {
                if !allow_motion() {
                    report(settle(motion.target));
                }
            }
        }
        WM_SETTINGCHANGE if w.0 == SPI_SETWORKAREA.0 as usize => {
            let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            report(
                work_area(monitor).and_then(|area| geometry_changed(area, GetDpiForWindow(hwnd))),
            );
        }
        WM_LBUTTONDOWN if state().accepts_input() => {
            release_pointer(hwnd);
            let target = click_hit(l);
            change(|s| {
                s.visual.hover = target;
                press_event(&mut s.visual.pressed, PressEvent::Down(target));
            });
            if target.is_some() {
                // Scope capture to this one button gesture. No foreground or mouse hook.
                let mut tracking = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let leaves = TrackMouseEvent(&mut tracking).is_ok();
                SetCapture(hwnd);
                if GetCapture() != hwnd && !leaves {
                    cancel_pointer(hwnd, false, false);
                }
            }
            repaint();
        }
        WM_LBUTTONUP if state().accepts_input() => {
            let hit = click_hit(l);
            let mut action = None;
            change(|s| action = press_event(&mut s.visual.pressed, PressEvent::Up(hit)));
            release_pointer(hwnd);
            if let Some(button) = action {
                invoke(button);
            } else {
                repaint();
            }
        }
        WM_MOUSEMOVE if state().visual.pressed.is_some() => {
            let inside = state()
                .rect
                .zip(mouse_point().ok())
                .is_some_and(|(rect, point)| contains_point(rect, point));
            if !inside {
                cancel_pointer(hwnd, false, true);
            }
        }
        WM_MOUSELEAVE => cancel_pointer(hwnd, false, true),
        WM_CAPTURECHANGED => cancel_pointer(hwnd, false, false),
        WM_CANCELMODE | WM_KILLFOCUS => cancel_pointer(hwnd, true, true),
        WM_KEYDOWN if state().accepts_input() => match w.0 as u16 {
            k if k == VK_ESCAPE.0 => dismiss(),
            k if k == VK_RETURN.0 || k == VK_SPACE.0 => {
                if let Some(item) = state().visual.focus {
                    invoke(item);
                }
            }
            k if k == VK_TAB.0 || k == VK_UP.0 || k == VK_DOWN.0 => {
                let back = k == VK_UP.0 || (k == VK_TAB.0 && GetKeyState(VK_SHIFT.0 as i32) < 0);
                change(|s| {
                    s.visual.focus = Some(next_action(s.visual.focus, back));
                });
                repaint();
            }
            _ => return DefWindowProcW(hwnd, message, w, l),
        },
        WM_NCDESTROY => {
            stop_timer(hwnd);
            if state().hwnd == hwnd {
                STATE.with(|v| v.set(State::default()));
                UPLOADER.with(|slot| drop(slot.take()));
                renderer::release_thread_cache();
            }
            release_pointer(hwnd);
            return DefWindowProcW(hwnd, message, w, l);
        }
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
        for (w, h) in [(8, 66), (54, 195), (68, 244), (81, 293), (108, 390)] {
            let pos = dock_position(work, w, h);
            assert_eq!(pos.x + w, work.right);
            assert!((pos.y * 2 + h - work.top - work.bottom).abs() <= 1);
        }
    }

    #[test]
    fn hidden_native_rail_controller_opens_and_closes_with_real_wndproc_timer() {
        struct HiddenRail(HWND);
        impl Drop for HiddenRail {
            fn drop(&mut self) {
                unsafe {
                    let _ = DestroyWindow(self.0);
                }
                TEST_INPUT.with(|input| input.set(None));
            }
        }

        let started = Instant::now();
        let set = |elapsed_ms, point| {
            TEST_INPUT.with(|input| {
                input.set(Some((started + Duration::from_millis(elapsed_ms), point)));
            })
        };
        set(0, POINT { x: 0, y: 0 });
        create().expect("allocate hidden Win32 rail");
        let hwnd = HiddenRail(state().hwnd);
        settle(Mode::Tab).expect("paint initial tab with real Win32 layer");
        let work = state().work.expect("monitor work area");
        let tab = state().rect.expect("painted tab bounds");
        let at_tab = POINT {
            x: tab.right - 1,
            y: tab.top + (tab.bottom - tab.top) / 2,
        };
        let outside = POINT {
            x: tab.left - 90,
            y: tab.bottom + 100,
        };
        let win_rect = || {
            let mut r = RECT::default();
            unsafe {
                GetWindowRect(hwnd.0, &mut r).expect("get native rail bounds");
            }
            r
        };
        let timer = || unsafe {
            let _ = SendMessageW(
                hwnd.0,
                WM_TIMER,
                Some(WPARAM(ANIMATION_TIMER)),
                Some(LPARAM(0)),
            );
        };
        assert!(
            rect_equal(win_rect(), tab),
            "initial HWND exactly matches the narrow drawn tab"
        );
        set(0, at_tab);
        tick();
        set(94, at_tab);
        tick();
        assert!(
            state().mode == Mode::Tab && state().motion.is_none(),
            "hover dwell does not fire early"
        );
        // Test input overrides only clock/pointer/motion preference and visibility.
        set(95, at_tab);
        tick();
        assert!(state().motion.is_some(), "edge dwell must schedule morph");
        set(129, at_tab);
        timer();
        let mid = state().rect.expect("initial motion frame");
        assert!(
            mid.left < tab.left && mid.right == work.right,
            "first frames grow inward at the same right edge"
        );
        assert!(
            rect_equal(win_rect(), mid),
            "HWND bounds track the visible bitmap"
        );
        assert!(
            !state().accepts_input(),
            "camera and other buttons disabled during animation"
        );
        set(295, at_tab);
        timer();
        let open = state().rect.expect("settled open frame");
        assert!(open.left < mid.left && open.right == work.right);
        assert!(rect_equal(win_rect(), open));
        assert!(state().accepts_input(), "visible frame now accepts input");
        set(350, outside);
        tick();
        set(770, outside);
        tick();
        set(965, outside);
        timer();
        assert!(state().mode == Mode::Tab && state().motion.is_none());
        assert!(rect_equal(win_rect(), tab));
        drop(hwnd);
        assert!(
            state().hwnd.0.is_null(),
            "native window teardown clears the controller state"
        );
    }

    #[test]
    fn cached_upload_uses_true_stride_without_exposing_padding() {
        let work = RECT {
            left: -1500,
            top: -30,
            right: -10,
            bottom: 950,
        };
        for dpi in [96, 120, 144, 192, 384] {
            let full = render_morph(dpi, Visual::default(), 1.0).unwrap();
            let full_frame = Placement::new(work, dpi, full.width, full.height).unwrap();
            let mut buf = vec![0xAA; full.bgra.len()];
            let expected_stride = full.width as usize * 4;
            write_frame(&mut buf, &full, full_frame).unwrap();
            assert_eq!(buf, full.bgra);
            for openness in [0.91, 0.49, 0.0] {
                let small = render_morph(dpi, Visual::default(), openness).unwrap();
                let frame = Placement::new(work, dpi, small.width, small.height).unwrap();
                assert_eq!(frame.painted.right, work.right);
                assert_eq!(frame.painted.right - frame.painted.left, small.width);
                assert_eq!(frame.painted.bottom - frame.painted.top, small.height);
                assert_eq!(frame.capacity.cx, full.width);
                assert_eq!(frame.capacity.cy, full.height);
                write_frame(&mut buf, &small, frame).unwrap();
                let pixel_bytes = small.width as usize * 4;
                for (y, row) in small.bgra.chunks_exact(pixel_bytes).enumerate() {
                    assert_eq!(
                        row,
                        &buf[y * expected_stride..y * expected_stride + pixel_bytes]
                    );
                }
            }
        }
    }

    #[test]
    fn ocr_camera_and_original_actions_match_renderer_hit_boxes_at_dpi() {
        assert_eq!(ACTION_SLOTS, [1, 2, 3, 4]);
        assert_eq!(action_at(0), None);
        assert_eq!(action_at(5), None);
        for dpi in [96, 120, 144, 192] {
            let px = |dip: f32| (dip * dpi as f32 / renderer::BASE_DPI as f32).round() as i32;
            let frame = render_morph(dpi, Visual::default(), 1.0).expect("expanded camera rail");
            for (slot, action) in ACTION_SLOTS.into_iter().zip([
                RailAction::Translate,
                RailAction::Capture,
                RailAction::Settings,
                RailAction::Collapse,
            ]) {
                let r = renderer::button_rect(slot);
                assert!(px(r.left) >= 0 && px(r.right) <= frame.width);
                assert!(px(r.top) >= 0 && px(r.bottom) < frame.height);
                let x = px((r.left + r.right) * 0.5);
                let y = px((r.top + r.bottom) * 0.5);
                assert_eq!(hit(x, y, dpi).and_then(action_at), Some(action));
                assert_eq!(hit(x, px(r.bottom + 2.0), dpi), None);
            }
            let cat = renderer::button_rect(0);
            assert_eq!(
                hit(
                    px((cat.left + cat.right) * 0.5),
                    px((cat.top + cat.bottom) * 0.5),
                    dpi
                ),
                None
            );
        }
    }

    #[test]
    fn ocr_camera_press_never_reuses_a_stale_or_cancelled_slot() {
        let mut pressed = None;
        press_event(&mut pressed, PressEvent::Down(Some(OCR_ACTION)));
        press_event(&mut pressed, PressEvent::Down(None));
        assert_eq!(
            press_event(&mut pressed, PressEvent::Up(Some(OCR_ACTION))),
            None
        );

        press_event(&mut pressed, PressEvent::Down(Some(OCR_ACTION)));
        press_event(&mut pressed, PressEvent::Cancel);
        assert_eq!(
            press_event(&mut pressed, PressEvent::Up(Some(OCR_ACTION))),
            None
        );

        press_event(&mut pressed, PressEvent::Down(Some(OCR_ACTION)));
        assert_eq!(
            press_event(&mut pressed, PressEvent::Up(Some(TEXT_ACTION))),
            None
        );
        assert_eq!(pressed, None);

        press_event(&mut pressed, PressEvent::Down(Some(OCR_ACTION)));
        assert_eq!(
            press_event(&mut pressed, PressEvent::Up(Some(OCR_ACTION))),
            Some(OCR_ACTION)
        );
        assert_eq!(
            press_event(&mut pressed, PressEvent::Up(Some(OCR_ACTION))),
            None
        );
    }

    #[test]
    fn ocr_camera_only_explicit_keyboard_open_requests_focus() {
        for mode in [Mode::Hidden, Mode::Tab, Mode::Hover, Mode::Manual] {
            assert!(!mode.requests_keyboard_focus());
        }
        assert!(Mode::Keyboard.requests_keyboard_focus());
    }

    #[test]
    fn ocr_camera_tab_cycle_wraps_actions_only() {
        assert_eq!(next_action(None, false), TEXT_ACTION);
        assert_eq!(next_action(Some(TEXT_ACTION), false), OCR_ACTION);
        assert_eq!(next_action(Some(OCR_ACTION), false), SETTINGS_ACTION);
        assert_eq!(next_action(Some(SETTINGS_ACTION), false), LAST_ACTION);
        assert_eq!(next_action(Some(LAST_ACTION), false), TEXT_ACTION);
        assert_eq!(next_action(Some(TEXT_ACTION), true), LAST_ACTION);
        assert_eq!(next_action(Some(SETTINGS_ACTION), true), OCR_ACTION);
        assert_eq!(next_action(Some(0), false), TEXT_ACTION);
        assert_eq!(next_action(None, true), LAST_ACTION);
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
    fn painted_tab_bounds_are_not_expanded_by_hover_hit_testing() {
        let screen = RECT {
            left: -1500,
            top: -30,
            right: -10,
            bottom: 950,
        };
        let at = dock_position(screen, 8, 66);
        let tab = RECT {
            left: at.x,
            top: at.y,
            right: at.x + 8,
            bottom: at.y + 66,
        };
        assert!(contains_point(tab, POINT { x: -11, y: 460 }));
        assert!(!contains_point(tab, POINT { x: -10, y: 460 }));
        assert!(!contains_point(tab, POINT { x: -19, y: 460 }));
        assert!(!contains_point(tab, POINT { x: -11, y: 410 }));
    }

    #[test]
    fn smooth_timeline_bounds_first_step_and_retarget_after_delayed_timer() {
        let t = Instant::now();
        let open = Motion {
            started: t,
            from: 0.0,
            target: Mode::Hover,
            duration: MORPH,
        };
        assert_eq!(open.sample(t - Duration::from_millis(4)), (0.0, false));
        let (p16, _) = open.sample(t + Duration::from_millis(16));
        let (p33, _) = open.sample(t + Duration::from_millis(33));
        assert!(p16 > 0.0 && p16 <= 0.021); // 2.6 DIP on first 129-DIP height delta
        assert!(p33 > p16 && p33 <= 0.081); // 10.4 DIP even after a missed tick
        assert_eq!(open.sample(t + Duration::from_millis(300)), (1.0, true));
        let reversing_at = t + Duration::from_millis(34);
        let close = Motion {
            started: reversing_at,
            from: p33,
            target: Mode::Tab,
            duration: MORPH,
        };
        assert_eq!(close.sample(reversing_at), (p33, false));
        let mut prev = p33;
        for ms in 1..=190 {
            let (v, _) = close.sample(reversing_at + Duration::from_millis(ms));
            assert!(v <= prev);
            prev = v;
        }
        assert_eq!(prev, 0.0);
    }

    #[test]
    fn only_automatic_hover_collapse_reverses_on_painted_reentry() {
        let mut s = State {
            mode: Mode::Hover,
            rect: Some(RECT {
                left: -25,
                top: 45,
                right: -5,
                bottom: 105,
            }),
            ..Default::default()
        };
        let closing = Motion {
            started: now(),
            from: 1.0,
            target: Mode::Tab,
            duration: MORPH,
        };
        let on_pill = POINT { x: -12, y: 65 };
        assert!(can_reverse_hover(s, closing, on_pill));
        assert!(!can_reverse_hover(s, closing, POINT { x: -32, y: 65 }));
        assert!(!can_reverse_hover(s, closing, POINT { x: -12, y: 44 }));
        s.edge.dismiss();
        assert!(!can_reverse_hover(s, closing, on_pill));
        s.edge = Edge::default();
        s.mode = Mode::Keyboard;
        assert!(!can_reverse_hover(s, closing, on_pill));
        s.mode = Mode::Hover;
        assert!(!can_reverse_hover(
            s,
            Motion {
                target: Mode::Hover,
                ..closing
            },
            on_pill
        ));
    }

    #[test]
    fn half_morph_is_eased_and_input_stays_off_until_full() {
        let t = Instant::now();
        let motion = Motion {
            started: t,
            from: 0.0,
            target: Mode::Hover,
            duration: MORPH,
        };
        let (half, done) = motion.sample(t + MORPH / 2);
        assert!(!done);
        assert!((half - 0.5).abs() < 1e-6);
        assert_eq!(motion.sample(t + MORPH), (1.0, true));
        let closing = Motion {
            started: t,
            from: half,
            target: Mode::Tab,
            duration: MORPH,
        };
        assert_eq!(closing.sample(t), (half, false));
        assert_eq!(closing.sample(t + MORPH), (0.0, true));
        assert!(!State {
            mode: Mode::Hover,
            openness: 0.99,
            ..Default::default()
        }
        .accepts_input());
        assert!(!State {
            mode: Mode::Hover,
            openness: 1.0,
            motion: Some(motion),
            ..Default::default()
        }
        .accepts_input());
        assert!(!State {
            mode: Mode::Hover,
            openness: 1.0,
            suspensions: 1,
            ..Default::default()
        }
        .accepts_input());
        assert!(State {
            mode: Mode::Hover,
            openness: 1.0,
            ..Default::default()
        }
        .accepts_input());
    }
}
