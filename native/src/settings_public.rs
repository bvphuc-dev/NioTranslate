//! Public nonsecret preferences, isolated from the private profile.
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AppSettings {
    pub placement: String,
    pub theme: String,
    pub locale: String,
    pub target_lang: String,
    pub hotkey_expand: String,
    pub hotkey_translate: String,
    pub ocr_enabled: bool,
    pub hotkey_ocr: String,
    pub auto_launch: bool,
}

pub const DEFAULT_OCR_HOTKEY: &str = "Alt+Shift+S";

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            placement: "edge-right".into(),
            theme: "dark".into(),
            locale: "vi".into(),
            target_lang: "vi".into(),
            hotkey_expand: "Alt+K".into(),
            hotkey_translate: "Alt+Shift+D".into(),
            ocr_enabled: true,
            hotkey_ocr: DEFAULT_OCR_HOTKEY.into(),
            auto_launch: false,
        }
    }
}

const MAX_BYTES: usize = 16 * 1024;
const VERSION: u8 = 1;
static STAGE_ID: AtomicU64 = AtomicU64::new(0);

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DiskPreferences {
    version: u8,
    theme: String,
    locale: String,
    target_lang: String,
    hotkey_expand: String,
    hotkey_translate: String,
    ocr_enabled: bool,
    hotkey_ocr: String,
}

impl From<&AppSettings> for DiskPreferences {
    fn from(s: &AppSettings) -> Self {
        Self {
            version: VERSION,
            theme: s.theme.clone(),
            locale: s.locale.clone(),
            target_lang: s.target_lang.clone(),
            hotkey_expand: s.hotkey_expand.clone(),
            hotkey_translate: s.hotkey_translate.clone(),
            ocr_enabled: true,
            hotkey_ocr: s.hotkey_ocr.clone(),
        }
    }
}
impl DiskPreferences {
    fn apply(self) -> Result<AppSettings, String> {
        if self.version != VERSION {
            return Err("Hồ sơ dùng phiên bản không được hỗ trợ.".into());
        }
        let mut s = AppSettings {
            theme: self.theme,
            locale: self.locale,
            target_lang: self.target_lang,
            hotkey_expand: self.hotkey_expand,
            hotkey_translate: self.hotkey_translate,
            ocr_enabled: true, // legacy false no longer disables an explicit capture
            hotkey_ocr: self.hotkey_ocr,
            ..AppSettings::default()
        };
        s.target_lang =
            crate::translator::normalize_target(&s.target_lang).map_err(str::to_owned)?;
        validate(&s)?;
        Ok(s)
    }
}

fn validate(s: &AppSettings) -> Result<(), String> {
    if !matches!(s.theme.as_str(), "dark" | "light")
        || s.locale.is_empty()
        || s.locale.len() > 35
        || s.locale
            .split('-')
            .any(|p| p.is_empty() || p.len() > 8 || !p.bytes().all(|b| b.is_ascii_alphanumeric()))
    {
        return Err("Hồ sơ: giao diện hoặc mã ngôn ngữ không hợp lệ.".into());
    }
    let _ = crate::translator::normalize_target(&s.target_lang).map_err(str::to_owned)?;
    crate::hotkeys::validate_stored(s)
}

pub fn installed_preferences_path(exe: &Path) -> Option<PathBuf> {
    exe.is_absolute().then_some(())?;
    Some(exe.parent()?.join("data").join("preferences.json"))
}

const ATTR_REPARSE: u32 = 0x400;
// Distinguish a blocked installation path from an absent, first-run file.
// Check root-to-leaf to never probe through a known junction.
fn verify_components_with(
    path: &Path,
    mut probe: impl FnMut(&Path) -> io::Result<Option<u32>>,
) -> io::Result<()> {
    if !path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected absolute preferences path",
        ));
    }
    let chain = path.ancestors().collect::<Vec<_>>();
    for at in chain.into_iter().rev() {
        if probe(at)?.is_some_and(|attributes| attributes & ATTR_REPARSE != 0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "redirected preferences path",
            ));
        }
    }
    Ok(())
}
fn verify_components(path: &Path) -> io::Result<()> {
    verify_components_with(path, |at| match fs::symlink_metadata(at) {
        Ok(m) => Ok(Some(m.file_attributes())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    })
}

fn read_small(path: &Path) -> io::Result<Option<Vec<u8>>> {
    verify_components(path)?;
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(0x0020_0000)
        .open(path)
    {
        Ok(v) => v,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.file_attributes() & ATTR_REPARSE != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "not a preference file",
        ));
    }
    let mut bytes = Vec::new();
    file.take((MAX_BYTES + 1) as u64).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "oversized preference file",
        ));
    }
    Ok(Some(bytes))
}

pub struct PublicPreferences {
    path: PathBuf,
    current: AppSettings,
    committed: Option<Vec<u8>>,
    error: Option<String>,
}

impl PublicPreferences {
    pub fn load(path: PathBuf) -> Self {
        let mut p = Self {
            path,
            current: AppSettings::default(),
            committed: None,
            error: None,
        };
        match read_small(&p.path) {
            Ok(Some(bytes)) => match serde_json::from_slice::<DiskPreferences>(&bytes)
                .map_err(|_| "Hồ sơ cài đặt không đúng định dạng.".to_owned())
                .and_then(DiskPreferences::apply)
            {
                Ok(s) => {
                    p.current = s;
                    p.committed = Some(bytes);
                }
                Err(reason) => p.error = Some(format!("{reason} File cũ vẫn được giữ.")),
            },
            Ok(None) => {}
            Err(_) => p.error = Some("Không đọc được hồ sơ cài đặt. File cũ vẫn được giữ.".into()),
        }
        p
    }
    pub fn settings(&self) -> &AppSettings {
        &self.current
    }
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
    pub fn save(&mut self, next: AppSettings) -> Result<(), String> {
        self.save_through(next, atomic_replace)
    }
    fn save_through(
        &mut self,
        mut next: AppSettings,
        commit: impl FnOnce(&Path, &[u8]) -> io::Result<()>,
    ) -> Result<(), String> {
        if let Some(e) = &self.error {
            return Err(e.clone());
        }
        next.ocr_enabled = true;
        next.auto_launch = false;
        next.placement = "edge-right".into();
        next.target_lang =
            crate::translator::normalize_target(&next.target_lang).map_err(str::to_owned)?;
        validate(&next)?;
        let fresh = read_small(&self.path)
            .map_err(|_| "Không đọc được hồ sơ hiện có. Chưa lưu thay đổi.".to_owned())?;
        if fresh != self.committed {
            return Err("Hồ sơ trên đĩa đã thay đổi. Mở lại ứng dụng trước khi lưu.".into());
        }
        let bytes = serde_json::to_vec_pretty(&DiskPreferences::from(&next))
            .map_err(|_| "Không chuẩn bị được hồ sơ.".to_owned())?;
        commit(&self.path, &bytes)
            .map_err(|_| "Không ghi được hồ sơ trong thư mục data của ứng dụng.".to_owned())?;
        self.current = next;
        self.committed = Some(bytes);
        Ok(())
    }
}

fn atomic_replace(path: &Path, data: &[u8]) -> io::Result<()> {
    let dir = path.parent().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "missing preference directory")
    })?;
    verify_components(path)?;
    fs::create_dir_all(dir)?;
    verify_components(path)?;
    let (staged, mut out) = loop {
        let id = STAGE_ID.fetch_add(1, Ordering::Relaxed);
        let p = dir.join(format!(".preferences-{}-{id}.tmp", std::process::id()));
        match OpenOptions::new().write(true).create_new(true).open(&p) {
            Ok(file) => break (p, file),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    };
    let wrote = out.write_all(data).and_then(|_| out.sync_all());
    drop(out);
    let result = wrote
        .and_then(|_| verify_components(path))
        .and_then(|_| fs::rename(&staged, path));
    if result.is_err() {
        let _ = fs::remove_file(&staged);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    struct TestFile(PathBuf);
    impl TestFile {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!(
                "NioPublicPrefs_TEST_{}_{}",
                std::process::id(),
                STAGE_ID.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&dir).unwrap();
            Self(dir.join("preferences.json"))
        }
    }
    impl Drop for TestFile {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
            let _ = fs::remove_dir(self.0.parent().unwrap());
        }
    }

    #[test]
    fn redirect_stops_before_probing_leaf_or_following_target() {
        let path = Path::new(r"F:\App\data\preferences.json");
        let redirect = Path::new(r"F:\App\data");
        let mut visited = Vec::new();
        assert!(verify_components_with(path, |p| {
            visited.push(p.to_path_buf());
            Ok((p == redirect).then_some(ATTR_REPARSE))
        })
        .is_err());
        assert_eq!(visited.last().unwrap(), redirect);
        assert!(!visited.iter().any(|p| p == path));
        assert!(verify_components_with(path, |_| Ok(None)).is_ok());
        assert!(verify_components_with(path, |p| Ok((p == path).then_some(ATTR_REPARSE))).is_err());
    }

    #[test]
    fn installed_path_stays_with_chosen_drive() {
        assert_eq!(
            installed_preferences_path(Path::new(r"F:\Games\NioTranslate\NioTranslate.exe"))
                .unwrap(),
            PathBuf::from(r"F:\Games\NioTranslate\data\preferences.json")
        );
        assert!(installed_preferences_path(Path::new("NioTranslate.exe")).is_none());
    }
    #[test]
    fn roundtrip_only_allowlist_and_ocr_always_ready() {
        let f = TestFile::new();
        let mut prefs = PublicPreferences::load(f.0.clone());
        assert!(prefs.settings().ocr_enabled);
        let mut next = prefs.settings().clone();
        next.hotkey_ocr = "Ctrl+Shift+U".into();
        next.ocr_enabled = true;
        prefs.save(next.clone()).unwrap();
        let data: serde_json::Value = serde_json::from_slice(&fs::read(&f.0).unwrap()).unwrap();
        let keys = data.as_object().unwrap();
        assert_eq!(keys.len(), 8);
        assert_eq!(keys["version"], 1);
        assert_eq!(PublicPreferences::load(f.0.clone()).settings(), &next);
        next.theme = "light".into();
        prefs.save(next.clone()).unwrap();
        assert_eq!(PublicPreferences::load(f.0.clone()).settings(), &next);
    }
    #[test]
    fn legacy_ocr_off_keeps_the_chord_and_becomes_ready() {
        let mut disk = DiskPreferences::from(&AppSettings::default());
        disk.ocr_enabled = false;
        disk.hotkey_ocr = "Ctrl+Shift+U".into();
        let loaded = disk.apply().unwrap();
        assert!(loaded.ocr_enabled);
        assert_eq!(loaded.hotkey_ocr, "Ctrl+Shift+U");
    }
    #[test]
    fn invalid_unknown_future_and_changed_files_preserved() {
        let f = TestFile::new();
        let mut future = DiskPreferences::from(&AppSettings::default());
        future.version = VERSION + 1;
        let future = serde_json::to_vec(&future).unwrap();
        let mut unknown =
            serde_json::to_value(DiskPreferences::from(&AppSettings::default())).unwrap();
        unknown["foreign_sample"] = serde_json::Value::String("fixture-only".into());
        let unknown = serde_json::to_vec(&unknown).unwrap();
        for bad in [b"{broken".as_slice(), future.as_slice(), unknown.as_slice()] {
            fs::write(&f.0, bad).unwrap();
            let mut p = PublicPreferences::load(f.0.clone());
            assert!(p.error().is_some());
            assert!(p.save(AppSettings::default()).is_err());
            assert_eq!(fs::read(&f.0).unwrap(), bad);
        }
        fs::remove_file(&f.0).unwrap();
        let mut p = PublicPreferences::load(f.0.clone());
        p.save(AppSettings::default()).unwrap();
        let good = fs::read(&f.0).unwrap();
        let mut modified = good.clone();
        modified.push(b'\n');
        fs::write(&f.0, &modified).unwrap();
        assert!(p.save(AppSettings::default()).is_err());
        assert_eq!(fs::read(&f.0).unwrap(), modified);
    }
    #[test]
    fn failed_commit_and_dormant_collision_keep_disk_and_memory() {
        let f = TestFile::new();
        let mut p = PublicPreferences::load(f.0.clone());
        p.save(AppSettings::default()).unwrap();
        let old = fs::read(&f.0).unwrap();
        let mut n = p.settings().clone();
        n.hotkey_expand = "Alt+J".into();
        n.theme = "light".into();
        assert!(p
            .save_through(n, |_, _| Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "fixture"
            )))
            .is_err());
        assert_eq!(fs::read(&f.0).unwrap(), old);
        assert_eq!(p.settings(), &AppSettings::default());
        let mut n = p.settings().clone();
        n.hotkey_ocr = n.hotkey_expand.clone();
        assert!(n.ocr_enabled);
        assert!(p.save(n).is_err());
        assert_eq!(fs::read(&f.0).unwrap(), old);
    }
}
