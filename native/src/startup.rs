//! Manual, current-user startup registration. Nothing is called at app startup.
//! This public Settings seam only mutates the Run value on an explicit Save.

const CONFLICT: &str =
    "Mục khởi động đang được dùng bởi bản NioTranslate khác. Không thay đổi mục đó.";
const READ: &str = "Không đọc được tùy chọn khởi động cùng Windows.";
const WRITE: &str = "Không lưu được tùy chọn khởi động cùng Windows; không thay thế mục khác.";
const ROLLBACK: &str =
    "Không khôi phục được tùy chọn khởi động sau khi lưu thất bại. Hãy kiểm tra lại trong Cài đặt.";
const BAD_PATH: &str = "Đường dẫn ứng dụng này không phù hợp để đăng ký tự khởi động.";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StartupState {
    Off,      // This value is absent in the current user's Run key.
    On,       // This exact local exe is registered; Windows can still suppress it.
    Conflict, // A different command or registry type is present; never change it.
}

const MAX_COMMAND_UNITS: usize = 259; // Plus the terminating NUL stays within 260.
const COMMAND_BUFFER: usize = MAX_COMMAND_UNITS + 1;

fn command(exe: impl Iterator<Item = u16>) -> Result<Vec<u16>, String> {
    let mut path: Vec<u16> = exe.take(COMMAND_BUFFER).collect();
    let ascii = |c: u8| c as u16;
    let drive = path
        .first()
        .is_some_and(|x| matches!(*x, 0x0041..=0x005a | 0x0061..=0x007a));
    let suffix = path.len().checked_sub(4).and_then(|at| path.get(at..));
    let is_exe = suffix.is_some_and(|s| {
        s.iter()
            .zip(b".exe")
            .all(|(&a, &want)| a == ascii(want) || (want != b'.' && a == ascii(want - 32)))
    });
    if !drive
        || path.get(1) != Some(&ascii(b':'))
        || path.get(2) != Some(&ascii(b'\\'))
        || !is_exe
        || path.len() + 2 > MAX_COMMAND_UNITS
        || path
            .iter()
            .any(|&c| c < 0x20 || c == 0x7f || c == ascii(b'"') || c == ascii(b'%'))
    {
        return Err(BAD_PATH.into());
    }
    path.insert(0, ascii(b'"'));
    path.push(ascii(b'"'));
    path.push(0);
    Ok(path)
}

fn classify(reg_sz: bool, bytes: usize, actual: &[u16], owned: &[u16]) -> StartupState {
    if reg_sz && bytes == std::mem::size_of_val(owned) && actual.get(..owned.len()) == Some(owned) {
        StartupState::On
    } else {
        StartupState::Conflict
    }
}

trait Store {
    fn status(&mut self) -> Result<StartupState, String>;
    // Backends must conditionally change only an expected absent/owned entry.
    fn replace(&mut self, before: StartupState, after: StartupState) -> Result<(), String>;
}

fn apply(
    store: &mut impl Store,
    enabled: bool,
    save: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let before = store.status()?;
    if before == StartupState::Conflict {
        return Err(CONFLICT.into());
    }
    let after = if enabled {
        StartupState::On
    } else {
        StartupState::Off
    };
    if before == after {
        return save();
    }
    // Fail/rollback registry separately from preference save. If a concurrent
    // owner has changed the entry, rollback must never overwrite that entry.
    store.replace(before, after)?;
    match save() {
        Ok(()) => Ok(()),
        Err(problem) => match store.replace(after, before) {
            Ok(()) => Err(problem),
            Err(_) => Err(format!("{problem}\n{ROLLBACK}")),
        },
    }
}

/// Read only this one value, never enumerate startup items.
pub(crate) fn status() -> Result<StartupState, String> {
    #[cfg(not(test))]
    {
        real::Run::current()?.status()
    }
    #[cfg(test)]
    {
        // Hidden/unit tests cannot reach the machine or inspect user settings.
        Ok(StartupState::Off)
    }
}

/// None means the user's checkbox was never changed: no registry or path IO.
/// Call only as part of an explicit manual Save, never on open/close, startup,
/// checkbox notifications alone, hotkey persistence, or auto-save.
pub(crate) fn save_with_choice(
    choice: Option<bool>,
    save: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let Some(enabled) = choice else { return save() };
    #[cfg(not(test))]
    {
        real::apply_once(enabled, save)
    }
    #[cfg(test)]
    {
        let _ = (enabled, save);
        Err("Khởi động cùng Windows bị chặn trong bản kiểm thử.".into())
    }
}

#[cfg(not(test))]
mod real {
    use super::*;
    use std::{
        os::windows::ffi::OsStrExt,
        ptr::{null, null_mut},
        sync::Mutex,
    };
    use windows_sys::Win32::{
        Foundation::{
            ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS, WIN32_ERROR,
        },
        System::Registry::{
            RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW,
            RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE,
            REG_OPTION_NON_VOLATILE, REG_SZ,
        },
    };

    const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const VALUE: &str = "NioTranslate.Public";
    const UNVERIFIED: &str =
        "Không xác minh được mục khởi động vừa ghi. Hãy mở lại Cài đặt để kiểm tra.";
    static MANUAL_SAVE: Mutex<()> = Mutex::new(());

    // Main already has a public single-instance guard. Reject concurrent or
    // re-entrant manual saves within that instance; don't claim this protects
    // against a foreign process with the same user's registry permissions.
    pub(super) fn apply_once(
        enabled: bool,
        save: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        let _save = MANUAL_SAVE.try_lock().map_err(|_| WRITE)?;
        apply(&mut Run::current()?, enabled, save)
    }
    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }
    fn absent(status: WIN32_ERROR) -> bool {
        matches!(status, ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND)
    }

    struct Key(HKEY);
    impl Drop for Key {
        fn drop(&mut self) {
            unsafe {
                RegCloseKey(self.0);
            }
        }
    }

    pub(super) struct Run {
        path: Vec<u16>,
        name: Vec<u16>,
        owned: Vec<u16>,
    }

    impl Run {
        pub(super) fn current() -> Result<Self, String> {
            let path = std::env::current_exe().map_err(|_| BAD_PATH)?;
            Ok(Self {
                path: wide(KEY),
                name: wide(VALUE),
                owned: command(path.as_os_str().encode_wide())?,
            })
        }

        fn read(&self, key: &Key) -> Result<StartupState, String> {
            let mut data = [0u16; COMMAND_BUFFER];
            let mut size = std::mem::size_of_val(&data) as u32;
            let mut kind = 0;
            let rc = unsafe {
                RegQueryValueExW(
                    key.0,
                    self.name.as_ptr(),
                    null(),
                    &mut kind,
                    data.as_mut_ptr().cast::<u8>(),
                    &mut size,
                )
            };
            if absent(rc) {
                return Ok(StartupState::Off);
            }
            if rc == ERROR_MORE_DATA {
                return Ok(StartupState::Conflict);
            }
            if rc != ERROR_SUCCESS {
                return Err(READ.into());
            }
            Ok(classify(kind == REG_SZ, size as usize, &data, &self.owned))
        }

        fn open_write(&self, create_if_absent: bool) -> Result<Option<Key>, String> {
            let mut raw = null_mut();
            let access = KEY_QUERY_VALUE | KEY_SET_VALUE;
            let rc = unsafe {
                RegOpenKeyExW(HKEY_CURRENT_USER, self.path.as_ptr(), 0, access, &mut raw)
            };
            if rc == ERROR_SUCCESS {
                return Ok(Some(Key(raw)));
            }
            if !absent(rc) {
                return Err(WRITE.into());
            }
            if !create_if_absent {
                return Ok(None);
            }
            // Explicit enable may make standard Run when absent. It is shared:
            // don't delete a newly empty Run key during rollback.
            let rc = unsafe {
                RegCreateKeyExW(
                    HKEY_CURRENT_USER,
                    self.path.as_ptr(),
                    0,
                    null(),
                    REG_OPTION_NON_VOLATILE,
                    access,
                    null(),
                    &mut raw,
                    null_mut(),
                )
            };
            if rc == ERROR_SUCCESS {
                Ok(Some(Key(raw)))
            } else {
                Err(WRITE.into())
            }
        }
    }

    impl Store for Run {
        fn status(&mut self) -> Result<StartupState, String> {
            let mut raw = null_mut();
            let rc = unsafe {
                RegOpenKeyExW(
                    HKEY_CURRENT_USER,
                    self.path.as_ptr(),
                    0,
                    KEY_QUERY_VALUE,
                    &mut raw,
                )
            };
            if absent(rc) {
                return Ok(StartupState::Off);
            }
            if rc != ERROR_SUCCESS {
                return Err(READ.into());
            }
            self.read(&Key(raw))
        }

        fn replace(&mut self, before: StartupState, after: StartupState) -> Result<(), String> {
            if before == after
                || before == StartupState::Conflict
                || after == StartupState::Conflict
            {
                return Err(WRITE.into());
            }
            let Some(key) =
                self.open_write(before == StartupState::Off && after == StartupState::On)?
            else {
                return Err(CONFLICT.into());
            };
            // Re-read same value immediately before each edit; never use the
            // Ui's earlier snapshot. Not a cross-process compare-and-swap.
            if self.read(&key)? != before {
                return Err(CONFLICT.into());
            }
            let rc = unsafe {
                if after == StartupState::On {
                    RegSetValueExW(
                        key.0,
                        self.name.as_ptr(),
                        0,
                        REG_SZ,
                        self.owned.as_ptr().cast::<u8>(),
                        std::mem::size_of_val(self.owned.as_slice()) as u32,
                    )
                } else {
                    RegDeleteValueW(key.0, self.name.as_ptr())
                }
            };
            if rc != ERROR_SUCCESS {
                return Err(WRITE.into());
            }
            if self.read(&key).ok() != Some(after) {
                // Do not retry/overwrite an independent mutation or failed read.
                return Err(UNVERIFIED.into());
            }
            Ok(())
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    struct Mock {
        entry: Cell<StartupState>,
        calls: RefCell<Vec<(StartupState, StartupState)>>,
        denied: Cell<bool>,
        race_before_change: Cell<bool>,
    }

    impl Mock {
        fn new(entry: StartupState) -> Self {
            Self {
                entry: Cell::new(entry),
                calls: RefCell::new(Vec::new()),
                denied: Cell::new(false),
                race_before_change: Cell::new(false),
            }
        }
    }

    impl Store for &Mock {
        fn status(&mut self) -> Result<StartupState, String> {
            if self.denied.get() {
                return Err(READ.into());
            }
            Ok(self.entry.get())
        }
        fn replace(&mut self, before: StartupState, after: StartupState) -> Result<(), String> {
            self.calls.borrow_mut().push((before, after));
            if self.race_before_change.replace(false) {
                self.entry.set(StartupState::Conflict);
            }
            if self.entry.get() != before {
                return Err(CONFLICT.into());
            }
            self.entry.set(after);
            Ok(())
        }
    }

    #[test]
    fn startup_untouched_saves_and_never_visits_real_backend() {
        assert_eq!(status().unwrap(), StartupState::Off);
        let count = Cell::new(0);
        save_with_choice(None, || {
            count.set(count.get() + 1);
            Ok(())
        })
        .unwrap();
        assert_eq!(count.get(), 1);
        assert!(save_with_choice(Some(true), || panic!("test backend must refuse")).is_err());
    }

    #[test]
    fn startup_register_exact_command_and_remove_only_own() {
        let m = Mock::new(StartupState::Off);
        apply(&mut &m, true, || {
            assert_eq!(m.entry.get(), StartupState::On);
            Ok(())
        })
        .unwrap();
        apply(&mut &m, true, || Ok(())).unwrap(); // no write
        apply(&mut &m, false, || {
            assert_eq!(m.entry.get(), StartupState::Off);
            Ok(())
        })
        .unwrap();
        apply(&mut &m, false, || Ok(())).unwrap(); // no write
        assert_eq!(
            *m.calls.borrow(),
            [
                (StartupState::Off, StartupState::On),
                (StartupState::On, StartupState::Off)
            ]
        );
    }

    #[test]
    fn startup_foreign_and_denied_neither_write_nor_continue_save() {
        let m = Mock::new(StartupState::Conflict);
        for enabled in [true, false] {
            assert_eq!(
                apply(&mut &m, enabled, || panic!("must not save")),
                Err(CONFLICT.into())
            );
        }
        assert!(m.calls.borrow().is_empty());
        m.denied.set(true);
        assert_eq!(
            apply(&mut &m, true, || panic!("must not save")),
            Err(READ.into())
        );
        assert!(m.calls.borrow().is_empty());
    }

    #[test]
    fn startup_recheck_detects_independent_change_before_mutation() {
        let m = Mock::new(StartupState::Off);
        m.race_before_change.set(true);
        assert_eq!(
            apply(&mut &m, true, || panic!("must not save")),
            Err(CONFLICT.into())
        );
        assert_eq!(m.entry.get(), StartupState::Conflict);
    }

    #[test]
    fn startup_failed_preference_save_rolls_back_enable_and_disable() {
        for (before, enabled, after) in [
            (StartupState::Off, true, StartupState::On),
            (StartupState::On, false, StartupState::Off),
        ] {
            let m = Mock::new(before);
            assert_eq!(
                apply(&mut &m, enabled, || Err("fixture save refused".into())),
                Err("fixture save refused".into())
            );
            assert_eq!(m.entry.get(), before);
            assert_eq!(*m.calls.borrow(), [(before, after), (after, before)]);
        }
    }

    #[test]
    fn startup_failed_rollback_reports_without_overwriting_other_owner() {
        let m = Mock::new(StartupState::On);
        let problem = apply(&mut &m, false, || {
            m.entry.set(StartupState::Conflict);
            Err("fixture save refused".into())
        })
        .unwrap_err();
        assert!(problem.contains(ROLLBACK));
        assert_eq!(m.entry.get(), StartupState::Conflict);
    }

    #[test]
    fn startup_unicode_local_path_is_quoted_with_no_switches() {
        let path = r"F:\Thư mục khác\NioTranslate.exe";
        let value = command(path.encode_utf16()).unwrap();
        assert_eq!(value.last(), Some(&0));
        assert_eq!(
            String::from_utf16(&value[..value.len() - 1]).unwrap(),
            format!("\"{path}\"")
        );
        assert!(command(r"e:\Apps\NIO.EXE".encode_utf16()).is_ok());
        for wrong in [
            r"\\server\share\NioTranslate.exe",
            r"relative\NioTranslate.exe",
            r"F:\%USERPROFILE%\NioTranslate.exe",
            "F:\\bad\"\nfile.exe",
            r"F:\NioTranslate.exe --startup",
            r"F:\other.bat",
        ] {
            assert!(command(wrong.encode_utf16()).is_err());
        }
        let long = format!("F:\\{}\\NioTranslate.exe", "a".repeat(250));
        assert!(command(long.encode_utf16()).is_err());
    }

    #[test]
    fn startup_ownership_requires_exact_type_content_quotes_and_nul() {
        let wanted = command(r"F:\A\NioTranslate.exe".encode_utf16()).unwrap();
        let n = std::mem::size_of_val(wanted.as_slice());
        assert_eq!(classify(true, n, &wanted, &wanted), StartupState::On);
        assert_eq!(classify(false, n, &wanted, &wanted), StartupState::Conflict);
        assert_eq!(
            classify(true, n - 2, &wanted, &wanted),
            StartupState::Conflict
        );
        for other in [
            "\"F:\\B\\NioTranslate.exe\"\0",
            "\"F:\\A\\NioTranslate.exe\" --other\0",
            "F:\\A\\NioTranslate.exe\0",
            "\"F:\\A\\NioTranslate.exe\"",
        ] {
            let actual: Vec<u16> = other.encode_utf16().collect();
            assert_eq!(
                classify(
                    true,
                    std::mem::size_of_val(actual.as_slice()),
                    &actual,
                    &wanted
                ),
                StartupState::Conflict
            );
        }
    }
}
