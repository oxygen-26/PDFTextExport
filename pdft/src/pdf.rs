//! PDF worker thread: open docs, extract text per page (OCR if needed), render previews on demand.
use crate::model::{NormRect, OcrMode, OcrSettings, TextLine, TextSource};
use crate::ocr;
use eframe::egui;
use pdfium_render::prelude::*;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use crate::i18n::{tr, trf};

static PDFIUM_DLL: &[u8] = include_bytes!("../vendor/pdfium.dll");

/// Reference width (px) for text coordinates
const REF_W: i32 = 1000;

pub enum Cmd {
    Open { path: PathBuf, password: Option<String> },
    /// Render a preview; `prefetch` marks neighbours of the visible page (lower priority)
    Render { page: usize, width: u32, prefetch: bool },
    /// Reprocess a page; force_ocr = true forces OCR
    Reprocess { pages: Vec<usize>, force_ocr: bool },
    SetOcr(OcrSettings),
    /// Internal: the OCR thread finished a job
    OcrDone,
}

pub enum Evt {
    Opened { doc_id: u64, path: PathBuf, sizes: Vec<(f32, f32)> },
    NeedPassword { path: PathBuf, wrong: bool },
    Page { doc_id: u64, page: usize, lines: Vec<TextLine>, ocr_lang: Option<String>, note: Option<String> },
    Rendered { doc_id: u64, page: usize, width: u32, image: egui::ColorImage },
    RenderFailed { doc_id: u64, page: usize, width: u32 },
    Finished { doc_id: u64 },
    Error(String),
}

pub struct Worker {
    pub tx: Sender<Cmd>,
    pub rx: Receiver<Evt>,
}

fn bind_pdfium() -> Result<Pdfium, String> {
    let dir = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("PDFT");
    std::fs::create_dir_all(&dir).map_err(|e| trf("无法创建目录 {}: {}", &[&dir.display(), &e]))?;
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for e in entries.flatten() {
            let n = e.file_name();
            let n = n.to_string_lossy();
            if n.starts_with("pdfium-") && n.ends_with(".tmp") {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    let path = dir.join("pdfium-8125.dll");
    // Size first, then compare through a read-only mapping (no 7 MB heap copy on every start)
    let has_valid = |p: &std::path::Path| {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_SHARE_READ (1): no other process can write or replace it while it is mapped
        let Ok(f) = std::fs::OpenOptions::new().read(true).share_mode(1).open(p) else { return false };
        if f.metadata().map(|m| m.len()).ok() != Some(PDFIUM_DLL.len() as u64) {
            return false;
        }
        // SAFETY: read-only view of a file nobody can write while it is open; dropped right here.
        unsafe { memmap2::Mmap::map(&f) }.is_ok_and(|m| m[..] == *PDFIUM_DLL)
    };
    if !has_valid(&path) {
        let tmp = dir.join(format!("pdfium-{}.tmp", std::process::id()));
        std::fs::write(&tmp, PDFIUM_DLL).map_err(|e| trf("无法写出 pdfium 组件: {}", &[&e]))?;
        if std::fs::rename(&tmp, &path).is_err() {
            if has_valid(&path) {
                let _ = std::fs::remove_file(&tmp);
            } else {
                let res = Pdfium::bind_to_library(&tmp)
                    .map(Pdfium::new)
                    .map_err(|e| trf("加载 pdfium 失败: {}", &[&(format!("{:?}", e))]));
                if res.is_err() {
                    let _ = std::fs::remove_file(&tmp);
                }
                return res;
            }
        }
    }
    Pdfium::bind_to_library(&path)
        .map(Pdfium::new)
        .map_err(|e| trf("加载 pdfium 失败: {}", &[&(format!("{:?}", e))]))
}

/// Affine transform from PDF points to reference pixels
struct Affine {
    ox: f32,
    oy: f32,
    xx: f32,
    xy: f32,
    yx: f32,
    yy: f32,
    ref_h: f32,
}

impl Affine {
    fn for_page(page: &PdfPage) -> Option<Affine> {
        let cfg = PdfRenderConfig::new().set_target_width(REF_W);
        let ratio = page.height().value / page.width().value.max(1.0);
        let ref_h = (REF_W as f32 * ratio).round().max(1.0);
        const K: f32 = 10000.0;
        let p0 = page.points_to_pixels(PdfPoints::new(0.0), PdfPoints::new(0.0), &cfg).ok()?;
        let px = page.points_to_pixels(PdfPoints::new(K), PdfPoints::new(0.0), &cfg).ok()?;
        let py = page.points_to_pixels(PdfPoints::new(0.0), PdfPoints::new(K), &cfg).ok()?;
        Some(Affine {
            ox: p0.0 as f32,
            oy: p0.1 as f32,
            xx: (px.0 - p0.0) as f32 / K,
            xy: (px.1 - p0.1) as f32 / K,
            yx: (py.0 - p0.0) as f32 / K,
            yy: (py.1 - p0.1) as f32 / K,
            ref_h,
        })
    }
    fn apply(&self, x: f32, y: f32) -> (f32, f32) {
        (self.ox + self.xx * x + self.yx * y, self.oy + self.xy * x + self.yy * y)
    }
    /// PDF rect -> reference pixel rect (x0, y0, x1, y1)
    fn rect(&self, r: &PdfRect) -> (f32, f32, f32, f32) {
        let (ax, ay) = self.apply(r.left().value, r.top().value);
        let (bx, by) = self.apply(r.right().value, r.bottom().value);
        (ax.min(bx), ay.min(by), ax.max(bx), ay.max(by))
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Dir {
    Unknown,
    Horizontal,
    Vertical,
}

struct LineBuilder {
    text: String,
    rect: Option<(f32, f32, f32, f32)>,
    last: Option<(f32, f32, f32, f32)>,
    char_h: f32,
    dir: Dir,
}

impl LineBuilder {
    fn new() -> Self {
        Self { text: String::new(), rect: None, last: None, char_h: 0.0, dir: Dir::Unknown }
    }
}

fn flush(cur: &mut LineBuilder, out: &mut Vec<TextLine>, aff: &Affine) {
    let text = cur.text.trim().to_string();
    if let (false, Some(r)) = (text.is_empty(), cur.rect) {
        let w = REF_W as f32;
        out.push(TextLine {
            text,
            rect: NormRect {
                x0: (r.0 / w).clamp(0.0, 1.0),
                y0: (r.1 / aff.ref_h).clamp(0.0, 1.0),
                x1: (r.2 / w).clamp(0.0, 1.0),
                y1: (r.3 / aff.ref_h).clamp(0.0, 1.0),
            },
            source: TextSource::Native,
        });
    }
    *cur = LineBuilder::new();
}

/// Extract native page text grouped by line (or vertical column); split at wide gaps (for tables).
fn extract_native(page: &PdfPage) -> Vec<TextLine> {
    let mut out = Vec::new();
    let Some(aff) = Affine::for_page(page) else { return out };
    let Ok(text) = page.text() else { return out };
    let chars = text.chars();
    let mut cur = LineBuilder::new();
    for ch in chars.iter() {
        let Some(c) = ch.unicode_char() else { continue };
        if c == '\r' || c == '\n' || c == '\u{2}' {
            flush(&mut cur, &mut out, &aff);
            continue;
        }
        if c.is_whitespace() || c == '\0' {
            if !cur.text.is_empty() && !cur.text.ends_with(' ') {
                cur.text.push(' ');
            }
            continue;
        }
        let b = match ch.loose_bounds() {
            Ok(b) => aff.rect(&b),
            Err(_) => {
                cur.text.push(c);
                continue;
            }
        };
        let (bw, bh) = (b.2 - b.0, b.3 - b.1);
        if bw <= 0.01 && bh <= 0.01 {
            cur.text.push(c);
            continue;
        }
        if let (Some(r), Some(last)) = (cur.rect, cur.last) {
            let h = cur.char_h.max(1.0);
            let cy = (b.1 + b.3) / 2.0;
            let cx = (b.0 + b.2) / 2.0;
            let same_row = cy >= r.1 - 0.35 * h && cy <= r.3 + 0.35 * h;
            let gap_x = b.0 - last.2;
            let row_ok = same_row && gap_x > -h * 1.5 && gap_x < h * 2.2;
            let col_w = (last.2 - last.0).max(1.0);
            let same_col = cx >= last.0 - 0.35 * col_w && cx <= last.2 + 0.35 * col_w;
            let gap_y = b.1 - last.3;
            let col_ok = same_col && gap_y > -h * 0.6 && gap_y < h * 1.5;
            let keep = match cur.dir {
                Dir::Horizontal => row_ok,
                Dir::Vertical => col_ok,
                Dir::Unknown => {
                    if row_ok {
                        cur.dir = Dir::Horizontal;
                        true
                    } else if col_ok {
                        cur.dir = Dir::Vertical;
                        true
                    } else {
                        false
                    }
                }
            };
            if !keep {
                flush(&mut cur, &mut out, &aff);
            }
        }
        cur.text.push(c);
        cur.rect = Some(match cur.rect {
            Some(r) => (r.0.min(b.0), r.1.min(b.1), r.2.max(b.2), r.3.max(b.3)),
            None => b,
        });
        cur.char_h = cur.char_h.max(bh.min(bw.max(bh)));
        cur.last = Some(b);
    }
    flush(&mut cur, &mut out, &aff);
    out
}

fn meaningful_chars(lines: &[TextLine]) -> usize {
    lines.iter().map(|l| l.text.chars().filter(|c| c.is_alphanumeric()).count()).sum()
}

/// Pixel size of a page rendered `width` px wide, shrunk to fit `max_h` px tall
/// (the same rounding pdfium-render applies to a target width + maximum height).
fn fit_size(page: &PdfPage, width: i32, max_h: i32) -> (i32, i32) {
    let (pw, ph) = (page.width().value.max(1.0), page.height().value.max(1.0));
    let mut scale = width.max(1) as f32 / pw;
    if ph * scale > max_h as f32 {
        scale = max_h as f32 / ph;
    }
    (((pw * scale).round() as i32).max(1), ((ph * scale).round() as i32).max(1))
}

/// Render a page as 32-bit pixels at exactly `w`×`h` into a caller-owned buffer of rows `stride`
/// bytes apart, so the image is never copied out of a pdfium-owned bitmap.
fn render_into(page: &PdfPage, cfg: PdfRenderConfig, w: i32, h: i32, buf: &mut [u8], stride: usize) -> Result<(), String> {
    let fail = |e: PdfiumError| trf("渲染失败: {}", &[&(format!("{:?}", e))]);
    let cfg = cfg.set_target_width(w).set_target_height(h).set_format(PdfBitmapFormat::BGRA);
    let row = w as usize * 4;
    if stride == row {
        let mut bmp = PdfBitmap::from_bytes(w, h, PdfBitmapFormat::BGRA, buf).map_err(fail)?;
        return page.render_into_bitmap_with_config(&mut bmp, &cfg).map_err(fail);
    }
    // Padded rows (not expected for 32-bit pixels): render tightly packed, then copy row by row
    let mut tmp = vec![0u8; row * h as usize];
    {
        let mut bmp = PdfBitmap::from_bytes(w, h, PdfBitmapFormat::BGRA, &mut tmp).map_err(fail)?;
        page.render_into_bitmap_with_config(&mut bmp, &cfg).map_err(fail)?;
    }
    for (dst, src) in buf.chunks_mut(stride).zip(tmp.chunks_exact(row)) {
        dst[..row].copy_from_slice(src);
    }
    Ok(())
}

/// Render a page for OCR straight into the OCR bitmap (opaque BGRA, pdfium's native layout).
fn render_for_ocr(page: &PdfPage, settings: &OcrSettings) -> Result<ocr::Bitmap, String> {
    let max_dim = ocr::max_image_dimension() as f32;
    let (wpt, hpt) = (page.width().value.max(1.0), page.height().value.max(1.0));
    let scale = (settings.dpi as f32 / 72.0).min(max_dim / wpt).min(max_dim / hpt);
    let width = (wpt * scale).floor().max(16.0) as i32;
    let (w, h) = fit_size(page, width, max_dim as i32);
    let cfg = PdfRenderConfig::new().render_form_data(true);
    ocr::new_bitmap(w as u32, h as u32, |buf, stride| render_into(page, cfg, w, h, buf, stride))
}

/// Combine an OCR result with the page's native text
fn finish_ocr(
    native: Vec<TextLine>,
    res: Result<(Vec<TextLine>, String), String>,
) -> (Vec<TextLine>, Option<String>, Option<String>) {
    match res {
        Ok((lines, lang)) => {
            if lines.is_empty() && !native.is_empty() {
                (native, Some(lang), Some(tr("OCR 未识别到文字，已保留原生文字").into()))
            } else {
                (lines, Some(lang), None)
            }
        }
        Err(e) => (native, None, Some(e)),
    }
}

/// Outcome of the pdfium part of page processing
enum Prepared {
    Done(Vec<TextLine>, Option<String>, Option<String>),
    /// The page needs OCR on this bitmap
    NeedOcr { native: Vec<TextLine>, bmp: ocr::Bitmap },
}

/// Native extraction + (if needed) OCR render. Only this part needs pdfium.
fn prepare_page(doc: &PdfDocument, index: usize, settings: &OcrSettings, force_ocr: bool) -> Prepared {
    let page = match doc.pages().get(index as PdfPageIndex) {
        Ok(p) => p,
        Err(e) => return Prepared::Done(vec![], None, Some(trf("读取页面失败: {}", &[&(format!("{:?}", e))]))),
    };
    let native = if force_ocr { vec![] } else { extract_native(&page) };
    let want_ocr = force_ocr
        || match settings.mode {
            OcrMode::Always => true,
            OcrMode::Never => false,
            OcrMode::Auto => meaningful_chars(&native) < 6,
        };
    if !want_ocr {
        return Prepared::Done(native, None, None);
    }
    match render_for_ocr(&page, settings) {
        Ok(bmp) => Prepared::NeedOcr { native, bmp },
        Err(e) => Prepared::Done(native, None, Some(e)),
    }
}

/// Synchronous full processing of one page (used by tests)
#[allow(dead_code)]
fn process_page(
    doc: &PdfDocument,
    index: usize,
    settings: &OcrSettings,
    force_ocr: bool,
) -> (Vec<TextLine>, Option<String>, Option<String>) {
    match prepare_page(doc, index, settings, force_ocr) {
        Prepared::Done(l, lang, note) => (l, lang, note),
        Prepared::NeedOcr { native, bmp } => finish_ocr(native, ocr::ocr_bitmap(&bmp, &settings.lang)),
    }
}

fn render_page(doc: &PdfDocument, index: usize, width: u32) -> Option<egui::ColorImage> {
    let page = doc.pages().get(index as PdfPageIndex).ok()?;
    let (w, h) = fit_size(&page, width as i32, 8000);
    let cfg = PdfRenderConfig::new()
        // pdfium writes RGBA directly, so pixels map 1:1 onto Color32
        .set_reverse_byte_order(true)
        .render_form_data(true)
        .render_annotations(true);
    // pdfium renders straight into the texture's pixel buffer: one full-size image instead of three
    let mut pixels: Vec<egui::Color32> = bytemuck::zeroed_vec(w as usize * h as usize);
    render_into(&page, cfg, w, h, bytemuck::cast_slice_mut(&mut pixels), w as usize * 4).ok()?;
    // The page is painted on an opaque white background
    for px in &mut pixels {
        *px = egui::Color32::from_rgb(px.r(), px.g(), px.b());
    }
    Some(egui::ColorImage::new([w as usize, h as usize], pixels))
}

fn is_password_error(e: &PdfiumError) -> bool {
    format!("{e:?}").contains("Password")
}

/// Max OCR jobs handed to the OCR thread at once: one recognizing + one ready,
/// so the OCR thread never waits for a render while memory stays bounded.
const OCR_PIPELINE: usize = 2;

struct OcrJob {
    doc_id: u64,
    page: usize,
    native: Vec<TextLine>,
    bmp: ocr::Bitmap,
    lang: String,
}

enum OcrMsg {
    Job(OcrJob),
    /// Forwarded as Evt::Finished once every earlier job is done
    Finished { doc_id: u64 },
    /// A page result produced while OCR jobs were in flight; routed through the OCR
    /// thread so it cannot overtake (and later be overwritten by) an older OCR result
    Forward(Evt),
}

/// OCR runs on its own thread so page previews keep rendering while a page is being recognized.
fn spawn_ocr(evt_tx: Sender<Evt>, done_tx: Sender<Cmd>, ctx: egui::Context) -> Sender<OcrMsg> {
    let (tx, rx) = channel::<OcrMsg>();
    std::thread::Builder::new()
        .name("ocr".into())
        .spawn(move || {
            ocr::init_thread();
            while let Ok(msg) = rx.recv() {
                let evt = match msg {
                    OcrMsg::Job(OcrJob { doc_id, page, native, bmp, lang }) => {
                        let res = ocr::ocr_bitmap(&bmp, &lang);
                        drop(bmp);
                        let _ = done_tx.send(Cmd::OcrDone);
                        let (lines, ocr_lang, note) = finish_ocr(native, res);
                        Evt::Page { doc_id, page, lines, ocr_lang, note }
                    }
                    OcrMsg::Finished { doc_id } => Evt::Finished { doc_id },
                    OcrMsg::Forward(evt) => evt,
                };
                let _ = evt_tx.send(evt);
                ctx.request_repaint();
            }
        })
        .expect(tr("无法启动工作线程"));
    tx
}

struct WorkerState<'a> {
    doc: Option<PdfDocument<'a>>,
    doc_id: u64,
    settings: OcrSettings,
    /// Pages waiting for extraction: (page, force_ocr)
    queue: VecDeque<(usize, bool)>,
    /// Pending preview renders, at most one per page: (page, width, prefetch)
    renders: Vec<(usize, u32, bool)>,
    /// A page that needs OCR but the OCR pipeline is full
    deferred: Option<OcrJob>,
    ocr_inflight: usize,
    announced_finish: bool,
}

impl WorkerState<'_> {
    fn has_work(&self) -> bool {
        !self.renders.is_empty()
            || match &self.deferred {
                Some(_) => self.ocr_inflight < OCR_PIPELINE,
                None => self.doc.is_some() && !self.queue.is_empty(),
            }
    }

    fn add_render(&mut self, page: usize, width: u32, prefetch: bool) {
        if !prefetch {
            // The user moved on: drop requests for pages that are no longer near the view.
            // (The UI forgets its pending entries for those pages too.)
            self.renders.retain(|(p, _, _)| p.abs_diff(page) <= 1);
        }
        // Only the newest size per page matters (zooming sends many)
        self.renders.retain(|(p, _, _)| *p != page);
        self.renders.push((page, width, prefetch));
    }

    /// The next render: the visible page before prefetches, oldest first
    fn take_render(&mut self) -> Option<(usize, u32)> {
        let i = self.renders.iter().position(|r| !r.2).or(if self.renders.is_empty() { None } else { Some(0) })?;
        let (p, w, _) = self.renders.remove(i);
        Some((p, w))
    }
}

pub fn spawn(ctx: egui::Context) -> Worker {
    let (tx, cmd_rx) = channel::<Cmd>();
    let (evt_tx, rx) = channel::<Evt>();
    let done_tx = tx.clone();
    std::thread::Builder::new()
        .name("pdf-worker".into())
        .spawn(move || {
            ocr::init_thread();
            let send = |e: Evt| {
                let _ = evt_tx.send(e);
                ctx.request_repaint();
            };
            let pdfium = match bind_pdfium() {
                Ok(p) => p,
                Err(e) => {
                    send(Evt::Error(e.clone()));
                    while let Ok(cmd) = cmd_rx.recv() {
                        if matches!(cmd, Cmd::Open { .. } | Cmd::Reprocess { .. }) {
                            send(Evt::Error(e.clone()));
                        }
                    }
                    return;
                }
            };
            let ocr_tx = spawn_ocr(evt_tx.clone(), done_tx, ctx.clone());
            let mut st = WorkerState {
                doc: None,
                doc_id: 0,
                settings: OcrSettings::default(),
                queue: VecDeque::new(),
                renders: Vec::new(),
                deferred: None,
                ocr_inflight: 0,
                announced_finish: true,
            };

            loop {
                // Block only when nothing is runnable; then drain every queued command so
                // stale render sizes are coalesced before any work starts.
                let mut cmds = Vec::new();
                if !st.has_work() {
                    if !st.announced_finish && st.queue.is_empty() && st.deferred.is_none() {
                        st.announced_finish = true;
                        let _ = ocr_tx.send(OcrMsg::Finished { doc_id: st.doc_id });
                    }
                    match cmd_rx.recv() {
                        Ok(c) => cmds.push(c),
                        Err(_) => break,
                    }
                }
                loop {
                    match cmd_rx.try_recv() {
                        Ok(c) => cmds.push(c),
                        Err(TryRecvError::Empty) => break,
                        Err(TryRecvError::Disconnected) => return,
                    }
                }
                for cmd in cmds {
                    match cmd {
                        Cmd::Open { path, password } => {
                            match pdfium.load_pdf_from_file(&path, password.as_deref()) {
                                Ok(d) => {
                                    st.queue.clear();
                                    st.renders.clear();
                                    st.deferred = None;
                                    st.doc_id += 1;
                                    let sizes: Vec<(f32, f32)> =
                                        d.pages().iter().map(|p| (p.width().value, p.height().value)).collect();
                                    st.queue.extend((0..sizes.len()).map(|i| (i, false)));
                                    st.announced_finish = false;
                                    send(Evt::Opened { doc_id: st.doc_id, path: path.clone(), sizes });
                                    st.doc = Some(d);
                                }
                                Err(e) if is_password_error(&e) => {
                                    send(Evt::NeedPassword { path, wrong: password.is_some() })
                                }
                                Err(e) => send(Evt::Error(trf("无法打开 PDF：{}", &[&(format!("{:?}", e))]))),
                            }
                        }
                        Cmd::Render { page, width, prefetch } => {
                            if st.doc.is_some() {
                                st.add_render(page, width, prefetch);
                            }
                        }
                        Cmd::Reprocess { pages, force_ocr } => {
                            if st.doc.is_some() {
                                for p in pages {
                                    st.queue.retain(|(q, _)| *q != p);
                                    if st.deferred.as_ref().is_some_and(|j| j.page == p) {
                                        st.deferred = None;
                                    }
                                    st.queue.push_back((p, force_ocr));
                                }
                                st.announced_finish = false;
                            }
                        }
                        Cmd::SetOcr(s) => st.settings = s,
                        Cmd::OcrDone => st.ocr_inflight = st.ocr_inflight.saturating_sub(1),
                    }
                }

                // 1. Previews first: they are what the user is looking at
                if let Some((page, width)) = st.take_render() {
                    match st.doc.as_ref().and_then(|d| render_page(d, page, width)) {
                        Some(image) => send(Evt::Rendered { doc_id: st.doc_id, page, width, image }),
                        None => send(Evt::RenderFailed { doc_id: st.doc_id, page, width }),
                    }
                    continue;
                }

                // 2. Hand a waiting OCR page to the OCR thread once it has room
                if st.deferred.is_some() {
                    if st.ocr_inflight < OCR_PIPELINE {
                        let job = st.deferred.take().unwrap();
                        st.ocr_inflight += 1;
                        let _ = ocr_tx.send(OcrMsg::Job(job));
                    }
                    continue;
                }

                // 3. Background extraction
                if let (Some(d), Some((page, force))) = (&st.doc, st.queue.front().copied()) {
                    st.queue.pop_front();
                    let doc_id = st.doc_id;
                    match prepare_page(d, page, &st.settings, force) {
                        Prepared::Done(lines, ocr_lang, note) => {
                            let evt = Evt::Page { doc_id, page, lines, ocr_lang, note };
                            if st.ocr_inflight > 0 {
                                let _ = ocr_tx.send(OcrMsg::Forward(evt));
                            } else {
                                send(evt);
                            }
                        }
                        Prepared::NeedOcr { native, bmp } => {
                            st.deferred = Some(OcrJob { doc_id, page, native, bmp, lang: st.settings.lang.clone() });
                        }
                    }
                }
            }
        })
        .expect(tr("无法启动工作线程"));
    Worker { tx, rx }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Whole worker pipeline on a real file:
    /// PDFT_SAMPLE_PDF=<file> [PDFT_OCR=always] cargo test --release worker_pipeline -- --ignored --nocapture
    #[test]
    #[ignore]
    fn worker_pipeline() {
        use std::time::{Duration, Instant};
        let path = PathBuf::from(std::env::var("PDFT_SAMPLE_PDF").unwrap());
        let mut settings = OcrSettings::default();
        if std::env::var("PDFT_OCR").as_deref() == Ok("always") {
            settings.mode = OcrMode::Always;
        }
        let w = spawn(egui::Context::default());
        w.tx.send(Cmd::SetOcr(settings)).unwrap();
        let t0 = Instant::now();
        w.tx.send(Cmd::Open { path, password: None }).unwrap();
        let (mut total, mut pages, mut ocr_pages) = (0, 0, 0);
        let mut renders = Vec::new();
        let mut mid: Option<Instant> = None;
        loop {
            match w.rx.recv_timeout(Duration::from_secs(300)).expect("worker timed out") {
                Evt::Opened { sizes, .. } => {
                    total = sizes.len();
                    // A zoom gesture: several sizes for the same page should coalesce
                    // (PDFT_RENDER_W=<px> stands in for a deep zoom)
                    let big = std::env::var("PDFT_RENDER_W").ok().and_then(|v| v.parse().ok()).unwrap_or(1600);
                    for width in [400, 800, 1200, big] {
                        w.tx.send(Cmd::Render { page: 0, width, prefetch: false }).unwrap();
                    }
                    w.tx.send(Cmd::Render { page: 1, width: big, prefetch: true }).unwrap();
                }
                Evt::Rendered { page, width, image, .. } => {
                    if page == 8 {
                        println!("MID-OCR render latency {:?}", mid.unwrap().elapsed());
                    }
                    assert_eq!(image.pixels.len(), image.size[0] * image.size[1]);
                    println!("render p{page} w{width} -> {:?} at {:?} (pages done: {pages})", image.size, t0.elapsed());
                    renders.push((page, width));
                }
                Evt::RenderFailed { .. } => {}
                Evt::Page { ocr_lang, note, .. } => {
                    pages += 1;
                    ocr_pages += ocr_lang.is_some() as usize;
                    if pages == 3 {
                        mid = Some(Instant::now());
                        w.tx.send(Cmd::Render { page: 8, width: 1600, prefetch: false }).unwrap();
                    }
                    if let Some(n) = note {
                        println!("note: {n}");
                    }
                }
                Evt::Finished { .. } => break,
                Evt::Error(e) => panic!("{e}"),
                Evt::NeedPassword { .. } => panic!("password protected"),
            }
        }
        println!("{pages}/{total} pages ({ocr_pages} OCR) in {:?}; renders {renders:?}", t0.elapsed());
        assert_eq!(pages, total, "every page must be reported before Finished");
        let big = std::env::var("PDFT_RENDER_W").ok().and_then(|v| v.parse().ok()).unwrap_or(1600);
        assert!(renders.contains(&(0, big)));
    }

    /// Needs samples: native.pdf / scan.pdf in PDFT_SAMPLE_DIR
    #[test]
    #[ignore]
    fn e2e_extract() {
        let dir = std::env::var("PDFT_SAMPLE_DIR").unwrap();
        ocr::init_thread();
        let pdfium = bind_pdfium().unwrap();
        for (file, force, lang) in [("native.pdf", false, "auto"), ("native.pdf", true, "auto"), ("scan.pdf", false, "auto"), ("scan.pdf", false, "ja")] {
            let doc = pdfium.load_pdf_from_file(&format!("{dir}/{file}"), None).unwrap();
            let settings = OcrSettings { lang: lang.into(), ..OcrSettings::default() };
            let (lines, lang, note) = process_page(&doc, 0, &settings, force);
            println!("==== {file} force={force} lang={lang:?} note={note:?} lines={}", lines.len());
            for l in &lines {
                println!("  [{:?}] ({:.3},{:.3})-({:.3},{:.3}) {}", l.source, l.rect.x0, l.rect.y0, l.rect.x1, l.rect.y1, l.text);
            }
            assert!(!lines.is_empty());
        }
    }
}
