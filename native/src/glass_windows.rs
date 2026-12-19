//! Shared blue/silver material policy for experimental secondary windows.
//! Keep image pixels and form text opaque; reveal glass only in the shell.
use std::{
    ffi::c_void,
    mem::{size_of, zeroed},
    ptr::null_mut,
    sync::OnceLock,
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM},
    Graphics::Gdi::{
        EnumFontFamiliesExW, GetDC, ReleaseDC, DEFAULT_CHARSET, LOGFONTW, TEXTMETRICW,
    },
    System::Threading::GetCurrentThreadId,
    UI::WindowsAndMessaging::{
        GetSystemMetrics, GetWindowLongW, GetWindowThreadProcessId, SystemParametersInfoW,
        GWL_EXSTYLE, SM_REMOTESESSION, SPI_GETHIGHCONTRAST, WS_EX_LAYERED,
    },
};

/// The approved rail at rest/full, straight RGB and per-stop alpha.
pub const RAIL_MATERIAL: [(f32, u32, f32, f32); 3] = [
    (0.0, 0x536B82, 0.58, 0.66),
    (0.35, 0x273D54, 0.61, 0.65),
    (1.0, 0x101D2E, 0.63, 0.68),
];
pub const RAIL_RIM: [(f32, u32, f32, f32); 4] = [
    (0.0, 0xEAF3FF, 0.60, 0.82),
    (0.28, 0xD8E2ED, 0.48, 0.65),
    (0.74, 0xAFC7DD, 0.43, 0.52),
    (1.0, 0xD8E2ED, 0.51, 0.68),
];
pub const TEXT_RGB: u32 = 0xF2F8FF;
pub const MUTED_RGB: u32 = 0xB8C5DA;
pub const ACCENT_RGB: u32 = 0xA4D9FF;
/// On the larger transparent shells, ordinary small text needs brighter ink
/// than the rail's muted/control hues. Keep bright controls their own role.
pub const PANEL_MUTED_RGB: u32 = 0xE2ECFA;
pub const PANEL_STATUS_RGB: u32 = 0xDCEEFF;
/// Opaque fallback under text, never the contrast of a translucent white scene.
pub const FALLBACK_BG_RGB: u32 = 0x101D2E;
pub const TEXT_WELL_RGB: u32 = 0x27374A;
pub const DARK_PAPER_RGB: u32 = 0x0D1C2F;
pub const LIGHT_PAPER_RGB: u32 = 0xF1F7FE;
pub const DARK_PAPER_INK_RGB: u32 = 0xF4F7FB;
pub const LIGHT_PAPER_INK_RGB: u32 = 0x111C2D;

/// Color in straight 0xRRGGBB plus coverage alpha. The renderer premultiplies
/// exactly once at its own raster boundary (not with COLORREF).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Material {
    pub rgb: u32,
    pub alpha: f32,
}

fn unit(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

pub fn mix_rgb(a: u32, b: u32, t: f32) -> u32 {
    let t = unit(t);
    [16u32, 8, 0].into_iter().fold(0, |color, shift| {
        let lo = ((a >> shift) & 255) as f32;
        let hi = ((b >> shift) & 255) as f32;
        color | (((lo + (hi - lo) * t).round() as u32) << shift)
    })
}

fn expanded_at(stops: &[(f32, u32, f32, f32)], t: f32) -> Material {
    let t = unit(t);
    let (_, rgb, _, alpha) = stops[0];
    let mut lower = (stops[0].0, Material { rgb, alpha });
    for &(position, rgb, _, alpha) in &stops[1..] {
        let upper = Material { rgb, alpha };
        if t == position {
            return upper;
        }
        if t < position {
            let local = (t - lower.0) / (position - lower.0);
            return Material {
                rgb: mix_rgb(lower.1.rgb, upper.rgb, local),
                alpha: lower.1.alpha + (upper.alpha - lower.1.alpha) * local,
            };
        }
        lower = (position, upper);
    }
    lower.1
}

/// Exact stops of the approved expanded rail:
/// interp is byte-rounded sRGB for the GDI consumer, not a replacement for the
/// original Direct2D rail renderer.
pub fn rail_body_at(t: f32) -> Material {
    expanded_at(&RAIL_MATERIAL, t)
}

pub fn rail_rim_at(t: f32) -> Material {
    expanded_at(&RAIL_RIM, t)
}

/// The common larger-shell tint is one continuous sampling of the same rail
/// pigments, starting just below the bright raw lip, not a full-width panel.
/// Alpha is strengthened for real UI labels on white wallpaper but stays
/// strictly translucent all the way through the body; crisp entry wells are
/// separate opaque controls. Hiding translucency uses the same pigments.
pub fn panel_body_at(t: f32) -> Material {
    let t = unit(t);
    let rgb = rail_body_at(0.25 + 0.75 * t).rgb;
    Material {
        rgb,
        alpha: 0.82 - 0.10 * t,
    }
}

pub fn panel_fallback_at(t: f32) -> u32 {
    panel_body_at(t).rgb
}

/// Convert 0xRRGGBB to GDI COLORREF (0x00BBGGRR). Do not use for PBGRA alpha.
pub const fn colorref(rgb: u32) -> u32 {
    ((rgb & 0xff) << 16) | (rgb & 0xff00) | ((rgb >> 16) & 0xff)
}

#[repr(C)]
struct HighContrast {
    size: u32,
    flags: u32,
    default_scheme: *mut u16,
}

const HCF_HIGHCONTRASTON: u32 = 0x01;
const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
const DWMWA_SYSTEMBACKDROP_TYPE: u32 = 38;
const DWMWCP_ROUND: i32 = 2;
const DWMSBT_NONE: i32 = 1;
const DWMSBT_TRANSIENTWINDOW: i32 = 3;

#[repr(C)]
struct Margins {
    left: i32,
    right: i32,
    top: i32,
    bottom: i32,
}

impl From<[i32; 4]> for Margins {
    fn from([left, right, top, bottom]: [i32; 4]) -> Self {
        Self {
            left,
            right,
            top,
            bottom,
        }
    }
}

#[link(name = "dwmapi")]
extern "system" {
    fn DwmSetWindowAttribute(hwnd: HWND, attribute: u32, value: *const c_void, len: u32) -> i32;
    fn DwmExtendFrameIntoClientArea(hwnd: HWND, margins: *const Margins) -> i32;
}

/// None means the policy query failed, so prefer an opaque fallback.
fn system_high_contrast() -> Option<bool> {
    let mut settings = HighContrast {
        size: size_of::<HighContrast>() as u32,
        flags: 0,
        default_scheme: null_mut(),
    };
    let queried = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            settings.size,
            (&mut settings as *mut HighContrast).cast(),
            0,
        )
    };
    (queried != 0).then_some(settings.flags & HCF_HIGHCONTRASTON != 0)
}

/// Shared explicit policy for optional effects; DWM chooses its solid fallback
/// when OS transparency/battery settings suppress system acrylic.
pub fn allow_translucency() -> bool {
    let desktop_session = unsafe { GetSystemMetrics(SM_REMOTESESSION) == 0 };
    desktop_session && system_high_contrast() == Some(false)
}

fn own_non_layered_window(hwnd: HWND) -> bool {
    !hwnd.is_null()
        && unsafe {
            GetWindowThreadProcessId(hwnd, null_mut()) == GetCurrentThreadId()
                && GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_LAYERED == 0
        }
}

fn valid_glass_margins(margins: [i32; 4]) -> bool {
    margins == [-1; 4] || (margins.iter().all(|&m| m >= 0) && margins != [0; 4])
}

fn set_dwm_int(hwnd: HWND, key: u32, value: i32) -> bool {
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            key,
            (&value as *const i32).cast(),
            size_of::<i32>() as u32,
        ) >= 0
    }
}

fn extend(hwnd: HWND, margins: [i32; 4]) -> bool {
    unsafe { DwmExtendFrameIntoClientArea(hwnd, &Margins::from(margins)) >= 0 }
}

fn disable_acrylic(hwnd: HWND) {
    // Best effort on older builds: attribute 38 may be unsupported, but extension
    // zero still clears any previously requested DWM client margins.
    let _ = extend(hwnd, [0; 4]);
    let _ = set_dwm_int(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, DWMSBT_NONE);
}

/// Request Desktop Acrylic for specified client margins (left/right/top/bottom,
/// in physical px). Paint these pixels with zero alpha, not a whole-window
/// opacity; leave text, controls and image content opaque. A true result means
/// the public DWM calls succeeded, not that the OS enabled blur or a given tint.
pub fn apply(hwnd: HWND, margins: [i32; 4]) -> bool {
    if !own_non_layered_window(hwnd) {
        return false;
    }
    if !valid_glass_margins(margins)
        || !allow_translucency()
        // Probe the documented attribute directly: DwmIsCompositionEnabled may
        // report compatibility FALSE for executables without a Win8 manifest.
        || !set_dwm_int(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, DWMSBT_TRANSIENTWINDOW)
        || !extend(hwnd, margins)
    {
        disable_acrylic(hwnd);
        return false;
    }
    true
}

pub fn apply_acrylic(hwnd: HWND) -> bool {
    apply(hwnd, [-1; 4])
}

/// Build-gated route used only by this isolated Public Settings candidate.
/// It stays off in ordinary binaries and cannot be enabled in a profile.
#[cfg(feature = "public-prototype")]
pub(crate) fn settings_physical_alpha_requested() -> bool {
    option_env!("NIO_SETTINGS_PHYSICAL_ALPHA") == Some("1")
}

/// Controls redirection alpha for Settings only. The caller must use
/// premultiplied client pixels while enabled, and disable it before any
/// unverified native paint. A successful call does not imply Desktop Acrylic.
#[cfg(feature = "public-prototype")]
pub(crate) fn set_settings_physical_alpha(hwnd: HWND, enabled: bool) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GWL_STYLE, WS_CHILD};

    const DWMWA_REDIRECTIONBITMAP_ALPHA: u32 = 39; // Win11 build 26100+
    if !own_non_layered_window(hwnd)
        || (unsafe { GetWindowLongW(hwnd, GWL_STYLE) } as u32 & WS_CHILD) != 0
    {
        return false;
    }

    if !enabled {
        // Failback must still be possible after the OS policy has changed.
        return set_dwm_int(hwnd, DWMWA_REDIRECTIONBITMAP_ALPHA, 0);
    }

    if !settings_physical_alpha_requested() || !allow_translucency() {
        return false;
    }

    // The approved experiment proved real transmission with no additional
    // DWM backing or extended margins behind the premultiplied sheet.
    if !extend(hwnd, [0; 4]) || !set_dwm_int(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, DWMSBT_NONE) {
        return false;
    }

    set_dwm_int(hwnd, DWMWA_REDIRECTIONBITMAP_ALPHA, 1)
}

#[cfg(all(test, feature = "public-prototype"))]
#[test]
fn physical_settings_alpha_is_build_gated_and_refuses_missing_owner() {
    assert_eq!(
        settings_physical_alpha_requested(),
        option_env!("NIO_SETTINGS_PHYSICAL_ALPHA") == Some("1")
    );
    assert!(!set_settings_physical_alpha(std::ptr::null_mut(), true));
    assert!(!set_settings_physical_alpha(std::ptr::null_mut(), false));
}

/// Optional DWM corner hint for an eligible normal HWND. Regions and layered
/// per-pixel surfaces keep their own geometric corners; never force a second rim.
pub fn prefer_round_corners(hwnd: HWND) -> bool {
    own_non_layered_window(hwnd) && set_dwm_int(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND)
}

const UI_VARIABLE: &str = "Segoe UI Variable Text";
const UI_FALLBACK: &str = "Segoe UI";
static UI_FACE: OnceLock<&'static str> = OnceLock::new();

/// Use the variable text family when actually installed, without bundling a font
/// or relying on CreateFontW's substitution on Windows 10.
pub fn ui_face() -> &'static str {
    UI_FACE.get_or_init(|| {
        unsafe extern "system" fn found(
            _font: *const LOGFONTW,
            _metric: *const TEXTMETRICW,
            _font_type: u32,
            result: LPARAM,
        ) -> i32 {
            *(result as *mut bool) = true;
            0
        }
        unsafe {
            let dc = GetDC(null_mut());
            if dc.is_null() {
                return UI_FALLBACK;
            }
            let mut request: LOGFONTW = zeroed();
            request.lfCharSet = DEFAULT_CHARSET;
            for (out, word) in request
                .lfFaceName
                .iter_mut()
                .zip(UI_VARIABLE.encode_utf16())
            {
                *out = word;
            }
            let mut available = false;
            EnumFontFamiliesExW(
                dc,
                &request,
                Some(found),
                (&mut available as *mut bool) as LPARAM,
                0,
            );
            ReleaseDC(null_mut(), dc);
            if available {
                UI_VARIABLE
            } else {
                UI_FALLBACK
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn brightness(rgb: u32) -> f64 {
        let c = |shift: u32| {
            let s = ((rgb >> shift) & 255) as f64 / 255.0;
            if s <= 0.04045 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * c(16) + 0.7152 * c(8) + 0.0722 * c(0)
    }

    fn contrast(a: u32, b: u32) -> f64 {
        let (a, b) = (brightness(a), brightness(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn rail_shell_still_requires_opaque_text_wells_on_bright_desktops() {
        let (_, top, _, alpha) = RAIL_MATERIAL[0];
        let blend = |shift: u32| {
            (alpha * ((top >> shift) & 255) as f32 + (1.0 - alpha) * 255.0).round() as u32
        };
        let top_on_white = (blend(16) << 16) | (blend(8) << 8) | blend(0);
        assert_eq!(top_on_white, 0x8D9DAD);
        assert!(contrast(TEXT_RGB, top_on_white) < 4.5);
        for ink in [TEXT_RGB, MUTED_RGB, ACCENT_RGB] {
            assert!(contrast(ink, TEXT_WELL_RGB) > 4.5);
            assert!(contrast(ink, FALLBACK_BG_RGB) > 4.5);
        }
        assert!(contrast(DARK_PAPER_INK_RGB, DARK_PAPER_RGB) > 7.0);
        assert!(contrast(LIGHT_PAPER_INK_RGB, LIGHT_PAPER_RGB) > 7.0);
        assert_eq!(RAIL_RIM[0], (0.0, 0xEAF3FF, 0.60, 0.82));
    }

    #[test]
    fn exposed_rail_samples_match_every_approved_stop() {
        for &(position, rgb, _, alpha) in &RAIL_MATERIAL {
            assert_eq!(rail_body_at(position), Material { rgb, alpha });
        }
        for &(position, rgb, _, alpha) in &RAIL_RIM {
            assert_eq!(rail_rim_at(position), Material { rgb, alpha });
        }
        assert_eq!(rail_rim_at(f32::NAN), rail_rim_at(0.0));
        assert_eq!(rail_body_at(2.0), rail_body_at(1.0));
    }

    #[test]
    fn one_panel_profile_transmits_actual_backing_and_keeps_enough_text_contrast() {
        assert_eq!(panel_body_at(0.0).rgb, 0x344A61);
        assert_eq!(panel_body_at(1.0).rgb, 0x101D2E);
        for y in 0..=256 {
            let t = y as f32 / 256.0;
            let panel = panel_body_at(t);
            assert!((0.70..0.83).contains(&panel.alpha));
            assert_eq!(panel_fallback_at(t), panel.rgb);
            let on_white = mix_rgb(0xffffff, panel.rgb, panel.alpha);
            let on_black = mix_rgb(0x000000, panel.rgb, panel.alpha);
            // A different desktop really remains visible, even under maximum tint.
            assert_ne!(on_white, on_black);
            for ink in [TEXT_RGB, PANEL_MUTED_RGB, PANEL_STATUS_RGB] {
                assert!(contrast(ink, on_white) >= 4.5, "bright backdrop at t={t}");
                assert!(contrast(ink, on_black) >= 4.5, "dark backdrop at t={t}");
                assert!(contrast(ink, panel_fallback_at(t)) >= 4.5);
            }
        }
    }

    #[test]
    fn margin_order_colorref_and_rejected_window_are_unambiguous() {
        let parts = Margins::from([1, 2, 3, 4]);
        assert_eq!(
            (parts.left, parts.right, parts.top, parts.bottom),
            (1, 2, 3, 4)
        );
        assert!(valid_glass_margins([12; 4]));
        assert!(valid_glass_margins([-1; 4]));
        assert!(!valid_glass_margins([0; 4]));
        assert!(!valid_glass_margins([12, 12, -1, 12]));
        assert_eq!(colorref(0x123456), 0x563412);
        assert!(!apply_acrylic(null_mut()));
        assert!(!prefer_round_corners(null_mut()));
    }
}
