//! One-shot screen OCR image viewer: selected pixels stay local and in RAM.

use crate::screen_image_viewer::{self as viewer, OverlayLabel};
use crate::settings::AppSettings;
use crate::{capture_select, message, rail, screen_ocr, settings_current, translator};
use std::{
    cell::{Cell, RefCell},
    future::{poll_fn, Future},
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc, Arc,
    },
    task::Poll,
    time::Duration,
};
use windows_sys::Win32::Foundation::RECT;

struct Job {
    id: u64,
    width: u32,
    height: u32,
    bgra: Arc<Vec<u8>>,
    settings: AppSettings,
    ocr_language: &'static str,
}

type Reply = Result<(Vec<OverlayLabel>, usize), String>;

struct Running {
    id: u64,
    receiver: mpsc::Receiver<Reply>,
}

#[derive(Default)]
struct Flow {
    running: Option<Running>,
    queued: Option<Job>,
}

#[cfg(feature = "public-prototype")]
impl Flow {
    fn discard_queued_and_has_active_work(&mut self, id: u64) -> bool {
        let queued = self.queued.take().is_some_and(|job| job.id == id);
        // Keep the slot occupied until the worker notices cancellation and
        // drains. A fast OCR off/on must not start a second native worker.
        queued || self.running.as_ref().is_some_and(|job| job.id == id)
    }
}

// Keep one request/worker active and one newest selection queued. Never OCR
// repeatedly, retain multiple windows of pixels, or resend automatically.
const MAX_REGIONS: usize = 96;
const MAX_TEXT: usize = 12_000;
const REQUEST_CANCEL_POLL: Duration = Duration::from_millis(100);
const CANCELLED: &str = "Đã hủy lần chụp cũ.";
#[cfg(not(feature = "public-prototype"))]
const UNCONFIGURED: &str = "Chưa cấu hình dịch trực tuyến. Ảnh gốc không thay đổi.";
static GENERATION: AtomicU64 = AtomicU64::new(0);
thread_local! {
    static FLOW: RefCell<Flow> = RefCell::new(Flow::default());
    static SELECTING: Cell<bool> = const { Cell::new(false) };
}

pub fn is_selecting() -> bool {
    SELECTING.with(Cell::get)
}

fn generation() -> u64 {
    GENERATION.load(Ordering::Acquire)
}

fn advance() -> u64 {
    GENERATION.fetch_add(1, Ordering::AcqRel).wrapping_add(1)
}

pub fn open() {
    if is_selecting() || crate::STOPPING.with(Cell::get) {
        return;
    }
    let settings = settings_current();
    #[cfg(feature = "public-prototype")]
    if let Some(issue) = translator::configuration_issue() {
        message(issue);
        return;
    }
    // The nested modal pumps messages: reject repeat capture and pause rail ticking.
    // On cancel leave the current viewer, OCR worker, geometry and generation intact.
    SELECTING.with(|state| state.set(true));
    let choice = crate::ocr_language_chooser::choose(crate::CONTROLLER.with(Cell::get));
    SELECTING.with(|state| state.set(false));
    if crate::STOPPING.with(Cell::get) { return; }
    let ocr_language = match choice {
        Ok(Some(lang)) => lang,
        Ok(None) => return,
        Err(error) => { message(&error); return; }
    };
    if let Err(error) = screen_ocr::preflight(ocr_language) {
        message(&error);
        return;
    }
    let id = advance();
    FLOW.with(|state| {
        state.borrow_mut().queued.take();
    });
    SELECTING.with(|v| v.set(true));
    viewer::dismiss();
    rail::suspend_for_capture();
    let captured = match crate::hide_panels_for_capture() {
        Ok(hidden) => {
            let result = capture_select::pick_region();
            // The picker is destroyed before BitBlt; hidden panels are restored afterward.
            drop(hidden);
            result
        }
        Err(error) => Err(error),
    };
    if !crate::STOPPING.with(Cell::get) {
        rail::resume_after_capture();
    }
    SELECTING.with(|v| v.set(false));
    if generation() != id {
        return;
    }
    let capture_select::CapturedRegion {
        rect,
        width,
        height,
        bgra,
    } = match captured {
        Ok(Some(frame)) => frame,
        Ok(None) => return,
        Err(error) => {
            message(&error);
            return;
        }
    };
    // No copy: viewer and worker share ownership of exactly the selected pixel buffer.
    let bgra = Arc::new(bgra);
    if let Err(error) =
        viewer::show_loading(id, rect, width, height, bgra.clone(), cancel_from_viewer)
    {
        if generation() == id {
            message(&error);
        }
        return;
    }
    if generation() != id || !viewer::is_visible(id) {
        return;
    }
    #[cfg(not(feature = "public-prototype"))]
    if !configured(&settings) {
        viewer::show_error(id, UNCONFIGURED);
        return;
    }
    FLOW.with(|state| {
        state.borrow_mut().queued = Some(Job {
            id,
            width,
            height,
            bgra,
            settings,
            ocr_language,
        });
    });
    tick();
}

#[cfg(not(feature = "public-prototype"))]
fn configured(settings: &AppSettings) -> bool {
    [
        &settings.api_base_url,
        &settings.api_model,
        &settings.api_key,
    ]
    .into_iter()
    .all(|value| !value.trim().is_empty())
}

fn invalidate(id: u64) -> bool {
    GENERATION
        .compare_exchange(id, id.wrapping_add(1), Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
}

/// Invoked synchronously after the visible viewer is explicitly closed by the user.
/// A stale close handler cannot affect a more recent selection.
fn cancel_from_viewer(id: u64) {
    if invalidate(id) {
        FLOW.with(|state| {
            let mut state = state.borrow_mut();
            if state.queued.as_ref().is_some_and(|job| job.id == id) {
                state.queued.take();
            }
        });
    }
}

/// Settings turning OCR off must not dismiss an existing image viewer.
#[cfg(feature = "public-prototype")]
pub(crate) fn disable_from_settings() {
    let id = generation();
    let pending = FLOW.with(|slot| slot.borrow_mut().discard_queued_and_has_active_work(id));
    if (pending || is_selecting()) && invalidate(id) && pending {
        // If the visible result is still loading, show its original pixels with
        // a clear cancellation status. Completed results are not touched.
        viewer::show_error(id, "Đã tắt OCR; ảnh gốc vẫn mở.");
    }
}

pub fn stop() {
    advance();
    FLOW.with(|state| {
        *state.borrow_mut() = Flow::default();
    });
    viewer::dismiss();
}

pub fn tick() {
    if is_selecting() || crate::STOPPING.with(Cell::get) {
        return;
    }
    let finished = FLOW.with(|state| {
        let mut state = state.borrow_mut();
        let active = state.running.as_ref()?;
        let reply = match active.receiver.try_recv() {
            Ok(reply) => reply,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => Err("Tác vụ OCR đã dừng.".into()),
        };
        let result = (active.id, reply);
        state.running = None;
        Some(result)
    });

    let current = generation();
    if !viewer::is_visible(current) {
        // Also cancel if the HWND was destroyed independently, for example at shutdown.
        let pending = FLOW.with(|state| {
            let state = state.borrow();
            state.queued.as_ref().is_some_and(|job| job.id == current)
                || state.running.as_ref().is_some_and(|job| job.id == current)
        });
        if pending {
            cancel_from_viewer(current);
        }
        return;
    }
    if let Some((id, reply)) = finished {
        if id == current {
            match reply {
                Ok((labels, omitted)) => viewer::show_labels(id, labels, omitted),
                Err(error) => viewer::show_error(id, &error),
            }
        }
    }

    let next = FLOW.with(|state| {
        let mut state = state.borrow_mut();
        if state.running.is_none() {
            state.queued.take()
        } else {
            None
        }
    });
    let Some(job) = next else { return };
    let id = job.id;
    if generation() != id || !viewer::is_visible(id) {
        return;
    }
    let (sender, receiver) = mpsc::channel();
    match std::thread::Builder::new()
        .name("nio-screen-image-ocr".into())
        .spawn(move || {
            let _ = sender.send(run(job));
        }) {
        Ok(_) => FLOW.with(|state| state.borrow_mut().running = Some(Running { id, receiver })),
        Err(_) => viewer::show_error(id, "Không khởi động được bộ nhận dạng chữ."),
    }
}

struct LocalRegion {
    id: u32,
    rect: RECT,
    text: String,
}

fn keep_original(text: &str, target: &str) -> bool {
    if !text.chars().any(char::is_alphabetic) {
        return true; // Do not send or paint over standalone numerals/symbols.
    }
    let target = target.trim();
    let vi = target.eq_ignore_ascii_case("vietnamese")
        || target.to_lowercase() == "tiếng việt"
        || target
            .split(['-', '_'])
            .next()
            .is_some_and(|base| base.eq_ignore_ascii_case("vi"));
    if !vi {
        return false;
    }
    // Conservative shortcut, not language identification: ordinary é, ô, â,
    // ê, etc. alone also occur in other languages. Keep foreign/mixed scripts
    // and unaccented ambiguous text eligible for the provider's language logic.
    let lower = || text.chars().flat_map(char::to_lowercase);
    lower().all(|c| {
        !c.is_alphabetic()
            || c.is_ascii()
            || matches!(
                c,
                'à' | 'á'
                    | 'â'
                    | 'ã'
                    | 'ă'
                    | 'đ'
                    | 'è'
                    | 'é'
                    | 'ê'
                    | 'ì'
                    | 'í'
                    | 'ò'
                    | 'ó'
                    | 'ô'
                    | 'õ'
                    | 'ơ'
                    | 'ù'
                    | 'ú'
                    | 'ư'
                    | 'ý'
                    | '\u{1EA0}'..='\u{1EF9}'
            )
    }) && lower().any(|c| {
        matches!(
            c,
            'ơ' | 'ư' | '\u{031b}' | '\u{0309}' | '\u{1EA0}'..='\u{1EF9}'
        )
    })
}

fn prepare_regions(
    lines: Vec<screen_ocr::OcrLine>,
    width: u32,
    height: u32,
    target: &str,
) -> Result<(Vec<LocalRegion>, usize), String> {
    let (width, height) = (
        width.min(i32::MAX as u32) as i32,
        height.min(i32::MAX as u32) as i32,
    );
    let mut regions = Vec::with_capacity(lines.len().min(MAX_REGIONS));
    let mut omitted = 0;
    let mut chars = 0;
    let mut unchanged = 0;
    for line in lines {
        let rect = RECT {
            left: line.rect.left.clamp(0, width),
            top: line.rect.top.clamp(0, height),
            right: line.rect.right.clamp(0, width),
            bottom: line.rect.bottom.clamp(0, height),
        };
        let text = line.text.trim();
        let count = text.chars().count();
        if rect.left >= rect.right
            || rect.top >= rect.bottom
            || text.is_empty()
            || text
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
        {
            omitted += 1;
            continue;
        }
        if keep_original(text, target) {
            unchanged += 1;
            continue;
        }
        if regions.len() == MAX_REGIONS || count > MAX_TEXT - chars {
            omitted += 1;
            continue;
        }
        let id = regions.len() as u32;
        regions.push(LocalRegion {
            id,
            rect,
            text: text.to_owned(),
        });
        chars += count;
    }
    if regions.is_empty() && unchanged == 0 {
        return Err(
            "Không tìm thấy dòng chữ rõ trong ảnh. Hãy khoanh sát phần chữ rồi thử lại.".into(),
        );
    }
    Ok((regions, omitted))
}

fn build_labels(
    regions: Vec<LocalRegion>,
    translations: Vec<translator::RegionTranslation>,
) -> Result<Vec<OverlayLabel>, String> {
    if regions.len() != translations.len() {
        return Err("Dịch vụ không trả bản dịch đúng theo từng vùng chữ.".into());
    }
    let mut labels = Vec::new();
    for (local, translated) in regions.into_iter().zip(translations) {
        let text = translated.text.trim();
        if local.id != translated.id || text.is_empty() {
            return Err("Dịch vụ không trả bản dịch đúng theo từng vùng chữ.".into());
        }
        if !local.text.split_whitespace().eq(text.split_whitespace()) {
            // Already-target text was returned unchanged: keep those original pixels.
            labels.push(OverlayLabel {
                rect: local.rect,
                text: text.to_owned(),
            });
        }
    }
    Ok(labels)
}

fn run(job: Job) -> Reply {
    let Job {
        id,
        width,
        height,
        bgra,
        settings,
        ocr_language,
    } = job;
    if generation() != id {
        return Err(CANCELLED.into());
    }
    let raw = screen_ocr::recognize_bgra_lines(
        width,
        height,
        bgra.as_slice(),
        ocr_language,
    );
    drop(bgra); // The network stage cannot access pixels; only the viewer retains them.
    if generation() != id {
        return Err(CANCELLED.into());
    }
    let (regions, omitted) = prepare_regions(raw?, width, height, "vi")?;
    if regions.is_empty() {
        return Ok((Vec::new(), omitted));
    }
    let input: Vec<_> = regions
        .iter()
        .map(|item| translator::RegionInput {
            id: item.id,
            text: &item.text,
        })
        .collect();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| "Không khởi động được bộ dịch.".to_owned())?;
    let translated = runtime.block_on(while_current(
        &GENERATION,
        id,
        translator::translate_regions(&settings, &input, Some("vi")),
    ));
    if generation() != id {
        return Err(CANCELLED.into());
    }
    Ok((
        build_labels(regions, translated.ok_or_else(|| CANCELLED.to_owned())??)?,
        omitted,
    ))
}

/// Check cancellation before first poll (before contacting provider). While a
/// request is pending, abandon it promptly instead of blocking the newest
/// selection for a full network timeout. Bytes already sent cannot be recalled.
async fn while_current<F: Future>(
    generation: &AtomicU64,
    id: u64,
    request: F,
) -> Option<F::Output> {
    let mut request = std::pin::pin!(request);
    let mut pulse = tokio::time::interval(REQUEST_CANCEL_POLL);
    pulse.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    poll_fn(|cx| {
        if generation.load(Ordering::Acquire) != id {
            return Poll::Ready(None);
        }
        if let Poll::Ready(reply) = request.as_mut().poll(cx) {
            return Poll::Ready(Some(reply));
        }
        while pulse.poll_tick(cx).is_ready() {}
        Poll::Pending
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(rect: (i32, i32, i32, i32), text: &str) -> screen_ocr::OcrLine {
        screen_ocr::OcrLine {
            rect: RECT {
                left: rect.0,
                top: rect.1,
                right: rect.2,
                bottom: rect.3,
            },
            text: text.to_owned(),
        }
    }

    #[cfg(feature = "public-prototype")]
    #[test]
    fn settings_disable_discards_queue_and_retains_running_worker_slot() {
        let mut flow = Flow::default();
        assert!(!flow.discard_queued_and_has_active_work(12)); // completed photo is untouched

        let (_tx, receiver) = mpsc::channel();
        flow.running = Some(Running { id: 11, receiver });
        assert!(!flow.discard_queued_and_has_active_work(12)); // stale worker cannot repaint newest
        flow.queued = Some(Job {
            id: 12,
            width: 4,
            height: 4,
            bgra: Arc::new(vec![0; 4 * 4 * 4]),
            settings: AppSettings::default(),
            ocr_language: "eng",
        });
        assert!(flow.discard_queued_and_has_active_work(12));
        assert!(flow.queued.is_none());
        assert_eq!(flow.running.as_ref().map(|r| r.id), Some(11));
        assert!(flow.discard_queued_and_has_active_work(11));
        assert!(flow.running.is_some()); // prevents overlapping worker until cancellation drains
    }

    #[test]
    fn prepare_regions_only_keeps_valid_local_geometry_and_limits_batch() {
        let mut lines = vec![
            line((-8, 3, 30, 12), "  你好  "),
            line((90, 24, 108, 55), "Bonjour"),
            line((5, 18, 7, 13), "bad reversed box"),
            line((4, 9, 6, 20), "bad\u{1b}control"),
            line((101, 24, 108, 55), "outside"),
        ];
        lines.extend((0..MAX_REGIONS).map(|_| line((20, 5, 25, 8), "a")));
        let (regions, omitted) = prepare_regions(lines, 100, 50, "vi").expect("valid lines");
        assert_eq!(regions.len(), MAX_REGIONS);
        assert_eq!(omitted, 5);
        assert_eq!(regions[0].text, "你好");
        assert_eq!((regions[0].rect.left, regions[0].rect.top), (0, 3));
        assert_eq!((regions[1].rect.right, regions[1].rect.bottom), (100, 50));
        assert_eq!(regions.last().unwrap().id, (MAX_REGIONS - 1) as u32);
    }

    #[test]
    fn leaves_vietnamese_and_number_regions_in_the_original_for_target_vi() {
        let input = || {
            vec![
                line((0, 1, 14, 8), "Tiếng Việt sẵn rồi"),
                line((0, 10, 14, 18), "42 / 100"),
                line((0, 20, 14, 28), "café crème"),
                line((0, 30, 14, 38), "你好 tiếng Việt"),
                line((0, 40, 14, 48), "Xin chao"),
            ]
        };
        let (regions, omitted) = prepare_regions(input(), 20, 60, "vi-VN").unwrap();
        assert_eq!(omitted, 0);
        assert_eq!(
            regions
                .iter()
                .map(|item| item.text.as_str())
                .collect::<Vec<_>>(),
            ["café crème", "你好 tiếng Việt", "Xin chao"]
        );
        let (english_target, _) = prepare_regions(input(), 20, 60, "en").unwrap();
        assert_eq!(english_target[0].text, "Tiếng Việt sẵn rồi");
        let (all_local, _) =
            prepare_regions(vec![line((0, 1, 14, 8), "Tiếng Việt")], 20, 60, "vi").unwrap();
        assert!(all_local.is_empty());
    }

    #[test]
    fn unchanged_target_text_keeps_pixels_and_ids_attach_correct_boxes() {
        let input = || {
            prepare_regions(
                vec![
                    line((0, 1, 14, 18), "Đã là tiếng Việt."),
                    line((11, 2, 19, 20), "你好"),
                ],
                20,
                20,
                "en",
            )
            .unwrap()
            .0
        };
        let result = || {
            vec![
                translator::RegionTranslation {
                    id: 0,
                    text: "Đã là tiếng Việt.".into(),
                },
                translator::RegionTranslation {
                    id: 1,
                    text: "Xin chào!".into(),
                },
            ]
        };
        let labels = build_labels(input(), result()).unwrap();
        assert_eq!(labels.len(), 1);
        assert_eq!(labels[0].rect.left, 11);
        assert_eq!(labels[0].rect.bottom, 20);
        assert_eq!(labels[0].text, "Xin chào!");
        let mut wrong = result();
        wrong.swap(0, 1);
        assert!(build_labels(input(), wrong).is_err());
    }

    #[test]
    fn stale_generation_never_polls_the_request() {
        let generation = AtomicU64::new(12);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let result = runtime.block_on(while_current(&generation, 11, async {
            panic!("request for a stale capture must not be started");
        }));
        assert!(result.is_none());
    }

    #[test]
    fn dropping_viewer_generation_abandons_pending_provider_work() {
        let generation = Arc::new(AtomicU64::new(9));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let cancel = generation.clone();
            let notify = tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(10)).await;
                cancel.store(10, Ordering::Release);
            });
            let result = tokio::time::timeout(
                Duration::from_secs(3),
                while_current(&generation, 9, std::future::pending::<()>()),
            )
            .await
            .expect("cancelled waiting request");
            assert_eq!(result, None);
            notify.await.unwrap();
        });
    }
}
