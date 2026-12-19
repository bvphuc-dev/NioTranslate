//! Native composer; its window and controls belong to the application's UI thread.
use std::{
    cell::RefCell,
    mem::{size_of, zeroed},
    ptr::{copy_nonoverlapping, null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{GlobalFree, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM},
    Graphics::Gdi::*,
    System::{
        DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
        LibraryLoader::GetModuleHandleW,
        Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE},
    },
    UI::{
        Controls::{
            DRAWITEMSTRUCT, EM_LIMITTEXT, EM_SETMARGINS, ODS_DISABLED, ODS_FOCUS, ODS_SELECTED,
        },
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::{
            GetFocus, GetKeyState, SetFocus, VK_ESCAPE, VK_RETURN, VK_SHIFT, VK_TAB,
        },
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};

const W: i32 = 326;
const H: i32 = 480;
// Palette from the approved blue-and-silver Island mock. Colors are RGB literals;
// Win32 color conversion is applied only at the GDI boundary.
const BK: u32 = 0x101923;
const SHELL_TOP: u32 = 0x26446c;
const RIM_TOP: u32 = 0x7690ae;
const RIM_BOTTOM: u32 = 0x465e7a;
const SILVER: u32 = 0xd5e4f0;
const SOURCE_BG: u32 = 0x0c121c;
const RESULT_BG: u32 = 0x22354c;
const FG: u32 = 0xf4f7ff;
const MUTED: u32 = 0xb8c5da;
const ACCENT: u32 = 0xaecbfa;
const STATUS_READY: u32 = 0xa8cbff;
const PRIMARY_TOP: u32 = 0xd8e9ff;
const PRIMARY_BOTTOM: u32 = 0x91bafb;
const PRIMARY_INK: u32 = 0x15233d;
const CF_UNICODETEXT: u32 = 13; // WinUser.h; only this clipboard format is written.
const EDIT_CLASS: &str = "EDIT";
const BUTTON_CLASS: &str = "BUTTON";
const CLASS: &str = "NioTranslate.NativeComposer.v1";
const SUBCLASS: usize = 1;

const BACK: u16 = 301;
const SETTINGS: u16 = 302;
const CLOSE: u16 = 303;
const SOURCE: u16 = 304;
const TARGET: u16 = 305;
const TRANSLATE: u16 = 306;
const RESULT: u16 = 307;
const ORIGINAL: u16 = 308;
const COPY: u16 = 309;

type Bounds = (i32, i32, i32, i32);

const CONTROLS: [(u16, Bounds); 9] = [
    (BACK, (15, 13, 32, 32)),
    (SETTINGS, (239, 13, 32, 32)),
    (CLOSE, (279, 13, 32, 32)),
    (SOURCE, (24, 110, 276, 67)),
    (TARGET, (24, 263, 190, 24)),
    (TRANSLATE, (233, 252, 77, 41)),
    (RESULT, (24, 369, 276, 40)),
    (ORIGINAL, (16, 429, 138, 36)),
    (COPY, (163, 429, 147, 36)),
];

#[derive(Clone, Copy)]
struct ShellGeometry {
    width: i32,
    height: i32,
    radius: f32,
    stroke: f32,
}

impl ShellGeometry {
    fn for_dpi(dpi: u32) -> Self {
        let scale = dpi.max(96) as f32 / 96.0;
        Self {
            width: px(W, dpi),
            height: px(H, dpi),
            radius: 24.0 * scale,
            stroke: scale,
        }
    }

    // Pixel-center coverage rule: the HWND region and the bitmap use this exact span.
    fn span(self, y: i32) -> (i32, i32) {
        let dy = (self.radius - (y.min(self.height - 1 - y) as f32 + 0.5)).max(0.0);
        let edge = self.radius - (self.radius * self.radius - dy * dy).max(0.0).sqrt();
        let inset = (edge - 0.5).ceil().max(0.0) as i32;
        (inset, self.width - inset)
    }

    // Positive inside the same round rectangle sampled by span().
    fn depth(self, x: i32, y: i32) -> f32 {
        let qx = self.radius - (x.min(self.width - 1 - x) as f32 + 0.5);
        let qy = self.radius - (y.min(self.height - 1 - y) as f32 + 0.5);
        self.radius - (qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0))
    }

    fn stroke_coverage(self, x: i32, y: i32) -> f32 {
        let d = self.depth(x, y);
        ((self.stroke + 0.5 - d).clamp(0.0, 1.0) - (0.5 - d).clamp(0.0, 1.0)).max(0.0)
    }

    fn row_color(self, y: i32) -> u32 {
        blend_rgb(SHELL_TOP, BK, y as f32 / (self.height - 1) as f32)
    }

    // Reflection is a change in the single rim's tint, never an inset line.
    fn stroke_color(self, x: i32, y: i32) -> u32 {
        let along = (x as f32 + 0.5) / self.width as f32;
        let rise = smooth01(1.0 - ((along - 0.21) / 0.30).abs());
        let top_fade = smooth01(1.0 - (y as f32 + 0.5) / (self.radius * 0.95));
        let base = blend_rgb(RIM_TOP, RIM_BOTTOM, y as f32 / (self.height - 1) as f32);
        blend_rgb(base, SILVER, 0.56 * rise * top_fade)
    }

    fn bands(self) -> Vec<RECT> {
        let mut out: Vec<RECT> = Vec::new();
        for row in 0..self.height {
            let (left, right) = self.span(row);
            if let Some(last) = out.last_mut() {
                if last.left == left && last.right == right {
                    last.bottom += 1;
                    continue;
                }
            }
            out.push(RECT {
                left,
                right,
                top: row,
                bottom: row + 1,
            });
        }
        out
    }

    unsafe fn region(self) -> HRGN {
        // RGNDATAHEADER and RECT consist of DWORDs, with 4-byte alignment.
        let bands = self.bands();
        let mut data: Vec<u32> = Vec::with_capacity(8 + bands.len() * 4);
        data.extend([
            size_of::<RGNDATAHEADER>() as u32,
            RDH_RECTANGLES,
            bands.len() as u32,
            (bands.len() * size_of::<RECT>()) as u32,
            0,
            0,
            self.width as u32,
            self.height as u32,
        ]);
        for r in bands {
            data.extend([r.left as u32, r.top as u32, r.right as u32, r.bottom as u32]);
        }
        ExtCreateRegion(
            null(),
            (data.len() * size_of::<u32>()) as u32,
            data.as_ptr().cast(),
        )
    }
}

struct ShellSurface {
    geometry: ShellGeometry,
    pixels: Vec<u32>,
}

impl ShellSurface {
    fn for_dpi(dpi: u32) -> Self {
        let geometry = ShellGeometry::for_dpi(dpi);
        let ShellGeometry {
            width,
            height,
            radius,
            stroke,
        } = geometry;
        let mut pixels = vec![0; width as usize * height as usize];
        let side = (stroke + 1.0).ceil() as i32;
        for y in 0..height {
            let ground = geometry.row_color(y);
            let row = &mut pixels[y as usize * width as usize..(y + 1) as usize * width as usize];
            row.fill(ground);
            let (left, right) = geometry.span(y);
            let mut tint = |x| {
                let amount = geometry.stroke_coverage(x, y);
                if amount > 0.0 {
                    row[x as usize] = blend_rgb(ground, geometry.stroke_color(x, y), amount);
                }
            };
            if (y.min(height - 1 - y) as f32) < radius + stroke + 1.0 {
                for x in left..right {
                    tint(x);
                }
            } else {
                // Straight portion: deeper pixels cannot overlap the antialiased stroke.
                for x in left..left + side {
                    tint(x);
                }
                for x in right - side..right {
                    tint(x);
                }
            }
        }
        Self { geometry, pixels }
    }

    unsafe fn blit(&self, dc: HDC) -> bool {
        let ShellGeometry { width, height, .. } = self.geometry;
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height, // top-down BGRA (0x00rrggbb in little endian).
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..zeroed()
            },
            ..zeroed()
        };
        let rows = StretchDIBits(
            dc,
            0,
            0,
            width,
            height,
            0,
            0,
            width,
            height,
            self.pixels.as_ptr().cast(),
            &bmi,
            DIB_RGB_COLORS,
            SRCCOPY,
        );
        rows > 0
    }
}

fn blend_rgb(a: u32, b: u32, factor: f32) -> u32 {
    let f = factor.clamp(0.0, 1.0);
    [16u32, 8, 0].into_iter().fold(0, |rgb, shift| {
        let low = ((a >> shift) & 0xff) as f32;
        let high = ((b >> shift) & 0xff) as f32;
        rgb | (((low + (high - low) * f).round() as u32) << shift)
    })
}

fn smooth01(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

struct Ui {
    hwnd: HWND,
    controls: [HWND; 9],
    fonts: [HFONT; 5],
    bg_source: HBRUSH,
    bg_result: HBRUSH,
    shell: Option<ShellSurface>,
    scale: u32,
    busy: bool,
    source_used: String,
    translation: String,
    original_shown: bool,
    status: &'static str,
    error: bool,
    ime: HWND,
}

impl Default for Ui {
    fn default() -> Self {
        Self {
            hwnd: null_mut(),
            controls: [null_mut(); 9],
            fonts: [null_mut(); 5],
            bg_source: null_mut(),
            bg_result: null_mut(),
            shell: None,
            scale: 96,
            busy: false,
            source_used: String::new(),
            translation: String::new(),
            original_shown: false,
            status: "Sẵn sàng",
            error: false,
            ime: null_mut(),
        }
    }
}

thread_local! { static UI: RefCell<Ui> = RefCell::new(Ui::default()); }

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}
fn px(a: i32, dpi: u32) -> i32 {
    (a * dpi.max(96) as i32 + 48) / 96
}
fn color(rgb: u32) -> u32 {
    ((rgb & 0xff) << 16) | (rgb & 0xff00) | ((rgb >> 16) & 0xff)
}

fn control(id: u16) -> HWND {
    UI.with(|u| u.borrow().controls[(id - BACK) as usize])
}

unsafe fn text_of(hwnd: HWND) -> String {
    if hwnd.is_null() {
        return String::new();
    }
    let len = GetWindowTextLengthW(hwnd);
    if len <= 0 {
        return String::new();
    }
    let mut out = vec![0; len as usize + 1];
    let n = GetWindowTextW(hwnd, out.as_mut_ptr(), out.len() as i32);
    String::from_utf16_lossy(&out[..n.max(0) as usize])
}

unsafe fn repaint() {
    let hwnd = UI.with(|u| u.borrow().hwnd);
    if !hwnd.is_null() {
        InvalidateRect(hwnd, null(), 0);
    }
}

fn target_code(input: &str) -> String {
    let value = input.trim();
    match value.to_lowercase().as_str() {
        "" | "tiếng việt" | "vietnamese" => "vi".into(),
        "tiếng anh" | "english" => "en".into(),
        "tiếng trung" | "chinese" | "中文" => "zh".into(),
        "tiếng nhật" | "japanese" | "日本語" => "ja".into(),
        "tiếng hàn" | "korean" | "한국어" => "ko".into(),
        "tiếng pháp" | "french" => "fr".into(),
        _ => value.to_owned(),
    }
}

unsafe fn submit() {
    if UI.with(|u| u.borrow().busy) {
        return;
    }
    let source = text_of(control(SOURCE));
    if source.trim().is_empty() {
        UI.with(|u| {
            let mut s = u.borrow_mut();
            s.status = "Nhập văn bản để dịch";
            s.error = true;
        });
        repaint();
        return;
    }
    let target = target_code(&text_of(control(TARGET)));
    UI.with(|u| {
        let mut s = u.borrow_mut();
        s.source_used = source.clone();
        s.translation.clear();
        s.original_shown = false;
        s.busy = true;
        s.status = "Đang dịch…";
        s.error = false;
    });
    SetWindowTextW(control(RESULT), wide("").as_ptr());
    InvalidateRect(control(ORIGINAL), null(), 0);
    repaint();
    crate::submit_translate(source, target);
}

/// Update the draft's result on the same UI thread as show().
pub fn update_result(result: Result<String, String>) {
    let Some(display) = UI.with(|u| {
        let mut s = u.borrow_mut();
        if s.hwnd.is_null() {
            return None;
        }
        s.busy = false;
        s.original_shown = false;
        match result {
            Ok(translated) if !translated.trim().is_empty() => {
                s.status = "Đã dịch";
                s.error = false;
                s.translation = translated;
                Some(s.translation.clone())
            }
            Ok(_) => {
                s.status = "Không có bản dịch";
                s.error = true;
                s.translation.clear();
                Some(String::new())
            }
            Err(message) => {
                s.status = "Lỗi dịch";
                s.error = true;
                s.translation.clear();
                Some(message)
            }
        }
    }) else {
        return;
    };
    unsafe {
        SetWindowTextW(control(RESULT), wide(&display).as_ptr());
        InvalidateRect(control(ORIGINAL), null(), 0);
        repaint();
    }
}

unsafe fn toggle_original() {
    let next = UI.with(|u| {
        let mut s = u.borrow_mut();
        if s.translation.is_empty() {
            return None;
        }
        s.original_shown = !s.original_shown;
        Some(if s.original_shown {
            s.source_used.clone()
        } else {
            s.translation.clone()
        })
    });
    if let Some(text) = next {
        SetWindowTextW(control(RESULT), wide(&text).as_ptr());
        InvalidateRect(control(ORIGINAL), null(), 0);
    }
}

unsafe fn write_clipboard(hwnd: HWND, text: &str) -> bool {
    let data = wide(text);
    let bytes = data.len() * size_of::<u16>();
    let handle = GlobalAlloc(GMEM_MOVEABLE, bytes);
    if handle.is_null() {
        return false;
    }
    let ptr = GlobalLock(handle).cast::<u16>();
    if ptr.is_null() {
        GlobalFree(handle);
        return false;
    }
    copy_nonoverlapping(data.as_ptr(), ptr, data.len());
    GlobalUnlock(handle);
    if OpenClipboard(hwnd) == 0 {
        GlobalFree(handle);
        return false;
    }
    let success = EmptyClipboard() != 0 && !SetClipboardData(CF_UNICODETEXT, handle).is_null();
    CloseClipboard();
    if !success {
        GlobalFree(handle);
    }
    success
}

unsafe fn copy_translation(hwnd: HWND) {
    let text = UI.with(|u| u.borrow().translation.clone());
    if text.is_empty() {
        return;
    }
    let ok = write_clipboard(hwnd, &text);
    UI.with(|u| {
        let mut s = u.borrow_mut();
        s.status = if ok {
            "Đã sao chép"
        } else {
            "Không sao chép được"
        };
        s.error = !ok;
    });
    repaint();
}

unsafe fn work_area() -> RECT {
    let mut p: POINT = zeroed();
    GetCursorPos(&mut p);
    let mut mi: MONITORINFO = zeroed();
    mi.cbSize = size_of::<MONITORINFO>() as u32;
    let monitor = MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST);
    if !monitor.is_null() && GetMonitorInfoW(monitor, &mut mi) != 0 {
        return mi.rcWork;
    }
    RECT {
        left: 0,
        top: 0,
        right: GetSystemMetrics(SM_CXSCREEN),
        bottom: GetSystemMetrics(SM_CYSCREEN),
    }
}

fn anchor(area: RECT, dpi: u32) -> (i32, i32) {
    let w = px(W, dpi);
    let h = px(H, dpi);
    let x = (area.right - w - px(70, dpi)).max(area.left);
    let y = (area.top + (area.bottom - area.top - h) / 2).max(area.top);
    (x, y)
}

unsafe fn font(dpi: u32, size: i32, weight: i32) -> HFONT {
    let face = wide("Segoe UI");
    CreateFontW(
        -px(size, dpi),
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

unsafe fn layout(hwnd: HWND, dpi: u32) {
    let shell = ShellSurface::for_dpi(dpi);
    let geometry = shell.geometry;
    let f = [
        font(dpi, 17, 650),
        font(dpi, 13, 600),
        font(dpi, 11, 400),
        font(dpi, 18, 500),
        font(dpi, 14, 550),
    ];
    let (controls, previous) = UI.with(|u| {
        let mut s = u.borrow_mut();
        s.scale = dpi.max(96);
        s.shell = Some(shell);
        (s.controls, std::mem::replace(&mut s.fonts, f))
    });
    for (index, &(id, (x, y, w, h))) in CONTROLS.iter().enumerate() {
        let child = controls[index];
        if child.is_null() {
            continue;
        }
        SetWindowPos(
            child,
            null_mut(),
            px(x, dpi),
            px(y, dpi),
            px(w, dpi),
            px(h, dpi),
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
        let base_font = f[if id == SOURCE || id == RESULT { 3 } else { 4 }];
        SendMessageW(child, WM_SETFONT, base_font as WPARAM, 1);
        if matches!(id, SOURCE | TARGET | RESULT) {
            let margin = px(5, dpi).clamp(0, u16::MAX as i32);
            SendMessageW(
                child,
                EM_SETMARGINS,
                (EC_LEFTMARGIN | EC_RIGHTMARGIN) as WPARAM,
                (margin | (margin << 16)) as LPARAM,
            );
        }
    }
    for h in previous {
        if !h.is_null() {
            DeleteObject(h);
        }
    }
    let rgn = geometry.region();
    if !rgn.is_null() && SetWindowRgn(hwnd, rgn, 1) == 0 {
        DeleteObject(rgn);
    }
    repaint();
}

unsafe fn create_child(parent: HWND, id: u16, instance: *mut std::ffi::c_void) -> HWND {
    let is_edit = matches!(id, SOURCE | TARGET | RESULT);
    let kind = wide(if is_edit { EDIT_CLASS } else { BUTTON_CLASS });
    let title = wide(match id {
        BACK => "Quay lại",
        SETTINGS => "Cài đặt",
        CLOSE => "Đóng",
        TARGET => "Tiếng Việt",
        TRANSLATE => "Dịch",
        ORIGINAL => "Hiện bản gốc",
        COPY => "Sao chép",
        _ => "",
    });
    let more = match id {
        SOURCE => (ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32,
        TARGET => ES_AUTOHSCROLL as u32,
        RESULT => (ES_MULTILINE | ES_AUTOVSCROLL | ES_READONLY) as u32,
        _ => BS_OWNERDRAW as u32,
    };
    let child = CreateWindowExW(
        0,
        kind.as_ptr(),
        title.as_ptr(),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | more,
        0,
        0,
        0,
        0,
        parent,
        id as usize as HMENU,
        instance,
        null(),
    );
    if !child.is_null() {
        SetWindowSubclass(child, Some(child_proc), SUBCLASS, id as usize);
        if id == SOURCE {
            SendMessageW(child, EM_LIMITTEXT, 12000, 0);
        }
        if id == TARGET {
            SendMessageW(child, EM_LIMITTEXT, 48, 0);
        }
    }
    child
}

/// Show the persistent composer and focus the Unicode input control.
pub fn show() {
    unsafe {
        let work = work_area();
        let mut hwnd = UI.with(|u| u.borrow().hwnd);
        if hwnd.is_null() {
            let instance = GetModuleHandleW(null());
            let class = wide(CLASS);
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(window_proc),
                hInstance: instance,
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                lpszClassName: class.as_ptr(),
                ..zeroed()
            };
            RegisterClassW(&wc);
            let (x, y) = anchor(work, 96);
            hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                class.as_ptr(),
                wide("NioTranslate").as_ptr(),
                WS_POPUP | WS_CLIPCHILDREN,
                x,
                y,
                W,
                H,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            if hwnd.is_null() {
                return;
            }
        }
        let dpi = GetDpiForWindow(hwnd).max(96);
        let (x, y) = anchor(work, dpi);
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            x,
            y,
            px(W, dpi),
            px(H, dpi),
            SWP_NOACTIVATE,
        );
        ShowWindow(hwnd, SW_SHOWNORMAL);
        SetForegroundWindow(hwnd);
        let source = control(SOURCE);
        if !source.is_null() {
            SetFocus(source);
        }
    }
}

unsafe extern "system" fn child_proc(
    hwnd: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    id: usize,
) -> LRESULT {
    let edit = id == SOURCE as usize || id == TARGET as usize;
    match msg {
        WM_IME_STARTCOMPOSITION if edit => UI.with(|u| u.borrow_mut().ime = hwnd),
        WM_IME_ENDCOMPOSITION | WM_KILLFOCUS if edit => UI.with(|u| {
            let mut s = u.borrow_mut();
            if s.ime == hwnd {
                s.ime = null_mut();
            }
        }),
        WM_NCDESTROY => {
            RemoveWindowSubclass(hwnd, Some(child_proc), SUBCLASS);
        }
        WM_KEYDOWN => {
            let shift = GetKeyState(VK_SHIFT as i32) < 0;
            let composing = UI.with(|u| u.borrow().ime == hwnd);
            if !composing && w == VK_ESCAPE as WPARAM {
                ShowWindow(GetParent(hwnd), SW_HIDE);
                return 0;
            }
            if !composing && w == VK_TAB as WPARAM {
                let children = UI.with(|u| u.borrow().controls);
                let i = id.saturating_sub(BACK as usize);
                let n = children.len();
                for step in 1..n {
                    let j = if shift {
                        (i + n - step) % n
                    } else {
                        (i + step) % n
                    };
                    if !children[j].is_null() {
                        SetFocus(children[j]);
                        break;
                    }
                }
                return 0;
            }
            if edit && !composing && w == VK_RETURN as WPARAM && !shift {
                if (l as usize & (1 << 30)) == 0 {
                    submit();
                }
                return 0;
            }
        }
        WM_CHAR if w == VK_TAB as WPARAM => {
            return 0;
        }
        WM_CHAR if edit && w == VK_RETURN as WPARAM => {
            let composing = UI.with(|u| u.borrow().ime == hwnd);
            let shift = GetKeyState(VK_SHIFT as i32) < 0;
            if !composing && (!shift || id == TARGET as usize) {
                return 0;
            }
        }
        _ => {}
    }
    DefSubclassProc(hwnd, msg, w, l)
}

unsafe fn line(dc: HDC, x: i32, y: i32, a: i32, b: i32, rgb: u32, width: i32) {
    let pen = CreatePen(PS_SOLID, width.max(1), color(rgb));
    if pen.is_null() {
        return;
    }
    let old = SelectObject(dc, pen);
    MoveToEx(dc, x, y, null_mut());
    LineTo(dc, a, b);
    SelectObject(dc, old);
    DeleteObject(pen);
}

unsafe fn rounded(dc: HDC, rc: RECT, radius: i32, fill: Option<u32>, border: u32) {
    let pen = CreatePen(PS_SOLID, 1, color(border));
    let brush = fill
        .map(|c| CreateSolidBrush(color(c)))
        .unwrap_or_else(|| GetStockObject(NULL_BRUSH));
    if !pen.is_null() && !brush.is_null() {
        let old_pen = SelectObject(dc, pen);
        let old_brush = SelectObject(dc, brush);
        RoundRect(dc, rc.left, rc.top, rc.right, rc.bottom, radius, radius);
        SelectObject(dc, old_brush);
        SelectObject(dc, old_pen);
    }
    if !pen.is_null() {
        DeleteObject(pen);
    }
    if fill.is_some() && !brush.is_null() {
        DeleteObject(brush);
    }
}

unsafe fn label(dc: HDC, f: HFONT, mut rc: RECT, s: &str, rgb: u32, format: u32) {
    let prior = if f.is_null() {
        null_mut()
    } else {
        SelectObject(dc, f)
    };
    SetBkMode(dc, TRANSPARENT as i32);
    SetTextColor(dc, color(rgb));
    let v = wide(s);
    DrawTextW(
        dc,
        v.as_ptr(),
        (v.len() - 1) as i32,
        &mut rc,
        DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS | format,
    );
    if !prior.is_null() {
        SelectObject(dc, prior);
    }
}

fn rect(dpi: u32, b: Bounds) -> RECT {
    let (x, y, w, h) = b;
    RECT {
        left: px(x, dpi),
        top: px(y, dpi),
        right: px(x + w, dpi),
        bottom: px(y + h, dpi),
    }
}

unsafe fn flat(dc: HDC, rc: &RECT, rgb: u32) {
    let brush = CreateSolidBrush(color(rgb));
    if !brush.is_null() {
        FillRect(dc, rc, brush);
        DeleteObject(brush);
    }
}

unsafe fn vertical_fill(dc: HDC, rc: RECT, top: u32, bottom: u32) -> bool {
    let vertex = |x, y, rgb: u32| TRIVERTEX {
        x,
        y,
        Red: (((rgb >> 16) & 0xff) as u16) << 8,
        Green: (((rgb >> 8) & 0xff) as u16) << 8,
        Blue: ((rgb & 0xff) as u16) << 8,
        Alpha: 0,
    };
    let points = [
        vertex(rc.left, rc.top, top),
        vertex(rc.right, rc.bottom, bottom),
    ];
    let rect = GRADIENT_RECT {
        UpperLeft: 0,
        LowerRight: 1,
    };
    GradientFill(
        dc,
        points.as_ptr(),
        2,
        (&rect as *const GRADIENT_RECT).cast(),
        1,
        GRADIENT_FILL_RECT_V,
    ) != 0
}

unsafe fn primary_gradient(dc: HDC, bounds: RECT, diameter: i32) {
    let inset = RECT {
        left: bounds.left + 1,
        top: bounds.top + 1,
        right: bounds.right - 1,
        bottom: bounds.bottom - 1,
    };
    if inset.left >= inset.right || inset.top >= inset.bottom {
        return;
    }
    let round = (diameter - 2).max(1);
    let shape = CreateRoundRectRgn(
        inset.left,
        inset.top,
        inset.right,
        inset.bottom,
        round,
        round,
    );
    if shape.is_null() {
        return;
    }
    let saved = SaveDC(dc);
    if saved != 0 {
        // Limit the gradient to the button interior. Its normal GDI outline and
        // keyboard-focus ring are painted separately and remain visible.
        if ExtSelectClipRgn(dc, shape, RGN_AND) > 0 {
            let _ = vertical_fill(dc, inset, PRIMARY_TOP, PRIMARY_BOTTOM);
        }
        RestoreDC(dc, saved);
    }
    DeleteObject(shape);
}

unsafe fn draw_button(item: &DRAWITEMSTRUCT) {
    let (dpi, f, shown) = UI.with(|u| {
        let s = u.borrow();
        (s.scale, s.fonts, s.original_shown)
    });
    let id = item.CtlID as u16;
    let dc = item.hDC;
    let b = item.rcItem;
    let active = item.itemState & ODS_SELECTED != 0;
    let focused = item.itemState & ODS_FOCUS != 0 && GetFocus() == item.hwndItem;
    let disabled = item.itemState & ODS_DISABLED != 0;
    // Child HWND rectangles are clipped out of the parent's paint DC. Paint
    // the same row colors into those corners instead of a separate dark tile.
    let geometry = ShellGeometry::for_dpi(dpi);
    let panel_top = CONTROLS
        .iter()
        .find(|(control, _)| *control == id)
        .map(|(_, (_, y, _, _))| px(*y, dpi))
        .unwrap_or(0);
    let start = geometry.row_color(panel_top);
    let end = geometry.row_color((panel_top + b.bottom - b.top).min(geometry.height - 1));
    if !vertical_fill(dc, b, start, end) {
        flat(dc, &b, start);
    }

    let (fill, border, text) = match id {
        TRANSLATE => (
            if disabled {
                0x7892b5
            } else if active {
                0x82ace0
            } else {
                PRIMARY_BOTTOM
            },
            ACCENT,
            PRIMARY_INK,
        ),
        COPY => (if active { 0x385373 } else { 0x22344e }, 0x6486b1, FG),
        ORIGINAL => (if active { 0x2d4058 } else { 0x162130 }, 0x576e8b, FG),
        _ => (if active { 0x2d4058 } else { start }, 0x466180, FG),
    };
    let diameter = px(20, dpi);
    // Header glyphs rest directly on the glass unless focused/pressed.
    if id > CLOSE || active || focused {
        rounded(
            dc,
            b,
            diameter,
            Some(fill),
            if focused { SILVER } else { border },
        );
    }
    if id == TRANSLATE && !active && !disabled {
        primary_gradient(dc, b, diameter);
    }
    let fg = if disabled && id != TRANSLATE {
        MUTED
    } else {
        text
    };
    let x = b.left + (b.right - b.left) / 2;
    let y = b.top + (b.bottom - b.top) / 2;
    let u = px(4, dpi);
    let v = px(7, dpi);
    let pen = px(1, dpi);
    match id {
        BACK => {
            line(dc, x + u, y, x - u, y, fg, pen);
            line(dc, x - u, y, x, y - u, fg, pen);
            line(dc, x - u, y, x, y + u, fg, pen);
        }
        SETTINGS => {
            for (row, knob) in [(y - px(3, dpi), x - u), (y + px(3, dpi), x + u)] {
                line(dc, x - v, row, x + v, row, fg, pen);
                line(
                    dc,
                    knob,
                    row - px(2, dpi),
                    knob,
                    row + px(3, dpi),
                    fg,
                    px(2, dpi),
                );
            }
        }
        CLOSE => {
            line(dc, x - u, y - u, x + u + 1, y + u + 1, fg, pen);
            line(dc, x + u, y - u, x - u - 1, y + u + 1, fg, pen);
        }
        TRANSLATE => label(dc, f[4], b, "Dịch", fg, DT_CENTER),
        ORIGINAL => label(
            dc,
            f[1],
            b,
            if shown {
                "Hiện bản dịch"
            } else {
                "Hiện bản gốc"
            },
            fg,
            DT_CENTER,
        ),
        COPY => label(dc, f[1], b, "Sao chép", fg, DT_CENTER),
        _ => {}
    }
}

unsafe fn paint(hwnd: HWND) {
    let mut ps: PAINTSTRUCT = zeroed();
    let dc = BeginPaint(hwnd, &mut ps);
    if dc.is_null() {
        return;
    }
    let (dpi, fonts, status, err, ready) = UI.with(|u| {
        let s = u.borrow();
        (
            s.scale,
            s.fonts,
            s.status,
            s.error,
            !s.translation.is_empty(),
        )
    });
    let layout = |b| rect(dpi, b);
    let painted = UI.with(|u| {
        u.borrow()
            .shell
            .as_ref()
            .is_some_and(|shell| shell.blit(dc))
    });
    if !painted {
        flat(dc, &layout((0, 0, W, H)), BK);
    }
    for y in [60, 313] {
        line(
            dc,
            px(16, dpi),
            px(y, dpi),
            px(311, dpi),
            px(y, dpi),
            0x3b4d64,
            1,
        );
    }

    label(
        dc,
        fonts[0],
        layout((58, 13, 165, 32)),
        "NioTranslate",
        FG,
        DT_LEFT,
    );
    label(
        dc,
        fonts[1],
        layout((16, 72, 294, 22)),
        "Văn bản",
        FG,
        DT_LEFT,
    );
    rounded(
        dc,
        layout((16, 101, 294, 86)),
        px(24, dpi),
        Some(SOURCE_BG),
        0x506580,
    );
    label(
        dc,
        fonts[2],
        layout((16, 193, 294, 19)),
        "Enter để dịch · Shift+Enter xuống dòng",
        MUTED,
        DT_LEFT,
    );
    label(
        dc,
        fonts[1],
        layout((16, 226, 294, 20)),
        "Dịch sang",
        FG,
        DT_LEFT,
    );
    rounded(
        dc,
        layout((16, 252, 208, 41)),
        px(20, dpi),
        Some(SOURCE_BG),
        0x506580,
    );
    label(
        dc,
        fonts[1],
        layout((16, 326, 140, 22)),
        "Bản dịch",
        FG,
        DT_LEFT,
    );
    // The status strings and their success mark carry meaning independently of color.
    let status_color = if err {
        SILVER
    } else if ready {
        STATUS_READY
    } else {
        MUTED
    };
    let mut status_bounds = layout((156, 326, 154, 22));
    if ready && !err {
        let f = fonts[2];
        let old = if f.is_null() {
            null_mut()
        } else {
            SelectObject(dc, f)
        };
        let v = wide(status);
        let mut extent: SIZE = zeroed();
        let measured = GetTextExtentPoint32W(dc, v.as_ptr(), (v.len() - 1) as i32, &mut extent);
        if !old.is_null() {
            SelectObject(dc, old);
        }
        if measured != 0 {
            let full = status_bounds.right - status_bounds.left;
            let text_width = (extent.cx + 1).clamp(0, (full - px(16, dpi)).max(0));
            let start = status_bounds.right - text_width - px(14, dpi);
            let pen = px(1, dpi);
            line(
                dc,
                start,
                px(337, dpi),
                start + px(4, dpi),
                px(341, dpi),
                STATUS_READY,
                pen,
            );
            line(
                dc,
                start + px(4, dpi),
                px(341, dpi),
                start + px(10, dpi),
                px(334, dpi),
                STATUS_READY,
                pen,
            );
            status_bounds.left += px(16, dpi);
        }
    }
    label(dc, fonts[2], status_bounds, status, status_color, DT_RIGHT);
    rounded(
        dc,
        layout((16, 355, 294, 63)),
        px(24, dpi),
        Some(RESULT_BG),
        0x738fb4,
    );
    EndPaint(hwnd, &ps);
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_CREATE => {
            let instance = GetModuleHandleW(null());
            let dpi = GetDpiForWindow(hwnd).max(96);
            let src = CreateSolidBrush(color(SOURCE_BG));
            let result = CreateSolidBrush(color(RESULT_BG));
            UI.with(|u| {
                let mut s = u.borrow_mut();
                s.hwnd = hwnd;
                s.bg_source = src;
                s.bg_result = result;
            });
            let mut children = [null_mut(); 9];
            for (i, (id, _)) in CONTROLS.iter().enumerate() {
                children[i] = create_child(hwnd, *id, instance);
            }
            UI.with(|u| u.borrow_mut().controls = children);
            if children.iter().any(|p| p.is_null()) {
                return -1;
            }
            layout(hwnd, dpi);
            0
        }
        WM_DPICHANGED => {
            let dpi = ((w >> 16) as u32).max(96);
            let proposed = l as *const RECT;
            if !proposed.is_null() {
                SetWindowPos(
                    hwnd,
                    null_mut(),
                    (*proposed).left,
                    (*proposed).top,
                    px(W, dpi),
                    px(H, dpi),
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            layout(hwnd, dpi);
            0
        }
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            paint(hwnd);
            0
        }
        WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC => {
            let child = l as HWND;
            let (bg, brush) = UI.with(|u| {
                let s = u.borrow();
                if child == s.controls[(RESULT - BACK) as usize] {
                    (RESULT_BG, s.bg_result)
                } else {
                    (SOURCE_BG, s.bg_source)
                }
            });
            if brush.is_null() {
                return DefWindowProcW(hwnd, msg, w, l);
            }
            SetTextColor(w as HDC, FG_COLOR);
            SetBkColor(w as HDC, color(bg));
            brush as LRESULT
        }
        WM_DRAWITEM if l != 0 => {
            draw_button(&*(l as *const DRAWITEMSTRUCT));
            1
        }
        WM_COMMAND if (w >> 16) == 0 => {
            match (w & 0xffff) as u16 {
                BACK | CLOSE => {
                    ShowWindow(hwnd, SW_HIDE);
                }
                SETTINGS => crate::show_settings(),
                TRANSLATE => submit(),
                ORIGINAL => toggle_original(),
                COPY => copy_translation(hwnd),
                _ => return DefWindowProcW(hwnd, msg, w, l),
            }
            0
        }
        WM_CLOSE => {
            ShowWindow(hwnd, SW_HIDE);
            0
        }
        WM_NCDESTROY => {
            let s = UI.with(|u| std::mem::take(&mut *u.borrow_mut()));
            for f in s.fonts {
                if !f.is_null() {
                    DeleteObject(f);
                }
            }
            for b in [s.bg_source, s.bg_result] {
                if !b.is_null() {
                    DeleteObject(b);
                }
            }
            DefWindowProcW(hwnd, msg, w, l)
        }
        _ => DefWindowProcW(hwnd, msg, w, l),
    }
}

const FG_COLOR: u32 = 0xfff7f4;

#[cfg(test)]
mod shell_tests {
    use super::*;

    #[test]
    fn palette_is_navy_blue_and_silver() {
        for color in [
            BK,
            SHELL_TOP,
            RIM_TOP,
            RIM_BOTTOM,
            SILVER,
            SOURCE_BG,
            RESULT_BG,
            FG,
            MUTED,
            ACCENT,
            STATUS_READY,
            PRIMARY_TOP,
            PRIMARY_BOTTOM,
            PRIMARY_INK,
        ] {
            let (r, g, b) = ((color >> 16) & 0xff, (color >> 8) & 0xff, color & 0xff);
            assert!(r <= g && g <= b, "non-blue palette value: #{color:06X}");
        }
        assert_ne!(PRIMARY_TOP, PRIMARY_BOTTOM);
        assert_ne!(STATUS_READY, MUTED);
    }

    #[test]
    fn footer_actions_fit_inside_the_shell_at_common_dpi() {
        for dpi in [96, 120, 144, 192] {
            let geometry = ShellGeometry::for_dpi(dpi);
            for (_, bounds) in CONTROLS
                .iter()
                .filter(|(id, _)| matches!(*id, ORIGINAL | COPY))
            {
                let bounds = rect(dpi, *bounds);
                assert!(geometry.height - bounds.bottom >= px(15, dpi) - 1);
                for y in bounds.top..bounds.bottom {
                    let (left, right) = geometry.span(y);
                    assert!(bounds.left >= left && bounds.right <= right);
                }
            }
        }
    }

    #[test]
    fn shell_mask_and_single_rim_agree_at_100_125_150_200_percent() {
        for (dpi, width, height) in [
            (96, 326, 480),
            (120, 408, 600),
            (144, 489, 720),
            (192, 652, 960),
        ] {
            let shell = ShellSurface::for_dpi(dpi);
            let g = shell.geometry;
            assert_eq!((g.width, g.height), (width, height));
            let region = unsafe { g.region() };
            assert!(!region.is_null());
            for y in 0..height {
                let (l, r) = g.span(y);
                assert_eq!(g.span(height - 1 - y), (l, r));
                assert_eq!((l, r), (width - r, width - l));
                for (x, expected) in [(l - 1, false), (l, true), (r - 1, true), (r, false)] {
                    assert_eq!(
                        unsafe { PtInRegion(region, x, y) } != 0,
                        expected,
                        "DPI {dpi}, mask boundary ({x},{y})"
                    );
                }
                for x in l..r {
                    let pixel = shell.pixels[(y * width + x) as usize];
                    let ground = g.row_color(y);
                    assert!(g.depth(x, y) >= -0.001);
                    let amount = g.stroke_coverage(x, y);
                    if amount == 0.0 {
                        assert_eq!(pixel, ground, "DPI {dpi}, detached stroke ({x},{y})");
                    } else if amount >= 0.05 {
                        assert_ne!(pixel, ground, "DPI {dpi}, missing stroke ({x},{y})");
                    }
                }
            }
            // The thin glint follows the top rim; an interior row cannot carry it.
            let glint_x = px(70, dpi);
            let end_x = px(267, dpi);
            assert!(shell.pixels[glint_x as usize] > shell.pixels[end_x as usize]);
            let inside = px(3, dpi);
            assert_eq!(
                shell.pixels[(inside * width + glint_x) as usize],
                g.row_color(inside)
            );
            unsafe { DeleteObject(region) };
        }
    }
}
