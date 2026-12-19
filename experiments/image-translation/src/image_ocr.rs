//! Local OCR transport. Never stores or sends the user's image.
use serde::Serialize;
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

const MAX_BYTES: usize = 12 * 1024 * 1024;
const MAX_SIDE: u32 = 4096;
const MAX_PIXELS: u64 = 12_000_000;
const MAX_TSV: usize = 1024 * 1024;
const MAX_REGIONS: usize = 120;
const MAX_LINE_CHARS: usize = 1000;
const OCR_TIMEOUT: Duration = Duration::from_secs(18);
static OCR_BUSY: AtomicBool = AtomicBool::new(false);

struct OcrLease;
impl Drop for OcrLease {
    fn drop(&mut self) { OCR_BUSY.store(false, Ordering::Release); }
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OcrRegion {
    id: u32,
    text: String,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

pub async fn recognize_png(png: Vec<u8>) -> Result<Vec<OcrRegion>, String> {
    let dims = png_dimensions(&png)?;
    OCR_BUSY.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
        .map_err(|_| "OCR đang đọc một ảnh khác.".to_string())?;
    let lease = OcrLease;
    tokio::task::spawn_blocking(move || {
        let _lease = lease;
        recognize_blocking(png, dims)
    })
        .await
        .map_err(|_| "OCR không thể hoàn tất.".to_string())?
}

fn png_dimensions(png: &[u8]) -> Result<(u32, u32), String> {
    const SIG: &[u8] = b"\x89PNG\r\n\x1a\n";
    let invalid = || "Ảnh PNG không hợp lệ.".to_string();
    if png.len() > MAX_BYTES {
        return Err("Ảnh PNG vượt giới hạn 12 MiB.".into());
    }
    if !png.starts_with(SIG) {
        return Err(invalid());
    }
    let mut offset = SIG.len();
    let mut dims = None;
    let mut seen_data = false;
    let mut finished_data = false;
    let mut seen_palette = false;
    let mut color = 0;
    while offset < png.len() {
        let head = png.get(offset..offset + 8).ok_or_else(invalid)?;
        let len = u32::from_be_bytes(head[..4].try_into().unwrap()) as usize;
        let kind = &head[4..];
        if !kind.iter().all(u8::is_ascii_alphabetic) || kind[2].is_ascii_lowercase() {
            return Err(invalid());
        }
        let start = offset + 8;
        let end = start.checked_add(len).ok_or_else(invalid)?;
        offset = end.checked_add(4).ok_or_else(invalid)?;
        if offset > png.len() {
            return Err(invalid());
        }
        let data = &png[start..end];
        if dims.is_none() && kind != b"IHDR" {
            return Err(invalid());
        }
        if seen_data && kind != b"IDAT" {
            finished_data = true;
        }
        match kind {
            b"IHDR" if dims.is_none() && len == 13 => {
                let w = u32::from_be_bytes(data[0..4].try_into().unwrap());
                let h = u32::from_be_bytes(data[4..8].try_into().unwrap());
                if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE
                    || u64::from(w) * u64::from(h) > MAX_PIXELS {
                    return Err("Ảnh quá lớn hoặc có kích thước không hợp lệ.".into());
                }
                color = data[9];
                let valid_depth = match color {
                    0 => matches!(data[8], 1 | 2 | 4 | 8 | 16),
                    3 => matches!(data[8], 1 | 2 | 4 | 8),
                    2 | 4 | 6 => matches!(data[8], 8 | 16),
                    _ => false,
                };
                if !valid_depth || data[10] != 0 || data[11] != 0 || data[12] > 1 {
                    return Err(invalid());
                }
                dims = Some((w, h));
            }
            b"PLTE" if !seen_data && !seen_palette && color != 0 && color != 4
                && len > 0 && len <= 768 && len % 3 == 0 => {
                seen_palette = true;
            }
            b"IDAT" if !finished_data && (color != 3 || seen_palette) => {
                seen_data |= len > 0;
            }
            b"IEND" if len == 0 && seen_data && offset == png.len() => {
                return dims.ok_or_else(invalid);
            }
            b"acTL" | b"fcTL" | b"fdAT" => return Err("Không hỗ trợ ảnh PNG động.".into()),
            b"IHDR" | b"PLTE" | b"IDAT" | b"IEND" => return Err(invalid()),
            _ if kind[0].is_ascii_uppercase() => return Err(invalid()),
            _ => {} // libpng additionally validates CRC and compressed pixel data.
        }
    }
    Err(invalid())
}

fn runtime() -> Result<(PathBuf, PathBuf, &'static str), String> {
    if !cfg!(windows) {
        return Err("Bản OCR này chỉ hỗ trợ Windows.".into());
    }
    let install = Path::new(r"C:\Program Files\Tesseract-OCR");
    let exe = install.join("tesseract.exe");
    if !exe.is_file() {
        return Err("Chưa tìm thấy Tesseract trong thư mục cài đặt chuẩn.".into());
    }
    fn language_set(dir: &Path) -> Option<&'static str> {
        let pack = |name: &str| dir.join(format!("{name}.traineddata")).is_file();
        if pack("chi_sim") && pack("vie") {
            Some(if pack("eng") { "chi_sim+vie+eng" } else { "chi_sim+vie" })
        } else { None }
    }
    let beside_exe = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("ocr-models")));
    for dir in [
        beside_exe.unwrap_or_else(|| install.join("tessdata")),
        install.join("tessdata"),

    ] {
        if let Some(languages) = language_set(&dir) {
            return Ok((exe, dir, languages));
        }
    }
    Err("Thiếu dữ liệu OCR tiếng Trung (chi_sim) và tiếng Việt (vie) của Tesseract.".into())
}

fn recognize_blocking(png: Vec<u8>, dims: (u32, u32)) -> Result<Vec<OcrRegion>, String> {
    let (exe, tessdata, languages) = runtime()?;
    let mut command = Command::new(&exe);
    command.args(["stdin", "stdout", "--tessdata-dir"])
        .arg(tessdata)
        .args(["-l", languages, "--psm", "11", "-c", "tessedit_create_tsv=1"])
        .current_dir(exe.parent().unwrap())
        .env_remove("TESSDATA_PREFIX")
        .env_remove("OMP_THREAD_LIMIT")
        .env("OMP_THREAD_LIMIT", "2")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = command.spawn()
        .map_err(|_| "Không khởi động được Tesseract.".to_string())?;
    let deadline = Instant::now() + OCR_TIMEOUT;
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let cleanup = |child: &mut std::process::Child| {
        let _ = child.kill();
        let _ = child.wait();
    };
    let write = thread::Builder::new().spawn(move || stdin.write_all(&png))
        .map_err(|_| { cleanup(&mut child); "Không gửi được ảnh tới OCR.".to_string() })?;
    let read = thread::Builder::new().spawn(move || {
        let mut data = Vec::new();
        stdout.take((MAX_TSV + 1) as u64).read_to_end(&mut data)?;
        Ok::<_, std::io::Error>(data)
    }).map_err(|_| { cleanup(&mut child); "Không đọc được kết quả OCR.".to_string() })?;

    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
            Ok(None) => {
                cleanup(&mut child);
                return Err("OCR quá thời gian xử lý.".into());
            }
            Err(_) => {
                cleanup(&mut child);
                return Err("Không theo dõi được tiến trình OCR.".into());
            }
        }
    };
    let write_ok = matches!(write.join(), Ok(Ok(())));
    let data = read.join().ok().and_then(Result::ok)
        .ok_or_else(|| "Không đọc được kết quả OCR.".to_string())?;
    if data.len() > MAX_TSV { return Err("Ảnh có quá nhiều chữ để xử lý an toàn.".into()); }
    if !status.success() || !write_ok {
        return Err("OCR không đọc được ảnh PNG này.".into());
    }
    let tsv = std::str::from_utf8(&data).map_err(|_| "Kết quả OCR không hợp lệ.".to_string())?;
    parse_tsv(tsv, dims)
}

#[derive(Debug)]
struct Line {
    key: [u32; 4],
    text: String,
    x: u32,
    y: u32,
    right: u32,
    bottom: u32,
}

fn parse_tsv(tsv: &str, (image_w, image_h): (u32, u32)) -> Result<Vec<OcrRegion>, String> {
    let mut rows = tsv.lines();
    if rows.next() != Some("level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext") {
        return Err("Kết quả OCR không đúng định dạng.".into());
    }
    let mut lines: Vec<Line> = Vec::new();
    for row in rows {
        let col: Vec<_> = row.splitn(12, '\t').collect();
        if col.len() != 12 || col[0] != "5" { continue; }
        let ints: Option<Vec<u32>> = col[1..10].iter().map(|v| v.parse().ok()).collect();
        let Some(bits) = ints else { continue };
        let key = [bits[0], bits[1], bits[2], bits[3]];
        let (x, y, w, h) = (bits[5], bits[6], bits[7], bits[8]);
        let Ok(confidence) = col[10].parse::<f32>() else { continue };
        let word = col[11].trim();
        if !confidence.is_finite() || !(45.0..=100.0).contains(&confidence)
            || word.is_empty() || word.chars().count() > MAX_LINE_CHARS
            || word.chars().any(char::is_control)
            || x >= image_w || y >= image_h || w == 0 || h == 0 {
            continue;
        }
        let right = x.saturating_add(w).min(image_w);
        let bottom = y.saturating_add(h).min(image_h);
        match lines.iter_mut().find(|line| line.key == key) {
            Some(line) => {
                let sep = need_space(&line.text, word);
                if line.text.chars().count() + word.chars().count() + usize::from(sep) > MAX_LINE_CHARS {
                    return Err("Một dòng chữ trong ảnh quá dài.".into());
                }
                if sep { line.text.push(' '); }
                line.text.push_str(word);
                line.x = line.x.min(x);
                line.y = line.y.min(y);
                line.right = line.right.max(right);
                line.bottom = line.bottom.max(bottom);
            }
            None => {
                if lines.len() >= MAX_REGIONS {
                    return Err("Ảnh có quá nhiều vùng chữ; hãy thử cắt ảnh nhỏ hơn.".into());
                }
                lines.push(Line { key, text: word.into(), x, y, right, bottom });
            }
        }
    }
    Ok(lines.into_iter().filter(|line| line.text.chars().any(char::is_alphabetic)).enumerate().map(|(i, line)| OcrRegion {
        id: (i + 1) as u32,
        text: line.text,
        x: line.x,
        y: line.y,
        width: line.right - line.x,
        height: line.bottom - line.y,
    }).collect())
}

fn cjk(c: char) -> bool {
    matches!(c, '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{f900}'..='\u{faff}'
        | '\u{20000}'..='\u{323af}')
}

fn need_space(text: &str, next: &str) -> bool {
    let last = text.chars().next_back().unwrap();
    let first = next.chars().next().unwrap();
    !(cjk(last) && cjk(first)
        || ",.!?:;%)]}、。，！？：；）】』」…".contains(first)
        || "([（【『「".contains(last))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_stub(w: u32, h: u32) -> Vec<u8> {
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut hdata = w.to_be_bytes().to_vec();
        hdata.extend(h.to_be_bytes());
        hdata.extend([8, 6, 0, 0, 0]);
        for (tag, data) in [(b"IHDR", &hdata[..]), (b"IDAT", &[1][..]), (b"IEND", &[][..])] {
            out.extend((data.len() as u32).to_be_bytes());
            out.extend(tag);
            out.extend(data);
            out.extend([0; 4]); // structural test only, CRC checked by decoder.
        }
        out
    }

    #[test]
    fn checks_png_bounds_and_complete_chunk_stream() {
        let png = png_stub(800, 600);
        assert_eq!(png_dimensions(&png).unwrap(), (800, 600));
        assert!(png_dimensions(&png[..png.len() - 1]).is_err());
        assert!(png_dimensions(&png_stub(0, 20)).is_err());
        assert!(png_dimensions(&png_stub(4096, 4096)).is_err());
        let mut trailing = png.clone(); trailing.push(0);
        assert!(png_dimensions(&trailing).is_err());
        assert!(png_dimensions(b"\xff\xd8").is_err());
    }

    #[test]
    fn joins_lines_and_cjk_words_and_clamps_to_image() {
        let tsv = concat!(
            "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext\r\n",
            "5\t1\t1\t1\t1\t1\t10\t12\t20\t8\t94.9\t明\r\n",
            "5\t1\t1\t1\t1\t2\t32\t11\t20\t10\t91.0\t天\r\n",
            "5\t1\t1\t1\t1\t3\t53\t12\t20\t8\t93.9\t见\r\n",
            "5\t1\t1\t1\t1\t4\t75\t12\t3\t8\t96.0\t!\r\n",
            "5\t1\t1\t1\t2\t1\t10\t32\t28\t8\t88.4\tHello\r\n",
            "5\t1\t1\t1\t2\t2\t40\t33\t90\t10\t90.8\tworld\r\n",
            "5\t1\t1\t1\t2\t3\t100\t33\t2\t8\t99.0\toutside\r\n",
            "5\t1\t1\t1\t2\t4\t2\t34\t1\t3\t-1\treject\r\n"
        );
        let got = parse_tsv(tsv, (90, 40)).unwrap();
        assert_eq!(got, vec![
            OcrRegion {id:1,text:"明天见!".into(),x:10,y:11,width:68,height:10},
            OcrRegion {id:2,text:"Hello world".into(),x:10,y:32,width:80,height:8},
        ]);
    }

    #[test]
    fn rejects_non_tsv() { assert!(parse_tsv("garbage", (5, 5)).is_err()); }
}
