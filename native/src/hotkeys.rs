//! Win32 system hotkeys owned by the UI thread's message-only window.
#[cfg(any(feature = "public-prototype", test))]
use crate::settings::AppSettings;

#[cfg(any(feature = "public-prototype", test))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ShortcutField {
    Rail,
    Composer,
    Ocr,
}

#[cfg(feature = "public-prototype")]
impl ShortcutField {
    pub(crate) fn get(self, s: &AppSettings) -> &str {
        match self {
            Self::Rail => &s.hotkey_expand,
            Self::Composer => &s.hotkey_translate,
            Self::Ocr => &s.hotkey_ocr,
        }
    }
    pub(crate) fn set(self, s: &mut AppSettings, value: String) {
        match self {
            Self::Rail => s.hotkey_expand = value,
            Self::Composer => s.hotkey_translate = value,
            Self::Ocr => s.hotkey_ocr = value,
        }
    }
}
use windows_sys::Win32::Foundation::{
    GetLastError, ERROR_HOTKEY_ALREADY_REGISTERED, ERROR_HOTKEY_NOT_REGISTERED, HWND, LPARAM,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN,
    VK_F1, VK_F12,
};

pub const SHOW_RAIL_ID: i32 = 0x4E01;
pub const SHOW_COMPOSER_ID: i32 = 0x4E02;
pub const SHOW_SCREEN_CAPTURE_ID: i32 = 0x4E03;
const IDS: [i32; 3] = [SHOW_RAIL_ID, SHOW_COMPOSER_ID, SHOW_SCREEN_CAPTURE_ID];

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

const STAGING_IDS: [i32; 3] = [0x4E11, 0x4E12, 0x4E13];

thread_local! {
    static ACTIVE_IDS: std::cell::Cell<[i32; 3]> = const { std::cell::Cell::new(IDS) };
    static ACTIVE_CHORDS: std::cell::Cell<[Option<Chord>; 3]> = const { std::cell::Cell::new([None; 3]) };
}

#[cfg(any(feature = "public-prototype", test))]
pub(crate) fn recorded_text(mods: u32, vk: u32) -> Result<String, &'static str> {
    let key = if (u32::from(b'A')..=u32::from(b'Z')).contains(&vk)
        || (u32::from(b'0')..=u32::from(b'9')).contains(&vk)
    {
        char::from(vk as u8).to_string()
    } else if (u32::from(VK_F1)..=u32::from(VK_F1) + 23).contains(&vk) {
        if vk == u32::from(VK_F12) {
            return Err("Windows dành riêng phím F12.");
        }
        format!("F{}", vk - u32::from(VK_F1) + 1)
    } else {
        return Err("Dùng A–Z, 0–9 hoặc F1–F24.");
    };
    let mut parts = Vec::new();
    for (flag, name) in [
        (MOD_CONTROL, "Ctrl"),
        (MOD_ALT, "Alt"),
        (MOD_SHIFT, "Shift"),
        (MOD_WIN, "Win"),
    ] {
        if mods & flag != 0 {
            parts.push(name);
        }
    }
    if parts.is_empty() {
        return Err("Giữ Alt, Ctrl, Shift hoặc Win khi nhấn phím.");
    }
    parts.push(&key);
    Ok(parts.join("+"))
}

fn payload(lparam: LPARAM) -> Chord {
    let value = lparam as u32;
    Chord {
        modifiers: value & (MOD_CONTROL | MOD_ALT | MOD_SHIFT | MOD_WIN),
        key: value >> 16,
    }
}

#[cfg(any(feature = "public-prototype", test))]
pub(crate) fn recorded_message(lparam: LPARAM) -> Result<String, &'static str> {
    let chord = payload(lparam);
    recorded_text(chord.modifiers, chord.key)
}

/// Ignore old queued WM_HOTKEY and any temporary probe IDs.
pub(crate) fn logical_hotkey(id: i32, lparam: LPARAM) -> Option<i32> {
    let i = ACTIVE_IDS.with(|v| v.get().iter().position(|&physical| physical == id))?;
    (ACTIVE_CHORDS.with(|v| v.get()[i]) == Some(payload(lparam))).then_some(IDS[i])
}

fn mark_active(index: usize, id: i32, chord: Option<Chord>) {
    ACTIVE_IDS.with(|v| {
        let mut ids = v.get();
        ids[index] = id;
        v.set(ids);
    });
    ACTIVE_CHORDS.with(|v| {
        let mut chords = v.get();
        chords[index] = chord;
        v.set(chords);
    });
}

#[cfg(any(feature = "public-prototype", test))]
fn stage_then_persist(
    current_id: i32,
    candidate_id: i32,
    activate: bool,
    mut remove: impl FnMut(i32) -> Result<(), String>,
    install: impl FnOnce(i32) -> Result<(), String>,
    persist: impl FnOnce() -> Result<(), String>,
    publish: impl FnOnce(i32),
) -> Result<(), String> {
    remove(candidate_id)?;
    install(candidate_id)?;
    if !activate {
        // A disabled OCR chord is only probed, never left registered.
        remove(candidate_id)?;
        return persist();
    }
    if let Err(error) = persist() {
        let _ = remove(candidate_id);
        return Err(error);
    }
    // Never release the old registration before the new configuration is durable.
    publish(candidate_id);
    // If the OS leaves a stale registration, its old physical ID is not routed.
    let _ = remove(current_id);
    Ok(())
}

#[cfg(any(feature = "public-prototype", test))]
pub(crate) fn save_recorded(
    hwnd: HWND,
    field: ShortcutField,
    next: &AppSettings,
    persist: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    if hwnd.is_null() {
        return Err("Chưa có cửa sổ quản lý phím tắt.".into());
    }
    // Use the configured OCR chord even when OCR is disabled; duplicate/reserved
    // shortcuts should not become broken only when OCR is enabled later.
    let planned = plan(
        &next.hotkey_expand,
        &next.hotkey_translate,
        &next.hotkey_ocr,
    )?;
    let i = match field {
        ShortcutField::Rail => 0,
        ShortcutField::Composer => 1,
        ShortcutField::Ocr => 2,
    };
    let binding = planned[i];
    let chord = binding.chord.ok_or("Phím tắt không được để trống.")?;
    #[cfg(feature = "public-prototype")]
    let activate = true;
    #[cfg(not(feature = "public-prototype"))]
    let activate = field != ShortcutField::Ocr || next.ocr_enabled;
    let current = ACTIVE_IDS.with(|v| v.get()[i]);
    if activate && ACTIVE_CHORDS.with(|v| v.get()[i]) == Some(chord) {
        return persist();
    }
    let staged = if current == IDS[i] {
        STAGING_IDS[i]
    } else {
        IDS[i]
    };
    stage_then_persist(
        current,
        staged,
        activate,
        |id| remove_for(hwnd, id),
        |id| register_one(hwnd, Binding { id, ..binding }, chord),
        persist,
        |id| mark_active(i, id, Some(chord)),
    )
}

#[cfg(feature = "public-prototype")]
pub(crate) fn validate_stored(next: &AppSettings) -> Result<(), String> {
    let all = plan(
        &next.hotkey_expand,
        &next.hotkey_translate,
        &next.hotkey_ocr,
    )?;
    if all.iter().any(|option| option.chord.is_none()) {
        return Err("Hồ sơ cần đủ ba phím tắt.".into());
    }
    Ok(())
}

#[cfg(feature = "public-prototype")]
pub(crate) fn apply_ocr_toggle(
    hwnd: HWND,
    next: &AppSettings,
    persist: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    if next.ocr_enabled {
        return save_recorded(hwnd, ShortcutField::Ocr, next, persist);
    }
    validate_stored(next)?;
    persist()?;
    let i = 2;
    let registered = ACTIVE_IDS.with(|v| v.get()[i]);
    // Even if Windows reports a cleanup failure, no stale message runs OCR.
    mark_active(i, IDS[i], None);
    let _ = remove_for(hwnd, registered);
    Ok(())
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

fn plan<'a>(
    rail: &'a str,
    composer: &'a str,
    screen: &'a str,
) -> Result<[Binding<'a>; IDS.len()], String> {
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

    let bindings = [
        binding(SHOW_RAIL_ID, "Mở/thu gọn menu", rail)?,
        binding(SHOW_COMPOSER_ID, "Mở ô dịch", composer)?,
        binding(SHOW_SCREEN_CAPTURE_ID, "Dịch màn hình", screen)?,
    ];
    for (index, left) in bindings.iter().enumerate() {
        if left.chord.is_some() {
            if let Some(right) = bindings[index + 1..].iter().find(|r| left.chord == r.chord) {
                return Err(format!(
                    "{} và {} không được dùng cùng một phím tắt.",
                    left.action, right.action,
                ));
            }
        }
    }
    Ok(bindings)
}

fn replace_bindings(
    planned: &[Binding<'_>; IDS.len()],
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

    let mut installed = [None; IDS.len()];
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

fn install_startup(
    rail: &str,
    composer: &str,
    screen: &str,
    mut remove: impl FnMut(i32) -> Result<(), String>,
    mut install: impl FnMut(Binding<'_>, Chord) -> Result<(), String>,
) -> Result<(), String> {
    // Bind the existing workflow first. A stale, invalid or occupied optional
    // shortcut must not leave the two established shortcuts unregistered.
    let core = plan(rail, composer, "")?;
    replace_bindings(&core, &mut remove, &mut install)?;
    let screen = plan(rail, composer, screen)?[2];
    if let Some(chord) = screen.chord {
        install(screen, chord)?;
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

fn register_one(hwnd: HWND, binding: Binding<'_>, chord: Chord) -> Result<(), String> {
    let ok = unsafe { RegisterHotKey(hwnd, binding.id, chord.modifiers | MOD_NOREPEAT, chord.key) };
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
}

/// Replace bindings on the HWND's owner thread; blank fields disable their hotkeys.
/// Validation errors leave current bindings alone. If any Windows registration
/// fails, newly registered hotkeys are removed; the caller can restore old settings.
#[cfg(not(feature = "public-prototype"))]
pub fn register(hwnd: HWND, rail: &str, composer: &str, screen: &str) -> Result<(), String> {
    if hwnd.is_null() {
        return Err("Chưa có cửa sổ nhận phím tắt.".to_owned());
    }
    let planned = plan(rail, composer, screen)?;
    for id in STAGING_IDS {
        remove_for(hwnd, id)?;
    }
    replace_bindings(
        &planned,
        |id| remove_for(hwnd, id),
        |binding, chord| register_one(hwnd, binding, chord),
    )?;
    for (i, binding) in planned.iter().enumerate() {
        mark_active(i, binding.id, binding.chord);
    }
    Ok(())
}

/// Initialize on the owner thread. An error specific to the optional screen
/// shortcut is reported while the two established hotkeys remain registered.
pub fn register_startup(
    hwnd: HWND,
    rail: &str,
    composer: &str,
    screen: &str,
) -> Result<(), String> {
    if hwnd.is_null() {
        return Err("Chưa có cửa sổ nhận phím tắt.".to_owned());
    }
    install_startup(
        rail,
        composer,
        screen,
        |id| {
            if let Some(i) = IDS.iter().position(|&candidate| candidate == id) {
                mark_active(i, id, None);
            }
            remove_for(hwnd, id)
        },
        |binding, chord| {
            register_one(hwnd, binding, chord)?;
            if let Some(i) = IDS.iter().position(|&candidate| candidate == binding.id) {
                mark_active(i, binding.id, Some(chord));
            }
            Ok(())
        },
    )
}

/// Release only this module's hotkeys on the message-only window before destroying it.
pub fn unregister(hwnd: HWND) {
    for (i, id) in IDS.into_iter().enumerate() {
        mark_active(i, id, None);
    }
    if !hwnd.is_null() {
        for id in IDS.into_iter().chain(STAGING_IDS) {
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
    fn screen_hotkey_is_optional_and_cannot_conflict_with_any_existing_chord() {
        assert_eq!(plan("Alt+K", "Alt+Shift+D", " ").unwrap()[2].chord, None);
        let planned = plan("Alt+K", "Alt+Shift+D", "Alt+Shift+S").unwrap();
        assert_eq!(planned[2].id, SHOW_SCREEN_CAPTURE_ID);
        assert_eq!(planned[2].chord, parse("Shift+Alt+s").unwrap());
        for value in [" alt+k ", "shift + alt + d", "Alt+F12"] {
            assert!(
                plan("Alt+K", "Alt+Shift+D", value).is_err(),
                "accepted {value}"
            );
        }
    }

    #[test]
    fn optional_startup_collision_does_not_remove_the_registered_pair() {
        let ops = RefCell::new(Vec::new());
        let result = install_startup(
            "Alt+K",
            "Alt+Shift+D",
            "Alt+Shift+S",
            |id| {
                ops.borrow_mut().push(('R', id));
                Ok(())
            },
            |binding, _| {
                ops.borrow_mut().push(('I', binding.id));
                if binding.id == SHOW_SCREEN_CAPTURE_ID {
                    Err("occupied".into())
                } else {
                    Ok(())
                }
            },
        );
        assert_eq!(result, Err("occupied".into()));
        assert_eq!(
            ops.into_inner(),
            [
                ('R', SHOW_RAIL_ID),
                ('R', SHOW_COMPOSER_ID),
                ('R', SHOW_SCREEN_CAPTURE_ID),
                ('I', SHOW_RAIL_ID),
                ('I', SHOW_COMPOSER_ID),
                ('I', SHOW_SCREEN_CAPTURE_ID),
            ]
        );
    }

    #[test]
    fn invalid_optional_startup_shortcut_still_installs_primary_hotkeys() {
        let installed = RefCell::new(Vec::new());
        let error = install_startup(
            "Alt+K",
            "Alt+Shift+D",
            "shift+ALT+d",
            |_| Ok(()),
            |binding, _| {
                installed.borrow_mut().push(binding.id);
                Ok(())
            },
        )
        .unwrap_err();
        assert!(error.contains("Dịch màn hình"));
        assert_eq!(installed.into_inner(), [SHOW_RAIL_ID, SHOW_COMPOSER_ID]);
    }

    #[test]
    fn settings_change_rolls_back_both_new_primary_bindings_if_screen_is_occupied() {
        let ops = RefCell::new(Vec::new());
        let bindings = plan("Alt+K", "Alt+Shift+D", "Alt+Shift+S").unwrap();
        let result = replace_bindings(
            &bindings,
            |id| {
                ops.borrow_mut().push(('R', id));
                Ok(())
            },
            |binding, _| {
                ops.borrow_mut().push(('I', binding.id));
                if binding.id == SHOW_SCREEN_CAPTURE_ID {
                    Err("occupied".into())
                } else {
                    Ok(())
                }
            },
        );
        assert_eq!(result, Err("occupied".into()));
        assert_eq!(
            ops.into_inner(),
            [
                ('R', SHOW_RAIL_ID),
                ('R', SHOW_COMPOSER_ID),
                ('R', SHOW_SCREEN_CAPTURE_ID),
                ('I', SHOW_RAIL_ID),
                ('I', SHOW_COMPOSER_ID),
                ('I', SHOW_SCREEN_CAPTURE_ID),
                ('R', SHOW_RAIL_ID),
                ('R', SHOW_COMPOSER_ID),
            ]
        );
    }

    #[test]
    fn verifies_conflicts_by_chord_and_allows_disabled_fields() {
        assert!(plan("ALT+Control+K", "ctrl+alt+k", "").is_err());
        assert!(plan("Alt+K", "Ctrl+K", "").is_ok());
        assert!(plan("Alt+K", "", "").is_ok());
        assert!(plan("", "", "").is_ok());
        assert!(parse("Alt+F12").is_ok());
        assert!(plan("Alt+F12", "", "").is_err());
        assert!(plan("Alt+K", "Alt+F12", "").is_err());
    }

    #[test]
    fn removing_or_replacing_never_keeps_stale_ids() {
        let ops = RefCell::new(Vec::new());
        let bindings = plan(" ", "Alt+Shift+D", "").unwrap();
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
                ('R', SHOW_SCREEN_CAPTURE_ID),
                ('I', SHOW_COMPOSER_ID),
            ]
        );
    }

    #[test]
    fn refuses_partial_registration_after_second_collision() {
        let ops = RefCell::new(Vec::new());
        let bindings = plan("Alt+K", "Alt+Shift+D", "").unwrap();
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
                ('R', SHOW_SCREEN_CAPTURE_ID),
                ('I', SHOW_RAIL_ID),
                ('I', SHOW_COMPOSER_ID),
                ('R', SHOW_RAIL_ID),
            ]
        );
    }
}

#[cfg(test)]
mod recorded_transaction_tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn all_stored_shortcuts_are_checked_even_if_ocr_is_disabled() {
        let cfg = AppSettings {
            ocr_enabled: false,
            hotkey_ocr: "alt+k".into(),
            ..AppSettings::default()
        };
        assert!(!cfg.ocr_enabled);
        assert!(plan(&cfg.hotkey_expand, &cfg.hotkey_translate, &cfg.hotkey_ocr).is_err());
        assert!(recorded_text(MOD_CONTROL, u32::from(VK_F12)).is_err());
        assert_eq!(
            recorded_text(MOD_CONTROL | MOD_ALT, u32::from(b'L')),
            Ok("Ctrl+Alt+L".into())
        );
        assert!(recorded_text(0, u32::from(b'L')).is_err());
    }

    #[test]
    fn staging_leaves_old_registration_on_registration_or_disk_failure() {
        let calls = RefCell::new(Vec::new());
        let result = stage_then_persist(
            1,
            2,
            true,
            |id| {
                calls.borrow_mut().push(("remove", id));
                Ok(())
            },
            |id| {
                calls.borrow_mut().push(("install", id));
                Err("conflict".into())
            },
            || panic!("must not persist after registration failure"),
            |_| panic!("must not publish"),
        );
        assert!(result.is_err());
        assert_eq!(
            calls.replace(Vec::new()),
            vec![("remove", 2), ("install", 2)]
        );
        let result = stage_then_persist(
            1,
            2,
            true,
            |id| {
                calls.borrow_mut().push(("remove", id));
                Ok(())
            },
            |id| {
                calls.borrow_mut().push(("install", id));
                Ok(())
            },
            || {
                calls.borrow_mut().push(("persist", 0));
                Err("disk".into())
            },
            |_| panic!("must not publish after disk failure"),
        );
        assert!(result.is_err());
        assert_eq!(
            calls.into_inner(),
            vec![("remove", 2), ("install", 2), ("persist", 0), ("remove", 2)]
        );
    }

    #[test]
    fn success_promotes_only_after_disk_and_disabled_ocr_probe_is_released() {
        let calls = RefCell::new(Vec::new());
        for (active, expected) in [
            (
                true,
                vec![
                    ("remove", 2),
                    ("install", 2),
                    ("persist", 0),
                    ("publish", 2),
                    ("remove", 1),
                ],
            ),
            (
                false,
                vec![("remove", 2), ("install", 2), ("remove", 2), ("persist", 0)],
            ),
        ] {
            stage_then_persist(
                1,
                2,
                active,
                |id| {
                    calls.borrow_mut().push(("remove", id));
                    Ok(())
                },
                |id| {
                    calls.borrow_mut().push(("install", id));
                    Ok(())
                },
                || {
                    calls.borrow_mut().push(("persist", 0));
                    Ok(())
                },
                |id| calls.borrow_mut().push(("publish", id)),
            )
            .unwrap();
            assert_eq!(calls.replace(Vec::new()), expected);
        }
    }

    #[test]
    fn only_promoted_physical_id_and_matching_payload_dispatch() {
        let pack = |key: u32| ((key << 16) | MOD_CONTROL) as LPARAM;
        let k = payload(pack(u32::from(b'K')));
        mark_active(0, STAGING_IDS[0], Some(k));
        assert_eq!(logical_hotkey(IDS[0], pack(u32::from(b'K'))), None);
        assert_eq!(logical_hotkey(STAGING_IDS[0], pack(u32::from(b'M'))), None);
        assert_eq!(
            logical_hotkey(STAGING_IDS[0], pack(u32::from(b'K'))),
            Some(SHOW_RAIL_ID)
        );
        mark_active(0, IDS[0], None);
    }
}
