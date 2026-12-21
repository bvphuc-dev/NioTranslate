//! Native composer; its window and controls belong to the application's UI thread.
use std::{
    cell::{Cell, RefCell},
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
            DRAWITEMSTRUCT, EM_GETFIRSTVISIBLELINE, EM_LIMITTEXT, EM_LINESCROLL, EM_SETMARGINS,
            EM_SETSEL, ODS_DISABLED, ODS_FOCUS, ODS_SELECTED,
        },
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::{
            GetCapture, GetFocus, GetKeyState, ReleaseCapture, SetCapture, SetFocus, VK_CONTROL,
            VK_ESCAPE, VK_MENU, VK_RETURN, VK_SHIFT, VK_TAB,
        },
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};

const W: i32 = 326;
const H: i32 = 480;
use crate::glass_windows as theme;

const BK: u32 = theme::FALLBACK_BG_RGB;
const SILVER: u32 = theme::RAIL_RIM[0].1;
const SOURCE_BG: u32 = theme::FALLBACK_BG_RGB;
const RESULT_BG: u32 = theme::TEXT_WELL_RGB;
const FG: u32 = theme::TEXT_RGB;
const MUTED: u32 = theme::PANEL_MUTED_RGB;
const ACCENT: u32 = theme::ACCENT_RGB;
const STATUS_READY: u32 = theme::PANEL_STATUS_RGB;
const PRIMARY_TOP: u32 = theme::RAIL_RIM[0].1;
const PRIMARY_BOTTOM: u32 = theme::ACCENT_RGB;
const PRIMARY_INK: u32 = theme::FALLBACK_BG_RGB;
const CF_UNICODETEXT: u32 = 13; // WinUser.h; only this clipboard format is written.
const EDIT_CLASS: &str = "EDIT";
const BUTTON_CLASS: &str = "BUTTON";
const CLASS: &str = "NioTranslate.NativeComposer.v1";
const SUBCLASS: usize = 1;
const STATUS_PULSE_TIMER: usize = 0x4e50;
const STATUS_TRANSLATING: u32 = 0xF0C65B;
const STATUS_TRANSLATED: u32 = 0x80DDA0;
const PRIMARY_BUTTON_TEXT: &str = "Dịch";
const PRIMARY_BUTTON_DIP: i32 = 15;
const PRIMARY_BUTTON_WEIGHT: i32 = 600;
const PRIMARY_BUTTON_FONT_SLOT: usize = 6;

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

const TARGET_CARD: Bounds = (16, 234, 208, 41);
const RESULT_CARD: Bounds = (16, 319, 294, 100);
const RESULT_VIEWPORT: Bounds = (24, 327, 276, 84);
const RESULT_CAPTION_Y: i32 = 293;
const RESULT_STYLE: u32 = (ES_MULTILINE | ES_AUTOVSCROLL | ES_READONLY) as u32 | WS_VSCROLL;

const CONTROLS: [(u16, Bounds); 9] = [
    (BACK, (15, 13, 32, 32)),
    (SETTINGS, (239, 13, 32, 32)),
    (CLOSE, (279, 13, 32, 32)),
    (SOURCE, (24, 110, 276, 67)),
    (TARGET, (24, 245, 190, 24)),
    (TRANSLATE, (233, 234, 77, 41)),
    (RESULT, RESULT_VIEWPORT),
    (ORIGINAL, (16, 429, 138, 36)),
    (COPY, (163, 429, 147, 36)),
];

const MIN_PANEL_W: i32 = 286;
const MIN_PANEL_H: i32 = 378;

// Layout dimensions can reflow without reducing the font DPI. Only fall back to
// a compact raster DPI when the physically available work area cannot fit even
// the reduced main/target/result arrangement.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Panel {
    dpi: u32,
    width: i32,
    height: i32,
}

impl Panel {
    fn full(dpi: u32) -> Self {
        Self {
            dpi: dpi.clamp(48, 768),
            width: W,
            height: H,
        }
    }
    fn physical(self) -> (i32, i32) {
        (px(self.width, self.dpi), px(self.height, self.dpi))
    }
    fn cuts(self) -> (i32, i32, i32) {
        let total = H - self.height;
        let src = (total * 2 / 5).min(40);
        (W - self.width, src, total - src)
    }
    fn control(self, id: u16, default: Bounds) -> Bounds {
        let (x, y, w, h) = default;
        let (wide, source, result) = self.cuts();
        match id {
            SETTINGS | CLOSE => (x - wide, y, w, h),
            SOURCE => (x, y, w - wide, h - source),
            TARGET => (x, y - source, w - wide, h),
            TRANSLATE => (x - wide, y - source, w, h),
            RESULT => (x, y - source, w - wide, h - result),
            ORIGINAL => (x, y - source - result, w - wide / 2, h),
            COPY => (x - wide / 2, y - source - result, w - (wide - wide / 2), h),
            _ => default,
        }
    }
}

#[derive(Clone, Copy)]
struct Placement {
    panel: Panel,
    x: i32,
    y: i32,
}

fn place_in_work_area(
    work: RECT,
    actual_dpi: u32,
    desired: Option<(i32, i32)>,
) -> Option<Placement> {
    let actual = actual_dpi.clamp(96, 768);
    let gutter = i64::from(px(8, actual));
    let (l, t, r, b) = (
        i64::from(work.left) + gutter,
        i64::from(work.top) + gutter,
        i64::from(work.right) - gutter,
        i64::from(work.bottom) - gutter,
    );
    let (width, height) = (r - l, b - t);
    let dpi = i64::from(actual)
        .min(width * 96 / i64::from(MIN_PANEL_W))
        .min(height * 96 / i64::from(MIN_PANEL_H));
    if dpi < 48 {
        return None;
    }
    let panel = Panel {
        dpi: dpi as u32,
        width: W.min((width * 96 / dpi).min(i64::from(W)) as i32),
        height: H.min((height * 96 / dpi).min(i64::from(H)) as i32),
    };
    let (w, h) = panel.physical();
    let (w, h) = (i64::from(w), i64::from(h));
    if w > width || h > height {
        return None;
    }
    let (x, y) = desired.map_or_else(
        || {
            (
                i64::from(work.right) - w - i64::from(px(70, actual)),
                t + (height - h) / 2,
            )
        },
        |(x, y)| (i64::from(x), i64::from(y)),
    );
    Some(Placement {
        panel,
        x: x.clamp(l, r - w) as i32,
        y: y.clamp(t, b - h) as i32,
    })
}

#[derive(Clone, Copy)]
struct ShellGeometry {
    width: i32,
    height: i32,
    radius: f32,
    stroke: f32,
}

impl ShellGeometry {
    fn for_dpi(dpi: u32) -> Self {
        Self::for_panel(Panel::full(dpi))
    }

    fn for_panel(panel: Panel) -> Self {
        let scale = panel.dpi as f32 / 96.0;
        let (width, height) = panel.physical();
        Self {
            width,
            height,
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
        self.composer_tint(y)
    }

    fn glass_pixel(self, y: i32) -> u32 {
        let t = y as f32 / (self.height - 1).max(1) as f32;
        premultiplied(self.composer_tint(y), theme::panel_body_at(t).alpha)
    }

    fn composer_tint(self, y: i32) -> u32 {
        let t = (y as f32 / (self.height - 1).max(1) as f32).clamp(0., 1.);
        if t < 0.53 {
            theme::mix_rgb(0x263A50, 0x17293D, t / 0.53)
        } else {
            theme::mix_rgb(0x17293D, 0x0D1928, (t - 0.53) / 0.47)
        }
    }

    fn glass_with_glint(self, x: i32, y: i32) -> u32 {
        let glass = self.glass_pixel(y);
        let along = (x as f32 + 0.5) / self.width.max(1) as f32;
        let hi = smooth01(1.0 - ((along - 0.23) / 0.22).abs());
        let fall = smooth01(1.0 - (y as f32 + 0.5) / (self.radius * 0.95).max(1.));
        // Subtle, directional sheen inside the DWM contour; never a second stroke.
        alpha_over(premultiplied(0xABC6DB, hi * fall * 0.045), glass)
    }

    // Reflection changes the coverage of the one rim, never adds another line.
    fn stroke_tint(self, x: i32, y: i32) -> theme::Material {
        let along = (x as f32 + 0.5) / self.width as f32;
        let rise = smooth01(1.0 - ((along - 0.21) / 0.30).abs());
        let top_fade = smooth01(1.0 - (y as f32 + 0.5) / (self.radius * 0.95));
        let rim = theme::rail_rim_at(y as f32 / (self.height - 1) as f32);
        theme::Material {
            rgb: rim.rgb,
            alpha: rim.alpha * (0.78 + 0.22 * rise * top_fade),
        }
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
    #[cfg(test)]
    fn for_dpi(dpi: u32) -> Self {
        Self::with_backdrop(dpi, false)
    }

    fn for_compositor_rounded_window(panel: Panel) -> Self {
        let geometry = ShellGeometry::for_panel(panel);
        let mut pixels = vec![0; geometry.width as usize * geometry.height as usize];
        // The compositor owns the rounded outer contour. Never carve out a
        // second client-only corner that exposes the bright Windows acrylic.
        for (y, row) in pixels.chunks_exact_mut(geometry.width as usize).enumerate() {
            for (x, pixel) in row.iter_mut().enumerate() {
                *pixel = geometry.glass_with_glint(x as i32, y as i32);
            }
        }
        Self { geometry, pixels }
    }

    #[cfg(test)]
    fn with_backdrop(dpi: u32, acrylic: bool) -> Self {
        Self::with_panel_backdrop(Panel::full(dpi), acrylic)
    }

    fn with_panel_backdrop(panel: Panel, acrylic: bool) -> Self {
        let geometry = ShellGeometry::for_panel(panel);
        let ShellGeometry {
            width,
            height,
            radius,
            stroke,
            ..
        } = geometry;
        let mut pixels = vec![0; width as usize * height as usize];
        let side = (stroke + 1.0).ceil() as i32;
        for y in 0..height {
            let ground = geometry.row_color(y);
            let row = &mut pixels[y as usize * width as usize..(y + 1) as usize * width as usize];
            let (left, right) = geometry.span(y);
            let base = if acrylic {
                geometry.glass_pixel(y)
            } else {
                0xff00_0000 | ground
            };
            row[left as usize..right as usize].fill(base);
            let mut tint = |x| {
                let amount = geometry.stroke_coverage(x, y);
                if amount > 0.0 {
                    let rim = geometry.stroke_tint(x, y);
                    let opacity = amount * rim.alpha;
                    row[x as usize] = if acrylic {
                        alpha_over(premultiplied(rim.rgb, opacity), base)
                    } else {
                        0xff00_0000 | theme::mix_rgb(ground, rim.rgb, opacity)
                    };
                }
            };
            if (y.min(height - 1 - y) as f32) < radius + stroke + 1.0 {
                for x in left..right {
                    tint(x);
                }
            } else {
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

    fn pixel(&self, x: i32, y: i32) -> u32 {
        if (0..self.geometry.width).contains(&x) && (0..self.geometry.height).contains(&y) {
            self.pixels[(y * self.geometry.width + x) as usize]
        } else {
            0
        }
    }

    unsafe fn blit(&self, dc: HDC) -> bool {
        let ShellGeometry { width, height, .. } = self.geometry;
        blit_pixels(dc, 0, 0, width, height, &self.pixels)
    }
}

fn dib_info(width: i32, height: i32) -> BITMAPINFO {
    unsafe {
        BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..zeroed()
            },
            ..zeroed()
        }
    }
}

unsafe fn blit_pixels(dc: HDC, x: i32, y: i32, width: i32, height: i32, pixels: &[u32]) -> bool {
    let bmi = dib_info(width, height);
    StretchDIBits(
        dc,
        x,
        y,
        width,
        height,
        0,
        0,
        width,
        height,
        pixels.as_ptr().cast(),
        &bmi,
        DIB_RGB_COLORS,
        SRCCOPY,
    ) > 0
}

struct PaintDib {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    bits: *mut u32,
    width: i32,
    height: i32,
}

impl PaintDib {
    unsafe fn new(width: i32, height: i32) -> Option<Self> {
        if width <= 0 || height <= 0 {
            return None;
        }
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return None;
        }
        let mut bits = null_mut();
        let info = dib_info(width, height);
        let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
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
        bits.cast::<u32>()
            .write_bytes(0, width as usize * height as usize);
        Some(Self {
            dc,
            bitmap,
            previous,
            bits: bits.cast(),
            width,
            height,
        })
    }

    fn pixels_mut(&mut self) -> &mut [u32] {
        // All pixels are initialized; GDI must flush before the caller reads them.
        unsafe {
            std::slice::from_raw_parts_mut(self.bits, self.width as usize * self.height as usize)
        }
    }
}

impl Drop for PaintDib {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            DeleteDC(self.dc);
            DeleteObject(self.bitmap);
        }
    }
}

thread_local! {
    static MATTE_CACHE: RefCell<Option<(PaintDib, PaintDib)>> = const { RefCell::new(None) };
}

fn alpha_over(front: u32, back: u32) -> u32 {
    let inv = 255 - (front >> 24);
    [24u32, 16, 8, 0].into_iter().fold(0, |packed, shift| {
        let f = (front >> shift) & 0xff;
        let b = (back >> shift) & 0xff;
        packed | ((f + (b * inv + 127) / 255).min(255) << shift)
    })
}

fn matte_overlay(black: u32, white: u32, back: u32) -> u32 {
    let black = black & 0x00ff_ffff;
    let white = white & 0x00ff_ffff;
    if black == 0 && white == 0x00ff_ffff {
        return back;
    }
    // All chrome uses grayscale antialiasing. The black matte already holds
    // premultiplied color; the white/black channel difference is uncovered alpha.
    let uncovered = [16_u32, 8, 0]
        .into_iter()
        .map(|s| ((white >> s) & 0xff).saturating_sub((black >> s) & 0xff))
        .min()
        .unwrap_or(255);
    alpha_over(((255 - uncovered) << 24) | black, back)
}

unsafe fn paint_over_glass(
    dc: HDC,
    output: RECT,
    base: impl Fn(i32, i32) -> u32,
    content: impl Fn(HDC),
    cache_main: bool,
) -> bool {
    let width = output.right - output.left;
    let height = output.bottom - output.top;
    let mut saved = if cache_main {
        MATTE_CACHE.with(|slot| slot.take())
    } else {
        None
    };
    if !saved
        .as_ref()
        .is_some_and(|(a, _)| (a.width, a.height) == (width, height))
    {
        let (Some(black), Some(white)) =
            (PaintDib::new(width, height), PaintDib::new(width, height))
        else {
            return false;
        };
        saved = Some((black, white));
    }
    let (mut dark, mut light) = saved.unwrap();
    dark.pixels_mut().fill(0);
    light.pixels_mut().fill(0x00ff_ffff);
    content(dark.dc);
    content(light.dc);
    GdiFlush();
    for (i, (black, &white)) in dark
        .pixels_mut()
        .iter_mut()
        .zip(light.pixels_mut().iter())
        .enumerate()
    {
        *black = matte_overlay(*black, white, base(i as i32 % width, i as i32 / width));
    }
    let ok = blit_pixels(
        dc,
        output.left,
        output.top,
        width,
        height,
        dark.pixels_mut(),
    );
    if cache_main {
        MATTE_CACHE.with(|slot| slot.replace(Some((dark, light))));
    }
    ok
}

fn premultiplied(rgb: u32, coverage: f32) -> u32 {
    let alpha = (255.0 * coverage.clamp(0.0, 1.0)).round() as u32;
    let channels = [16u32, 8, 0].into_iter().fold(0, |packed, shift| {
        let channel = (rgb >> shift) & 0xff;
        packed | (((channel * alpha + 127) / 255) << shift)
    });
    (alpha << 24) | channels
}

fn smooth01(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

struct Ui {
    hwnd: HWND,
    controls: [HWND; 9],
    fonts: [HFONT; PRIMARY_BUTTON_FONT_SLOT + 1],
    bg_source: HBRUSH,
    bg_result: HBRUSH,
    shell: Option<ShellSurface>,
    acrylic: bool,
    panel: Panel,
    busy: bool,
    source_used: String,
    translation: String,
    original_shown: bool,
    manually_placed: bool,
    saved_target: String,
    pulse: u8,
    status: &'static str,
    error: bool,
    ime: HWND,
}

impl Default for Ui {
    fn default() -> Self {
        Self {
            hwnd: null_mut(),
            controls: [null_mut(); 9],
            fonts: [null_mut(); PRIMARY_BUTTON_FONT_SLOT + 1],
            bg_source: null_mut(),
            bg_result: null_mut(),
            shell: None,
            acrylic: false,
            panel: Panel::full(96),
            busy: false,
            source_used: String::new(),
            translation: String::new(),
            original_shown: false,
            manually_placed: false,
            saved_target: String::new(),
            pulse: 0,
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
    (a * dpi.clamp(48, 768) as i32 + 48) / 96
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

// Classic multiline EDIT treats CRLF as a hard line break. Normalize only the
// display buffer; both the source and full-copy result retain their original text.
fn edit_lines(text: &str) -> String {
    let mut display = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' || ch == '\n' {
            if ch == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            display.push_str("\r\n");
        } else {
            display.push(ch);
        }
    }
    display
}

unsafe fn set_result_text(hwnd: HWND, text: &str) {
    if hwnd.is_null() {
        return;
    }
    SetWindowTextW(hwnd, wide(&edit_lines(text)).as_ptr());
    SendMessageW(hwnd, EM_SETSEL, 0, 0);
    let first_line = SendMessageW(hwnd, EM_GETFIRSTVISIBLELINE, 0, 0);
    if first_line > 0 {
        SendMessageW(hwnd, EM_LINESCROLL, 0, -first_line);
    }
}

// WM_MOUSEWHEEL may be sent to the focused input rather than the edit under the
// pointer, depending on the user's Windows wheel-routing setting. Forward only
// when the pointer is over the result, without moving edit focus or touching IME.
unsafe fn wheel_over_result(w: WPARAM, l: LPARAM) -> bool {
    let result = control(RESULT);
    let mut bounds: RECT = zeroed();
    if result.is_null() || GetWindowRect(result, &mut bounds) == 0 {
        return false;
    }
    let point = POINT {
        x: l as i16 as i32,
        y: (l >> 16) as i16 as i32,
    };
    if point.x < bounds.left
        || point.x >= bounds.right
        || point.y < bounds.top
        || point.y >= bounds.bottom
    {
        return false;
    }
    SendMessageW(result, WM_MOUSEWHEEL, w, l);
    true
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
        s.pulse = 0;
        s.status = "Đang dịch";
        s.error = false;
    });
    let owner = UI.with(|u| u.borrow().hwnd);
    if !owner.is_null() { SetTimer(owner, STATUS_PULSE_TIMER, 110, None); }
    set_result_text(control(RESULT), "");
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
        let owner = UI.with(|u| u.borrow().hwnd);
        if !owner.is_null() { KillTimer(owner, STATUS_PULSE_TIMER); }
        set_result_text(control(RESULT), &display);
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
        set_result_text(control(RESULT), &text);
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

unsafe fn monitor_work(monitor: HMONITOR) -> RECT {
    let mut mi: MONITORINFO = zeroed();
    mi.cbSize = size_of::<MONITORINFO>() as u32;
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

unsafe fn work_area() -> RECT {
    let mut p: POINT = zeroed();
    GetCursorPos(&mut p);
    monitor_work(MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST))
}

unsafe fn fit_window(hwnd: HWND, placement: Placement, raise: bool) {
    let (width, height) = placement.panel.physical();
    let mut current: RECT = zeroed();
    if raise
        || GetWindowRect(hwnd, &mut current) == 0
        || (
            current.left,
            current.top,
            current.right - current.left,
            current.bottom - current.top,
        ) != (placement.x, placement.y, width, height)
    {
        SetWindowPos(
            hwnd,
            if raise { HWND_TOPMOST } else { null_mut() },
            placement.x,
            placement.y,
            width,
            height,
            SWP_NOACTIVATE | if raise { 0 } else { SWP_NOZORDER },
        );
    }
    if UI.with(|u| u.borrow().panel != placement.panel) {
        layout(hwnd, placement.panel);
    }
}

unsafe fn fit_existing(hwnd: HWND) {
    let mut current: RECT = zeroed();
    let desired = (GetWindowRect(hwnd, &mut current) != 0).then_some((current.left, current.top));
    let work = monitor_work(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST));
    if let Some(placement) = place_in_work_area(work, GetDpiForWindow(hwnd), desired) {
        fit_window(hwnd, placement, false);
    }
}

unsafe fn font(dpi: u32, size: i32, weight: i32) -> HFONT {
    font_with_quality(dpi, size, weight, CLEARTYPE_QUALITY as u32)
}

unsafe fn chrome_font(dpi: u32, size: i32, weight: i32) -> HFONT {
    font_with_quality(dpi, size, weight, ANTIALIASED_QUALITY as u32)
}

unsafe fn font_with_quality(dpi: u32, size: i32, weight: i32, quality: u32) -> HFONT {
    let face = wide(crate::glass_windows::ui_face());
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
        quality,
        0,
        face.as_ptr(),
    )
}

#[link(name = "dwmapi")]
extern "system" {
    fn DwmSetWindowAttribute(
        hwnd: HWND,
        attribute: u32,
        value: *const std::ffi::c_void,
        bytes: u32,
    ) -> i32;
}

unsafe fn window_material(hwnd: HWND, panel: Panel, try_glass: bool) -> bool {
    // Windows cannot apply system rounded corners to a region-shaped HWND.
    // Make this a rectangular, thick-frame-eligible popup only in acrylic mode.
    // Its caption stays client-rendered (no native caption bar or resize hit).
    if try_glass && theme::prefer_round_corners(hwnd) {
        if SetWindowRgn(hwnd, null_mut(), 0) != 0 && theme::apply_acrylic(hwnd) {
            const DWMWA_BORDER_COLOR: u32 = 34;
            let rim = theme::colorref(0x536B81);
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, (&rim as *const u32).cast(), 4);
            return true;
        }
    }
    let _ = theme::apply(hwnd, [0; 4]);
    let rgn = ShellGeometry::for_panel(panel).region();
    if !rgn.is_null() && SetWindowRgn(hwnd, rgn, 0) == 0 {
        DeleteObject(rgn);
    }
    false
}

// SOURCE remains the same native EDIT class and message path. A documented
// independent Win32 layer gives its native paint a fully opaque surface.
unsafe fn source_is_opaque_layer(hwnd: HWND) -> bool {
    if hwnd.is_null() || GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_LAYERED == 0 {
        return false;
    }
    let (mut alpha, mut flags) = (0, 0);
    GetLayeredWindowAttributes(hwnd, null_mut(), &mut alpha, &mut flags) != 0
        && alpha == 255 && flags == LWA_ALPHA
}

unsafe fn composer_material(hwnd: HWND, panel: Panel) -> bool {
    // Older or restricted systems use the existing solid parent and the same
    // native EDIT renderer. No Source PrintClient path in either mode.
    let opaque_source = source_is_opaque_layer(control(SOURCE));
    window_material(hwnd, panel, opaque_source && theme::allow_translucency())
}

fn buffered_aux_edit(id: usize) -> bool {
    id == TARGET as usize || id == RESULT as usize
}

fn shell_for_material(panel: Panel, acrylic: bool) -> ShellSurface {
    if acrylic {
        ShellSurface::for_compositor_rounded_window(panel)
    } else {
        ShellSurface::with_panel_backdrop(panel, false)
    }
}

unsafe fn refresh_glass(hwnd: HWND) {
    let (panel, current, initialized) = UI.with(|u| {
        let s = u.borrow();
        (s.panel, s.acrylic, s.shell.is_some())
    });
    if !initialized {
        return;
    }
    let acrylic = composer_material(hwnd, panel);
    if acrylic != current {
        let shell = shell_for_material(panel, acrylic);
        UI.with(|u| {
            let mut s = u.borrow_mut();
            s.acrylic = acrylic;
            s.shell = Some(shell);
        });
        repaint();
    }
}

unsafe fn layout(hwnd: HWND, panel: Panel) {
    let dpi = panel.dpi;
    let acrylic = composer_material(hwnd, panel);
    let shell = shell_for_material(panel, acrylic);
    let f = [
        chrome_font(dpi, 17, 650),
        chrome_font(dpi, 13, 600),
        chrome_font(dpi, 11, 400),
        font(dpi, 18, 500),
        chrome_font(dpi, 14, 550),
        font(dpi, 14, 550),
        chrome_font(dpi, PRIMARY_BUTTON_DIP, PRIMARY_BUTTON_WEIGHT),
    ];
    let (controls, previous) = UI.with(|u| {
        let mut s = u.borrow_mut();
        s.panel = panel;
        s.acrylic = acrylic;
        s.shell = Some(shell);
        (s.controls, std::mem::replace(&mut s.fonts, f))
    });
    for (index, &(id, bounds)) in CONTROLS.iter().enumerate() {
        let child = controls[index];
        if child.is_null() {
            continue;
        }
        let r = rect(dpi, panel.control(id, bounds));
        SetWindowPos(
            child,
            null_mut(),
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
        let base_font = f[match id {
            SOURCE | RESULT => 3,
            TARGET => 5,
            TRANSLATE => PRIMARY_BUTTON_FONT_SLOT,
            _ => 4,
        }];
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
        TRANSLATE => PRIMARY_BUTTON_TEXT,
        ORIGINAL => "Hiện bản gốc",
        COPY => "Sao chép",
        _ => "",
    });
    let more = match id {
        SOURCE => (ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32,
        TARGET => ES_AUTOHSCROLL as u32,
        RESULT => RESULT_STYLE,
        _ => BS_OWNERDRAW as u32,
    };
    let create = |extended, side| CreateWindowExW(
        extended, kind.as_ptr(), title.as_ptr(), WS_CHILD | WS_VISIBLE | WS_TABSTOP | more,
        0, 0, side, side, parent, id as usize as HMENU, instance, null(),
    );
    let child = if id == SOURCE {
        // Parent is still hidden and this child has never held a draft or
        // keyboard focus. If initialization fails, replace only this empty
        // initial HWND, before installing its subclass or exposing anything.
        let isolated = create(WS_EX_LAYERED, 1);
        if !isolated.is_null()
            && GetClassLongW(isolated, GCL_STYLE) & (CS_OWNDC | CS_CLASSDC) == 0
            && SetLayeredWindowAttributes(isolated, 0, 255, LWA_ALPHA) != 0
            && source_is_opaque_layer(isolated)
        {
            isolated
        } else {
            if !isolated.is_null() {
                DestroyWindow(isolated);
            }
            create(0, 0)
        }
    } else {
        create(0, 0)
    };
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

fn is_source_select_all_key(msg: u32, key: WPARAM, ctrl: bool, alt: bool, shift: bool) -> bool {
    msg == WM_KEYDOWN && key == b'A' as WPARAM && ctrl && !alt && !shift
}

/// Consume only the native Source's Ctrl+A before TranslateMessage can add
/// WM_CHAR 0x01. Delete, Backspace, clipboard and undo stay with native EDIT.
pub(crate) fn pretranslate_message(msg: &MSG) -> bool {
    if msg.message != WM_KEYDOWN || msg.wParam != b'A' as WPARAM {
        return false;
    }
    let source = control(SOURCE);
    if source.is_null() || msg.hwnd != source || UI.with(|u| u.borrow().ime == source) {
        return false;
    }
    unsafe {
        if GetFocus() != source || !is_source_select_all_key(
            msg.message, msg.wParam, GetKeyState(VK_CONTROL as i32) < 0,
            GetKeyState(VK_MENU as i32) < 0, GetKeyState(VK_SHIFT as i32) < 0,
        ) {
            return false;
        }
        SendMessageW(source, EM_SETSEL, 0, -1);
    }
    true
}

/// Show the persistent composer and focus the Unicode input control.
pub fn show() {
    unsafe {
        let mut hwnd = UI.with(|u| u.borrow().hwnd);
        let mut pos: RECT = zeroed();
        let keep = !hwnd.is_null() && UI.with(|u| u.borrow().manually_placed) && GetWindowRect(hwnd, &mut pos) != 0;
        let desired = keep.then_some((pos.left, pos.top));
        let work = if keep { monitor_work(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST)) } else { work_area() };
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
            let Some(initial) = place_in_work_area(work, 96, None) else {
                return;
            };
            let (width, height) = initial.panel.physical();
            hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                class.as_ptr(),
                wide("NioTranslate").as_ptr(),
                WS_POPUP | WS_THICKFRAME | WS_CLIPCHILDREN,
                initial.x,
                initial.y,
                width,
                height,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            if hwnd.is_null() {
                return;
            }
        }
        let dpi = GetDpiForWindow(hwnd);
        let Some(first) = place_in_work_area(work, dpi, desired) else {
            return;
        };
        fit_window(hwnd, first, true);
        // If this moved an existing panel across monitors, WM_DPICHANGED has
        // run synchronously. Read the DPI of that actual HWND, not the cursor.
        let target_dpi = GetDpiForWindow(hwnd);
        if target_dpi != dpi {
            if let Some(final_place) = place_in_work_area(work, target_dpi, desired) {
                fit_window(hwnd, final_place, false);
            }
        }
        let saved = crate::settings_current().target_lang;
        let field = control(TARGET);
        if !field.is_null() {
            let current = target_code(&text_of(field));
            let apply = UI.with(|u| {
                let mut s = u.borrow_mut();
                let apply = s.saved_target.is_empty() || (s.saved_target != saved && current == s.saved_target);
                s.saved_target.clone_from(&saved);
                apply
            });
            if apply {
                let display = match saved.as_str() { "vi" => "Tiếng Việt", "en" => "Tiếng Anh", "zh" => "Tiếng Trung", "ja" => "Tiếng Nhật", "ko" => "Tiếng Hàn", "fr" => "Tiếng Pháp", x => x };
                SetWindowTextW(field, wide(display).as_ptr());
            }
        }
        ShowWindow(hwnd, SW_SHOWNORMAL);
        SetForegroundWindow(hwnd);
        let source = control(SOURCE);
        if !source.is_null() {
            SetFocus(source);
        }
    }
}

fn native_ink_present(pixels: &[u32], bg: u32) -> bool {
    let mut has_background = false;
    let mut has_ink = false;
    for &pixel in pixels {
        let rgb = pixel & 0x00ff_ffff;
        has_background |= rgb == bg;
        // Ink or native selection text must have at least one genuinely bright
        // line pixel; an untouched fill or a completely wrong solid surface
        // cannot certify that the default Edit was actually rendered.
        has_ink |= [16, 8, 0]
            .into_iter()
            .all(|shift| ((rgb >> shift) & 0xff_u32) >= 124);
        if has_background && has_ink {
            return true;
        }
    }
    false
}

unsafe fn paint_buffered_aux_edit(hwnd: HWND, id: usize) -> bool {
    if !buffered_aux_edit(id) {
        return false; // SOURCE always has one renderer: native EDIT.
    }
    let mut rc: RECT = zeroed();
    if GetClientRect(hwnd, &mut rc) == 0 {
        return false;
    }
    let Some(mut dib) = PaintDib::new(rc.right - rc.left, rc.bottom - rc.top) else {
        return false;
    };
    let bg = if id == RESULT as usize {
        RESULT_BG
    } else {
        SOURCE_BG
    };
    dib.pixels_mut().fill(0xff00_0000 | bg);
    DefSubclassProc(
        hwnd, WM_PRINTCLIENT, dib.dc as WPARAM, (PRF_CLIENT | PRF_ERASEBKGND) as LPARAM,
    );
    GdiFlush();
    if GetWindowTextLengthW(hwnd) > 0 && !native_ink_present(dib.pixels_mut(), bg) {
        return false;
    }
    let mut ps: PAINTSTRUCT = zeroed();
    let dc = BeginPaint(hwnd, &mut ps);
    if dc.is_null() {
        return false;
    }
    let (width, height) = (dib.width, dib.height);
    for pixel in dib.pixels_mut() {
        *pixel |= 0xff00_0000;
    }
    let ok = blit_pixels(dc, 0, 0, width, height, dib.pixels_mut());
    EndPaint(hwnd, &ps);
    if !ok {
        // Let the default Edit get another native update if the DC was lost.
        InvalidateRect(hwnd, null(), 1);
    }
    ok
}

#[derive(Clone, Copy)]
struct ResultScroll {
    at: RECT,
    arrow: i32,
    thumb: (i32, i32), // relative to the rail's screen-space top
    low: i32,
    high: i32,
}

impl ResultScroll {
    fn active(self) -> bool {
        self.low < self.high && self.thumb.0 < self.thumb.1
    }

    fn line_at(self, screen_y: i32, grab: i32) -> i32 {
        let travel =
            (self.at.bottom - self.at.top - self.arrow * 2 - (self.thumb.1 - self.thumb.0)).max(1);
        let along = (screen_y - self.at.top - self.arrow - grab).clamp(0, travel);
        let length = i64::from(self.high) - i64::from(self.low);
        (i64::from(self.low)
            + (i64::from(along) * length + i64::from(travel / 2)) / i64::from(travel))
            as i32
    }
}

#[derive(Clone, Copy)]
struct ThumbDrag {
    hwnd: HWND,
    grab: i32,
}
thread_local! {
    static RESULT_DRAG: Cell<Option<ThumbDrag>> = const { Cell::new(None) };
}

unsafe fn result_scroll(hwnd: HWND) -> Option<ResultScroll> {
    let mut bar = SCROLLBARINFO {
        cbSize: size_of::<SCROLLBARINFO>() as u32,
        ..zeroed()
    };
    const OBJID_VSCROLL: i32 = -5;
    let mut info = SCROLLINFO {
        cbSize: size_of::<SCROLLINFO>() as u32,
        fMask: SIF_RANGE | SIF_PAGE,
        ..zeroed()
    };
    if GetScrollBarInfo(hwnd, OBJID_VSCROLL, &mut bar) == 0
        || bar.rcScrollBar.bottom <= bar.rcScrollBar.top
        || bar.rcScrollBar.right <= bar.rcScrollBar.left
    {
        return None;
    }
    let height = bar.rcScrollBar.bottom - bar.rcScrollBar.top;
    let in_range = GetScrollInfo(hwnd, SB_VERT, &mut info) != 0;
    let high = if in_range {
        (i64::from(info.nMax) - i64::from(info.nPage.saturating_sub(1))).max(i64::from(info.nMin))
            as i32
    } else {
        info.nMin
    };
    Some(ResultScroll {
        at: bar.rcScrollBar,
        arrow: bar.dxyLineButton.clamp(0, height / 2),
        thumb: (
            bar.xyThumbTop.clamp(0, height),
            bar.xyThumbBottom.clamp(0, height),
        ),
        low: info.nMin,
        high,
    })
}

unsafe fn paint_result_scroll_pixels(
    dc: HDC,
    bar: ResultScroll,
    width: i32,
    height: i32,
    grabbed: bool,
) {
    let bounds = RECT {
        left: 0,
        top: 0,
        right: width,
        bottom: height,
    };
    let bg = CreateSolidBrush(color(RESULT_BG));
    if !bg.is_null() {
        FillRect(dc, &bounds, bg);
        DeleteObject(bg);
    }
    if !bar.active() || width < 5 {
        return;
    }
    let x = width / 2;
    let shaft = (width / 5).clamp(1, 4);
    let thumb_width = (width / 4).max(2);
    let track = RECT {
        left: x - shaft,
        top: bar.arrow,
        right: x + shaft + 1,
        bottom: height - bar.arrow,
    };
    if track.top < track.bottom {
        rounded(dc, track, shaft * 2, Some(0x314762), 0x314762);
    }
    let thumb = RECT {
        left: x - thumb_width,
        top: bar.thumb.0,
        right: x + thumb_width + 1,
        bottom: bar.thumb.1,
    };
    let ink = if grabbed { 0xBCD7F1 } else { 0x88A5C0 };
    rounded(dc, thumb, thumb_width * 2, Some(ink), ink);
    if bar.arrow >= 8 {
        let y = bar.arrow / 2;
        for (cy, sign) in [(y, -1), (height - y - 1, 1)] {
            line(dc, x - 2, cy - sign, x, cy + sign, ink, 1);
            line(dc, x, cy + sign, x + 2, cy - sign, ink, 1);
        }
    }
}

unsafe fn paint_result_scroll(hwnd: HWND) -> bool {
    let Some(bar) = result_scroll(hwnd) else {
        return false;
    };
    let width = bar.at.right - bar.at.left;
    let height = bar.at.bottom - bar.at.top;
    let mut rc: RECT = zeroed();
    if GetWindowRect(hwnd, &mut rc) == 0 {
        return false;
    }
    let Some(mut image) = PaintDib::new(width, height) else {
        return false;
    };
    let grabbed = RESULT_DRAG.with(|slot| slot.get().is_some_and(|d| d.hwnd == hwnd));
    paint_result_scroll_pixels(image.dc, bar, width, height, grabbed);
    GdiFlush();
    for pixel in image.pixels_mut() {
        // NC EDIT brush pixels must remain opaque over a full-sheet Acrylic frame.
        *pixel |= 0xff00_0000;
    }
    let dc = GetWindowDC(hwnd);
    if dc.is_null() {
        return false;
    }
    let ok = blit_pixels(
        dc,
        bar.at.left - rc.left,
        bar.at.top - rc.top,
        width,
        height,
        image.pixels_mut(),
    );
    ReleaseDC(hwnd, dc);
    ok
}

unsafe fn scroll_result_to_line(hwnd: HWND, line: i32) {
    let first = SendMessageW(hwnd, EM_GETFIRSTVISIBLELINE, 0, 0);
    let delta = (line as isize).saturating_sub(first);
    if delta != 0 {
        SendMessageW(hwnd, EM_LINESCROLL, 0, delta);
    }
}

unsafe fn begin_result_scroll(hwnd: HWND, y: i32) -> bool {
    let Some(bar) = result_scroll(hwnd) else {
        return false;
    };
    if !bar.active() {
        return true;
    }
    let at = y - bar.at.top;
    let click = if at < bar.arrow {
        Some(SB_LINEUP)
    } else if y >= bar.at.bottom - bar.arrow {
        Some(SB_LINEDOWN)
    } else if at < bar.thumb.0 {
        Some(SB_PAGEUP)
    } else if at >= bar.thumb.1 {
        Some(SB_PAGEDOWN)
    } else {
        None
    };
    if let Some(click) = click {
        SendMessageW(hwnd, WM_VSCROLL, click as WPARAM, 0);
    } else {
        // Keep native selection and input focus unchanged, and use a normal
        // Win32 mouse capture exclusively for the physical thumb gesture.
        SetCapture(hwnd);
        if GetCapture() == hwnd {
            RESULT_DRAG.with(|slot| {
                slot.set(Some(ThumbDrag {
                    hwnd,
                    grab: at - bar.thumb.0,
                }))
            });
        }
    }
    paint_result_scroll(hwnd);
    true
}

unsafe fn handle_result_scroll_mouse(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> bool {
    match msg {
        WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if w == HTVSCROLL as WPARAM => {
            return begin_result_scroll(hwnd, (l >> 16) as i16 as i32);
        }
        WM_MOUSEMOVE | WM_LBUTTONUP => {
            let Some(drag) = RESULT_DRAG.with(|slot| slot.get().filter(|d| d.hwnd == hwnd)) else {
                return false;
            };
            let mut point = POINT {
                x: l as i16 as i32,
                y: (l >> 16) as i16 as i32,
            };
            if ClientToScreen(hwnd, &mut point) != 0 {
                if let Some(bar) = result_scroll(hwnd) {
                    scroll_result_to_line(hwnd, bar.line_at(point.y, drag.grab));
                }
            }
            if msg == WM_LBUTTONUP {
                RESULT_DRAG.with(|slot| slot.set(None));
                if GetCapture() == hwnd {
                    ReleaseCapture();
                }
            }
            paint_result_scroll(hwnd);
            return true;
        }
        WM_CAPTURECHANGED | WM_CANCELMODE | WM_NCDESTROY => {
            let removed = RESULT_DRAG.with(|slot| {
                let was_this = slot.get().is_some_and(|d| d.hwnd == hwnd);
                if was_this {
                    slot.set(None);
                }
                was_this
            });
            if removed && msg == WM_CANCELMODE && GetCapture() == hwnd {
                ReleaseCapture();
            }
            if removed && msg != WM_NCDESTROY {
                paint_result_scroll(hwnd);
            }
        }
        _ => {}
    }
    false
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
    let result = id == RESULT as usize;
    // The classic Edit still owns the real SB_VERT range and accessible object.
    // Only its visible NC skin and physical thumb gesture are replaced; use the
    // system's own presentation/actions for high contrast and remote sessions.
    let custom = result && theme::allow_translucency();
    if result
        && (custom || matches!(msg, WM_CAPTURECHANGED | WM_CANCELMODE | WM_NCDESTROY))
        && handle_result_scroll_mouse(hwnd, msg, w, l)
    {
        return 0;
    }
    if custom && msg == WM_NCPAINT && paint_result_scroll(hwnd) {
        return 0;
    }
    match msg {
        WM_PAINT
            if buffered_aux_edit(id)
                && UI.with(|u| u.borrow().acrylic)
                && paint_buffered_aux_edit(hwnd, id) =>
        {
            if custom {
                paint_result_scroll(hwnd);
            }
            return 0;
        }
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
        WM_MOUSEWHEEL if id != RESULT as usize && wheel_over_result(w, l) => return 0,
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
    let value = DefSubclassProc(hwnd, msg, w, l);
    if custom
        && matches!(
            msg,
            WM_PAINT
                | WM_NCACTIVATE
                | WM_VSCROLL
                | WM_MOUSEWHEEL
                | WM_KEYDOWN
                | WM_SETTEXT
                | WM_SIZE
                | WM_SETFOCUS
                | WM_KILLFOCUS
                | EM_LINESCROLL
                | EM_SETSEL
        )
    {
        paint_result_scroll(hwnd);
    }
    value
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

fn rounded_coverage(w: i32, h: i32, diameter: i32, x: i32, y: i32) -> (f32, f32) {
    let half_w = w as f32 * 0.5;
    let half_h = h as f32 * 0.5;
    let r = (diameter as f32 * 0.5).clamp(0.0, half_w.min(half_h));
    let qx = ((x as f32 + 0.5) - half_w).abs() - (half_w - r);
    let qy = ((y as f32 + 0.5) - half_h).abs() - (half_h - r);
    let depth = r - if qx > 0.0 && qy > 0.0 {
        qx.hypot(qy)
    } else {
        qx.max(qy)
    };
    let outer = (depth + 0.5).clamp(0.0, 1.0);
    let inside = (depth - 0.5).clamp(0.0, 1.0);
    (inside, (outer - inside).max(0.0))
}

fn covered_fill(fill: Option<u32>, edge: u32, inner: f32, rim: f32) -> u32 {
    let inner = if fill.is_some() { inner } else { 0.0 };
    let alpha = ((inner + rim) * 255.0).round() as u32;
    let fill = fill.unwrap_or(0);
    [0u32, 8, 16].into_iter().fold(alpha << 24, |word, shift| {
        let a = ((fill >> shift) & 255) as f32;
        let b = ((edge >> shift) & 255) as f32;
        word | (((a * inner + b * rim).round() as u32).min(alpha) << shift)
    })
}

// One 1-physical-pixel coverage contour and optional integrated fill. Using a
// single bitmap avoids GDI's jagged integer RoundRect/HRGN seam at the join.
unsafe fn smooth_round(
    dc: HDC,
    b: RECT,
    radius: i32,
    fill: Option<(u32, u32)>,
    border: u32,
) -> bool {
    let w = b.right - b.left;
    let h = b.bottom - b.top;
    if !(1..=2000).contains(&w) || !(1..=1600).contains(&h) || i64::from(w) * i64::from(h) > 800_000
    {
        return false;
    }
    let Some(mut pixels) = PaintDib::new(w, h) else {
        return false;
    };
    for (y, row) in pixels.pixels_mut().chunks_exact_mut(w as usize).enumerate() {
        let ink = fill.map(|(a, z)| {
            let t = ((y as f32 - 1.0) / (h as f32 - 2.0).max(1.0)).clamp(0.0, 1.0);
            theme::mix_rgb(a, z, t)
        });
        for (x, pixel) in row.iter_mut().enumerate() {
            let (inner, rim) = rounded_coverage(w, h, radius, x as i32, y as i32);
            *pixel = covered_fill(ink, border, inner, rim);
        }
    }
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    GdiAlphaBlend(dc, b.left, b.top, w, h, pixels.dc, 0, 0, w, h, blend) != 0
}

unsafe fn rounded(dc: HDC, rc: RECT, radius: i32, fill: Option<u32>, border: u32) {
    if !smooth_round(dc, rc, radius, fill.map(|c| (c, c)), border) {
        classic_rounded(dc, rc, radius, fill, border);
    }
}

unsafe fn classic_rounded(dc: HDC, rc: RECT, radius: i32, fill: Option<u32>, border: u32) {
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
    let used_acrylic = UI.with(|u| {
        let s = u.borrow();
        let Some(shell) = s.shell.as_ref().filter(|_| s.acrylic) else {
            return false;
        };
        let Some((id, bounds)) = CONTROLS.iter().find(|(id, _)| *id as u32 == item.CtlID) else {
            return false;
        };
        let (x, y, _, _) = s.panel.control(*id, *bounds);
        let (x, y) = (px(x, s.panel.dpi), px(y, s.panel.dpi));
        let mut local = *item;
        local.rcItem = RECT {
            left: 0,
            top: 0,
            right: item.rcItem.right - item.rcItem.left,
            bottom: item.rcItem.bottom - item.rcItem.top,
        };
        paint_over_glass(
            item.hDC,
            item.rcItem,
            |col, row| shell.pixel(x + col, y + row),
            |temp| draw_button_content(&local, temp, false),
            false,
        )
    });
    if !used_acrylic {
        draw_button_content(item, item.hDC, true);
    }
}

unsafe fn draw_button_content(item: &DRAWITEMSTRUCT, dc: HDC, fill_background: bool) {
    let (panel, f, shown) = UI.with(|u| {
        let s = u.borrow();
        (s.panel, s.fonts, s.original_shown)
    });
    let dpi = panel.dpi;
    let id = item.CtlID as u16;

    let b = item.rcItem;
    let active = item.itemState & ODS_SELECTED != 0;
    let focused = item.itemState & ODS_FOCUS != 0 && GetFocus() == item.hwndItem;
    let disabled = item.itemState & ODS_DISABLED != 0;
    // Child HWND rectangles are clipped out of the parent's paint DC. Paint
    // the same row colors into those corners instead of a separate dark tile.
    let geometry = ShellGeometry::for_panel(panel);
    let panel_top = CONTROLS
        .iter()
        .find(|(control, _)| *control == id)
        .map(|(id, bounds)| px(panel.control(*id, *bounds).1, dpi))
        .unwrap_or(0);
    let start = geometry.row_color(panel_top);
    let end = geometry.row_color((panel_top + b.bottom - b.top).min(geometry.height - 1));
    if fill_background && !vertical_fill(dc, b, start, end) {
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
        COPY => (
            if active {
                theme::RAIL_MATERIAL[0].1
            } else {
                RESULT_BG
            },
            theme::RAIL_RIM[2].1,
            FG,
        ),
        ORIGINAL => (
            if active { RESULT_BG } else { SOURCE_BG },
            theme::RAIL_RIM[2].1,
            FG,
        ),
        _ => (
            if active { RESULT_BG } else { start },
            theme::RAIL_RIM[2].1,
            FG,
        ),
    };
    let diameter = px(20, dpi);
    // Header glyphs rest directly on the glass unless focused/pressed.
    if id > CLOSE || active || focused {
        let primary = id == TRANSLATE && !active && !disabled;
        let edge = if focused {
            SILVER
        } else if primary {
            border
        } else {
            theme::mix_rgb(border, fill, 0.12)
        };
        let colors = if primary {
            (PRIMARY_TOP, PRIMARY_BOTTOM)
        } else {
            (fill, fill)
        };
        if !smooth_round(dc, b, diameter, Some(colors), edge) {
            classic_rounded(dc, b, diameter, Some(fill), edge);
            if primary {
                primary_gradient(dc, b, diameter);
            }
        }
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
        TRANSLATE => label(
            dc,
            f[PRIMARY_BUTTON_FONT_SLOT],
            b,
            PRIMARY_BUTTON_TEXT,
            fg,
            DT_CENTER,
        ),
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
    let (acrylic, composed) = UI.with(|u| {
        let s = u.borrow();
        let Some(shell) = s.shell.as_ref().filter(|_| s.acrylic) else {
            return (s.acrylic, false);
        };
        let bounds = RECT {
            left: 0,
            top: 0,
            right: shell.geometry.width,
            bottom: shell.geometry.height,
        };
        (
            true,
            paint_over_glass(
                dc,
                bounds,
                |x, y| shell.pixel(x, y),
                |temp| paint_client(temp, false),
                true,
            ),
        )
    });
    if !composed {
        if acrylic {
            // If the backing raster cannot be composed, use a single rounded
            // opaque shell instead of leaving a partially painted bitmap.
            let panel = UI.with(|u| u.borrow().panel);
            window_material(hwnd, panel, false);
            UI.with(|u| {
                let mut s = u.borrow_mut();
                s.acrylic = false;
                s.shell = Some(shell_for_material(s.panel, false));
            });
        }
        paint_client(dc, true);
    }
    EndPaint(hwnd, &ps);
}

unsafe fn paint_client(dc: HDC, draw_shell: bool) {
    let (panel, fonts, status, err, ready, busy, pulse) = UI.with(|u| {
        let s = u.borrow();
        (
            s.panel,
            s.fonts,
            s.status,
            s.error,
            !s.translation.is_empty(), s.busy, s.pulse,
        )
    });
    let dpi = panel.dpi;
    let (dx, src_cut, out_cut) = panel.cuts();
    let caption = RESULT_CAPTION_Y - src_cut;
    let layout = |b| rect(dpi, b);
    if draw_shell {
        let painted = UI.with(|u| {
            u.borrow()
                .shell
                .as_ref()
                .is_some_and(|shell| shell.blit(dc))
        });
        if !painted {
            flat(dc, &layout((0, 0, panel.width, panel.height)), BK);
        }
    }
    for y in [60, 286 - src_cut] {
        line(
            dc,
            px(16, dpi),
            px(y, dpi),
            px(311 - dx, dpi),
            px(y, dpi),
            0x3b4d64,
            1,
        );
    }

    label(
        dc,
        fonts[0],
        layout((58, 13, 165 - dx, 32)),
        "NioTranslate",
        FG,
        DT_LEFT,
    );
    label(
        dc,
        fonts[1],
        layout((16, 72, 294 - dx, 22)),
        "Văn bản",
        FG,
        DT_LEFT,
    );
    rounded(
        dc,
        layout((16, 101, 294 - dx, 86 - src_cut)),
        px(24, dpi),
        Some(SOURCE_BG),
        0x506580,
    );
    label(
        dc,
        fonts[2],
        layout((16, 190 - src_cut, 294 - dx, 19)),
        "Enter để dịch · Shift+Enter xuống dòng",
        MUTED,
        DT_LEFT,
    );
    label(
        dc,
        fonts[1],
        layout((16, 211 - src_cut, 294 - dx, 20)),
        "Dịch sang",
        FG,
        DT_LEFT,
    );
    rounded(
        dc,
        layout((
            TARGET_CARD.0,
            TARGET_CARD.1 - src_cut,
            TARGET_CARD.2 - dx,
            TARGET_CARD.3,
        )),
        px(20, dpi),
        Some(SOURCE_BG),
        0x506580,
    );
    label(
        dc,
        fonts[1],
        layout((16, caption, 140 - dx, 22)),
        "Bản dịch",
        FG,
        DT_LEFT,
    );
    // The status strings and their success mark carry meaning independently of color.
    let status_color = if err {
        SILVER
    } else if busy {
        STATUS_TRANSLATING
    } else if ready && status == "Đã dịch" {
        STATUS_TRANSLATED
    } else {
        MUTED
    };
    let mut status_bounds = layout((156 - dx, caption, 154, 22));
    if busy || (ready && !err && status == "Đã dịch") {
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
            let cx = start + px(5, dpi);
            let cy = px(caption + 11, dpi);
            let dot = px(3, dpi);
            let box_at = |r| RECT { left: cx-r, top: cy-r, right: cx+r+1, bottom: cy+r+1 };
            if busy {
                let phase = f32::from(pulse % 8) / 7.0;
                let ring = px(4 + (phase * 3.0).round() as i32, dpi);
                let mix = |shift| {
                    let shift: u32 = shift;
                    let a = ((STATUS_TRANSLATING >> shift) & 255) as f32;
                    let b = ((BK >> shift) & 255) as f32;
                    ((a + (b-a)*phase).round() as u32) << shift
                };
                rounded(dc, box_at(ring), ring*2, None, mix(16)|mix(8)|mix(0));
            }
            rounded(dc, box_at(dot), dot*2, Some(status_color), status_color);
            status_bounds.left += px(16, dpi);
        }
    }
    label(dc, fonts[2], status_bounds, status, status_color, DT_RIGHT);
    rounded(
        dc,
        layout((
            RESULT_CARD.0,
            RESULT_CARD.1 - src_cut,
            RESULT_CARD.2 - dx,
            RESULT_CARD.3 - out_cut,
        )),
        px(24, dpi),
        Some(RESULT_BG),
        0x738fb4,
    );
}

fn draggable_header(panel: Panel, x: i32, y: i32) -> bool {
    // Only the blank title/brand surface; no input, text, or button ever becomes draggable.
    let settings_left = panel.control(SETTINGS, CONTROLS[1].1).0;
    x >= px(50, panel.dpi) && x < px(settings_left-3, panel.dpi)
        && y >= px(5,panel.dpi) && y < px(53,panel.dpi)
}
#[cfg(test)]
#[test]
fn title_drag_region_excludes_all_inputs_and_actions() {
    for panel in [Panel::full(96), Panel { dpi: 144, width: MIN_PANEL_W, height: MIN_PANEL_H }] {
        let dpi = panel.dpi;
        assert!(draggable_header(panel, px(80,dpi), px(25,dpi)));
        for (id,bounds) in CONTROLS {
            let r = rect(dpi, panel.control(id,bounds));
            assert!(!draggable_header(panel,(r.left+r.right)/2,(r.top+r.bottom)/2));
        }
        assert!(!draggable_header(panel,px(80,dpi),px(57,dpi)));
    }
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
            let work = monitor_work(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST));
            let panel = place_in_work_area(work, dpi, None)
                .map(|p| p.panel)
                .unwrap_or_else(|| Panel::full(dpi));
            layout(hwnd, panel);
            0
        }
        WM_DPICHANGED => {
            let dpi = (w >> 16) as u32;
            if let Some(proposed) = (l as *const RECT).as_ref() {
                let work = monitor_work(MonitorFromRect(proposed, MONITOR_DEFAULTTONEAREST));
                if let Some(placement) =
                    place_in_work_area(work, dpi, Some((proposed.left, proposed.top)))
                {
                    fit_window(hwnd, placement, false);
                }
            } else {
                fit_existing(hwnd);
            }
            0
        }
        // A captionless popup: only our inset blue/silver rim is drawn.
        WM_NCCALCSIZE | WM_NCPAINT => 0,
        WM_NCHITTEST => {
            let mut point = POINT { x: l as i16 as i32, y: (l >> 16) as i16 as i32 };
            if ScreenToClient(hwnd, &mut point) != 0 {
                let panel = UI.with(|u| u.borrow().panel);
                if draggable_header(panel, point.x, point.y) { return HTCAPTION as LRESULT; }
            }
            HTCLIENT as LRESULT
        }
        WM_EXITSIZEMOVE => { UI.with(|u| u.borrow_mut().manually_placed = true); 0 }
        WM_TIMER if w == STATUS_PULSE_TIMER => {
            let busy = UI.with(|u| { let mut s=u.borrow_mut(); s.pulse=s.pulse.wrapping_add(1); s.busy });
            if busy && IsWindowVisible(hwnd) != 0 {
                let panel = UI.with(|u| u.borrow().panel);
                let (dx, cut, _) = panel.cuts();
                InvalidateRect(hwnd, &rect(panel.dpi,(150-dx,RESULT_CAPTION_Y-cut,164,24)),0);
            } else { KillTimer(hwnd,STATUS_PULSE_TIMER); }
            0
        }
        WM_SHOWWINDOW => {
            if w != 0 && UI.with(|u| u.borrow().busy) { SetTimer(hwnd, STATUS_PULSE_TIMER, 110, None); }
            else if w == 0 { KillTimer(hwnd, STATUS_PULSE_TIMER); }
            DefWindowProcW(hwnd,msg,w,l)
        }
        WM_NCACTIVATE => 1,
        WM_ACTIVATE if w & 0xffff != WA_INACTIVE as WPARAM => {
            refresh_glass(hwnd);
            DefWindowProcW(hwnd, msg, w, l)
        }
        WM_DISPLAYCHANGE => {
            fit_existing(hwnd);
            DefWindowProcW(hwnd, msg, w, l)
        }
        WM_SETTINGCHANGE | WM_THEMECHANGED | WM_DWMCOMPOSITIONCHANGED => {
            if msg == WM_SETTINGCHANGE && w == SPI_SETWORKAREA as WPARAM {
                fit_existing(hwnd);
            }
            refresh_glass(hwnd);
            DefWindowProcW(hwnd, msg, w, l)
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
            MATTE_CACHE.with(|slot| drop(slot.take()));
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

const FG_COLOR: u32 = theme::colorref(FG);
#[cfg(test)]
mod primary_button_font_tests {
    use super::*;

    unsafe fn native_button(dpi: u32, size: i32, weight: i32, state: u32) -> PaintDib {
        let (width, height) = (px(77, dpi), px(41, dpi));
        let mut frame = PaintDib::new(width, height).unwrap();
        let font = chrome_font(dpi, size, weight);
        assert!(!font.is_null());
        let before = UI.with(|entry| {
            let mut ui = entry.borrow_mut();
            let before = (ui.panel, ui.fonts[PRIMARY_BUTTON_FONT_SLOT]);
            ui.panel = Panel::full(dpi);
            ui.fonts[PRIMARY_BUTTON_FONT_SLOT] = font;
            before
        });
        let item = DRAWITEMSTRUCT {
            CtlID: TRANSLATE as u32,
            itemState: state,
            hDC: frame.dc,
            rcItem: RECT {
                left: 0,
                top: 0,
                right: width,
                bottom: height,
            },
            ..zeroed()
        };
        draw_button_content(&item, frame.dc, true);
        GdiFlush();
        UI.with(|entry| {
            let mut ui = entry.borrow_mut();
            ui.panel = before.0;
            ui.fonts[PRIMARY_BUTTON_FONT_SLOT] = before.1;
        });
        DeleteObject(font);
        frame
    }

    fn luma(pixel: u32) -> u32 {
        (54 * ((pixel >> 16) & 255) + 183 * ((pixel >> 8) & 255) + 19 * (pixel & 255)) / 256
    }

    #[test]
    fn primary_font_keeps_gradient_edges_exact_and_renders_strong_center_ink_at_dpi() {
        unsafe {
            for dpi in [96, 120, 144, 192] {
                for state in [0, ODS_SELECTED, ODS_DISABLED] {
                    let mut old = native_button(dpi, 14, 550, state);
                    let mut new =
                        native_button(dpi, PRIMARY_BUTTON_DIP, PRIMARY_BUTTON_WEIGHT, state);
                    let (width, height) = (new.width as usize, new.height as usize);
                    let mut changed = 0;
                    let (mut original_core, mut new_core) = (0, 0);
                    for (i, (&a, &b)) in old
                        .pixels_mut()
                        .iter()
                        .zip(new.pixels_mut().iter())
                        .enumerate()
                    {
                        let (x, y) = (i % width, i / width);
                        let text_zone = x > width / 5
                            && x < width * 4 / 5
                            && y > height / 5
                            && y < height * 4 / 5;
                        if text_zone {
                            original_core += usize::from(luma(a) < 80);
                            new_core += usize::from(luma(b) < 80);
                        }
                        if (a ^ b) & 0x00ff_ffff != 0 {
                            assert!(text_zone, "non-label pixel changed at {dpi} {x},{y}");
                            changed += 1;
                        }
                    }
                    assert!(changed > 12 && new_core >= 12, "new glyph missing at {dpi}");
                    if dpi == 96 && state == 0 {
                        assert!(
                            new_core > original_core,
                            "target DPI label needs stronger ink"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn primary_font_keeps_the_below_baseline_vietnamese_dot() {
        unsafe {
            assert_eq!(PRIMARY_BUTTON_TEXT, "D\u{1ecb}ch");
            for dpi in [96, 120, 144, 192] {
                let font = chrome_font(dpi, PRIMARY_BUTTON_DIP, PRIMARY_BUTTON_WEIGHT);
                assert!(!font.is_null());
                let last_ink = |text| {
                    let (width, height) = (px(50, dpi), px(34, dpi));
                    let mut dib = PaintDib::new(width, height).unwrap();
                    dib.pixels_mut().fill(0xffd1_eaff);
                    let bounds = RECT {
                        left: 0,
                        top: 0,
                        right: width,
                        bottom: height,
                    };
                    label(dib.dc, font, bounds, text, PRIMARY_INK, DT_CENTER);
                    GdiFlush();
                    dib.pixels_mut()
                        .chunks_exact(width as usize)
                        .rposition(|row| row.iter().any(|&p| luma(p) < 125))
                        .expect("native glyph visibly rasterized")
                };
                assert!(
                    last_ink("ị") > last_ink("i"),
                    "Vietnamese lower mark lost at {dpi}"
                );
                assert!(last_ink(PRIMARY_BUTTON_TEXT) < (px(34, dpi) - 2) as usize);
                DeleteObject(font);
            }
        }
    }
}

#[cfg(test)]
mod shell_tests {
    use super::*;

    #[test]
    fn palette_is_navy_blue_and_silver() {
        for color in [
            BK,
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
    fn acrylic_has_one_continuous_translucent_face_without_inset_plate() {
        for dpi in [96, 120, 144, 192, 288, 384] {
            let acrylic = ShellSurface::with_backdrop(dpi, true);
            let opaque = ShellSurface::with_backdrop(dpi, false);
            let g = acrylic.geometry;
            assert_eq!(acrylic.pixel(0, 0), 0);
            for y in [px(58, dpi), px(132, dpi), px(288, dpi), px(458, dpi)] {
                let center = acrylic.pixel(g.width / 2, y);
                assert!((1..255).contains(&(center >> 24)));
                assert_eq!(center, g.glass_pixel(y));
                // No collision with an inset rectangular plate from either edge.
                assert_eq!(center, acrylic.pixel(px(12, dpi), y));
                assert_eq!(center, acrylic.pixel(g.width - px(12, dpi) - 1, y));
                assert_eq!(opaque.pixel(g.width / 2, y) >> 24, 255);
            }
            assert!(acrylic.pixels.iter().all(|p| {
                let a = p >> 24;
                [0, 8, 16]
                    .into_iter()
                    .all(|shift| ((p >> shift) & 0xff) <= a)
            }));
        }
    }

    #[test]
    fn blank_or_wrong_native_print_cannot_replace_an_edit_with_text() {
        assert!(!native_ink_present(
            &[0xff00_0000 | SOURCE_BG; 8],
            SOURCE_BG
        ));
        assert!(!native_ink_present(&[0xffff_ffff; 8], SOURCE_BG));
        assert!(native_ink_present(&[SOURCE_BG, 0xfff4_f7ff], SOURCE_BG));
    }

    #[test]
    fn compositor_keeps_gaps_translucent_and_opaque_decoration_opaque() {
        let glass = premultiplied(0x26466b, 0.75);
        assert_eq!(matte_overlay(0, 0x00ff_ffff, glass), glass);
        assert_eq!(
            matte_overlay(0x00ff_ffff, 0x00ff_ffff, glass),
            0xff_ff_ff_ff
        );
        let edge = matte_overlay(0x007f_7f7f, 0x00ff_ffff, glass);
        assert!((glass >> 24) < (edge >> 24) && (edge >> 24) < 255);
    }

    #[test]
    fn win32_shell_blit_keeps_premultiplied_bits() {
        unsafe {
            let raster = ShellSurface::with_backdrop(96, true);
            let g = raster.geometry;
            let dc = CreateCompatibleDC(null_mut());
            assert!(!dc.is_null());
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: g.width,
                    biHeight: -g.height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    ..zeroed()
                },
                ..zeroed()
            };
            let mut bits = null_mut();
            let bitmap = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            assert!(!bitmap.is_null() && !bits.is_null());
            let previous = SelectObject(dc, bitmap);
            assert!(!previous.is_null());
            let success = raster.blit(dc);
            GdiFlush();
            let actual = std::slice::from_raw_parts(bits.cast::<u32>(), raster.pixels.len());
            let exact = actual == raster.pixels.as_slice();
            SelectObject(dc, previous);
            DeleteObject(bitmap);
            DeleteDC(dc);
            assert!(
                success && exact,
                "Win32 DIB must copy 0xAARRGGBB without losing the alpha byte"
            );
        }
    }

    #[test]
    fn text_and_status_keep_readable_contrast_at_their_own_rows() {
        fn luminance(rgb: u32) -> f64 {
            let linear = |shift: u32| {
                let u = ((rgb >> shift) & 0xff_u32) as f64 / 255.0;
                if u <= 0.04045 {
                    u / 12.92
                } else {
                    ((u + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * linear(16) + 0.7152 * linear(8) + 0.0722 * linear(0)
        }
        let contrast = |fg, bg| (luminance(fg) + 0.05) / (luminance(bg) + 0.05);
        let g = ShellGeometry::for_dpi(96);
        for (y, fg) in [
            (13, FG),
            (72, FG),
            (190, MUTED),
            (211, FG),
            (RESULT_CAPTION_Y, MUTED),
            (RESULT_CAPTION_Y, STATUS_READY),
        ] {
            assert!(
                contrast(fg, g.row_color(y)) >= 4.5,
                "label contrast at y={y}"
            );
        }
        for (y, fg) in [(13, FG), (190, MUTED), (RESULT_CAPTION_Y, STATUS_READY)] {
            for backdrop in [0xff00_0000, 0xffff_ffff] {
                let actual = alpha_over(g.glass_pixel(y), backdrop) & 0x00ff_ffff;
                assert!(
                    contrast(fg, actual) >= 4.5,
                    "label contrast on real backing at y={y}"
                );
            }
        }
        for bg in [SOURCE_BG, RESULT_BG] {
            assert!(contrast(FG, bg) >= 7.0, "native Edit contrast");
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
                    let ground = 0xff00_0000 | g.row_color(y);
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
                0xff00_0000 | g.row_color(inside)
            );
            unsafe { DeleteObject(region) };
        }
    }
}

#[cfg(test)]
mod source_selection_visual_tests {
    use super::*;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_DELETE;
    use windows_sys::Win32::UI::Controls::{EM_GETSEL, EM_UNDO};

    #[test]
    fn source_select_all_pretranslation_matches_plain_ctrl_a_only() {
        let key = b'A' as WPARAM;
        assert!(is_source_select_all_key(WM_KEYDOWN, key, true, false, false));
        assert!(!is_source_select_all_key(WM_KEYDOWN, key, false, false, false));
        assert!(!is_source_select_all_key(WM_KEYDOWN, key, true, true, false));
        assert!(!is_source_select_all_key(WM_KEYDOWN, key, true, false, true));
        assert!(!is_source_select_all_key(WM_SYSKEYDOWN, key, true, false, false));
        assert!(!is_source_select_all_key(WM_CHAR, 0x01, true, false, false));
        assert!(!is_source_select_all_key(WM_KEYDOWN, b'V' as WPARAM, true, false, false));
        assert!(!is_source_select_all_key(WM_KEYDOWN, VK_DELETE as WPARAM, true, false, false));
    }

    #[test]
    fn only_auxiliary_edits_are_buffered() {
        assert!(!buffered_aux_edit(SOURCE as usize));
        assert!(buffered_aux_edit(TARGET as usize));
        assert!(buffered_aux_edit(RESULT as usize));
        assert!(!buffered_aux_edit(TRANSLATE as usize));
    }

    #[test]
    #[ignore = "run on supported real Windows, where layered child capabilities can be confirmed"]
    fn native_source_opaque_layer_keeps_class_styles_and_value() {
        unsafe {
            let module = GetModuleHandleW(null());
            let host = CreateWindowExW(
                0, wide("STATIC").as_ptr(), wide("").as_ptr(), WS_POPUP,
                0, 0, 326, 480, null_mut(), null_mut(), module, null(),
            );
            assert!(!host.is_null());
            let edit = create_child(host, SOURCE, module);
            assert!(!edit.is_null());
            // Hidden synthetic fixture: do not touch system clipboard or actual GUI.
            let sample = "giữ alpha lại\r\n你好";
            assert_ne!(SetWindowTextW(edit, wide(sample).as_ptr()), 0);
            let original = GetWindowLongW(edit, GWL_STYLE);
            assert!(source_is_opaque_layer(edit));
            assert_ne!(GetWindowLongW(edit, GWL_EXSTYLE) as u32 & WS_EX_LAYERED, 0);
            assert_eq!(GetWindowLongW(edit, GWL_EXSTYLE) as u32 & WS_EX_TRANSPARENT, 0);
            let mut class = [0u16; 16];
            let n = GetClassNameW(edit, class.as_mut_ptr(), class.len() as i32);
            assert!(n > 0);
            assert!(String::from_utf16_lossy(&class[..n as usize]).eq_ignore_ascii_case(EDIT_CLASS));
            assert_ne!(IsWindowUnicode(edit), 0);
            assert_eq!(GetWindowLongW(edit, GWL_STYLE), original);
            assert_eq!(text_of(edit), sample);
            DestroyWindow(host);
        }
    }

    #[test]
    fn native_hidden_source_selection_delete_undo_keeps_utf16_text() {
        struct HiddenSource(HWND);
        impl Drop for HiddenSource {
            fn drop(&mut self) {
                unsafe { DestroyWindow(self.0); }
            }
        }

        unsafe {
            let module = GetModuleHandleW(null());
            let parent = HiddenSource(CreateWindowExW(
                0, wide("STATIC").as_ptr(), wide("").as_ptr(), WS_POPUP,
                0, 0, 326, 480, null_mut(), null_mut(), module, null(),
            ));
            assert!(!parent.0.is_null());
            let edit = create_child(parent.0, SOURCE, module);
            assert!(!edit.is_null());
            assert_ne!(IsWindowUnicode(edit), 0);
            assert_eq!(GetWindowLongW(edit, GWL_STYLE) as u32 & ES_READONLY as u32, 0);
            // Programmatic selection in a hidden HWND is only an EDIT contract
            // check, not the real click/foreground/acrylic reproduction.
            let before = "giữ alpha lại\r\n你好";
            assert_ne!(SetWindowTextW(edit, wide(before).as_ptr()), 0);
            let low = "giữ ".encode_utf16().count();
            let high = low + "alpha".encode_utf16().count();
            SendMessageW(edit, EM_SETSEL, low, high as LPARAM);
            let mut a = 0u32;
            let mut b = 0u32;
            SendMessageW(edit, EM_GETSEL,
                (&mut a as *mut u32) as WPARAM, (&mut b as *mut u32) as LPARAM,
            );
            assert_eq!((a, b), (low as u32, high as u32));
            SendMessageW(edit, WM_KEYDOWN, VK_DELETE as WPARAM, 1);
            assert_eq!(text_of(edit), "giữ  lại\r\n你好");
            assert_ne!(SendMessageW(edit, EM_UNDO, 0, 0), 0);
            assert_eq!(text_of(edit), before);
            assert_eq!(IsWindowVisible(parent.0), 0);
        }
    }
}

#[cfg(test)]
mod result_tests {
    use super::*;
    use windows_sys::Win32::UI::{
        Controls::{EM_GETLINECOUNT, EM_GETSEL},
        Input::KeyboardAndMouse::VK_NEXT,
    };

    // Exercise the real classic Win32 EDIT below an invisible parent. Nothing is
    // shown, activated, put on the clipboard, or sent to the translation provider.
    struct HiddenResult {
        parent: HWND,
        edit: HWND,
        font: HFONT,
    }

    impl HiddenResult {
        unsafe fn new(dpi: u32) -> Self {
            let instance = GetModuleHandleW(null());
            let parent = CreateWindowExW(
                0,
                wide("STATIC").as_ptr(),
                wide("").as_ptr(),
                WS_POPUP,
                0,
                0,
                px(W, dpi),
                px(H, dpi),
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            assert!(!parent.is_null());
            let mut hidden = Self {
                parent,
                edit: null_mut(),
                font: null_mut(),
            };
            hidden.edit = create_child(parent, RESULT, instance);
            assert!(!hidden.edit.is_null());
            let (x, y, w, h) = RESULT_VIEWPORT;
            SetWindowPos(
                hidden.edit,
                null_mut(),
                px(x, dpi),
                px(y, dpi),
                px(w, dpi),
                px(h, dpi),
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            hidden.font = font(dpi, 18, 500);
            SendMessageW(hidden.edit, WM_SETFONT, hidden.font as WPARAM, 0);
            assert_eq!(IsWindowVisible(parent), 0);
            hidden
        }

        unsafe fn first_line(&self) -> LRESULT {
            SendMessageW(self.edit, EM_GETFIRSTVISIBLELINE, 0, 0)
        }
    }

    impl Drop for HiddenResult {
        fn drop(&mut self) {
            unsafe {
                DestroyWindow(self.parent);
                if !self.font.is_null() {
                    DeleteObject(self.font);
                }
            }
        }
    }

    #[test]
    fn real_readonly_result_wraps_paragraph_and_unbroken_text_at_the_edge() {
        let vietnamese =
            "Bản dịch tiếng Việt có đủ dấu, câu dài xuống dòng trước cạnh phải của ô. ".repeat(9);
        for dpi in [96, 120, 144, 192] {
            unsafe {
                let hidden = HiddenResult::new(dpi);
                for input in [&vietnamese, &"W".repeat(480), &"漢字".repeat(240)] {
                    set_result_text(hidden.edit, input);
                    let style = GetWindowLongW(hidden.edit, GWL_STYLE) as u32;
                    assert_ne!(style & WS_VSCROLL, 0, "DPI {dpi}");
                    assert_eq!(style & (WS_HSCROLL | ES_AUTOHSCROLL as u32), 0);
                    assert_ne!(style & ES_READONLY as u32, 0);
                    assert!(
                        SendMessageW(hidden.edit, EM_GETLINECOUNT, 0, 0) > 5,
                        "DPI {dpi}"
                    );
                    assert_eq!(
                        text_of(hidden.edit),
                        *input,
                        "soft wrapping must not edit content"
                    );
                }
            }
        }
    }

    #[test]
    fn real_result_scrolls_and_resets_for_translation_and_original() {
        unsafe {
            let hidden = HiddenResult::new(96);
            struct ResetThreadState;
            impl Drop for ResetThreadState {
                fn drop(&mut self) {
                    UI.with(|u| *u.borrow_mut() = Ui::default());
                }
            }
            let _reset = ResetThreadState;
            let original = (1..50)
                .map(|n| format!("Nguyên văn {n}"))
                .collect::<Vec<_>>()
                .join("\n");
            let translated = (1..50)
                .map(|n| format!("Bản dịch {n}"))
                .collect::<Vec<_>>()
                .join("\n");
            UI.with(|u| {
                let mut u = u.borrow_mut();
                u.hwnd = hidden.parent;
                u.controls[(RESULT - BACK) as usize] = hidden.edit;
                u.source_used = original.clone();
            });
            update_result(Ok(translated.clone()));
            assert_eq!(hidden.first_line(), 0);

            SendMessageW(hidden.edit, WM_KEYDOWN, VK_NEXT as WPARAM, 1);
            assert!(hidden.first_line() > 0, "Page Down");
            let selected = SendMessageW(hidden.edit, EM_GETSEL, 0, 0);
            assert_eq!(selected & 0xffff, (selected >> 16) & 0xffff);
            SendMessageW(hidden.edit, EM_SETSEL, 0, 8);
            assert_eq!(SendMessageW(hidden.edit, EM_GETSEL, 0, 0), 8 << 16);
            // A native thumb notification simulates the standard scrollbar drag
            // endpoint without injecting mouse input into the owner's desktop.
            SendMessageW(
                hidden.edit,
                WM_VSCROLL,
                SB_THUMBPOSITION as WPARAM | (20 << 16),
                0,
            );
            assert_eq!(hidden.first_line(), 20, "thumb position");

            toggle_original();
            assert_eq!(hidden.first_line(), 0);
            assert_eq!(text_of(hidden.edit), edit_lines(&original));
            assert_eq!(SendMessageW(hidden.edit, EM_GETSEL, 0, 0), 0);

            SendMessageW(hidden.edit, WM_VSCROLL, SB_PAGEDOWN as WPARAM, 0);
            assert!(hidden.first_line() > 0);
            toggle_original();
            assert_eq!(hidden.first_line(), 0);
            assert_eq!(text_of(hidden.edit), edit_lines(&translated));
            assert_eq!(UI.with(|u| u.borrow().translation.clone()), translated);
        }
    }

    #[test]
    fn wheel_over_result_scrolls_without_moving_focus_from_the_input() {
        unsafe {
            let hidden = HiddenResult::new(96);
            let instance = GetModuleHandleW(null());
            let source = create_child(hidden.parent, SOURCE, instance);
            assert!(!source.is_null());
            struct ResetThreadState;
            impl Drop for ResetThreadState {
                fn drop(&mut self) {
                    UI.with(|u| *u.borrow_mut() = Ui::default());
                }
            }
            let _reset = ResetThreadState;
            UI.with(|u| u.borrow_mut().controls[(RESULT - BACK) as usize] = hidden.edit);
            let mut bounds: RECT = zeroed();
            assert_ne!(GetWindowRect(hidden.edit, &mut bounds), 0);
            let coordinates =
                |x: i32, y: i32| (i32::from(x as u16) | (i32::from(y as u16) << 16)) as LPARAM;
            let mut lines: u32 = 0;
            assert_ne!(
                SystemParametersInfoW(
                    SPI_GETWHEELSCROLLLINES,
                    0,
                    (&mut lines as *mut u32).cast(),
                    0
                ),
                0
            );
            let start_focus = GetFocus();
            let downward_notch = ((-120_i16) as u16 as WPARAM) << 16;
            set_result_text(hidden.edit, &"Bản dịch tiếng Việt đủ dấu.\n".repeat(50));
            SendMessageW(
                source,
                WM_MOUSEWHEEL,
                downward_notch,
                coordinates(bounds.left - 1, bounds.top),
            );
            assert_eq!(hidden.first_line(), 0, "outside result does not scroll it");
            SendMessageW(
                source,
                WM_MOUSEWHEEL,
                downward_notch,
                coordinates(bounds.left + 5, bounds.top + 5),
            );
            if lines != 0 {
                assert!(hidden.first_line() > 0, "wheel was forwarded to result");
            }
            assert_eq!(start_focus, GetFocus());
        }
    }

    #[test]
    fn result_viewport_and_footer_do_not_overlap_at_scaled_dpi() {
        assert_eq!(
            edit_lines("Tiếng Việt\n漢字\rX\r\nY"),
            "Tiếng Việt\r\n漢字\r\nX\r\nY"
        );
        for dpi in [96, 120, 144, 192, 288, 384] {
            let panel = rect(dpi, RESULT_CARD);
            let view = rect(dpi, RESULT_VIEWPORT);
            assert!(view.left - panel.left >= px(7, dpi));
            assert!(panel.right - view.right >= px(9, dpi));
            assert!(view.top - panel.top >= px(7, dpi));
            assert!(panel.bottom - view.bottom >= px(7, dpi));
            assert!(view.bottom - view.top >= px(84, dpi));
            for (_, bounds) in CONTROLS
                .iter()
                .filter(|(id, _)| matches!(*id, ORIGINAL | COPY))
            {
                assert!(rect(dpi, *bounds).top - panel.bottom >= px(9, dpi));
            }
        }
    }
}

#[cfg(test)]
mod public_corner_and_scroll_tests {
    use super::*;

    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmGetWindowAttribute(
            hwnd: HWND,
            attribute: u32,
            value: *mut std::ffi::c_void,
            bytes: u32,
        ) -> i32;
    }

    struct HiddenComposer(HWND);
    impl HiddenComposer {
        unsafe fn new() -> Self {
            let instance = GetModuleHandleW(null());
            let class = wide("NioTranslate.Test.PublicCorners.Hidden");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                hInstance: instance,
                lpszClassName: class.as_ptr(),
                ..zeroed()
            };
            RegisterClassW(&wc);
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                class.as_ptr(),
                wide("").as_ptr(),
                WS_POPUP | WS_THICKFRAME | WS_CLIPCHILDREN,
                0,
                0,
                W,
                H,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            assert!(!hwnd.is_null());
            assert_eq!(IsWindowVisible(hwnd), 0);
            Self(hwnd)
        }
    }
    impl Drop for HiddenComposer {
        fn drop(&mut self) {
            unsafe {
                DestroyWindow(self.0);
            }
        }
    }

    #[test]
    fn hidden_popup_selects_dwm_clip_or_client_region_never_both() {
        unsafe {
            let hidden = HiddenComposer::new();
            let hwnd = hidden.0;
            let shape = CreateRectRgn(0, 0, 0, 0);
            assert!(!shape.is_null());
            let did_apply = UI.with(|u| u.borrow().acrylic);
            if did_apply {
                let mut backdrop = 0_i32;
                let mut rounded = 0_i32;
                assert!(
                    DwmGetWindowAttribute(hwnd, 38, (&mut backdrop as *mut i32).cast(), 4) >= 0
                );
                assert!(DwmGetWindowAttribute(hwnd, 33, (&mut rounded as *mut i32).cast(), 4) >= 0);
                assert_eq!((backdrop, rounded), (3, 2));
                assert_eq!(
                    GetWindowRgn(hwnd, shape),
                    0,
                    "DWM cannot own a region-shaped window"
                );
            }
            assert!(!window_material(hwnd, Panel::full(96), false));
            assert_eq!(GetWindowRgn(hwnd, shape), COMPLEXREGION as i32);
            assert_eq!(PtInRegion(shape, 0, 0), 0);
            assert_ne!(PtInRegion(shape, W / 2, H / 2), 0);
            DeleteObject(shape);
            eprintln!("hidden actual DWM attr acrylic/round verified: {did_apply}");
        }
    }

    #[test]
    fn synthetic_thumb_drag_moves_actual_edit_range_with_native_accessible_bar() {
        unsafe {
            let _hidden = HiddenComposer::new();
            let hwnd = control(RESULT);
            let fixture = (1..72)
                .map(|i| format!("Visible line {i}"))
                .collect::<Vec<_>>()
                .join("\n");
            set_result_text(hwnd, &fixture);
            let applied = result_scroll(hwnd).expect("native GetScrollBarInfo on edit");
            assert!(applied.active() && applied.high >= 40);
            assert_eq!(SendMessageW(hwnd, EM_GETFIRSTVISIBLELINE, 0, 0), 0);
            let check = |target: i32, finish: bool| {
                let mut point = POINT {
                    x: applied.at.left,
                    y: target,
                };
                ScreenToClient(hwnd, &mut point);
                let packed = ((point.x as i16 as u16 as u32)
                    | ((point.y as i16 as u16 as u32) << 16))
                    as LPARAM;
                assert!(handle_result_scroll_mouse(
                    hwnd,
                    if finish { WM_LBUTTONUP } else { WM_MOUSEMOVE },
                    0,
                    packed
                ));
            };
            // Do not capture input on a live desktop during the test. Inject only
            // the already-captured owner and dispatch the real drag update path.
            assert_ne!(GetCapture(), hwnd);
            RESULT_DRAG.with(|slot| slot.set(Some(ThumbDrag { hwnd, grab: 2 })));
            check(applied.at.bottom + 30, false);
            assert_eq!(
                SendMessageW(hwnd, EM_GETFIRSTVISIBLELINE, 0, 0),
                applied.high as isize
            );
            check(applied.at.top - 30, true);
            assert_eq!(SendMessageW(hwnd, EM_GETFIRSTVISIBLELINE, 0, 0), 0);
            assert!(RESULT_DRAG.with(|slot| slot.get().is_none()));
            assert_eq!(text_of(hwnd), edit_lines(&fixture));
        }
    }

    #[test]
    fn compositor_raster_paints_no_clear_corner_to_reveal_a_white_wedge() {
        for dpi in [96, 120, 144, 192, 384] {
            let system = shell_for_material(Panel::full(dpi), true);
            let fallback = shell_for_material(Panel::full(dpi), false);
            let g = system.geometry;
            for y in [0, 1, g.height - 2, g.height - 1] {
                let tint = g.glass_pixel(y);
                assert!((150..230).contains(&(tint >> 24)));
                assert_eq!(system.pixel(0, y), tint);
                assert_eq!(system.pixel(g.width - 1, y), tint);
                assert_eq!(fallback.pixel(0, y), 0);
                assert_eq!(fallback.pixel(g.width - 1, y), 0);
            }
        }
    }

    #[test]
    fn blue_silver_scrollbar_fills_entire_native_rect_without_white_pixels() {
        unsafe {
            let bar = ResultScroll {
                at: RECT {
                    left: 0,
                    top: 0,
                    right: 17,
                    bottom: 84,
                },
                arrow: 16,
                thumb: (24, 46),
                low: 0,
                high: 48,
            };
            let mut surface = PaintDib::new(17, 84).unwrap();
            surface.pixels_mut().fill(0xffff_ffff);
            paint_result_scroll_pixels(surface.dc, bar, 17, 84, false);
            GdiFlush();
            let rgb: Vec<_> = surface
                .pixels_mut()
                .iter()
                .map(|p| p & 0x00ff_ffff)
                .collect();
            assert!(rgb.iter().all(|p| *p != 0x00ff_ffff && (*p & 0xff) <= 0xc0));
            assert_eq!(rgb[0], RESULT_BG);
            assert_eq!(rgb[34 * 17 + 8], 0x88A5C0);
            let track_min = bar.arrow;
            let track_max = 84 - bar.arrow - (bar.thumb.1 - bar.thumb.0);
            assert_eq!(bar.line_at(track_min + 5, 5), bar.low);
            assert_eq!(bar.line_at(track_max + 5, 5), bar.high);
            assert_eq!(bar.line_at(-1111, 5), bar.low);
            assert_eq!(bar.line_at(1111, 5), bar.high);
            let a = bar.line_at(track_min + 10, 5);
            let b = bar.line_at(track_min + 15, 5);
            assert!(bar.low < a && a < b && b < bar.high);
        }
    }
}

#[cfg(test)]
mod adaptive_polish_tests {
    use super::*;

    #[test]
    fn short_monitor_reflows_wells_and_keeps_edit_and_button_fonts_at_real_dpi() {
        let work = RECT {
            left: -1260,
            top: -30,
            right: -236,
            bottom: 698,
        };
        let fit = place_in_work_area(work, 168, Some((-1800, 2000))).unwrap();
        let p = fit.panel;
        assert_eq!(p.dpi, 168);
        assert_eq!(p.width, W);
        assert!(p.height < H);
        let (width, height) = p.physical();
        let (dx, src, out) = p.cuts();
        assert_eq!(dx, 0);
        assert!(src > 0 && out > 0);
        assert!(fit.x >= work.left + 14 && fit.y >= work.top + 14);
        assert!(fit.x + width <= work.right - 14 && fit.y + height <= work.bottom - 14);
        for (id, raw) in CONTROLS {
            let bounds = rect(p.dpi, p.control(id, raw));
            assert!(bounds.left >= 0 && bounds.top >= 0);
            assert!(bounds.right <= width && bounds.bottom <= height - px(10, p.dpi));
            assert!(bounds.right > bounds.left && bounds.bottom > bounds.top);
            if matches!(id, SOURCE | RESULT) {
                assert!(bounds.bottom - bounds.top >= px(22, p.dpi));
            }
        }
        let regular = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        assert_eq!(
            place_in_work_area(regular, 96, None).unwrap().panel,
            Panel::full(96)
        );
    }

    #[test]
    fn physically_extreme_work_area_compacts_without_stretching_or_overflow() {
        for (x, y, w, h, dpi) in [
            (-300, -20, 300, 350, 144),
            (0, -640, 640, 480, 216),
            (800, 0, 420, 640, 192),
            (0, 0, 3440, 1440, 96),
        ] {
            let of = RECT {
                left: x,
                top: y,
                right: x + w,
                bottom: y + h,
            };
            let fit = place_in_work_area(of, dpi, Some((x + 3000, y - 3000))).unwrap();
            let p = fit.panel;
            assert!(p.dpi <= dpi);
            let (pw, ph) = p.physical();
            assert!(fit.x >= x && fit.y >= y && fit.x + pw <= x + w && fit.y + ph <= y + h);
            let tr = rect(p.dpi, p.control(TRANSLATE, CONTROLS[5].1));
            let target = rect(p.dpi, p.control(TARGET, CONTROLS[4].1));
            assert!(target.right < tr.left);
            let view = rect(p.dpi, p.control(RESULT, RESULT_VIEWPORT));
            let footer = rect(p.dpi, p.control(COPY, CONTROLS[8].1));
            assert!(view.bottom < footer.top);
        }
        assert!(place_in_work_area(
            RECT {
                left: -32,
                top: 0,
                right: 36,
                bottom: 20
            },
            96,
            None
        )
        .is_none());
    }

    #[test]
    fn one_fractional_control_contour_and_dark_glass_does_not_flatten_backing() {
        let mut partial = 0;
        for y in 0..41 {
            for x in 0..77 {
                let (inside, rim) = rounded_coverage(77, 41, 20, x, y);
                let alpha = covered_fill(Some(PRIMARY_BOTTOM), ACCENT, inside, rim) >> 24;
                partial += usize::from((1..255).contains(&alpha));
                assert!(inside + rim <= 1.00001);
            }
        }
        assert!(partial >= 20);
        assert_eq!(rounded_coverage(77, 41, 20, 0, 0), (0.0, 0.0));
        assert_eq!(rounded_coverage(77, 41, 20, 38, 0), (0.0, 1.0));
        let geometry = ShellGeometry::for_panel(Panel::full(96));
        for y in [60, 210, 400] {
            let tint = geometry.composer_tint(y);
            let previous = theme::panel_fallback_at(y as f32 / 479.0);
            assert!([16, 8, 0]
                .into_iter()
                .all(|s| (tint >> s & 255) <= (previous >> s & 255)));
            let pixel = geometry.glass_with_glint(90, y);
            assert_eq!(pixel >> 24, geometry.glass_pixel(y) >> 24);
            let after_dark = alpha_over(pixel, 0xff121823);
            let after_light = alpha_over(pixel, 0xff96afce);
            assert!([16, 8, 0]
                .into_iter()
                .all(|s| (after_light >> s & 255) > (after_dark >> s & 255) + 14));
        }
        assert!(geometry.glass_with_glint(75, 3) > geometry.glass_pixel(3));
        assert_eq!(
            geometry.glass_with_glint(geometry.width - 1, 3),
            geometry.glass_pixel(3)
        );
    }

    unsafe fn render_synthetic_panel(panel: Panel) -> PaintDib {
        let (w, h) = panel.physical();
        let frame = PaintDib::new(w, h).unwrap();
        let shell = shell_for_material(panel, true);
        let dpi = panel.dpi;
        let fontset = [
            chrome_font(dpi, 17, 650),
            chrome_font(dpi, 13, 600),
            chrome_font(dpi, 11, 400),
            font(dpi, 18, 500),
            chrome_font(dpi, 14, 550),
            font(dpi, 14, 550),
            chrome_font(dpi, PRIMARY_BUTTON_DIP, PRIMARY_BUTTON_WEIGHT),
        ];
        let old = UI.with(|cell| {
            let mut ui = cell.borrow_mut();
            let mut synthetic = Ui::default();
            synthetic.panel = panel;
            synthetic.fonts = fontset;
            std::mem::replace(&mut *ui, synthetic)
        });
        let full = RECT {
            left: 0,
            top: 0,
            right: w,
            bottom: h,
        };
        assert!(paint_over_glass(
            frame.dc,
            full,
            |x, y| shell.pixel(x, y),
            |temp| {
                paint_client(temp, false);
                let language = rect(dpi, panel.control(TARGET, CONTROLS[4].1));
                let clipped = RECT {
                    left: language.left + px(5, dpi),
                    ..language
                };
                label(temp, fontset[5], clipped, "Tiếng Việt", FG, DT_LEFT);
            },
            false
        ));
        for (id, raw) in CONTROLS {
            if matches!(id, SOURCE | TARGET | RESULT) {
                continue;
            }
            let r = rect(dpi, panel.control(id, raw));
            let item = DRAWITEMSTRUCT {
                CtlID: id as u32,
                rcItem: RECT {
                    left: 0,
                    top: 0,
                    right: r.right - r.left,
                    bottom: r.bottom - r.top,
                },
                ..zeroed()
            };
            assert!(paint_over_glass(
                frame.dc,
                r,
                |x, y| shell.pixel(r.left + x, r.top + y),
                |temp| draw_button_content(&item, temp, false),
                false
            ));
        }
        GdiFlush();
        UI.with(|cell| drop(std::mem::replace(&mut *cell.borrow_mut(), old)));
        for f in fontset {
            if !f.is_null() {
                DeleteObject(f);
            }
        }
        frame
    }

    #[test]
    #[ignore = "requires an explicitly selected directory for a synthetic test image"]
    fn export_composer_rim_and_glass_proof() {
        use std::io::Write;
        use std::os::windows::fs::MetadataExt;

        let output_dir = std::path::PathBuf::from(
            std::env::var_os("NIO_COMPOSER_TEST_OUTPUT_DIR")
                .expect("set NIO_COMPOSER_TEST_OUTPUT_DIR to an existing absolute test directory"),
        );
        const REPARSE_POINT: u32 = 0x400;
        assert!(
            output_dir.is_absolute()
                && !output_dir.components().any(|component| matches!(
                    component,
                    std::path::Component::ParentDir | std::path::Component::CurDir
                ))
                && output_dir.ancestors().all(|ancestor| {
                    std::fs::symlink_metadata(ancestor).is_ok_and(|metadata| {
                        metadata.is_dir() && metadata.file_attributes() & REPARSE_POINT == 0
                    })
                }),
            "test output must be in an existing absolute directory without redirected components"
        );
        let path = output_dir.join("composer-synthetic-proof.bmp");
        unsafe {
            let mut frame = render_synthetic_panel(Panel::full(96));
            let (w, h) = (frame.width as usize, frame.height as usize);
            let image_width = 2 * (w + 24) + 12;
            let image_height = h + 40;
            let image = frame.pixels_mut();
            let mut output = vec![0_u32; image_width * image_height];
            for (iy, line) in output.chunks_exact_mut(image_width).enumerate() {
                for (ix, pixel) in line.iter_mut().enumerate() {
                    let light = ix >= image_width / 2;
                    let cell = if light { ix - image_width / 2 } else { ix };
                    let back = if light { 0xff96afce } else { 0xff121823 };
                    // Only a synthetic DWM-clip visualization for the exported
                    // pixel sheet; no monitor, wallpaper or active window.
                    if (16..(16 + w)).contains(&cell) && (20..(20 + h)).contains(&iy) {
                        let (x, y) = (cell - 16, iy - 20);
                        let (inside, rim) =
                            rounded_coverage(w as i32, h as i32, 16, x as i32, y as i32);
                        let coverage = inside + rim;
                        let source = image[y * w + x];
                        let source = [0u32, 8, 16, 24].into_iter().fold(0, |packed, s| {
                            packed | ((((source >> s & 255) as f32 * coverage).round() as u32) << s)
                        });
                        *pixel = alpha_over(source, back);
                    } else {
                        *pixel = back;
                    }
                }
            }
            let len = (output.len() * 4 + 54) as u32;
            let mut bmp = Vec::with_capacity(len as usize);
            bmp.extend_from_slice(b"BM");
            for v in [
                len,
                0,
                54,
                40,
                image_width as u32,
                (-(image_height as i32)) as u32,
            ] {
                bmp.extend_from_slice(&v.to_le_bytes());
            }
            bmp.extend_from_slice(&1_u16.to_le_bytes());
            bmp.extend_from_slice(&32_u16.to_le_bytes());
            for v in [0, (output.len() * 4) as u32, 0, 0, 0, 0] {
                bmp.extend_from_slice(&v.to_le_bytes());
            }
            for pixel in output {
                bmp.extend_from_slice(&pixel.to_le_bytes());
            }
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)
                .expect("refusing to overwrite a test image")
                .write_all(&bmp)
                .unwrap();
        }
    }
}
