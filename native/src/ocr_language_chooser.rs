//! One-shot OCR language prompt. Windows resource 3300 is a genuine modal
//! dialog with WS_EX_TOPMOST. No owner, rail, result or settings style changes.
const OPTIONS: [(&str, &str); 8] = [
    ("Trung giản thể + Anh (mặc định)", "chi_sim+eng"),
    ("Tiếng Anh", "eng"),
    ("Tiếng Trung giản thể", "chi_sim"),
    ("Tiếng Hàn", "kor"),
    ("Tiếng Nhật", "jpn"),
    ("Tiếng Nga", "rus"),
    ("Tiếng Pháp", "fra"),
    ("Tiếng Tây Ban Nha", "spa"),
];
const PICK: isize = 101;
const CANCEL: isize = 2;

fn decode(raw: isize) -> Result<Option<&'static str>, String> {
    if raw == CANCEL { return Ok(None); }
    raw.checked_sub(PICK).and_then(|i| usize::try_from(i).ok())
        .and_then(|i| OPTIONS.get(i)).map(|p| Some(p.1))
        .ok_or_else(|| "Không mở được hộp chọn ngôn ngữ OCR. Chưa chụp màn hình.".into())
}

#[cfg(windows)]
pub(crate) fn choose(owner: windows_sys::Win32::Foundation::HWND) -> Result<Option<&'static str>, String> {
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::DialogBoxParamW;
    let raw = unsafe {
        let instance = GetModuleHandleW(std::ptr::null());
        if owner.is_null() || instance.is_null() { return decode(-1); }
        DialogBoxParamW(instance, 3300usize as *const u16, owner, Some(dialog_proc), 0)
    };
    decode(raw)
}

#[cfg(windows)]
unsafe extern "system" fn dialog_proc(
    dialog: windows_sys::Win32::Foundation::HWND, message: u32, wparam: usize, _: isize
) -> isize {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    match message {
        WM_INITDIALOG => {
            let wide = |text: &str| text.encode_utf16().chain(std::iter::once(0)).collect::<Vec<_>>();
            let combo = GetDlgItem(dialog, 3301);
            let mut valid = !combo.is_null()
                && SetWindowTextW(dialog, wide("Ngôn ngữ ảnh chụp · NioTranslate").as_ptr()) != 0
                && SetDlgItemTextW(dialog, 3302, wide("Chọn tiếng có trong vùng sẽ kéo").as_ptr()) != 0
                && SetDlgItemTextW(dialog, IDOK, wide("Chụp vùng").as_ptr()) != 0
                && SetDlgItemTextW(dialog, IDCANCEL, wide("Hủy").as_ptr()) != 0;
            if valid {
                for (i, (label, _)) in OPTIONS.iter().enumerate() {
                    if SendMessageW(combo, CB_ADDSTRING, 0, wide(label).as_ptr() as isize) != i as isize {
                        valid = false;
                        break;
                    }
                }
            }
            if !valid || SendMessageW(combo, CB_SETCURSEL, 0, 0) != 0
                || SetWindowPos(dialog, HWND_TOPMOST, 0, 0, 0, 0,
                    SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_NOMOVE | SWP_NOSIZE) == 0
                || (GetWindowLongW(dialog, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST) == 0
            {
                EndDialog(dialog, -2);
            }
            1
        }
        WM_COMMAND => {
            match (wparam & 0xFFFF) as i32 {
                IDOK => {
                    let idx = SendDlgItemMessageW(dialog, 3301, CB_GETCURSEL, 0, 0);
                    if idx >= 0 && (idx as usize) < OPTIONS.len() { EndDialog(dialog, PICK + idx); }
                    1
                }
                IDCANCEL => { EndDialog(dialog, CANCEL); 1 }
                _ => 0,
            }
        }
        WM_CLOSE => { EndDialog(dialog, CANCEL); 1 }
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn language_roundtrip_and_order() {
        let expect = ["chi_sim+eng","eng","chi_sim","kor","jpn","rus","fra","spa"];
        for (i, tag) in expect.iter().enumerate() { assert_eq!(decode(PICK+i as isize), Ok(Some(*tag))); }
    }
    #[test]
    fn cancel_and_bad_results_cannot_capture() {
        assert_eq!(decode(CANCEL), Ok(None));
        for invalid in [isize::MIN,-2,-1,0,1,100,109,isize::MAX] { assert!(decode(invalid).is_err()); }
    }
}
