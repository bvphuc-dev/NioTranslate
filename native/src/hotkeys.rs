//! Win32 system hotkeys owned by the UI thread's message-only window.
use windows_sys::Win32::Foundation::{
    GetLastError, ERROR_HOTKEY_ALREADY_REGISTERED, ERROR_HOTKEY_NOT_REGISTERED, HWND,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN,
    VK_F1, VK_F12,
};

pub const SHOW_RAIL_ID: i32 = 0x4E01;
pub const SHOW_COMPOSER_ID: i32 = 0x4E02;
const IDS: [i32; 2] = [SHOW_RAIL_ID, SHOW_COMPOSER_ID];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Chord {
    modifiers: u32,
    key: u32,
}

#[derive(Clone, Copy, Debug)]
struct Binding<'a> {
    id: i32,
    action: &'static str,
    configured: &'a str,
    chord: Option<Chord>,
}

fn key_code(token: &str) -> Option<u32> {
    if token.len() == 1 {
        let byte = token.as_bytes()[0];
        return byte.is_ascii_alphanumeric().then_some(u32::from(byte));
    }
    let number = token.strip_prefix('F')?;
    if number.starts_with('0') || number.is_empty() || !number.bytes().all(|x| x.is_ascii_digit()) {
        return None;
    }
    let function = number.parse::<u32>().ok()?;
    (1..=24)
        .contains(&function)
        .then(|| u32::from(VK_F1) + function - 1)
}

fn parse(raw: &str) -> Result<Option<Chord>, &'static str> {
    if raw.trim().is_empty() {
        return Ok(None);
    }

    let mut pieces = raw.split('+').map(str::trim).peekable();
    let mut modifiers = 0;

    while let Some(piece) = pieces.next() {
        if piece.is_empty() {
            return Err("Thiếu phím ở trước hoặc sau dấu +.");
        }
        if pieces.peek().is_none() {
            if modifiers == 0 {
                return Err("Thêm ít nhất một phím bổ trợ: Alt, Ctrl, Shift hoặc Win.");
            }
            let key = key_code(&piece.to_ascii_uppercase())
                .ok_or("Phím cuối phải là A–Z, 0–9 hoặc F1–F24.")?;
            return Ok(Some(Chord { modifiers, key }));
        }

        let flag = match piece.to_ascii_uppercase().as_str() {
            "ALT" => MOD_ALT,
            "CTRL" | "CONTROL" => MOD_CONTROL,
            "SHIFT" => MOD_SHIFT,
            "WIN" | "WINDOWS" => MOD_WIN,
            _ => return Err("Chỉ dùng Alt, Ctrl, Shift hoặc Win trước phím cuối."),
        };
        if modifiers & flag != 0 {
            return Err("Một phím bổ trợ bị lặp lại.");
        }
        modifiers |= flag;
    }
    Err("Phím tắt không hợp lệ.")
}

fn plan<'a>(rail: &'a str, composer: &'a str) -> Result<[Binding<'a>; 2], String> {
    fn binding<'a>(id: i32, action: &'static str, raw: &'a str) -> Result<Binding<'a>, String> {
        let chord = parse(raw).map_err(|reason| format!("{action}: {reason}"))?;
        // The debugger reserves F12 even when a given machine would accept RegisterHotKey.
        if chord.is_some_and(|chord| chord.key == u32::from(VK_F12)) {
            return Err(format!(
                "{action}: Windows dành riêng F12 cho trình gỡ lỗi."
            ));
        }
        Ok(Binding {
            id,
            action,
            configured: raw.trim(),
            chord,
        })
    }

    let rail = binding(SHOW_RAIL_ID, "Mở/thu gọn menu", rail)?;
    let composer = binding(SHOW_COMPOSER_ID, "Mở ô dịch", composer)?;
    if rail.chord.is_some() && rail.chord == composer.chord {
        return Err("Phím mở menu và phím mở ô dịch không được trùng nhau.".to_owned());
    }
    Ok([rail, composer])
}

fn replace_bindings(
    planned: &[Binding<'_>; 2],
    mut remove: impl FnMut(i32) -> Result<(), String>,
    mut install: impl FnMut(Binding<'_>, Chord) -> Result<(), String>,
) -> Result<(), String> {
    // RegisterHotKey can retain older bindings sharing an HWND and ID. Explicitly
    // remove only these private IDs, even when a new binding is disabled.
    let mut first_removal_error = None;
    for id in IDS {
        if let Err(error) = remove(id) {
            first_removal_error.get_or_insert(error);
        }
    }
    if let Some(error) = first_removal_error {
        return Err(error);
    }

    let mut installed = [None; 2];
    for (i, &binding) in planned.iter().enumerate() {
        let Some(chord) = binding.chord else { continue };
        if let Err(error) = install(binding, chord) {
            let mut cleanup_failed = false;
            for id in installed.into_iter().flatten() {
                cleanup_failed |= remove(id).is_err();
            }
            return if cleanup_failed {
                Err(format!(
                    "{error} Windows cũng không gỡ được phím tắt vừa đặt."
                ))
            } else {
                Err(error)
            };
        }
        installed[i] = Some(binding.id);
    }
    Ok(())
}

fn remove_for(hwnd: HWND, id: i32) -> Result<(), String> {
    // The Win32 API validates the HWND. Calls must run on the owner thread.
    if unsafe { UnregisterHotKey(hwnd, id) } != 0 {
        return Ok(());
    }
    let code = unsafe { GetLastError() };
    if code == ERROR_HOTKEY_NOT_REGISTERED {
        Ok(())
    } else {
        Err(format!(
            "Không thể gỡ phím tắt của NioTranslate (Windows {code})."
        ))
    }
}

/// Replace bindings on the HWND's owner thread; blank fields disable their hotkeys.
/// A validation error leaves existing bindings alone. If Windows rejects either
/// new binding, newly installed bindings are removed; the caller may restore the old settings.
pub fn register(hwnd: HWND, rail: &str, composer: &str) -> Result<(), String> {
    if hwnd.is_null() {
        return Err("Chưa có cửa sổ nhận phím tắt.".to_owned());
    }
    let planned = plan(rail, composer)?;
    replace_bindings(
        &planned,
        |id| remove_for(hwnd, id),
        |binding, chord| {
            let ok = unsafe {
                RegisterHotKey(hwnd, binding.id, chord.modifiers | MOD_NOREPEAT, chord.key)
            };
            if ok != 0 {
                return Ok(());
            }
            let code = unsafe { GetLastError() };
            if code == ERROR_HOTKEY_ALREADY_REGISTERED {
                Err(format!(
                    "{}: \"{}\" đang được Windows hoặc ứng dụng khác sử dụng.",
                    binding.action, binding.configured
                ))
            } else {
                Err(format!(
                    "{}: Windows không nhận phím tắt \"{}\" (mã lỗi {}).",
                    binding.action, binding.configured, code
                ))
            }
        },
    )
}

/// Release only this module's hotkeys on the message-only window before destroying it.
pub fn unregister(hwnd: HWND) {
    if !hwnd.is_null() {
        for id in IDS {
            let _ = remove_for(hwnd, id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn parses_defaults_aliases_digits_and_function_boundaries() {
        assert_eq!(
            parse("Alt+K"),
            Ok(Some(Chord {
                modifiers: MOD_ALT,
                key: u32::from(b'K')
            }))
        );
        assert_eq!(
            parse(" shift + ALT + d "),
            Ok(Some(Chord {
                modifiers: MOD_SHIFT | MOD_ALT,
                key: u32::from(b'D')
            }))
        );
        assert_eq!(
            parse("Control+Windows+9"),
            Ok(Some(Chord {
                modifiers: MOD_CONTROL | MOD_WIN,
                key: u32::from(b'9')
            }))
        );
        assert_eq!(parse("Ctrl+F1").unwrap().unwrap().key, u32::from(VK_F1));
        assert_eq!(
            parse("Ctrl+f24").unwrap().unwrap().key,
            u32::from(VK_F1) + 23
        );
        assert_eq!(parse("  ").unwrap(), None);
    }

    #[test]
    fn rejects_bare_unknown_repeated_and_malformed_keys() {
        for input in [
            "x",
            "F2",
            "Ctrl",
            "Ctrl+Control+A",
            "Windows+Win+F2",
            "K+Alt",
            "Ctrl+Alt",
            "Alt+A+B",
            "Alt++K",
            "+K",
            "Alt+",
            "Alt+Comma",
            "Alt+F0",
            "Alt+F25",
            "Alt+F01",
            "Alt+F+1",
            "Alt+á",
            "Alt+²",
        ] {
            assert!(parse(input).is_err(), "accepted {input}");
        }
    }

    #[test]
    fn verifies_conflicts_by_chord_and_allows_disabled_fields() {
        assert!(plan("ALT+Control+K", "ctrl+alt+k").is_err());
        assert!(plan("Alt+K", "Ctrl+K").is_ok());
        assert!(plan("Alt+K", "").is_ok());
        assert!(plan("", "").is_ok());
        assert!(parse("Alt+F12").is_ok());
        assert!(plan("Alt+F12", "").is_err());
        assert!(plan("Alt+K", "Alt+F12").is_err());
    }

    #[test]
    fn removing_or_replacing_never_keeps_stale_ids() {
        let ops = RefCell::new(Vec::new());
        let bindings = plan(" ", "Alt+Shift+D").unwrap();
        replace_bindings(
            &bindings,
            |id| {
                ops.borrow_mut().push(('R', id));
                Ok(())
            },
            |binding, _| {
                ops.borrow_mut().push(('I', binding.id));
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(
            ops.into_inner(),
            [
                ('R', SHOW_RAIL_ID),
                ('R', SHOW_COMPOSER_ID),
                ('I', SHOW_COMPOSER_ID),
            ]
        );
    }

    #[test]
    fn refuses_partial_registration_after_second_collision() {
        let ops = RefCell::new(Vec::new());
        let bindings = plan("Alt+K", "Alt+Shift+D").unwrap();
        let result = replace_bindings(
            &bindings,
            |id| {
                ops.borrow_mut().push(('R', id));
                Ok(())
            },
            |binding, _| {
                ops.borrow_mut().push(('I', binding.id));
                if binding.id == SHOW_COMPOSER_ID {
                    Err("occupied".to_owned())
                } else {
                    Ok(())
                }
            },
        );
        assert_eq!(result, Err("occupied".to_owned()));
        assert_eq!(
            ops.into_inner(),
            [
                ('R', SHOW_RAIL_ID),
                ('R', SHOW_COMPOSER_ID),
                ('I', SHOW_RAIL_ID),
                ('I', SHOW_COMPOSER_ID),
                ('R', SHOW_RAIL_ID),
            ]
        );
    }
}
