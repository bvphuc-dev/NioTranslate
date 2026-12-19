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
pub const HEIGHT: f32 = 158.0;
pub const FIRST_ACTION: usize = 1;
pub const LAST_ACTION: usize = 3;
pub const BASE_DPI: u32 = 96;
const LOGO_SIZE: u32 = 32;
const LOGO_BYTES: usize = (LOGO_SIZE * LOGO_SIZE * 4) as usize;
const LOGO_DIP: f32 = 22.0;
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
    let dpi = dpi_in_range(dpi) as f32;
    let width = (WIDTH * dpi / BASE_DPI as f32).round() as i32;
    let height = (HEIGHT * dpi / BASE_DPI as f32).round() as i32;
    let _com = Com::acquire()?;
    unsafe {
        let wic: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let image = wic.CreateBitmap(
            width as u32,
            height as u32,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapCacheOnLoad,
        )?;
        let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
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
        let point = |x, y| {
            let mut p = D2D1_ELLIPSE::default().point;
            p.X = x;
            p.Y = y;
            p
        };
        let outline = rail_outline(width, height, dpi);
        // Compile-time conversion retains transparent edges. The bitmap belongs
        // to this short-lived WIC render target; explicitly drop it before rt.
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
                    endPoint: point(0.0, HEIGHT),
                },
                None,
                &colors,
            )
        };
        let material = gradient(&[
            (0.0, 0x536B82, 0.66),
            (0.35, 0x273D54, 0.65),
            (1.0, 0x101D2E, 0.68),
        ])?;
        let rim = gradient(&[
            (0.0, 0xEAF3FF, 0.82),
            (0.28, 0xD8E2ED, 0.65),
            (0.74, 0xAFC7DD, 0.52),
            (1.0, 0xD8E2ED, 0.68),
        ])?;
        let glyph = rt.CreateSolidColorBrush(&tint(0xF2F8FF, 1.0), None)?;
        let accent = rt.CreateSolidColorBrush(&tint(0xA4D9FF, 1.0), None)?;
        let hover = rt.CreateSolidColorBrush(&tint(0xC8E7FF, 0.15), None)?;
        let press = rt.CreateSolidColorBrush(&tint(0xC8E7FF, 0.28), None)?;
        let focus = rt.CreateSolidColorBrush(&tint(0xB9DCFF, 0.92), None)?;
        let center = WIDTH / 2.0;
        let rule = |y, x0, y0, x1, y1, width, brush: &ID2D1SolidColorBrush| {
            rt.DrawLine(
                point(center + x0, y + y0),
                point(center + x1, y + y1),
                brush,
                width,
                None,
            );
        };
        rt.BeginDraw();
        rt.Clear(Some(&rgba(0.0, 0.0, 0.0, 0.0)));
        rt.FillRoundedRectangle(&outline, &material);
        rt.DrawRoundedRectangle(&outline, &rim, BASE_DPI as f32 / dpi, None);
        for i in 0..=LAST_ACTION {
            let r = button_rect(i);
            let active = D2D1_ROUNDED_RECT {
                rect: r,
                radiusX: 8.0,
                radiusY: 8.0,
            };
            if i >= FIRST_ACTION {
                if visual.pressed == Some(i) {
                    rt.FillRoundedRectangle(&active, &press);
                } else if visual.hover == Some(i) {
                    rt.FillRoundedRectangle(&active, &hover);
                }
                if visual.focus == Some(i) {
                    rt.DrawRoundedRectangle(&active, &focus, 1.2, None);
                }
            }
            let y = (r.top + r.bottom) * 0.5;
            // Line icons render reliably without relying on a CJK font fallback.
            match i {
                0 => rt.DrawBitmap(
                    &logo,
                    Some(&logo_rect()),
                    1.0,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                ),
                1 => {
                    rule(y, -10.0, -3.5, 1.0, -3.5, 1.45, &glyph);
                    rule(y, -4.5, -7.0, -4.5, -4.0, 1.45, &glyph);
                    rule(y, -2.0, -3.4, -4.4, 1.8, 1.45, &glyph);
                    rule(y, -4.4, 1.8, -9.0, 5.5, 1.45, &glyph);
                    rule(y, -8.4, -0.6, -2.8, 4.8, 1.45, &glyph);
                    rule(y, 2.0, 6.6, 5.9, -2.3, 1.50, &accent);
                    rule(y, 5.9, -2.3, 9.8, 6.6, 1.50, &accent);
                    rule(y, 3.7, 3.5, 8.1, 3.5, 1.40, &accent);
                }
                2 => {
                    rule(y, -7.5, -3.4, 7.5, -3.4, 1.40, &glyph);
                    rule(y, -7.5, 3.4, 7.5, 3.4, 1.40, &glyph);
                    rule(y, -2.7, -6.0, -2.7, -0.9, 1.80, &glyph);
                    rule(y, 2.9, 0.9, 2.9, 6.0, 1.80, &glyph);
                }
                3 => {
                    rule(y, -4.7, -4.7, 4.7, 4.7, 1.65, &glyph);
                    rule(y, 4.7, -4.7, -4.7, 4.7, 1.65, &glyph);
                }
                _ => unreachable!(),
            }
        }
        rt.EndDraw(None, None)?;
        drop(logo);
        drop(rt);
        let mut bgra = vec![0; width as usize * height as usize * 4];
        image.CopyPixels(std::ptr::null(), width as u32 * 4, &mut bgra)?;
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
