//! Offline, one-shot OCR for a user-selected screen region. Run on a worker thread.
use std::{
    collections::{btree_map::Entry, BTreeMap},
    env,
    fs::{self, Metadata},
    io::{self, Read, Write},
    mem::{size_of, zeroed},
    os::windows::{fs::MetadataExt, io::AsRawHandle, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    ptr::null,
    sync::mpsc::{self, Sender},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, RECT},
    System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    },
};

pub const DEFAULT_LANGUAGES: &str = "chi_sim+eng";
#[cfg(not(feature = "public-prototype"))]
const ENGINE_DIR: &str = r"C:\Program Files\Tesseract-OCR";
const LOCALES: [&str; 9] = ["chi_sim", "eng", "chi_tra", "vie", "kor", "jpn", "rus", "fra", "spa"];
const CREATE_NO_WINDOW: u32 = 0x08000000;
const REPARSE_POINT: u32 = 0x400;
const MAX_SIDE: usize = 8192;
const MAX_PIXELS: usize = 16 * 1024 * 1024;
const MAX_OUTPUT_BYTES: usize = 128 * 1024;
const MAX_OUTPUT_CHARS: usize = 12_000;
const MAX_TSV_BYTES: usize = 512 * 1024;
const MAX_TSV_ROWS: usize = 8192;
const MAX_TSV_WORDS: usize = 4096;
const MAX_POSITIONED_LINES: usize = 256;
const MAX_WORD_CHARS: usize = 512;
const MIN_WORD_CONFIDENCE: f32 = 25.0;
const TIMEOUT: Duration = Duration::from_secs(18);

#[derive(Debug)]
struct Models {
    dir: PathBuf,
    locales: Vec<&'static str>,
}

fn safe_metadata(path: &Path) -> Option<Metadata> {
    let m = fs::symlink_metadata(path).ok()?;
    (m.file_attributes() & REPARSE_POINT == 0).then_some(m)
}

#[cfg(not(feature = "public-prototype"))]
fn trusted_engine() -> Result<PathBuf, String> {
    let dir = Path::new(ENGINE_DIR);
    let exe = dir.join("tesseract.exe");
    if !safe_metadata(dir).is_some_and(|m| m.is_dir())
        || !safe_metadata(&exe).is_some_and(|m| m.is_file() && m.len() > 0)
    {
        return Err("Chưa có Tesseract OCR ở thư mục cài đặt chuẩn trong Program Files.".into());
    }
    Ok(exe)
}

fn models_at(dir: PathBuf) -> Option<Models> {
    if !safe_metadata(&dir).is_some_and(|m| m.is_dir()) {
        return None;
    }
    let locales = LOCALES
        .into_iter()
        .filter(|id| {
            safe_metadata(&dir.join(format!("{id}.traineddata")))
                .is_some_and(|m| m.is_file() && m.len() > 0)
        })
        .collect::<Vec<_>>();
    (!locales.is_empty()).then_some(Models { dir, locales })
}

#[cfg(not(feature = "public-prototype"))]
fn search_models() -> Vec<Models> {
    let mut found = Vec::new();
    if let Some(installed) = models_at(Path::new(ENGINE_DIR).join("tessdata")) {
        found.push(installed);
    }
    if let Some(base) = env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        let profile = base.join("NioTranslateNativePreview");
        if base.is_absolute()
            && safe_metadata(&base).is_some_and(|m| m.is_dir())
            && safe_metadata(&profile).is_some_and(|m| m.is_dir())
        {
            if let Some(personal) = models_at(profile.join("ocr-models")) {
                found.push(personal);
            }
        }
    }
    found
}

fn parse_languages(input: &str) -> Result<Vec<&'static str>, String> {
    let mut tags = Vec::new();
    for entry in input.trim().split('+') {
        let Some(lang) = LOCALES.into_iter().find(|&id| id == entry) else {
            return Err("Mã gói ngôn ngữ OCR không được hỗ trợ.".into());
        };
        if tags.contains(&lang) {
            return Err("Có gói ngôn ngữ OCR bị lặp.".into());
        }
        tags.push(lang);
    }
    Ok(tags)
}

fn pick_models(states: &[Models], request: &str) -> Result<(PathBuf, String), String> {
    if !request.trim().is_empty() {
        let requested = parse_languages(request)?;
        return states
            .iter()
            .find(|m| requested.iter().all(|id| m.locales.contains(id)))
            .map(|m| (m.dir.clone(), requested.join("+")))
            .ok_or_else(|| {
                format!(
                    "Thiếu gói OCR {}. Các gói đã chọn phải ở cùng thư mục dữ liệu Tesseract.",
                    requested.join(" + ")
                )
            });
    }

    // Auto mode is explicitly requested by passing an empty language string.
    // Prefer the complete Chinese + English pair, otherwise an available subset
    // from one directory. Never point the executable or its CWD at user data.
    let priority = ["chi_sim", "eng"];
    if let Some(m) = states
        .iter()
        .find(|m| priority.iter().all(|x| m.locales.contains(x)))
    {
        return Ok((m.dir.clone(), priority.join("+")));
    }
    for id in priority {
        if let Some(m) = states.iter().find(|m| m.locales.contains(&id)) {
            return Ok((m.dir.clone(), id.to_string()));
        }
    }
    states
        .first()
        .map(|m| (m.dir.clone(), m.locales[0].to_string()))
        .ok_or_else(|| "Chưa có gói ngôn ngữ OCR đã cài.".into())
}

struct Runtime {
    engine: PathBuf,
    working_dir: PathBuf,
    models: PathBuf,
    languages: String,
}

#[cfg(not(feature = "public-prototype"))]
fn resolve_runtime(languages: &str) -> Result<Runtime, String> {
    let engine = trusted_engine()?;
    let (models, languages) = pick_models(&search_models(), languages)?;
    Ok(Runtime {
        engine,
        working_dir: PathBuf::from(ENGINE_DIR),
        models,
        languages,
    })
}

#[cfg(feature = "public-prototype")]
const INSTALL_ENGINE_ERROR: &str =
    "Thiếu hoặc không đọc được bộ OCR đi kèm. Hãy cài lại NioTranslate bằng bộ cài.";
#[cfg(feature = "public-prototype")]
const INSTALL_MODELS_ERROR: &str =
    "Thiếu gói nhận chữ Trung giản thể hoặc tiếng Anh trong bộ OCR đi kèm. Hãy cài lại ứng dụng.";

#[cfg(feature = "public-prototype")]
fn plain_local_install_path(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Component, Prefix};

    let mut parts = path.components();
    matches!(
        parts.next(),
        Some(Component::Prefix(p))
            if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
    ) && matches!(parts.next(), Some(Component::RootDir))
        && parts.all(|part| match part {
            Component::Normal(name) => !name.encode_wide().any(|c| c == u16::from(b':')),
            _ => false,
        })
}

#[cfg(feature = "public-prototype")]
fn ordinary_file(path: &Path) -> bool {
    safe_metadata(path).is_some_and(|m| m.is_file() && m.len() > 0)
}

#[cfg(feature = "public-prototype")]
fn ordinary_dir(path: &Path) -> bool {
    safe_metadata(path).is_some_and(|m| m.is_dir())
}

#[cfg(feature = "public-prototype")]
fn windows_x64_image(path: &Path, dll: bool) -> bool {
    use std::io::{Seek, SeekFrom};

    // A basic PE sanity check, not publisher authentication. Installed assets
    // and exact dependency hashes are the release/installer's responsibility.
    if !ordinary_file(path) {
        return false;
    }
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    let mut header = [0_u8; 64];
    if file.read_exact(&mut header).is_err() || &header[..2] != b"MZ" {
        return false;
    }
    let pe_offset = u32::from_le_bytes(header[60..64].try_into().unwrap());
    if !(64..=1024 * 1024).contains(&pe_offset)
        || file.seek(SeekFrom::Start(u64::from(pe_offset))).is_err()
    {
        return false;
    }
    let mut image = [0_u8; 26];
    if file.read_exact(&mut image).is_err() {
        return false;
    }
    let flags = u16::from_le_bytes([image[22], image[23]]);
    &image[..4] == b"PE\0\0"
        && u16::from_le_bytes([image[4], image[5]]) == 0x8664
        && u16::from_le_bytes([image[20], image[21]]) >= 2
        && u16::from_le_bytes([image[24], image[25]]) == 0x20b
        && flags & 0x0002 != 0
        && (flags & 0x2000 != 0) == dll
}

#[cfg(feature = "public-prototype")]
fn installed_runtime_at(app: &Path, request: &str) -> Result<Runtime, String> {
    if !plain_local_install_path(app) || !ordinary_file(app) {
        return Err(INSTALL_ENGINE_ERROR.into());
    }
    let install = app.parent().ok_or(INSTALL_ENGINE_ERROR)?;
    // Reject junctions or symlinks of the app and its ancestor directories, so
    // a matching relative name cannot silently come from a redirected tree.
    if !install.ancestors().all(ordinary_dir) {
        return Err(INSTALL_ENGINE_ERROR.into());
    }
    let working_dir = install.join("ocr");
    let engine = working_dir.join("tesseract.exe");
    if !ordinary_dir(&working_dir) || !windows_x64_image(&engine, false) {
        return Err(INSTALL_ENGINE_ERROR.into());
    }

    // Dependencies live only beside Tesseract, as in the installer layout.
    // Refuse redirected, malformed or wrong-architecture DLLs before spawn.
    let entries = fs::read_dir(&working_dir).map_err(|_| INSTALL_ENGINE_ERROR)?;
    for (i, entry) in entries.enumerate() {
        if i == 256 {
            return Err(INSTALL_ENGINE_ERROR.into());
        }
        let path = entry.map_err(|_| INSTALL_ENGINE_ERROR)?.path();
        if path
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.eq_ignore_ascii_case("dll"))
            && !windows_x64_image(&path, true)
        {
            return Err(INSTALL_ENGINE_ERROR.into());
        }
    }

    let pair = models_at(working_dir.join("tessdata")).ok_or(INSTALL_MODELS_ERROR)?;
    if !["chi_sim", "eng"]
        .into_iter()
        .all(|lang| pair.locales.contains(&lang))
    {
        return Err(INSTALL_MODELS_ERROR.into());
    }
    let (models, languages) = pick_models(&[pair], request)?;
    Ok(Runtime {
        engine,
        working_dir,
        models,
        languages,
    })
}

#[cfg(feature = "public-prototype")]
fn resolve_runtime(languages: &str) -> Result<Runtime, String> {
    let app = env::current_exe().map_err(|_| INSTALL_ENGINE_ERROR)?;
    installed_runtime_at(&app, languages)
}

/// Verify the same exact engine and language combination that OCR will use.
pub(crate) fn preflight(languages: &str) -> Result<(), String> {
    resolve_runtime(languages).map(|_| ())
}

/// Accept tightly packed, top-down 32-bit BGRA. Pixels never go to disk or network.
pub fn recognize_bgra(
    width: u32,
    height: u32,
    pixels_bgra: &[u8],
    languages: &str,
) -> Result<String, String> {
    let output = recognize_raw(width, height, pixels_bgra, languages, OutputMode::Plain)?;
    decode_ocr(output)
}

/// Positioned OCR line for the image overlay. RECT uses half-open coordinates
/// in original image pixels, not monitor coordinates or display scale.
#[derive(Clone)]
pub struct OcrLine {
    pub rect: RECT,
    pub text: String,
}

/// Local/offline OCR only; returns lines/runs in Tesseract reading order.
pub fn recognize_bgra_lines(
    width: u32,
    height: u32,
    pixels_bgra: &[u8],
    languages: &str,
) -> Result<Vec<OcrLine>, String> {
    // Korean TSV word segmentation loses spacing. Tesseract PAGE line-level Unicode
    // retains the complete line; positions remain in local image coordinates.
    if languages == "kor" {
        let raw = recognize_raw(width, height, pixels_bgra, languages, OutputMode::KoreanPage)?;
        return crate::ocr_page::lines(&raw, width, height).map(|rows| rows.into_iter()
            .map(|([left,top,right,bottom],text)| OcrLine { rect: RECT{left,top,right,bottom}, text }).collect());
    }
    let output = recognize_raw(
        width,
        height,
        pixels_bgra,
        languages,
        OutputMode::Positioned,
    )?;
    decode_tsv(&output, width, height)
}

#[derive(Clone, Copy)]
enum OutputMode {
    Plain,
    Positioned,
    KoreanPage,
}

impl OutputMode {
    fn max_bytes(self) -> usize {
        match self {
            Self::Plain => MAX_OUTPUT_BYTES,
            Self::Positioned | Self::KoreanPage => MAX_TSV_BYTES,
        }
    }
}

fn recognize_raw(
    width: u32,
    height: u32,
    pixels_bgra: &[u8],
    languages: &str,
    mode: OutputMode,
) -> Result<Vec<u8>, String> {
    let runtime = resolve_runtime(languages)?;
    let bmp = encode_bmp(width, height, pixels_bgra)?;
    run_ocr(runtime, bmp, mode)
}

fn encode_bmp(width: u32, height: u32, input: &[u8]) -> Result<Vec<u8>, String> {
    let (w, h) = (width as usize, height as usize);
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE || w * h > MAX_PIXELS {
        return Err("Vùng chụp OCR trống hoặc quá lớn. Hãy chọn vùng nhỏ hơn.".into());
    }
    if input.len() != w * h * 4 {
        return Err("Dữ liệu vùng chụp OCR không hợp lệ.".into());
    }

    // BITMAPFILEHEADER (14 bytes) + BITMAPINFOHEADER (40 bytes), uncompressed
    // BGR24. Positive height denotes bottom-up; input alpha is not required.
    let row = (w * 3 + 3) & !3;
    let image_bytes = row * h;
    let mut out = Vec::with_capacity(54 + image_bytes);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&((54 + image_bytes) as u32).to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&54u32.to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&24u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(image_bytes as u32).to_le_bytes());
    out.extend_from_slice(&[0; 16]);
    debug_assert_eq!(out.len(), 54);

    for src in input.chunks_exact(w * 4).rev() {
        for pixel in src.chunks_exact(4) {
            out.extend_from_slice(&pixel[..3]);
        }
        out.resize(out.len() + row - w * 3, 0);
    }
    Ok(out)
}

// This handle is non-inheritable. Process exit closes it even when full quit
// happens while a worker is waiting, so the OCR child cannot keep running.
struct ChildJob(HANDLE);

impl ChildJob {
    fn new() -> io::Result<Self> {
        let handle = unsafe { CreateJobObjectW(null(), null()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let job = Self(handle);
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let ok = unsafe {
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(job)
    }

    fn attach(&self, child: &Child) -> io::Result<()> {
        let ok = unsafe { AssignProcessToJobObject(self.0, child.as_raw_handle() as HANDLE) };
        if ok == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }
}

impl Drop for ChildJob {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

fn abort(mut child: Child, job: ChildJob) {
    drop(job); // Kill the entire OCR job, then reap our direct child.
    let _ = child.kill();
    let _ = child.wait();
}

enum PipeResult {
    Input(io::Result<()>),
    Output(io::Result<Vec<u8>>),
}

// Drain diagnostics without retaining/logging them, so neither recognized
// content nor machine-local paths are forwarded from child stderr.
fn pipe_io(
    child: &mut Child,
    bmp: Vec<u8>,
    tx: Sender<PipeResult>,
    max_output_bytes: usize,
) -> io::Result<()> {
    let mut input = child
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("stdin"))?;
    let output = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("stdout"))?;
    let mut diagnostics = child
        .stderr
        .take()
        .ok_or_else(|| io::Error::other("stderr"))?;
    let written = tx.clone();
    thread::Builder::new()
        .name("ocr-stdin".into())
        .spawn(move || {
            let result = input.write_all(&bmp);
            drop(input);
            let _ = written.send(PipeResult::Input(result));
        })?;
    thread::Builder::new()
        .name("ocr-stdout".into())
        .spawn(move || {
            let mut bytes = Vec::new();
            let result = output
                .take((max_output_bytes + 1) as u64)
                .read_to_end(&mut bytes)
                .map(|_| bytes);
            let _ = tx.send(PipeResult::Output(result));
        })?;
    thread::Builder::new()
        .name("ocr-stderr".into())
        .spawn(move || {
            let _ = io::copy(&mut diagnostics, &mut io::sink());
        })?;
    Ok(())
}

#[cfg(feature = "public-prototype")]
fn public_tessdata_arg(runtime: &Runtime) -> Result<&'static Path, String> {
    // Tesseract on Windows can encode a non-ASCII absolute argv path through
    // its narrow CLI layer. Windows already sets the verified Unicode child
    // working directory; pass only the fixed ASCII sibling name on Public.
    let relative = Path::new("tessdata");
    if runtime.models != runtime.working_dir.join(relative) {
        return Err(INSTALL_MODELS_ERROR.into());
    }
    Ok(relative)
}

fn run_ocr(runtime: Runtime, bmp: Vec<u8>, mode: OutputMode) -> Result<Vec<u8>, String> {
    #[cfg(feature = "public-prototype")]
    let model_arg = public_tessdata_arg(&runtime)?;
    #[cfg(not(feature = "public-prototype"))]
    let model_arg = &runtime.models;
    let job =
        ChildJob::new().map_err(|_| "Không tạo được tiến trình OCR có giới hạn.".to_string())?;
    // No shell, no PATH, no user-controlled executable or working directory.
    // On Windows, set the system directory only; avoid passing API/provider env.
    let mut command = Command::new(&runtime.engine);
    command
        .current_dir(&runtime.working_dir)
        .env_clear()
        .env(
            "SystemRoot",
            env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into()),
        )
        .env("OMP_THREAD_LIMIT", "1")
        .args(["stdin", "stdout", "--tessdata-dir"])
        .arg(model_arg)
        .args(["-l", &runtime.languages, "--oem", "1", "--psm"])
        .arg(match mode {
            OutputMode::Plain | OutputMode::KoreanPage => "6",
            OutputMode::Positioned => "3", // Layout/column detection, no OSD model.
        })
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if matches!(mode, OutputMode::Positioned) {
        // Explicit parameters work with traineddata-only dirs (no configs/tsv).
        command.args(["-c", "tessedit_create_tsv=1", "-c", "tessedit_create_txt=0"]);
    } else if matches!(mode, OutputMode::KoreanPage) {
        command.args(["-c", "tessedit_create_page_xml=1", "-c", "page_xml_level=0",
            "-c", "page_xml_polygon=0", "-c", "tessedit_create_txt=0"]);
    }
    let mut child = command
        .spawn()
        .map_err(|_| "Không mở được Tesseract OCR.".to_string())?;
    if job.attach(&child).is_err() {
        abort(child, job);
        return Err("Không cô lập được tiến trình OCR. Không đọc vùng chụp.".into());
    }

    let (tx, rx) = mpsc::channel();
    if pipe_io(&mut child, bmp, tx, mode.max_bytes()).is_err() {
        abort(child, job);
        return Err("Không chuẩn bị được luồng dữ liệu OCR.".into());
    }

    let end = Instant::now() + TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < end => thread::sleep(Duration::from_millis(20)),
            Ok(None) => {
                abort(child, job);
                return Err("OCR quá thời gian. Hãy thử vùng nhỏ hơn.".into());
            }
            Err(_) => {
                abort(child, job);
                return Err("Không theo dõi được tiến trình OCR.".into());
            }
        }
    };
    drop(job);
    if !status.success() {
        return Err("Tesseract không đọc được vùng chụp hoặc gói ngôn ngữ đã chọn.".into());
    }

    let mut output = Vec::new();
    for _ in 0..2 {
        match rx.recv_timeout(end.saturating_duration_since(Instant::now())) {
            Ok(PipeResult::Input(Ok(()))) => {}
            Ok(PipeResult::Output(Ok(data))) => output = data,
            _ => return Err("Không nhận được kết quả OCR đầy đủ.".into()),
        }
    }
    Ok(output)
}

fn decode_ocr(output: Vec<u8>) -> Result<String, String> {
    if output.len() > MAX_OUTPUT_BYTES {
        return Err("Vùng OCR có quá nhiều chữ. Hãy thử vùng nhỏ hơn.".into());
    }
    let text =
        String::from_utf8(output).map_err(|_| "Kết quả OCR không phải UTF-8.".to_string())?;
    let text = text.replace("\r\n", "\n");
    let text = text.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    if text.is_empty() {
        return Err("Không tìm thấy chữ rõ trong vùng chụp.".into());
    }
    if text.chars().take(MAX_OUTPUT_CHARS + 1).count() > MAX_OUTPUT_CHARS {
        return Err("Vùng OCR có quá nhiều chữ. Hãy thử vùng nhỏ hơn.".into());
    }
    Ok(text.to_owned())
}

const TSV_HEADER: &str =
    "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext";

type LineId = (u32, u32, u32, u32);

struct TsvWord {
    rect: RECT,
    text: String,
}

fn word_box(x: i32, y: i32, w: i32, h: i32, width: i32, height: i32) -> Option<RECT> {
    if w <= 0 || h <= 0 {
        return None;
    }
    // Wide arithmetic before clipping. In particular, a box partly west or
    // north of the source loses the out-of-image area rather than shifting.
    let right = (i64::from(x) + i64::from(w)).clamp(0, i64::from(width)) as i32;
    let bottom = (i64::from(y) + i64::from(h)).clamp(0, i64::from(height)) as i32;
    let left = x.clamp(0, width);
    let top = y.clamp(0, height);
    (left < right && top < bottom).then_some(RECT {
        left,
        top,
        right,
        bottom,
    })
}

fn clean_word(raw: &str) -> Option<String> {
    // Retain normal Unicode, accents and combining characters. Remove
    // invisible direction overrides/isolates and control bytes from OCR.
    let mut text = String::new();
    let mut chars = 0;
    let mut space = false;
    for ch in raw.chars() {
        if ch.is_whitespace() {
            space = !text.is_empty();
        } else if !ch.is_control()
            && !matches!(
                ch,
                '\u{061c}' | '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}'
                    | '\u{2060}' | '\u{2066}'..='\u{2069}' | '\u{feff}' | '\u{fffd}'
            )
        {
            if space {
                text.push(' ');
                chars += 1;
                space = false;
            }
            text.push(ch);
            chars += 1;
            if chars > MAX_WORD_CHARS {
                return None;
            }
        }
    }
    (!text.is_empty()).then_some(text)
}

fn parse_word(row: &str, width: i32, height: i32) -> Option<(LineId, u32, TsvWord)> {
    let mut fields = row.splitn(12, '\t');
    if fields.next()? != "5" {
        return None;
    }
    let page = fields.next()?.parse::<u32>().ok()?;
    let block = fields.next()?.parse::<u32>().ok()?;
    let para = fields.next()?.parse::<u32>().ok()?;
    let line = fields.next()?.parse::<u32>().ok()?;
    let word = fields.next()?.parse::<u32>().ok()?;
    // Input is one in-memory BMP, never a multipage document.
    if page != 1 || [block, para, line, word].contains(&0) {
        return None;
    }
    let x = fields.next()?.parse().ok()?;
    let y = fields.next()?.parse().ok()?;
    let w = fields.next()?.parse().ok()?;
    let h = fields.next()?.parse().ok()?;
    let confidence = fields.next()?.parse::<f32>().ok()?;
    if !(MIN_WORD_CONFIDENCE..=100.0).contains(&confidence) {
        return None;
    }
    let rect = word_box(x, y, w, h, width, height)?;
    let text = clean_word(fields.next()?)?;
    Some(((page, block, para, line), word, TsvWord { rect, text }))
}

fn is_cjk(ch: char) -> bool {
    matches!(
        ch,
        '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{f900}'..='\u{faff}'
            | '\u{20000}'..='\u{323af}'
    )
}

fn word_gap(previous: char, next: char) -> bool {
    !((is_cjk(previous) && is_cjk(next))
        || "([{（《「『【".contains(previous)
        || ",.!?:;%)]}，。！？：；、）》」』】".contains(next)
        || ("，。！？：；、）》」』】".contains(previous) && is_cjk(next)))
}

/// A composite TSV line can straddle two unrelated UI columns. Retain
/// normal gaps even for mixed scripts; only an unusually large blank span
/// (three full neighboring word heights, minimum 12 px) starts a new run.
fn separate_horizontal_run(previous: RECT, next: RECT) -> bool {
    let gap = (next.left - previous.right).max(previous.left - next.right);
    let height = (previous.bottom - previous.top).max(next.bottom - next.top);
    gap >= 3 * height.max(4)
}

fn push_positioned_run(lines: &mut Vec<OcrLine>, rect: RECT, text: String) -> Result<(), String> {
    if lines.len() == MAX_POSITIONED_LINES {
        return Err("Vùng OCR có quá nhiều dòng. Hãy thử vùng nhỏ hơn.".into());
    }
    lines.push(OcrLine { rect, text });
    Ok(())
}

fn decode_tsv(output: &[u8], width: u32, height: u32) -> Result<Vec<OcrLine>, String> {
    if output.len() > MAX_TSV_BYTES {
        return Err("Vùng OCR có quá nhiều chữ. Hãy thử vùng nhỏ hơn.".into());
    }
    if width == 0 || height == 0 || width as usize > MAX_SIDE || height as usize > MAX_SIDE {
        return Err("Kích thước ảnh OCR không hợp lệ.".into());
    }
    let text =
        std::str::from_utf8(output).map_err(|_| "Kết quả OCR không phải UTF-8.".to_string())?;
    let mut rows = text.trim_start_matches('\u{feff}').lines();
    if rows.next() != Some(TSV_HEADER) {
        return Err("Tesseract không trả đúng định dạng vị trí chữ.".into());
    }
    // Map to insertion indices rather than sorting IDs/spatial positions,
    // preserving Tesseract's first-seen order across multiple blocks.
    let mut line_ids = BTreeMap::<LineId, usize>::new();
    let mut groups = Vec::<BTreeMap<u32, TsvWord>>::new();
    let mut word_count = 0;
    for (row_idx, row) in rows.enumerate() {
        if row_idx >= MAX_TSV_ROWS {
            return Err("Vùng OCR có quá nhiều dòng. Hãy thử vùng nhỏ hơn.".into());
        }
        let Some((id, word, value)) = parse_word(row, width as i32, height as i32) else {
            continue;
        };
        let index = match line_ids.entry(id) {
            Entry::Occupied(entry) => *entry.get(),
            Entry::Vacant(entry) => {
                if groups.len() == MAX_POSITIONED_LINES {
                    return Err("Vùng OCR có quá nhiều dòng. Hãy thử vùng nhỏ hơn.".into());
                }
                let index = groups.len();
                entry.insert(index);
                groups.push(BTreeMap::new());
                index
            }
        };
        if let Entry::Vacant(entry) = groups[index].entry(word) {
            if word_count == MAX_TSV_WORDS {
                return Err("Vùng OCR có quá nhiều chữ. Hãy thử vùng nhỏ hơn.".into());
            }
            word_count += 1;
            entry.insert(value);
        }
    }

    let mut result = Vec::with_capacity(groups.len());
    let mut total_chars = 0;
    for group in groups {
        let mut words = group.into_values();
        let Some(first) = words.next() else { continue };
        let mut rect = first.rect;
        let mut previous = rect;
        let mut text = first.text;
        total_chars += text.chars().count();
        for word in words {
            total_chars += word.text.chars().count();
            if separate_horizontal_run(previous, word.rect) {
                push_positioned_run(&mut result, rect, text)?;
                rect = word.rect;
                text = word.text;
            } else {
                rect.left = rect.left.min(word.rect.left);
                rect.top = rect.top.min(word.rect.top);
                rect.right = rect.right.max(word.rect.right);
                rect.bottom = rect.bottom.max(word.rect.bottom);
                if text
                    .chars()
                    .next_back()
                    .zip(word.text.chars().next())
                    .is_some_and(|(last, next)| word_gap(last, next))
                {
                    text.push(' ');
                    total_chars += 1;
                }
                text.push_str(&word.text);
            }
            previous = word.rect;
        }
        if total_chars > MAX_OUTPUT_CHARS {
            return Err("Vùng OCR có quá nhiều chữ. Hãy thử vùng nhỏ hơn.".into());
        }
        push_positioned_run(&mut result, rect, text)?;
    }
    if result.is_empty() {
        return Err("Không tìm thấy chữ rõ trong vùng chụp.".into());
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bmp_synthetic_bgra_fixture_has_bottom_up_padded_rows() {
        // Top pixel red, bottom pixel blue, arbitrary captured alpha.
        let bgra = [0, 0, 255, 0, 255, 0, 0, 128];
        let bmp = encode_bmp(1, 2, &bgra).unwrap();
        assert_eq!(&bmp[..2], b"BM");
        assert_eq!(&bmp[2..6], &62u32.to_le_bytes());
        assert_eq!(&bmp[10..14], &54u32.to_le_bytes());
        assert_eq!(&bmp[18..22], &1u32.to_le_bytes());
        assert_eq!(&bmp[22..26], &2u32.to_le_bytes());
        assert_eq!(&bmp[28..30], &24u16.to_le_bytes());
        assert_eq!(&bmp[54..], &[255, 0, 0, 0, 0, 0, 255, 0]);
    }

    #[test]
    fn bmp_rejects_invalid_dimensions_or_length_before_encoding() {
        assert!(encode_bmp(0, 2, &[]).is_err());
        assert!(encode_bmp(u32::MAX, 2, &[]).is_err());
        assert!(encode_bmp(4096, 4097, &[]).is_err());
        assert!(encode_bmp(2, 2, &[0; 8]).is_err());
    }

    #[cfg(feature = "public-prototype")]
    #[test]
    fn public_cli_uses_only_validated_ascii_tessdata_child_of_unicode_cwd() {
        let cwd = PathBuf::from(r"F:\Kiểm thử NioTranslate\ocr");
        let mut runtime = Runtime {
            engine: cwd.join("tesseract.exe"),
            working_dir: cwd.clone(),
            models: cwd.join("tessdata"),
            languages: DEFAULT_LANGUAGES.into(),
        };
        assert_eq!(
            public_tessdata_arg(&runtime).unwrap(),
            Path::new("tessdata")
        );
        for bogus in [
            cwd.join("alt").join("tessdata"),
            PathBuf::from("tessdata"),
            cwd.join("..").join("tessdata"),
        ] {
            runtime.models = bogus;
            assert_eq!(
                public_tessdata_arg(&runtime).unwrap_err(),
                INSTALL_MODELS_ERROR
            );
        }
    }

    #[cfg(feature = "public-prototype")]
    fn fixture_install(tag: &str) -> PathBuf {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        // The scoped QA runner uses TEMP and TMP on F:. These bytes never run.
        let base = env::temp_dir().join(format!(
            "Nio installer OCR fixture {} {n} {tag} chữ Việt",
            std::process::id()
        ));
        fs::create_dir_all(base.join("ocr").join("tessdata")).unwrap();
        let app = base.join("NioTranslate.exe");
        fs::write(&app, b"local resolver test only; not executed").unwrap();
        app
    }

    #[cfg(feature = "public-prototype")]
    fn dummy_x64(dll: bool) -> [u8; 90] {
        let mut pe = [0_u8; 90];
        pe[..2].copy_from_slice(b"MZ");
        pe[60] = 64;
        pe[64..68].copy_from_slice(b"PE\0\0");
        pe[68..70].copy_from_slice(&0x8664_u16.to_le_bytes());
        pe[84..86].copy_from_slice(&2_u16.to_le_bytes());
        pe[86..88].copy_from_slice(&(if dll { 0x2002_u16 } else { 0x0002_u16 }).to_le_bytes());
        pe[88..90].copy_from_slice(&0x020b_u16.to_le_bytes());
        pe
    }

    #[cfg(feature = "public-prototype")]
    #[test]
    fn public_resolver_uses_only_exact_relative_engine_and_model_pair() {
        let app = fixture_install("complete");
        let ocr = app.parent().unwrap().join("ocr");
        let tessdata = ocr.join("tessdata");
        // A plausible sibling EXE outside ocr must not be admitted.
        fs::write(
            app.parent().unwrap().join("tesseract.exe"),
            dummy_x64(false),
        )
        .unwrap();
        assert!(installed_runtime_at(&app, DEFAULT_LANGUAGES).is_err());
        fs::write(ocr.join("tesseract.exe"), dummy_x64(false)).unwrap();
        fs::write(ocr.join("support.DLL"), dummy_x64(true)).unwrap();
        fs::write(tessdata.join("eng.traineddata"), b"synthetic model data").unwrap();
        // Even if only English were requested, this install is incomplete.
        assert!(installed_runtime_at(&app, "eng").is_err());
        fs::write(
            tessdata.join("chi_sim.traineddata"),
            b"synthetic model data",
        )
        .unwrap();

        let runtime = installed_runtime_at(&app, DEFAULT_LANGUAGES).unwrap();
        assert_eq!(runtime.engine, ocr.join("tesseract.exe"));
        assert_eq!(runtime.working_dir, ocr);
        assert_eq!(runtime.models, tessdata);
        assert_eq!(runtime.languages, DEFAULT_LANGUAGES);
        assert!(installed_runtime_at(&app, "chi_tra").is_err());
    }

    #[cfg(feature = "public-prototype")]
    #[test]
    fn installer_resolver_rejects_nonlocal_paths_wrong_machine_and_dll_flag() {
        assert!(!plain_local_install_path(Path::new(
            r"\\local\share\NioTranslate.exe"
        )));
        assert!(!plain_local_install_path(Path::new(
            r"F:relative\NioTranslate.exe"
        )));
        assert!(!plain_local_install_path(Path::new(
            r"F:\package\..\NioTranslate.exe"
        )));
        assert!(!plain_local_install_path(Path::new(
            r"F:\package\NioTranslate.exe:stream"
        )));
        let app = fixture_install("bad-pe");
        let ocr = app.parent().unwrap().join("ocr");
        let tessdata = ocr.join("tessdata");
        fs::write(tessdata.join("eng.traineddata"), b"synthetic model data").unwrap();
        fs::write(
            tessdata.join("chi_sim.traineddata"),
            b"synthetic model data",
        )
        .unwrap();

        let exe = ocr.join("tesseract.exe");
        let mut wrong = dummy_x64(false);
        wrong[68..70].copy_from_slice(&0x014c_u16.to_le_bytes());
        fs::write(&exe, wrong).unwrap();
        assert!(installed_runtime_at(&app, DEFAULT_LANGUAGES).is_err());
        fs::write(&exe, dummy_x64(true)).unwrap();
        assert!(installed_runtime_at(&app, DEFAULT_LANGUAGES).is_err());
        fs::write(&exe, dummy_x64(false)).unwrap();
        fs::write(ocr.join("fake.dll"), dummy_x64(false)).unwrap();
        assert!(installed_runtime_at(&app, DEFAULT_LANGUAGES).is_err());
    }

    #[cfg(feature = "public-prototype")]
    #[test]
    #[ignore = "requires an explicitly staged synthetic F: junction fixture"]
    fn installer_resolver_rejects_staged_windows_junction() {
        let app = PathBuf::from(env::var_os("NIO_STAGED_OCR_TEST_APP").unwrap());
        let ocr = app.parent().unwrap().join("ocr");
        use std::os::windows::fs::MetadataExt;
        assert_ne!(
            fs::symlink_metadata(ocr).unwrap().file_attributes() & REPARSE_POINT,
            0
        );
        assert!(installed_runtime_at(&app, DEFAULT_LANGUAGES).is_err());
    }

    #[test]
    fn language_choice_never_mixes_install_directories_or_unknown_args() {
        let system = Models {
            dir: "system".into(),
            locales: vec!["eng"],
        };
        let partial = Models {
            dir: "user".into(),
            locales: vec!["chi_sim"],
        };
        let pair = Models {
            dir: "user".into(),
            locales: vec!["chi_sim", "eng"],
        };
        let split = [system, partial];
        assert!(pick_models(&split, DEFAULT_LANGUAGES).is_err());
        assert_eq!(
            pick_models(&split, "").unwrap(),
            ("user".into(), "chi_sim".into())
        );
        let installed = [
            Models {
                dir: "system".into(),
                locales: vec!["eng"],
            },
            pair,
        ];
        assert_eq!(
            pick_models(&installed, DEFAULT_LANGUAGES).unwrap(),
            ("user".into(), "chi_sim+eng".into())
        );
        assert_eq!(
            pick_models(&installed, "").unwrap(),
            ("user".into(), "chi_sim+eng".into())
        );
        assert!(parse_languages("eng+--debug").is_err());
        assert!(parse_languages("eng+eng").is_err());
    }

    #[test]
    fn ocr_output_keeps_cjk_and_vietnamese_and_refuses_empty() {
        assert_eq!(
            decode_ocr("明天见！\r\nChào bạn.\n\x0c".as_bytes().to_vec()).unwrap(),
            "明天见！\nChào bạn."
        );
        assert!(decode_ocr(b"\r\n\x0c".to_vec()).is_err());
        assert!(decode_ocr(vec![0xff]).is_err());
        assert!(decode_ocr("a".repeat(MAX_OUTPUT_CHARS + 1).into_bytes()).is_err());
    }

    fn corners(rect: RECT) -> (i32, i32, i32, i32) {
        (rect.left, rect.top, rect.right, rect.bottom)
    }

    #[test]
    fn tsv_splits_aligned_columns_without_breaking_close_cjk_and_numeric_tokens() {
        let fixture = format!(
            "{TSV_HEADER}\n\
             5\t1\t1\t1\t1\t1\t33\t28\t45\t15\t97\t先别\n\
             5\t1\t1\t1\t1\t2\t82\t29\t47\t14\t98\t开怪\n\
             5\t1\t1\t1\t1\t3\t348\t28\t40\t17\t96\t掉率\n\
             5\t1\t1\t1\t1\t4\t398\t28\t66\t15\t99\t+12.5%\n\
             5\t1\t1\t1\t2\t1\t33\t64\t97\t17\t96\t等我拉稳\n\
             5\t1\t1\t1\t2\t2\t348\t65\t41\t15\t91\t道具\n\
             5\t1\t1\t1\t2\t3\t395\t66\t33\t13\t97\t2/4\n\
             5\t1\t1\t1\t3\t1\t34\t101\t93\t17\t90\t再开爆发\n\
             5\t1\t1\t1\t3\t2\t348\t101\t39\t17\t97\t冷却\n\
             5\t1\t1\t1\t3\t3\t394\t102\t52\t16\t95\t00:45\n"
        );
        let lines = decode_tsv(fixture.as_bytes(), 560, 160).unwrap();
        assert_eq!(
            lines
                .iter()
                .map(|line| line.text.as_str())
                .collect::<Vec<_>>(),
            [
                "先别开怪",
                "掉率 +12.5%",
                "等我拉稳",
                "道具 2/4",
                "再开爆发",
                "冷却 00:45"
            ]
        );
        for pair in lines.chunks_exact(2) {
            assert!(pair[0].rect.right < 200 && pair[1].rect.left > 300);
        }
        assert_eq!(corners(lines[0].rect), (33, 28, 129, 43));
        assert_eq!(corners(lines[1].rect), (348, 28, 464, 45));
    }

    #[test]
    fn split_runs_cannot_bypass_the_output_count_budget() {
        let mut fixture = format!("{TSV_HEADER}\n");
        for n in 1..=MAX_POSITIONED_LINES / 2 + 1 {
            fixture.push_str(&format!(
                "5\t1\t1\t1\t{n}\t1\t1\t1\t4\t4\t90\tleft\n\
                 5\t1\t1\t1\t{n}\t2\t30\t1\t4\t4\t90\tright\n"
            ));
        }
        assert!(decode_tsv(fixture.as_bytes(), 50, 10).is_err());
    }

    #[test]
    fn tsv_groups_cjk_and_latin_by_full_line_id_in_first_seen_order() {
        let fixture = format!(
            "\u{feff}{TSV_HEADER}\r\n\
             4\t1\t3\t2\t1\t0\t5\t20\t80\t10\t-1\t\r\n\
             5\t1\t3\t2\t1\t2\t22\t21\t10\t10\t99.50\t见\r\n\
             5\t1\t2\t2\t1\t1\t1\t2\t10\t8\t97\tNIO\r\n\
             5\t1\t3\t2\t1\t1\t8\t20\t13\t12\t98\t明天\r\n\
             5\t1\t2\t2\t1\t2\t15\t3\t20\t8\t80.4\tTEST\r\n\
             5\t1\t3\t2\t1\t3\t32\t22\t4\t9\t75\t！\r\n\
             5\t1\t3\t1\t1\t1\t2\t32\t24\t8\t81\tChào\r\n\
             5\t1\t3\t1\t1\t2\t27\t33\t15\t8\t99\tbạn\r\n"
        );
        let lines = decode_tsv(fixture.as_bytes(), 100, 60).unwrap();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].text, "明天见！");
        assert_eq!(corners(lines[0].rect), (8, 20, 36, 32));
        assert_eq!(lines[1].text, "NIO TEST");
        assert_eq!(corners(lines[1].rect), (1, 2, 35, 11));
        assert_eq!(lines[2].text, "Chào bạn");
        assert_eq!(corners(lines[2].rect), (2, 32, 42, 41));
    }

    #[test]
    fn tsv_ignores_malformed_duplicate_unreliable_or_off_image_words() {
        let fixture = format!(
            "{TSV_HEADER}\n\
             malformed\n\
             4\t1\t1\t1\t1\t0\t0\t0\t10\t10\t-1\tignored hierarchy\n\
             5\t1\t1\t1\t1\t0\t4\t4\t1\t2\t99\tbad word id\n\
             5\t1\t1\t1\t1\t1\t-3\t-4\t8\t11\t25\t\u{feff}中\u{202e}文\u{0}\n\
             5\t1\t1\t1\t1\t1\t0\t0\t10\t10\t97\tduplicate\n\
             5\t1\t1\t1\t1\t2\t10\t2\t2\t2\t99\toff image\n\
             5\t1\t1\t1\t1\t3\t3\t10\t2\t2\t99\toff image\n\
             5\t1\t1\t1\t1\t4\t-5\t-5\t2\t2\t99\toff image\n\
             5\t1\t1\t1\t1\t5\t0\t0\t7\t0\t99\tempty box\n\
             5\t1\t1\t1\t1\t6\t0\t0\t-1\t7\t99\tnegative width\n\
             5\t1\t1\t1\t1\t7\tx\t1\t7\t7\t99\tbad coordinate\n\
             5\t1\t1\t1\t1\t8\t2147483648\t1\t7\t7\t99\toverflow coordinate\n\
             5\t1\t1\t1\t1\t9\t1\t1\t7\t7\tNaN\tbad confidence\n\
             5\t1\t1\t1\t1\t10\t1\t1\t7\t7\tinf\tbad confidence\n\
             5\t1\t1\t1\t1\t11\t1\t1\t7\t7\t100.1\tbad confidence\n\
             5\t1\t1\t1\t1\t12\t1\t1\t7\t7\t24.9\tlow confidence\n\
             5\t1\t1\t1\t1\t13\t1\t1\t7\t7\t99\t\u{2067}\u{feff}\n\
             5\t1\t1\t1\t1\t14\t1\t1\t7\t7\t99\n\
             5\t2\t1\t1\t1\t15\t1\t1\t7\t7\t90\tunexpected page\n\
             5\t1\t1\t1\t2\t1\t8\t9\t2147483647\t10\t94\t A\t  B \n"
        );
        let lines = decode_tsv(fixture.as_bytes(), 10, 10).unwrap();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].text, "中文");
        assert_eq!(corners(lines[0].rect), (0, 0, 5, 7));
        assert_eq!(lines[1].text, "A B");
        assert_eq!(corners(lines[1].rect), (8, 9, 10, 10));
    }

    #[test]
    fn tsv_rejects_wrong_format_empty_lines_and_budget_overflow() {
        assert!(decode_tsv(b"plain OCR is not TSV", 10, 10).is_err());
        assert!(decode_tsv(&[0xff], 10, 10).is_err());
        assert!(decode_tsv(TSV_HEADER.as_bytes(), 10, 10).is_err());
        assert!(decode_tsv(TSV_HEADER.as_bytes(), 0, 10).is_err());
        assert!(decode_tsv(&vec![b'x'; MAX_TSV_BYTES + 1], 10, 10).is_err());
        let too_many_rows = format!("{TSV_HEADER}\n{}", "junk\n".repeat(MAX_TSV_ROWS + 1));
        assert!(decode_tsv(too_many_rows.as_bytes(), 10, 10).is_err());
        let mut too_many_lines = format!("{TSV_HEADER}\n");
        for i in 1..=MAX_POSITIONED_LINES + 1 {
            too_many_lines.push_str(&format!("5\t1\t1\t1\t{i}\t1\t1\t1\t1\t1\t90\tword\n"));
        }
        assert!(decode_tsv(too_many_lines.as_bytes(), 10, 10).is_err());
        let mut too_many_words = format!("{TSV_HEADER}\n");
        for i in 1..=MAX_TSV_WORDS + 1 {
            too_many_words.push_str(&format!("5\t1\t1\t1\t1\t{i}\t1\t1\t1\t1\t90\tx\n"));
        }
        assert!(decode_tsv(too_many_words.as_bytes(), 10, 10).is_err());
        let mut too_many_chars = format!("{TSV_HEADER}\n");
        let word = "字".repeat(MAX_WORD_CHARS);
        for i in 1..=MAX_OUTPUT_CHARS / MAX_WORD_CHARS + 1 {
            too_many_chars.push_str(&format!("5\t1\t1\t1\t1\t{i}\t1\t1\t1\t1\t90\t{word}\n"));
        }
        assert!(decode_tsv(too_many_chars.as_bytes(), 10, 10).is_err());
    }

    #[test]
    #[ignore = "requires the trusted Windows Tesseract install and Chinese + English model data"]
    fn offline_engine_reads_synthetic_ascii_pixels() {
        let glyphs: [&[&str]; 8] = [
            &[
                "10001", "11001", "10101", "10011", "10001", "10001", "10001",
            ], // N
            &[
                "11111", "00100", "00100", "00100", "00100", "00100", "11111",
            ], // I
            &[
                "01110", "10001", "10001", "10001", "10001", "10001", "01110",
            ], // O
            &[
                "00000", "00000", "00000", "00000", "00000", "00000", "00000",
            ], // space
            &[
                "11111", "00100", "00100", "00100", "00100", "00100", "00100",
            ], // T
            &[
                "11111", "10000", "10000", "11110", "10000", "10000", "11111",
            ], // E
            &[
                "01111", "10000", "10000", "01110", "00001", "00001", "11110",
            ], // S
            &[
                "11111", "00100", "00100", "00100", "00100", "00100", "00100",
            ], // T
        ];
        let (w, h, zoom) = (385usize, 91usize, 7usize);
        let mut bgra = vec![255u8; w * h * 4];
        for (letter, glyph) in glyphs.iter().enumerate() {
            let ox = 28 + letter * (6 * zoom);
            for (glyph_y, line) in glyph.iter().enumerate() {
                for (glyph_x, pixel) in line.bytes().enumerate() {
                    if pixel != b'1' {
                        continue;
                    }
                    for yy in 0..zoom {
                        for xx in 0..zoom {
                            let x = ox + glyph_x * zoom + xx;
                            let y = 21 + glyph_y * zoom + yy;
                            let i = (y * w + x) * 4;
                            bgra[i..i + 3].fill(0);
                        }
                    }
                }
            }
        }
        let text = recognize_bgra(w as u32, h as u32, &bgra, DEFAULT_LANGUAGES)
            .expect("local OCR must accept the synthetic bitmap");
        assert!(text.to_ascii_uppercase().contains("TEST"));

        let lines = recognize_bgra_lines(w as u32, h as u32, &bgra, DEFAULT_LANGUAGES)
            .expect("local OCR must emit positioned TSV for the same synthetic bitmap");
        assert_eq!(lines.len(), 1);
        assert!(lines[0].text.to_ascii_uppercase().contains("TEST"));
        let (left, top, right, bottom) = corners(lines[0].rect);
        assert!((20..46).contains(&left) && (13..35).contains(&top));
        assert!((340..380).contains(&right) && (60..81).contains(&bottom));
    }
}
