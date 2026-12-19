//! NioTranslate's original Rust rail renderer. No WebView or app screenshot assets.
use windows::{
    core::Result,
    Win32::{
        Foundation::RPC_E_CHANGED_MODE,
        Graphics::{
            Direct2D::{Common::*, *},
            Dxgi::Common::*,
            Imaging::*,
        },
        System::Com::*,
    },
};

pub const WIDTH: f32 = 54.0;
pub const HEIGHT: f32 = 195.0;
const DORMANT_WIDTH: f32 = 8.0;
const DORMANT_HEIGHT: f32 = 66.0;
pub const TEXT_ACTION: usize = 1;
pub const OCR_ACTION: usize = 2;
pub const SETTINGS_ACTION: usize = 3;
pub const FIRST_ACTION: usize = TEXT_ACTION;
pub const LAST_ACTION: usize = 4;
pub const BASE_DPI: u32 = 96;
const LOGO_SIZE: u32 = 32;
const LOGO_BYTES: usize = (LOGO_SIZE * LOGO_SIZE * 4) as usize;
const LOGO_DIP: f32 = 22.0;

// Font-free translation motif (2 distinct glyphs) shared by text and OCR.
// The camera body's open bottom-right makes room for the mark, no badge fill.
const HAN_STROKES: [(f32, f32, f32, f32); 7] = [
    (-5.25, -6.25, -4.2, -4.75),
    (-9.4, -3.3, 0.3, -3.3),
    (-2.1, -3.2, -3.5, 0.7),
    (-3.5, 0.7, -6.3, 3.7),
    (-6.3, 3.7, -9.1, 5.7),
    (-7.4, -0.9, -4.9, 2.1),
    (-4.9, 2.1, -0.5, 5.7),
];
const LATIN_STROKES: [(f32, f32, f32, f32); 3] = [
    (1.8, 5.7, 5.7, -4.8),
    (5.7, -4.8, 9.6, 5.7),
    (3.0, 2.6, 8.4, 2.6),
];
const CAMERA_OUTLINE: [(f32, f32); 12] = [
    (5.75, 9.35),
    (-8.3, 9.35),
    (-10.0, 7.75),
    (-10.0, -4.0),
    (-8.4, -5.6),
    (-5.8, -5.6),
    (-3.3, -8.6),
    (2.25, -8.6),
    (4.55, -5.6),
    (9.85, -5.6),
    (11.5, -4.0),
    (11.5, 4.05),
];
const LOGO_RGBA: &[u8; LOGO_BYTES] = include_bytes!("../assets/niotranslate-cat-01-rail.rgba");
static LOGO_PBGRA: [u8; LOGO_BYTES] = premultiply_rgba(LOGO_RGBA);

const fn premultiply_rgba(rgba: &[u8; LOGO_BYTES]) -> [u8; LOGO_BYTES] {
    let mut bgra = [0; LOGO_BYTES];
    let mut i = 0;
    while i < LOGO_BYTES {
        let a = rgba[i + 3] as u16;
        bgra[i] = ((rgba[i + 2] as u16 * a + 127) / 255) as u8;
        bgra[i + 1] = ((rgba[i + 1] as u16 * a + 127) / 255) as u8;
        bgra[i + 2] = ((rgba[i] as u16 * a + 127) / 255) as u8;
        bgra[i + 3] = rgba[i + 3];
        i += 4;
    }
    bgra
}

pub fn dpi_in_range(dpi: u32) -> u32 {
    dpi.clamp(BASE_DPI, 384)
}

pub struct Pixels {
    pub width: i32,
    pub height: i32,
    pub bgra: Vec<u8>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Visual {
    pub hover: Option<usize>,
    pub pressed: Option<usize>,
    pub focus: Option<usize>,
}

/// Pure frame geometry. The HWND owner keeps the actual bitmap docked to
/// the right and centered vertically, so the tab grows inward around its center.
struct Frame {
    openness: f32,
    width: f32,
    height: f32,
    pixel_width: i32,
    pixel_height: i32,
}

impl Frame {
    fn new(dpi: f32, openness: f32) -> Self {
        let openness = if openness.is_finite() {
            openness.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let width = mix(DORMANT_WIDTH, WIDTH, openness);
        let height = mix(DORMANT_HEIGHT, HEIGHT, openness);
        let px = |dip: f32| (dip * dpi / BASE_DPI as f32).round() as i32;
        Self {
            openness,
            width,
            height,
            pixel_width: px(width),
            pixel_height: px(height),
        }
    }

    fn glyph_opacity(&self) -> f32 {
        // Let the glass grow around the marks first, then fade them in smoothly.
        let t = ((self.openness - 0.34) / 0.54).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }
}

fn mix(from: f32, to: f32, progress: f32) -> f32 {
    if progress == 1.0 {
        to
    } else {
        from + (to - from) * progress
    }
}

struct Com(bool);
impl Com {
    fn acquire() -> Result<Self> {
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if hr == RPC_E_CHANGED_MODE {
            // The UI thread already has a different COM apartment. Use that apartment.
            return Ok(Self(false));
        }
        hr.ok()?;
        Ok(Self(true))
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

fn rect(left: f32, top: f32, right: f32, bottom: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left,
        top,
        right,
        bottom,
    }
}
fn rgba(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

fn tint(hex: u32, alpha: f32) -> D2D1_COLOR_F {
    let channel = |shift: u32| ((hex >> shift) & 255) as f32 / 255.0;
    rgba(channel(16), channel(8), channel(0), alpha)
}

/// The same capsule defines both the fill and the only rim. Use the actual
/// bitmap extent so its rightmost stroke lands inside the final device pixel
/// at fractional DPI, while the Win32 window itself stays docked flush right.
fn rail_outline(width: i32, height: i32, dpi: f32) -> D2D1_ROUNDED_RECT {
    let scale = BASE_DPI as f32 / dpi;
    let inset = scale / 2.0;
    let right = (width as f32 - 0.5) * scale;
    let bottom = (height as f32 - 0.5) * scale;
    let radius = (right - inset) / 2.0;
    D2D1_ROUNDED_RECT {
        rect: rect(inset, inset, right, bottom),
        radiusX: radius,
        radiusY: radius,
    }
}

pub fn button_rect(i: usize) -> D2D_RECT_F {
    let y = 7.0 + 37.0 * i as f32;
    if i == LAST_ACTION {
        // Keep the X state outline and its hit area inside the curved end.
        rect(11.0, y, WIDTH - 11.0, y + 32.0)
    } else {
        rect(7.0, y, WIDTH - 5.0, y + 32.0)
    }
}

fn logo_rect() -> D2D_RECT_F {
    let slot = button_rect(0);
    let x = WIDTH / 2.0;
    let y = (slot.top + slot.bottom) / 2.0;
    let half = LOGO_DIP / 2.0;
    rect(x - half, y - half, x + half, y + half)
}

pub fn hit(x: i32, y: i32, dpi: u32) -> Option<usize> {
    let scale = BASE_DPI as f32 / dpi_in_range(dpi) as f32;
    let (x, y) = (x as f32 * scale, y as f32 * scale);
    (FIRST_ACTION..=LAST_ACTION).find(|i| {
        let r = button_rect(*i);
        x >= r.left && x < r.right && y >= r.top && y < r.bottom
    })
}

pub fn render(dpi: u32, visual: Visual) -> Result<Pixels> {
    render_morph(dpi, visual, 1.0)
}

// Keep the factories and one full-sized render target on their owning UI
// thread. Intermediate frames paint/copy only their current extent; the HWND
// still receives the same cropped pixels and positioning geometry as before.
// No cache accumulates frames or allocates one surface per monitor.
thread_local! {
    static RENDERER: std::cell::RefCell<Option<Renderer>> =
        const { std::cell::RefCell::new(None) };
}

/// Release before the owning HWND/thread exits. Waiting for a Windows TLS
/// destructor can be too late for COM during process teardown.
pub fn release_thread_cache() {
    let cache = RENDERER.with(|slot| slot.borrow_mut().take());
    drop(cache);
}

struct Renderer {
    surface: Option<Surface>,
    wic: IWICImagingFactory,
    d2d: ID2D1Factory,
    // Rust drops fields in declaration order: release all COM-owned objects
    // before balancing the apartment initialization.
    _com: Com,
}

impl Renderer {
    fn new() -> Result<Self> {
        let com = Com::acquire()?;
        unsafe {
            Ok(Self {
                surface: None,
                wic: CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?,
                d2d: D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?,
                _com: com,
            })
        }
    }

    fn render(&mut self, dpi: f32, frame: Frame, visual: Visual) -> Result<Pixels> {
        if !self
            .surface
            .as_ref()
            .is_some_and(|surface| surface.dpi == dpi)
        {
            self.surface = Some(Surface::new(&self.wic, &self.d2d, dpi)?);
        }
        let result = paint(self.surface.as_ref().unwrap(), &self.d2d, frame, visual);
        if result.is_err() {
            // A failed/lost D2D target must not poison subsequent redraws.
            self.surface = None;
        }
        result
    }
}

struct Surface {
    logo: ID2D1Bitmap,
    glyph: ID2D1SolidColorBrush,
    accent: ID2D1SolidColorBrush,
    hover: ID2D1SolidColorBrush,
    press: ID2D1SolidColorBrush,
    focus: ID2D1SolidColorBrush,
    rt: ID2D1RenderTarget,
    image: IWICBitmap,
    dpi: f32,
}

impl Surface {
    fn new(wic: &IWICImagingFactory, d2d: &ID2D1Factory, dpi: f32) -> Result<Self> {
        let maximum = Frame::new(dpi, 1.0);
        unsafe {
            let image = wic.CreateBitmap(
                maximum.pixel_width as u32,
                maximum.pixel_height as u32,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapCacheOnLoad,
            )?;
            let format = D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            };
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: format,
                dpiX: dpi,
                dpiY: dpi,
                ..Default::default()
            };
            let rt = d2d.CreateWicBitmapRenderTarget(&image, &props)?;
            let logo = rt.CreateBitmap(
                D2D_SIZE_U {
                    width: LOGO_SIZE,
                    height: LOGO_SIZE,
                },
                Some(LOGO_PBGRA.as_ptr().cast()),
                LOGO_SIZE * 4,
                &D2D1_BITMAP_PROPERTIES {
                    pixelFormat: format,
                    dpiX: BASE_DPI as f32,
                    dpiY: BASE_DPI as f32,
                },
            )?;
            Ok(Self {
                logo,
                glyph: rt.CreateSolidColorBrush(&tint(0xF2F8FF, 1.0), None)?,
                accent: rt.CreateSolidColorBrush(&tint(0xA4D9FF, 1.0), None)?,
                hover: rt.CreateSolidColorBrush(&tint(0xC8E7FF, 0.15), None)?,
                press: rt.CreateSolidColorBrush(&tint(0xC8E7FF, 0.28), None)?,
                focus: rt.CreateSolidColorBrush(&tint(0xB9DCFF, 0.92), None)?,
                rt,
                image,
                dpi,
            })
        }
    }
}

pub fn render_morph(dpi: u32, visual: Visual, openness: f32) -> Result<Pixels> {
    let dpi = dpi_in_range(dpi) as f32;
    let frame = Frame::new(dpi, openness);
    RENDERER.with(|slot| {
        let mut state = slot.borrow_mut();
        if state.is_none() {
            *state = Some(Renderer::new()?);
        }
        state.as_mut().unwrap().render(dpi, frame, visual)
    })
}

/// Render one transparent Direct2D frame; before fully expanded it never shows
/// an actionable state, even with stale visual flags.
fn paint(surface: &Surface, d2d: &ID2D1Factory, frame: Frame, visual: Visual) -> Result<Pixels> {
    let (width, height) = (frame.pixel_width, frame.pixel_height);
    let icon_opacity = frame.glyph_opacity();
    let expanded = frame.openness == 1.0;
    let Surface {
        rt,
        image,
        dpi,
        logo,
        glyph,
        accent,
        hover,
        press,
        focus,
    } = surface;
    let dpi = *dpi;
    unsafe {
        let point = |x, y| {
            let mut p = D2D1_ELLIPSE::default().point;
            p.X = x;
            p.Y = y;
            p
        };
        let outline = rail_outline(width, height, dpi);
        let gradient = |stops: &[(f32, u32, f32)]| {
            let stops: Vec<_> = stops
                .iter()
                .map(|&(position, hex, alpha)| D2D1_GRADIENT_STOP {
                    position,
                    color: tint(hex, alpha),
                })
                .collect();
            let colors =
                rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?;
            rt.CreateLinearGradientBrush(
                &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                    startPoint: point(0.0, 0.0),
                    endPoint: point(0.0, frame.height),
                },
                None,
                &colors,
            )
        };
        let opacity = |rest, full| mix(rest, full, frame.openness);
        let material = gradient(&[
            (0.0, 0x536B82, opacity(0.58, 0.66)),
            (0.35, 0x273D54, opacity(0.61, 0.65)),
            (1.0, 0x101D2E, opacity(0.63, 0.68)),
        ])?;
        let rim = gradient(&[
            (0.0, 0xEAF3FF, opacity(0.60, 0.82)),
            (0.28, 0xD8E2ED, opacity(0.48, 0.65)),
            (0.74, 0xAFC7DD, opacity(0.43, 0.52)),
            (1.0, 0xD8E2ED, opacity(0.51, 0.68)),
        ])?;
        glyph.SetColor(&tint(0xF2F8FF, icon_opacity));
        accent.SetColor(&tint(0xA4D9FF, icon_opacity));
        let center = frame.width / 2.0;
        let symbol_scale = mix(0.72, 1.0, icon_opacity);
        let rule = |y, x0, y0, x1, y1, width, brush: &ID2D1SolidColorBrush| {
            rt.DrawLine(
                point(center + x0 * symbol_scale, y + y0 * symbol_scale),
                point(center + x1 * symbol_scale, y + y1 * symbol_scale),
                brush,
                width * symbol_scale,
                None,
            );
        };
        rt.BeginDraw();
        rt.Clear(Some(&rgba(0.0, 0.0, 0.0, 0.0)));
        rt.FillRoundedRectangle(&outline, &material);
        rt.DrawRoundedRectangle(&outline, &rim, BASE_DPI as f32 / dpi, None);
        for i in 0..=LAST_ACTION {
            if icon_opacity == 0.0 {
                break;
            }
            let r = button_rect(i);
            let active = D2D1_ROUNDED_RECT {
                rect: r,
                radiusX: 8.0,
                radiusY: 8.0,
            };
            if expanded && i >= FIRST_ACTION {
                if visual.pressed == Some(i) {
                    rt.FillRoundedRectangle(&active, press);
                } else if visual.hover == Some(i) {
                    rt.FillRoundedRectangle(&active, hover);
                }
                if visual.focus == Some(i) {
                    rt.DrawRoundedRectangle(&active, focus, 1.2, None);
                }
            }
            let y = ((r.top + r.bottom) * 0.5) * (frame.height / HEIGHT);
            // Line icons render reliably without relying on a CJK font fallback.
            match i {
                0 => {
                    let half = LOGO_DIP * symbol_scale / 2.0;
                    let mark = if expanded {
                        logo_rect()
                    } else {
                        rect(center - half, y - half, center + half, y + half)
                    };
                    rt.DrawBitmap(
                        logo,
                        Some(&mark),
                        icon_opacity,
                        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                        None,
                    );
                }
                TEXT_ACTION => {
                    for (x0, y0, x1, y1) in HAN_STROKES {
                        rule(y, x0, y0, x1, y1, 1.48, glyph);
                    }
                    for (x0, y0, x1, y1) in LATIN_STROKES {
                        rule(y, x0, y0, x1, y1, 1.48, accent);
                    }
                }
                OCR_ACTION => {
                    let body_scale = 1.16 * symbol_scale;
                    let place = |x, dy| point(center + x * body_scale, y + dy * body_scale);
                    let body = d2d.CreatePathGeometry()?;
                    {
                        let sink = body.Open()?;
                        let points = CAMERA_OUTLINE.map(|(x, dy)| place(x, dy));
                        sink.BeginFigure(points[0], D2D1_FIGURE_BEGIN_HOLLOW);
                        sink.AddLines(&points[1..]);
                        sink.EndFigure(D2D1_FIGURE_END_OPEN);
                        sink.Close()?;
                    }
                    rt.DrawGeometry(&body, glyph, 1.50 * symbol_scale, None);
                    rt.DrawEllipse(
                        &D2D1_ELLIPSE {
                            point: place(-1.55, 0.55),
                            radiusX: 3.7 * body_scale,
                            radiusY: 3.7 * body_scale,
                        },
                        glyph,
                        1.40 * symbol_scale,
                        None,
                    );
                    let mini = |(x0, y0, x1, y1)| {
                        rule(
                            y,
                            8.15 + 0.48 * x0,
                            5.15 + 0.52 * y0,
                            8.15 + 0.48 * x1,
                            5.15 + 0.52 * y1,
                            1.10,
                            accent,
                        );
                    };
                    HAN_STROKES.into_iter().chain(LATIN_STROKES).for_each(mini);
                }
                SETTINGS_ACTION => {
                    rule(y, -7.5, -3.4, 7.5, -3.4, 1.40, glyph);
                    rule(y, -7.5, 3.4, 7.5, 3.4, 1.40, glyph);
                    rule(y, -2.7, -6.0, -2.7, -0.9, 1.80, glyph);
                    rule(y, 2.9, 0.9, 2.9, 6.0, 1.80, glyph);
                }
                LAST_ACTION => {
                    rule(y, -4.7, -4.7, 4.7, 4.7, 1.65, glyph);
                    rule(y, 4.7, -4.7, -4.7, 4.7, 1.65, glyph);
                }
                _ => unreachable!(),
            }
        }
        rt.EndDraw(None, None)?;
        let crop = WICRect {
            X: 0,
            Y: 0,
            Width: width,
            Height: height,
        };
        let mut bgra = vec![0; width as usize * height as usize * 4];
        image.CopyPixels(&crop, width as u32 * 4, &mut bgra)?;
        Ok(Pixels {
            width,
            height,
            bgra,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renderer_cache_releases_and_rebuilds_at_a_new_dpi() {
        let first = render_morph(96, Visual::default(), 0.3).expect("start cache");
        RENDERER.with(|slot| {
            assert_eq!(
                slot.borrow()
                    .as_ref()
                    .unwrap()
                    .surface
                    .as_ref()
                    .unwrap()
                    .dpi,
                96.0
            );
        });
        let _ = render_morph(144, Visual::default(), 1.0).expect("replace target");
        RENDERER.with(|slot| {
            assert_eq!(
                slot.borrow()
                    .as_ref()
                    .unwrap()
                    .surface
                    .as_ref()
                    .unwrap()
                    .dpi,
                144.0
            );
        });
        release_thread_cache();
        RENDERER.with(|slot| assert!(slot.borrow().is_none()));
        let rebuilt = render_morph(96, Visual::default(), 0.3).expect("rebuild safely");
        assert_eq!(rebuilt.bgra, first.bgra);
        release_thread_cache();
    }

    #[test]
    fn camera_is_a_separate_action_with_silver_lens_and_blue_unbacked_text() {
        for dpi in [96, 120, 144, 168, 192, 384] {
            let scale = dpi as f32 / BASE_DPI as f32;
            let px = |dip: f32| (dip * scale).round() as i32;
            let p = render(dpi, Visual::default()).expect("render camera slot");
            assert_eq!((p.width, p.height), (px(54.0), px(195.0)));
            let slot = button_rect(OCR_ACTION);
            let x = WIDTH / 2.0;
            let y = (slot.top + slot.bottom) / 2.0;
            let get = |x: i32, y: i32| {
                let from = ((y * p.width + x) * 4) as usize;
                &p.bgra[from..from + 4]
            };
            let count = |l, t, r, b, matches: fn(&[u8]) -> bool| {
                (px(y + t)..=px(y + b))
                    .map(|yy| {
                        (px(x + l)..=px(x + r))
                            .filter(|&xx| matches(get(xx, yy)))
                            .count()
                    })
                    .sum::<usize>()
            };
            let silver = |p: &[u8]| p[3] > 190 && p[0] > 135 && p[0].saturating_sub(p[2]) < 43;
            let blue = |p: &[u8]| p[3] > 188 && p[0] > 135 && p[0].saturating_sub(p[2]) > 48;
            assert!(
                count(-4.5, -11.2, 4.0, -8.5, silver) >= 2,
                "camera crown: {dpi}"
            );
            assert!(count(-13.1, -3.3, -11.1, 4.1, silver) >= 3, "body: {dpi}");
            assert!(
                count(-7.0, -1.5, -5.6, 2.3, silver) >= 2,
                "left lens: {dpi}"
            );
            assert!(count(1.4, -1.7, 3.6, 2.2, silver) >= 1, "right lens: {dpi}");
            assert!(count(3.3, 1.5, 8.5, 8.6, blue) >= 2, "mini 文: {dpi}");
            assert!(count(8.8, 1.5, 13.1, 8.6, blue) >= 2, "mini A: {dpi}");
            assert!(
                count(12.4, 2.5, 14.0, 4.5, silver) >= 1,
                "extended right edge: {dpi}"
            );
            assert!(
                count(5.0, 10.2, 6.4, 11.3, silver) >= 1,
                "extended bottom edge: {dpi}"
            );
            let glass = |dy| get(px(x + 15.0), px(y + dy));
            assert_eq!(
                get(px(x - 1.8), px(y + 0.6)),
                glass(0.6),
                "lens stays hollow"
            );
            assert_eq!(get(px(x + 7.9), px(y + 10.2)), glass(10.2), "no badge box");
            assert_eq!(
                get(px(x + 10.3), px(y + 9.3)),
                glass(9.3),
                "camera lower right is open"
            );
            assert_eq!(hit(px(x), px(y), dpi), Some(OCR_ACTION));
            assert_eq!(hit(px(x), px(slot.top - 2.0), dpi), None);
            assert_eq!(hit(px(x), px(slot.bottom + 2.0), dpi), None);
        }
    }

    #[test]
    fn dormant_pill_morph_has_a_single_docked_rim_and_monotonic_extent() {
        for dpi in [96, 120, 144, 168, 192, 384] {
            let scale = dpi as f32 / BASE_DPI as f32;
            let px = |v: f32| (v * scale).round() as i32;
            let mut previous = (0, 0);
            for step in 0..=12 {
                let progress = step as f32 / 12.0;
                let frame = render_morph(dpi, Visual::default(), progress).expect("render frame");
                if step == 0 {
                    assert_eq!((frame.width, frame.height), (px(8.0), px(66.0)));
                }
                assert!(frame.width >= previous.0 && frame.height >= previous.1);
                previous = (frame.width, frame.height);
                let sample = |x, y| {
                    let i = ((y * frame.width + x) * 4) as usize;
                    &frame.bgra[i..i + 4]
                };
                let right = frame.width - 1;
                assert_eq!(sample(right, 0)[3], 0, "rounded top-right, {dpi} DPI");
                assert_eq!(
                    sample(right, frame.height - 1)[3],
                    0,
                    "rounded bottom-right"
                );
                let end = ((frame.width + 1) / 2) + 2;
                for y in end..(frame.height - end) {
                    let border = sample(right, y);
                    assert!(
                        border[0] >= sample(right - 2, y)[0].saturating_add(12) && border[3] >= 100,
                        "no broken seam at frame {step}, y {y}, {dpi} DPI"
                    );
                }
                if step == 0 {
                    for y in 4..frame.height - 4 {
                        let center = sample(frame.width / 2, y);
                        assert!(center[3] < 190, "no glyph or opaque button in dormant tab");
                        assert!(center[0] >= center[1] && center[1] >= center[2]);
                    }
                }
                assert!(frame
                    .bgra
                    .chunks_exact(4)
                    .all(|p| (0..3).all(|c| p[c] <= p[3])));
            }
            assert_eq!(previous, (px(WIDTH), px(HEIGHT)));
        }
    }

    #[test]
    fn hover_press_and_focus_only_paint_after_fully_expanded() {
        let flagged = Visual {
            hover: Some(FIRST_ACTION),
            pressed: Some(LAST_ACTION),
            focus: Some(LAST_ACTION),
        };
        let normal = Visual::default();
        for progress in [0.0, 0.25, 0.66, 0.99] {
            let a = render_morph(120, normal, progress).unwrap();
            let b = render_morph(120, flagged, progress).unwrap();
            assert_eq!(a.bgra, b.bgra);
        }
        let rest = render(120, normal).unwrap();
        let activated = render_morph(120, flagged, 1.0).unwrap();
        assert_ne!(rest.bgra, activated.bgra);
        assert_eq!(render(120, flagged).unwrap().bgra, activated.bgra);
        let dormant = render_morph(120, normal, 0.0).unwrap();
        assert_eq!(
            render_morph(120, normal, f32::NAN).unwrap().bgra,
            dormant.bgra
        );
    }

    #[test]
    fn one_silver_rim_reaches_the_last_pixel_in_the_docked_capsule() {
        for dpi in [96, 120, 144, 168, 192, 384] {
            let p = render(dpi, Visual::default()).expect("render resting rail");
            let alpha = |x, y| p.bgra[((y * p.width + x) * 4 + 3) as usize];
            let blue = |x, y| p.bgra[((y * p.width + x) * 4) as usize];
            let last = p.width - 1;
            for (x, y) in [(0, 0), (last, 0), (0, p.height - 1), (last, p.height - 1)] {
                assert_eq!(alpha(x, y), 0, "capsule corners stay rounded; {dpi} DPI");
            }
            let start_cap = (WIDTH * dpi as f32 / BASE_DPI as f32).ceil() as i32 / 2 + 2;
            for y in start_cap..p.height - start_cap {
                assert!(
                    blue(last, y) > blue(last - 2, y).saturating_add(24) && alpha(last, y) >= 125,
                    "right rim missing at y {y}, {dpi} DPI",
                );
            }
            let center = p.width / 2;
            assert!(blue(center, 0) > blue(center, 2).saturating_add(24));
            assert!(blue(center, p.height - 1) > blue(center, p.height - 3).saturating_add(24));
            let image_scale = dpi as f32 / BASE_DPI as f32;
            let mark = logo_rect();
            assert!(
                p.bgra.chunks_exact(4).enumerate().all(|(index, pixel)| {
                    let x = (index as i32 % p.width) as f32 / image_scale;
                    let y = (index as i32 / p.width) as f32 / image_scale;
                    let inside_logo = x >= mark.left - 1.0
                        && x <= mark.right + 1.0
                        && y >= mark.top - 1.0
                        && y <= mark.bottom + 1.0;
                    inside_logo || (pixel[0] >= pixel[1] && pixel[1] >= pixel[2])
                }),
                "The capsule and controls must remain neutral-blue outside the logo artwork"
            );
            for y in 0..p.height {
                for x in 0..p.width {
                    if hit(x, y, dpi).is_some() {
                        assert!(
                            alpha(x, y) >= 90,
                            "input outside glass; {x},{y} at {dpi} DPI"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn approved_mark_keeps_transparent_edges_and_is_not_an_action() {
        let source_alpha = |x: u32, y: u32| LOGO_RGBA[((y * LOGO_SIZE + x) * 4 + 3) as usize];
        for (x, y) in [
            (0, 0),
            (LOGO_SIZE - 1, 0),
            (0, LOGO_SIZE - 1),
            (LOGO_SIZE - 1, LOGO_SIZE - 1),
        ] {
            assert_eq!(
                source_alpha(x, y),
                0,
                "The artwork cannot add a square plate"
            );
        }
        assert!(
            LOGO_RGBA.chunks_exact(4).any(|p| p[3] >= 220),
            "Missing opaque artwork"
        );
        assert!(LOGO_PBGRA
            .chunks_exact(4)
            .all(|p| p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3]));
        let bounds = logo_rect();
        assert!(bounds.bottom < button_rect(FIRST_ACTION).top);
        for y in bounds.top as i32..bounds.bottom as i32 {
            for x in bounds.left as i32..bounds.right as i32 {
                assert_eq!(hit(x, y, BASE_DPI), None);
            }
        }
    }

    #[test]
    fn drawn_buttons_and_dip_hits_have_one_outer_rail_without_resting_boxes() {
        for dpi in [96, 120, 144, 192] {
            let px = |x: f32| (x * dpi as f32 / BASE_DPI as f32).round() as i32;
            let resting = render(dpi, Visual::default()).expect("render rest with WIC");
            let hovered = render(
                dpi,
                Visual {
                    hover: Some(FIRST_ACTION),
                    ..Visual::default()
                },
            )
            .expect("render hover");
            let get = |image: &Pixels, x, y| {
                let i = ((y * image.width + x) * 4) as usize;
                [
                    image.bgra[i],
                    image.bgra[i + 1],
                    image.bgra[i + 2],
                    image.bgra[i + 3],
                ]
            };
            assert_eq!(get(&resting, 0, 0)[3], 0);
            assert_eq!(
                get(&resting, px(10.0), px(56.0)),
                get(&resting, px(4.0), px(56.0))
            );
            assert_ne!(
                get(&resting, px(12.0), px(58.0)),
                get(&hovered, px(12.0), px(58.0))
            );
            assert_eq!(
                get(&resting, px(3.0), px(58.0)),
                get(&hovered, px(3.0), px(58.0))
            );
            for i in 0..=LAST_ACTION {
                let r = button_rect(i);
                let x = px((r.left + r.right) * 0.5);
                let y = px(r.top + 15.0);
                assert_eq!(hit(x, y, dpi), (i >= FIRST_ACTION).then_some(i));
                assert_eq!(hit(px(3.0), y, dpi), None);
                assert_eq!(hit(x, px(r.bottom + 2.0), dpi), None);
                assert!((px(r.top + 3.0)..px(r.bottom - 3.0))
                    .any(|y| (px(16.0)..px(37.0)).any(|x| get(&resting, x, y)[3] > 220)));
            }
        }
    }
}
