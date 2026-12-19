use serde::Serialize;
use std::{sync::Mutex, time::{Duration, Instant}};
use tauri::{AppHandle, Emitter, Manager, WebviewWindow};

pub const POLL: Duration = Duration::from_millis(45);
const LEAVE_GRACE: Duration = Duration::from_millis(220);
const RETRACT: Duration = Duration::from_millis(210);

#[derive(Clone, Copy, Default, Serialize, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum View { #[default] Hidden, Rail, Composer }

#[derive(Clone, Copy, Serialize)]
struct Frame { view: View, revision: u64, focus: bool }

#[derive(Default)]
pub struct HoverMenu(Mutex<State>);

#[derive(Default)]
struct State {
    pending_paint: Option<Frame>,
    layout: Option<Layout>,
    view: View,
    renderer_ready: bool,
    focused: bool,
    focus_grace_until: Option<Instant>,
    pinned: bool,
    edge: bool,
    near: bool,
    suppress_edge: bool,
    departed: Option<Instant>,
    revision: u64,
}

impl State {
    fn set_view(&mut self, view: View, focus: bool) -> Option<Frame> {
        if !self.renderer_ready || (self.view == view && !focus) { return None; }
        self.focus_grace_until = if focus && view == View::Composer { Some(Instant::now() + Duration::from_millis(1500)) } else { None };
        self.pending_paint = None;
        self.view = view;
        self.departed = None;
        if view == View::Hidden { self.focused = false; self.pinned = false; }
        self.revision += 1;
        Some(Frame { view, revision: self.revision, focus })
    }

    fn sample(&mut self, x: i32, y: i32, now: Instant) -> Option<Frame> {
        let layout = self.layout?;
        self.edge = layout.trigger(x, y);
        self.near = layout.near(self.view, x, y);
        if !self.edge { self.suppress_edge = false; }
        if !self.renderer_ready { return None; }
        if self.view == View::Hidden {
            return if self.edge && !self.suppress_edge { self.set_view(View::Rail, false) } else { None };
        }
        let editing = self.view == View::Composer && (self.focused || self.focus_grace_until.is_some_and(|limit| now < limit));
        if self.edge || self.near || self.pinned || editing {
            self.departed = None;
            return None;
        }
        if now.saturating_duration_since(*self.departed.get_or_insert(now)) >= LEAVE_GRACE {
            return self.set_view(View::Hidden, false);
        }
        None
    }

    fn signal(&mut self, signal: &str) -> Option<Frame> {
        match signal {
            "ready" => { self.renderer_ready = true; None }
            "compose" if self.view != View::Hidden => self.set_view(View::Composer, true),
            "focus" => { self.pinned = false; self.set_view(View::Composer, true) }
            "pin" if self.view == View::Hidden => {
                self.pinned = self.renderer_ready;
                self.set_view(View::Rail, false)
            }
            "pin" | "close" => {
                self.suppress_edge = self.edge;
                self.set_view(View::Hidden, false)
            }
            "back" if self.view == View::Composer => {
                self.focused = false;
                self.pinned = false;
                let keep_rail = self.edge || self.near;
                self.set_view(if keep_rail { View::Rail } else { View::Hidden }, false)
            }
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect { pub left: i32, pub top: i32, pub right: i32, pub bottom: i32 }

impl Rect {
    pub fn width(self) -> i32 { self.right - self.left }
    pub fn height(self) -> i32 { self.bottom - self.top }
    fn has(self, x: i32, y: i32) -> bool {
        self.left <= x && x < self.right && self.top <= y && y < self.bottom
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub bounds: Rect,
    pub host: Rect,
    pub scale: f64,
}

pub const HOST_W: f64 = 326.0;
pub const HOST_H: f64 = 480.0;
pub const RAIL_W: f64 = 55.0;
pub const RAIL_H: f64 = 158.0;
pub const CORNER_RADIUS: f64 = 16.0;

impl Layout {
    pub fn new(bounds: Rect, work: Rect, scale: f64) -> Option<Self> {
        if !scale.is_finite() || scale <= 0.0 || work.width() < 1 || work.height() < 1
            || bounds.width() < 1 || bounds.height() < 1 { return None; }
        let w = Self::pixels(scale, HOST_W).min(work.width());
        let h = Self::pixels(scale, HOST_H).min(work.height());
        let trigger_y = bounds.top + bounds.height() / 2;
        let top = (trigger_y - Self::pixels(scale, 28.0)).clamp(work.top, work.bottom - h);
        Some(Self { bounds, host: Rect { left: work.right - w, right: work.right, top, bottom: top + h }, scale })
    }
    pub fn pixels(scale: f64, logical: f64) -> i32 { (scale * logical).round().max(1.0) as i32 }
    pub fn px(self, logical: f64) -> i32 { Self::pixels(self.scale, logical) }
    fn center(self) -> i32 { self.bounds.top + self.bounds.height() / 2 }
    pub fn trigger(self, x: i32, y: i32) -> bool {
        self.bounds.has(x, y) && x >= self.bounds.right - self.px(6.0)
            && y.abs_diff(self.center()) <= self.px(150.0) as u32
    }
    fn near(self, view: View, x: i32, y: i32) -> bool {
        if view == View::Composer && self.host.has(x, y) { return true; }
        if view != View::Rail { return false; }
        let rail_left = self.host.right - self.px(RAIL_W);
        let in_rail = x >= rail_left && x < self.host.right && y >= self.host.top
            && y < self.host.top + self.px(RAIL_H).min(self.host.height());
        // Keep the handoff from the physical bezel to a narrow rail, including any taskbar gutter.
        let in_bridge = x >= rail_left && x < self.bounds.right && self.bounds.has(x, y)
            && y.abs_diff(self.center()) <= self.px(180.0) as u32;
        in_rail || in_bridge
    }
}

pub fn needs_layout(app: &AppHandle, layout: Layout) -> bool {
    let stored = app.state::<HoverMenu>();
    let changed = stored.0.lock().map(|s| s.layout != Some(layout)).unwrap_or(false);
    changed
}

pub fn invalidate_layout(app: &AppHandle, window: &WebviewWindow) {
    let stored = app.state::<HoverMenu>();
    let revision = stored.0.lock().ok().map(|s| s.revision);
    if let Some(revision) = revision { fail_closed(app, window, revision); }
}

pub fn install_layout(app: &AppHandle, layout: Layout, restore_focus: bool) {
    let stored = app.state::<HoverMenu>();
    let frame = stored.0.lock().ok().and_then(|mut s| {
        s.layout = Some(layout);
        if s.view == View::Hidden { return None; }
        s.revision += 1;
        Some(Frame { view: s.view, revision: s.revision, focus: restore_focus && s.view == View::Composer })
    });
    if let Some(frame) = frame { present(app, frame); }
}


pub fn window_focus(app: &AppHandle, focused: bool) {
    let state = app.state::<HoverMenu>();
    if let Ok(mut state) = state.0.lock() {
        state.focused = focused && state.view == View::Composer;
        if state.focused { state.departed = None; }
    };
}

#[tauri::command]
pub fn preview_hover(app: AppHandle, window: WebviewWindow, signal: String, painted: Option<u64>) -> Result<(), String> {
    if window.label() != "main" || !matches!(signal.as_str(), "ready" | "compose" | "back" | "close")
        || (painted.is_some() && signal != "ready") { return Err("Invalid local overlay action.".into()); }
    if let Some(revision) = painted { accept_paint(&app, revision); }
    else { dispatch(&app, &signal); }
    Ok(())
}

pub fn dispatch(app: &AppHandle, signal: &str) {
    let state = app.state::<HoverMenu>();
    let frame = state.0.lock().ok().and_then(|mut state| state.signal(signal));
    if let Some(frame) = frame { present(app, frame); }
}

fn fail_closed(app: &AppHandle, window: &WebviewWindow, revision: u64) {
    crate::windows::set_visibility(window, false);
    let stored = app.state::<HoverMenu>();
    let next = stored.0.lock().ok().and_then(|mut s| {
        if s.revision != revision { return None; }
        s.suppress_edge = s.edge;
        s.layout = None;
        s.set_view(View::Hidden, false)
    });
    if let Some(frame) = next { let _ = app.emit_to("main", "vertical-view", frame); }
}

fn accept_paint(app: &AppHandle, revision: u64) {
    let app = app.clone();
    let thread_app = app.clone();
    let _ = app.run_on_main_thread(move || {
        let state = thread_app.state::<HoverMenu>();
        let frame = state.0.lock().ok().and_then(|mut s| {
            if s.revision != revision { return None; }
            s.pending_paint.take().filter(|f| f.revision == revision && f.view != View::Hidden)
        });
        let (Some(frame), Some(window)) = (frame, thread_app.get_webview_window("main")) else { return; };
        if window.set_ignore_cursor_events(false).is_err() || !crate::windows::accepts_pointer(&window) {
            fail_closed(&thread_app, &window, revision);
            return;
        }
        if !crate::windows::set_visibility(&window, true) { fail_closed(&thread_app, &window, revision); return; }
        if frame.focus {
            let _ = window.set_focus();
            // A rail click may have already focused this window: no Focused(true)
            // would fire on the transition to Composer in that case.
            if window.is_focused().unwrap_or(false) {
                if let Ok(mut s) = state.0.lock() {
                    if s.revision == revision && s.view == View::Composer { s.focus_grace_until = None; s.focused = true; s.departed = None; }
                }
            }
        }
    });
}

fn present(app: &AppHandle, frame: Frame) {
    let app = app.clone();
    let thread_app = app.clone();
    let _ = app.run_on_main_thread(move || {
        let state = thread_app.state::<HoverMenu>();
        let layout = match state.0.lock() {
            Ok(state) if state.revision == frame.revision => state.layout,
            _ => return,
        };
        let Some(window) = thread_app.get_webview_window("main") else { return; };
        // An accepted API call alone isn't proof that this HWND passes clicks.
        let passes = window.set_ignore_cursor_events(true).is_ok() && crate::windows::has_passthrough(&window);
        if !passes { crate::windows::set_visibility(&window, false); }
        if frame.view == View::Hidden {
            let _ = thread_app.emit_to("main", "vertical-view", frame);
            if !passes { return; }
            let hide_app = thread_app.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(RETRACT).await;
                let main_app = hide_app.clone();
                let _ = hide_app.run_on_main_thread(move || {
                    let state = main_app.state::<HoverMenu>();
                    if !state.0.lock().is_ok_and(|s| s.revision == frame.revision) { return; }
                    if let Some(window) = main_app.get_webview_window("main") { crate::windows::set_visibility(&window, false); }
                });
            });
            return;
        }
        let Some(layout) = layout else { fail_closed(&thread_app, &window, frame.revision); return; };
        if !crate::windows::clip_to_surface(&window, layout, frame.view) {
            fail_closed(&thread_app, &window, frame.revision);
            return;
        }
        if let Ok(mut s) = state.0.lock() {
            if s.revision != frame.revision { return; }
            s.pending_paint = Some(frame);
        } else { return; }
        if passes { crate::windows::set_visibility(&window, true); }
        // The DOM acknowledges this revision after its transition, not on hover.
        if thread_app.emit_to("main", "vertical-view", frame).is_err() {
            fail_closed(&thread_app, &window, frame.revision);
        }
    });
}


#[cfg(windows)]
pub fn start_native_gate(app: &AppHandle) {
    use windows_sys::Win32::{Foundation::POINT, UI::WindowsAndMessaging::GetCursorPos};
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut ticks = 0_u32;
        loop {
            let mut point = POINT { x: 0, y: 0 };
            // Coordinates are used only for a local predicate; never published, stored or logged.
            if unsafe { GetCursorPos(&mut point) } != 0 {
                let state = app.state::<HoverMenu>();
                let frame = state.0.lock().ok().and_then(|mut s| s.sample(point.x, point.y, Instant::now()));
                if let Some(frame) = frame { present(&app, frame); }
            }
            if ticks % 22 == 0 {
                let main_app = app.clone();
                let _ = app.run_on_main_thread(move || crate::windows::refresh_layout(&main_app));
            }
            ticks = ticks.wrapping_add(1);
            tokio::time::sleep(POLL).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    fn state(scale: f64) -> State {
        let bounds = Rect { left: -1920, top: 20, right: 0, bottom: 1100 };
        State { layout: Layout::new(bounds, bounds, scale), renderer_ready: true, ..State::default() }
    }
    #[test]
    fn signed_edge_uses_dips_once_and_excludes_neighbor_monitor() {
        let l = state(1.5).layout.unwrap();
        assert_eq!(l.host.width(), 489);
        assert_eq!(l.host.height(), 720);
        assert_eq!(l.host.top, 380);
        assert!(l.trigger(-9, 785));
        assert!(!l.trigger(-10, 785));
        assert!(!l.trigger(-9, 786));
        assert!(!l.trigger(0, 560));
    }
    #[test]
    fn enter_opens_rail_not_editor_and_keeps_focus_elsewhere() {
        let mut s = state(1.0);
        let now = Instant::now();
        let show = s.sample(-3, 560, now).unwrap();
        assert_eq!(show.view, View::Rail);
        assert!(!show.focus);
        assert!(s.sample(-34, 595, now + Duration::from_millis(40)).is_none());
        let edit = s.signal("compose").unwrap();
        assert_eq!(edit.view, View::Composer);
        assert!(edit.focus);
    }
    #[test]
    fn explicit_hotkey_off_edge_waits_for_renderer_to_focus() {
        let mut s = state(1.0);
        s.signal("focus").unwrap();
        let now = Instant::now();
        assert!(s.sample(-1000, 250, now).is_none());
        assert!(s.sample(-1000, 250, now + Duration::from_millis(300)).is_none());
        let later = now + Duration::from_secs(2);
        assert!(s.sample(-1000, 250, later).is_none());
        assert_eq!(s.sample(-1000, 250, later + LEAVE_GRACE).unwrap().view, View::Hidden);
    }

    #[test]
    fn leave_has_grace_and_reentry_cancels_it() {
        let mut s = state(1.0);
        let t = Instant::now();
        s.sample(-1, 560, t).unwrap();
        assert!(s.sample(-500, 560, t).is_none());
        assert!(s.sample(-500, 560, t + Duration::from_millis(219)).is_none());
        assert!(s.sample(-4, 560, t + Duration::from_millis(220)).is_none());
        assert!(s.sample(-500, 560, t + Duration::from_millis(221)).is_none());
        assert_eq!(s.sample(-500, 560, t + Duration::from_millis(441)).unwrap().view, View::Hidden);
    }
    #[test]
    fn explicit_close_suppresses_until_edge_exit() {
        let mut s = state(1.0);
        let t = Instant::now();
        s.sample(-1, 560, t).unwrap();
        s.signal("close").unwrap();
        assert!(s.sample(-1, 560, t).is_none());
        assert!(s.sample(-80, 560, t).is_none());
        assert_eq!(s.sample(-1, 560, t).unwrap().view, View::Rail);
    }
    #[test]
    fn focused_editor_survives_leave_and_blur_frees_it() {
        let mut s = state(1.0);
        let t = Instant::now();
        s.sample(-1, 560, t);
        s.signal("compose").unwrap();
        s.focused = true;
        assert!(s.sample(-500, 560, t).is_none());
        assert!(s.sample(-500, 560, t + Duration::from_secs(1)).is_none());
        s.focused = false;
        let later = t + Duration::from_secs(2);
        assert!(s.sample(-500, 560, later).is_none());
        assert_eq!(s.sample(-500, 560, later + Duration::from_millis(220)).unwrap().view, View::Hidden);
    }
    #[test]
    fn no_surface_before_renderer_is_ready_and_portrait_anchor_fits_work_area() {
        let mut s = state(1.0);
        s.renderer_ready = false;
        assert!(s.sample(-1, 560, Instant::now()).is_none());
        assert!(s.signal("compose").is_none());
        let l = s.layout.unwrap();
        let smaller = Rect { left: -600, top: 30, right: -25, bottom: 330 };
        let c = Layout::new(l.bounds, smaller, 1.5).unwrap();
        assert_eq!(c.host.right, -25);
        assert_eq!(c.host.top, 30);
        assert_eq!(c.host.bottom, 330);
        assert_eq!(c.host.height(), smaller.height());
    }
}
