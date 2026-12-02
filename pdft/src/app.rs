//! Main UI
use crate::docx::{self, Block, PLACEHOLDER_RE, ParaAlign, WordDoc};
use crate::icons::{self, Icon, WinCtl};
use crate::model::*;
use crate::pdf::{self, Cmd, Evt, Worker};
use crate::theme::{self, Palette, palette};
use crate::xlsx::{self, ExcelDoc};
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontId, Key, Layout, Pos2, Rect, RichText, Sense, Stroke,
    StrokeKind, TextureHandle, Vec2, text::{CCursor, CCursorRange, LayoutJob},
};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use crate::i18n::{self, Lang, tr, trf};

// ---------------------------------------------------------------- Data

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
struct Prefs {
    dark: bool,
    ocr: OcrSettings,
    numeric: bool,
    fill_down: bool,
    show_boxes: bool,
    last_dir: Option<PathBuf>,
    /// UI language; None follows the system
    lang: Option<Lang>,
    /// Check GitHub Releases for a new version on startup
    auto_update: bool,
    /// Split-view ratio for PDF vs Target preview (0.25..=0.75)
    split_ratio: f32,
    /// Whether the right-side extracted text panel is visible
    show_text_panel: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            dark: true,
            ocr: OcrSettings::default(),
            numeric: true,
            fill_down: true,
            show_boxes: true,
            last_dir: None,
            lang: None,
            auto_update: true,
            split_ratio: 0.5,
            show_text_panel: true,
        }
    }
}

/// Open-source license notices, embedded so the standalone (OTA-updated) exe carries them
static THIRD_PARTY_LICENSES: &str = include_str!("../THIRD_PARTY_LICENSES.txt");
static OWN_LICENSE: &str = include_str!("../../LICENSE");

struct LicenseEntry {
    title: String,
    subtitle: String,
    group: &'static str,
    body: String,
}

fn clean_pdfium_name(raw: &str) -> String {
    if raw == "PDFIUM_LICENSE" {
        return "PDFium".to_string();
    }
    raw.strip_suffix(".txt").unwrap_or(raw).to_string()
}

fn parse_licenses() -> Vec<LicenseEntry> {
    let mut entries = vec![LicenseEntry {
        title: format!("PDF Text Export v{} (MIT)", crate::update::CURRENT),
        subtitle: "PDF Text Export".to_string(),
        group: "App",
        body: OWN_LICENSE.trim().to_string(),
    }];

    let lines: Vec<&str> = THIRD_PARTY_LICENSES.lines().collect();
    let mut i = 0;
    let mut cur_group: &'static str = "PDFium";
    let mut cur_title: Option<String> = None;
    let mut cur_sub = String::new();
    let mut cur_body: Vec<&str> = Vec::new();

    let flush = |entries: &mut Vec<LicenseEntry>, title: &mut Option<String>, sub: &mut String, body: &mut Vec<&str>, group: &'static str| {
        if let Some(t) = title.take() {
            let text = body.join("\n").trim().to_string();
            if !text.is_empty() || !sub.is_empty() {
                entries.push(LicenseEntry {
                    title: t,
                    subtitle: std::mem::take(sub),
                    group,
                    body: text,
                });
            }
            body.clear();
        }
    };

    let is_hash_rule = |s: &str| s.len() >= 40 && s.bytes().all(|b| b == b'#');
    let dash_rule = "-".repeat(80);

    while i < lines.len() {
        let line = lines[i].trim_end_matches('\r');
        if is_hash_rule(line) && i + 2 < lines.len() && is_hash_rule(lines[i + 2].trim_end_matches('\r')) {
            flush(&mut entries, &mut cur_title, &mut cur_sub, &mut cur_body, cur_group);
            let heading = lines[i + 1].trim();
            cur_group = if heading.contains("Rust") { "Rust crates" } else { "PDFium" };
            i += 3;
            continue;
        }
        if let Some(rest) = line.strip_prefix("==== ").and_then(|s| s.strip_suffix(" ====")) {
            flush(&mut entries, &mut cur_title, &mut cur_sub, &mut cur_body, cur_group);
            cur_title = Some(clean_pdfium_name(rest.trim()));
            cur_sub = "PDFium".to_string();
            i += 1;
            continue;
        }
        if line == dash_rule {
            flush(&mut entries, &mut cur_title, &mut cur_sub, &mut cur_body, cur_group);
            i += 1;
            while i < lines.len() && lines[i].trim().is_empty() {
                i += 1;
            }
            if i < lines.len() {
                cur_title = Some(lines[i].trim().to_string());
                i += 1;
            }
            if i < lines.len() {
                let next = lines[i].trim();
                if let Some(used) = next.strip_prefix("Used by:") {
                    cur_sub = used.trim().to_string();
                    i += 1;
                }
            }
            continue;
        }
        if cur_title.is_some() {
            cur_body.push(line);
        }
        i += 1;
    }
    flush(&mut entries, &mut cur_title, &mut cur_sub, &mut cur_body, cur_group);
    entries
}

static LICENSE_ENTRIES: std::sync::LazyLock<Vec<LicenseEntry>> = std::sync::LazyLock::new(parse_licenses);

#[derive(Default)]
struct PageState {
    size: (f32, f32),
    lines: Vec<TextLine>,
    done: bool,
    ocr_lang: Option<String>,
    note: Option<String>,
}

enum Target {
    Word { path: PathBuf, doc: WordDoc },
    Excel { path: PathBuf, doc: ExcelDoc, sheet: usize },
}

impl Target {
    fn path(&self) -> &Path {
        match self {
            Target::Word { path, .. } | Target::Excel { path, .. } => path,
        }
    }
    fn is_excel(&self) -> bool {
        matches!(self, Target::Excel { .. })
    }
}

#[derive(Clone, PartialEq, Eq)]
enum Pick {
    Excel { sheet: usize, col: u32, row: u32 },
    Placeholder(usize),
    Table { t: usize, r: usize, c: usize },
    Para { block: usize, append: bool },
    Append,
}

#[derive(PartialEq, Clone, Copy)]
enum CenterTab {
    Pdf,
    Split,
    Target,
}

#[derive(PartialEq, Clone, Copy)]
enum WordMode {
    Edit,
    Preview,
    Split,
}

#[derive(PartialEq, Clone, Copy)]
enum SelectionMode {
    Edit,
    Preview,
    Split,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WordFocus {
    Para(usize),
    Cell { block: usize, t: usize, r: usize, c: usize },
}

/// A visible line in the text list. Hits are kept sorted by (page, idx).
struct Hit {
    page: usize,
    idx: usize,
    /// Extracted value ("match only" mode); None means the whole line text
    value: Option<String>,
    spans: Vec<(usize, usize)>,
}

#[derive(PartialEq, Clone)]
struct FilterKey {
    q: String,
    regex: bool,
    case: bool,
    extract: bool,
    all_pages: bool,
    page: usize,
}

struct HitsCache {
    key: FilterKey,
    /// Compiled filter; None with a non-empty query means the regex is invalid
    re: Option<Regex>,
    hits: Vec<Hit>,
}

/// Append the hits of one page to `out`
fn collect_page_hits(lines: &[TextLine], page: usize, q_empty: bool, re: Option<&Regex>, extract: bool, out: &mut Vec<Hit>) {
    for (idx, line) in lines.iter().enumerate() {
        match re {
            None if !q_empty => {}
            None => out.push(Hit { page, idx, value: None, spans: vec![] }),
            Some(re) => {
                let mut spans = Vec::new();
                for caps in re.captures_iter(&line.text) {
                    let m = caps.get(1).unwrap_or_else(|| caps.get(0).unwrap());
                    if m.start() != m.end() {
                        spans.push((m.start(), m.end()));
                    }
                }
                if !spans.is_empty() {
                    let value = extract.then(|| spans.iter().map(|&(s, e)| &line.text[s..e]).collect::<Vec<_>>().join(" "));
                    out.push(Hit { page, idx, value, spans });
                }
            }
        }
    }
}

struct Toast {
    text: String,
    err: bool,
    until: f64,
}

struct Report {
    title: String,
    lines: Vec<String>,
    out: Option<PathBuf>,
}

pub struct App {
    prefs: Prefs,
    worker: Worker,
    ocr_langs: Vec<(String, String)>,
    /// Title bar rect and the interactive controls inside it, published to chrome.rs at frame end
    caption: (Rect, Vec<Rect>),
    /// Last applied pixels_per_point, for live DPI-change tracking across monitors
    last_ppp: f32,

    pdf_path: Option<PathBuf>,
    doc_id: u64,
    pages: Vec<PageState>,
    current: usize,
    textures: HashMap<usize, (u32, TextureHandle)>,
    pending_render: HashMap<usize, u32>,
    /// Debounced 1:1 physical-pixel refine render: (page, target_width_px, since_time)
    pdf_refine: Option<(usize, u32, f64)>,
    processing: bool,
    zoom: f32,
    drag_start: Option<Pos2>,
    flash: Option<(usize, usize, f64)>,
    scroll_to_hit: bool,

    selected: BTreeSet<(usize, usize)>,
    selection_text: String,
    selection_dirty: bool,
    selection_mode: SelectionMode,
    selection_expanded: bool,
    focus_selection_edit: bool,
    anchor: Option<usize>,
    filter: String,
    filter_regex: bool,
    filter_case: bool,
    filter_extract: bool,
    filter_all: bool,
    filter_error: Option<String>,
    hits_cache: Option<HitsCache>,

    target: Option<Target>,
    /// Word preview / editor: last measured height per block, to skip laying out off-screen blocks
    word_heights: Vec<f32>,
    word_heights_width: f32,
    word_edit_heights: Vec<f32>,
    word_edit_heights_width: f32,
    word_table_heights: HashMap<usize, Vec<f32>>,
    word_prev_table_heights: HashMap<usize, Vec<f32>>,
    word_doc_gen: u64,
    word_mode: WordMode,
    word_focus: Option<WordFocus>,
    word_cursor_char: usize,
    word_focus_req: Option<(WordFocus, Option<usize>)>,
    mappings: Vec<Mapping>,
    old_cache_key: (u64, u64, usize, Vec<(FillKind, String)>),
    old_cache_vals: Vec<Option<String>>,
    active: Option<usize>,
    pending_target: Option<Pick>,
    hovered_mapping: Option<usize>,
    next_hovered_mapping: Option<usize>,
    hovered_pdf_line: Option<(usize, usize)>,
    next_hovered_pdf_line: Option<(usize, usize)>,
    hovered_excel_cell: Option<(u32, u32)>,
    next_hovered_excel_cell: Option<(u32, u32)>,
    hovered_word_pick: Option<Pick>,
    next_hovered_word_pick: Option<Pick>,
    focus_search: bool,
    tab: CenterTab,

    toasts: Vec<Toast>,
    password: Option<(PathBuf, String, bool, bool)>,
    report: Option<Report>,
    licenses_dialog: bool,
    licenses_selected: usize,
    licenses_query: String,
    pending_rules: bool,
    updater: crate::update::Updater,
}

// ---------------------------------------------------------------- Helpers

fn file_name(p: &Path) -> String {
    p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()
}

fn ext_of(p: &Path) -> String {
    p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

fn sheet_ref(name: &str) -> String {
    if name.chars().all(|c| c.is_alphanumeric() || c == '_') && !name.is_empty() {
        name.to_string()
    } else {
        format!("'{}'", name.replace('\'', "''"))
    }
}

fn open_external(p: &Path) {
    let _ = std::process::Command::new("explorer.exe").arg(p).spawn();
}

fn reveal(p: &Path) {
    let _ = std::process::Command::new("explorer.exe").arg(format!("/select,{}", p.display())).spawn();
}

fn map_edited_lines_to_sources(keys: &[(usize, usize)], edited_text: &str) -> Vec<(Vec<(usize, usize)>, String)> {
    let edited: Vec<String> = edited_text.split('\n').map(|s| s.to_string()).collect();
    if edited.len() == keys.len() {
        keys.iter().copied().zip(edited).map(|(k, v)| (vec![k], v)).collect()
    } else if edited.len() == 1 {
        vec![(keys.to_vec(), edited.into_iter().next().unwrap_or_default())]
    } else {
        edited
            .into_iter()
            .enumerate()
            .map(|(idx, v)| (if idx == 0 { keys.to_vec() } else { Vec::new() }, v))
            .collect()
    }
}

fn preview_grid_offset(fill_down: bool, col: usize, row: usize, hc: usize, hr: usize) -> Option<usize> {
    if fill_down {
        (col == hc).then(|| row.checked_sub(hr)).flatten()
    } else {
        (row == hr).then(|| col.checked_sub(hc)).flatten()
    }
}

/// Vertically centered single-line input matching 30px control height
fn singleline_edit<'a>(text: &'a mut String) -> egui::TextEdit<'a> {
    egui::TextEdit::singleline(text)
        .align(Align2::LEFT_CENTER)
        .margin(egui::Margin::symmetric(8, 0))
}

/// Fixed-minimum-width single-line input for `egui::Grid` cells, where `desired_width`
/// alone gets clamped to the header label's width.
fn grid_singleline_edit<'a>(text: &'a mut String, width: f32) -> egui::TextEdit<'a> {
    singleline_edit(text)
        .min_size(egui::vec2(width, 0.0))
        .desired_width(width)
}

fn insert_into_word_focus_state(
    doc: &mut WordDoc,
    word_focus: &mut Option<WordFocus>,
    word_cursor_char: &mut usize,
    word_focus_req: &mut Option<(WordFocus, Option<usize>)>,
    text: &str,
) {
    let Some(focus) = *word_focus else { return };
    let added_chars = text.chars().count();
    match focus {
        WordFocus::Para(bi) => {
            if let Some(Block::Para { text: cur, .. }) = doc.blocks.get(bi) {
                let cur_chars = cur.chars().count();
                let pos = (*word_cursor_char).min(cur_chars);
                let byte_idx = cur.char_indices().nth(pos).map(|(b, _)| b).unwrap_or(cur.len());
                let mut next = cur.clone();
                next.insert_str(byte_idx, text);
                doc.edit_para(bi, next);
                let new_pos = pos + added_chars;
                *word_cursor_char = new_pos;
                *word_focus_req = Some((focus, Some(new_pos)));
            }
        }
        WordFocus::Cell { block, t, r, c } => {
            if let Some(Block::Table(rows)) = doc.blocks.get(block)
                && let Some(cur) = rows.get(r.saturating_sub(1)).and_then(|row| row.get(c.saturating_sub(1)))
            {
                let cur_chars = cur.chars().count();
                let pos = (*word_cursor_char).min(cur_chars);
                let byte_idx = cur.char_indices().nth(pos).map(|(b, _)| b).unwrap_or(cur.len());
                let mut next = cur.clone();
                next.insert_str(byte_idx, text);
                doc.edit_cell(block, t, r, c, next);
                let new_pos = pos + added_chars;
                *word_cursor_char = new_pos;
                *word_focus_req = Some((focus, Some(new_pos)));
            }
        }
    }
}

fn first_word_focus(t: &Target) -> Option<(WordFocus, Option<usize>)> {
    let Target::Word { doc, .. } = t else { return None };
    first_word_focus_in_doc(doc)
}

fn first_word_focus_in_doc(doc: &WordDoc) -> Option<(WordFocus, Option<usize>)> {
    let mut tcount = 0usize;
    for (bi, b) in doc.blocks.iter().enumerate() {
        match b {
            Block::Para { .. } => return Some((WordFocus::Para(bi), Some(0))),
            Block::Table(rows) => {
                tcount += 1;
                if !rows.is_empty() && !rows[0].is_empty() {
                    return Some((WordFocus::Cell { block: bi, t: tcount, r: 1, c: 1 }, Some(0)));
                }
            }
        }
    }
    None
}

fn clamp_word_cursor(doc: &WordDoc, focus: Option<WordFocus>, cursor_char: &mut usize) {
    let max_len = match focus {
        Some(WordFocus::Para(bi)) => match doc.blocks.get(bi) {
            Some(Block::Para { text, .. }) => text.chars().count(),
            _ => 0,
        },
        Some(WordFocus::Cell { block, r, c, .. }) => match doc.blocks.get(block) {
            Some(Block::Table(rows)) => rows
                .get(r.saturating_sub(1))
                .and_then(|row| row.get(c.saturating_sub(1)))
                .map(|s| s.chars().count())
                .unwrap_or(0),
            _ => 0,
        },
        None => 0,
    };
    *cursor_char = (*cursor_char).min(max_len);
}

fn visible_word_blocks(doc: &WordDoc) -> Vec<usize> {
    let orig = doc.orig_block_count();
    (0..orig.min(800)).chain(orig..doc.blocks.len()).collect()
}

fn focus_in_block(focus: WordFocus, bi: usize) -> bool {
    match focus {
        WordFocus::Para(p) => p == bi,
        WordFocus::Cell { block, .. } => block == bi,
    }
}

fn apply_word_focus_req(
    ctx: &egui::Context,
    req: &mut Option<(WordFocus, Option<usize>)>,
    target_focus: WordFocus,
    edit_id: egui::Id,
    text: &str,
) -> bool {
    let Some((req_focus, req_pos)) = *req else { return false };
    if req_focus != target_focus {
        return false;
    }
    *req = None;
    ctx.memory_mut(|m| m.request_focus(edit_id));
    let mut state = egui::TextEdit::load_state(ctx, edit_id).unwrap_or_default();
    if let Some(pos) = req_pos {
        let clamped = pos.min(text.chars().count());
        state.cursor.set_char_range(Some(CCursorRange::one(CCursor::new(clamped))));
    }
    egui::TextEdit::store_state(ctx, edit_id, state);
    true
}

fn apply_word_replaces(text: &str, replaces: &[(usize, String, String)]) -> Vec<(String, Option<usize>)> {
    let mut segs: Vec<(String, Option<usize>)> = vec![(text.to_string(), None)];
    for (mi, find, val) in replaces {
        if find.is_empty() {
            continue;
        }
        let mut next = Vec::with_capacity(segs.len());
        for (seg, rep) in segs {
            if rep.is_some() || !seg.contains(find.as_str()) {
                next.push((seg, rep));
                continue;
            }
            let mut rest = seg.as_str();
            while let Some(pos) = rest.find(find.as_str()) {
                if pos > 0 {
                    next.push((rest[..pos].to_string(), None));
                }
                next.push((val.clone(), Some(*mi)));
                rest = &rest[pos + find.len()..];
            }
            if !rest.is_empty() {
                next.push((rest.to_string(), None));
            }
        }
        segs = next;
    }
    segs
}

fn build_preview_job(
    text: &str,
    style: &crate::docx::ParaStyle,
    wrap_w: f32,
    p: &Palette,
    text_col: Color32,
    strong_col: Color32,
    replaces: &[(usize, String, String)],
    ph_index: &HashMap<&str, usize>,
) -> (LayoutJob, Vec<(usize, usize, usize, String)>, bool) {
    let font_size = style.font_size.unwrap_or(if style.bold { 14.5 } else { 13.5 });
    let normal_col = if style.bold { strong_col } else { text_col };
    let font = FontId::proportional(font_size);
    let mut job = LayoutJob::default();
    job.halign = match style.align {
        ParaAlign::Left => Align::LEFT,
        ParaAlign::Center => Align::Center,
        ParaAlign::Right => Align::RIGHT,
    };
    job.wrap.max_width = wrap_w.max(20.0);

    let segs = apply_word_replaces(text, replaces);
    let mut ph_spans = Vec::new();
    let mut cur_byte = 0usize;
    for (seg, rep) in segs {
        if rep.is_some() {
            if !seg.is_empty() {
                let mut fmt = egui::TextFormat::simple(font.clone(), p.accent);
                fmt.background = p.accent_soft;
                job.append(&seg, 0.0, fmt);
                cur_byte += seg.len();
            }
        } else {
            let mut pos = 0;
            for m in PLACEHOLDER_RE.find_iter(&seg) {
                if m.start() > pos {
                    job.append(&seg[pos..m.start()], 0.0, egui::TextFormat::simple(font.clone(), normal_col));
                    cur_byte += m.start() - pos;
                }
                let ph = m.as_str();
                let mut fmt = egui::TextFormat::simple(font.clone(), normal_col);
                fmt.background = p.hit;
                job.append(ph, 0.0, fmt);
                let bs = cur_byte;
                cur_byte += ph.len();
                if let Some(&pi) = ph_index.get(ph) {
                    ph_spans.push((bs, cur_byte, pi, ph.to_string()));
                }
                pos = m.end();
            }
            if pos < seg.len() {
                job.append(&seg[pos..], 0.0, egui::TextFormat::simple(font.clone(), normal_col));
                cur_byte += seg.len() - pos;
            }
        }
    }
    let empty = cur_byte == 0;
    (job, ph_spans, empty)
}

/// Compact numbered pill painted directly on preview items (e.g., "#1")
fn paint_tag_pill(painter: &egui::Painter, pos: Pos2, text: &str, bg: Color32, fg: Color32) -> Rect {
    let ppp = painter.pixels_per_point();
    let g = painter.layout_no_wrap(text.to_string(), theme::font(10.0, ppp), fg);
    let size = egui::vec2((g.size().x + 8.0).max(16.0), 15.0);
    let r = Rect::from_min_size(pos, size);
    painter.rect_filled(r, CornerRadius::same(4), bg);
    painter.galley(r.center() - g.size() / 2.0, g, fg);
    r
}

/// Small tag: neutral gray background, tintable text
fn badge(ui: &mut egui::Ui, text: &str, color: Color32) -> egui::Response {
    badge_max(ui, text, color, f32::INFINITY)
}

/// Badge limited to `max_w` (including padding); overflowing text is elided with "…"
fn badge_max(ui: &mut egui::Ui, text: &str, color: Color32, max_w: f32) -> egui::Response {
    badge_styled(ui, text, color, ui.visuals().faint_bg_color, ui.visuals().widgets.noninteractive.bg_stroke, max_w)
}

/// Tinted pill badge for status counts and active states
fn badge_tinted(ui: &mut egui::Ui, text: &str, fg: Color32, bg: Color32) -> egui::Response {
    let hl = theme::hairline(ui.ctx().pixels_per_point());
    badge_styled(ui, text, fg, bg, Stroke::new(hl, fg.gamma_multiply(0.28)), f32::INFINITY)
}

fn badge_styled(ui: &mut egui::Ui, text: &str, color: Color32, bg: Color32, stroke: Stroke, max_w: f32) -> egui::Response {
    let ppp = ui.ctx().pixels_per_point();
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), theme::font(11.0, ppp), color);
    job.wrap = egui::text::TextWrapping { max_width: (max_w - 12.0).max(0.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let galley = ui.painter().layout_job(job);
    let size = galley.size() + egui::vec2(14.0, 6.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(6), bg);
    ui.painter().rect_stroke(rect, CornerRadius::same(6), stroke, StrokeKind::Inside);
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, color);
    resp
}

#[derive(PartialEq, Clone, Copy)]
enum Btn {
    Primary,
    Secondary,
}

/// Button with optional leading icon
fn button(ui: &mut egui::Ui, icon: Option<Icon>, text: &str, kind: Btn, dark: bool) -> egui::Response {
    let p = palette(dark);
    let ppp = ui.ctx().pixels_per_point();
    let h = ui.spacing().interact_size.y;
    let enabled = ui.is_enabled();
    let base_text_col = match kind {
        Btn::Primary => Color32::WHITE,
        Btn::Secondary => ui.visuals().strong_text_color(),
    };
    let text_col = if enabled { base_text_col } else { base_text_col.gamma_multiply(0.45) };
    let galley = ui.painter().layout_no_wrap(text.to_string(), theme::font(13.0, ppp), text_col);
    let icon_w = if icon.is_some() { 15.0 + 6.0 } else { 0.0 };
    let w = galley.size().x + icon_w + 24.0;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, h), Sense::click());
    let hot = enabled && resp.hovered();
    let down = enabled && resp.is_pointer_button_down_on();
    let v = ui.visuals();
    let icon_col = match kind {
        Btn::Primary => text_col,
        Btn::Secondary if !enabled => text_col,
        Btn::Secondary if hot || down => v.strong_text_color(),
        Btn::Secondary => v.text_color(),
    };
    let r = CornerRadius::same(8);
    match kind {
        Btn::Primary => {
            let fill = if !enabled {
                p.accent.gamma_multiply(0.42)
            } else if down {
                p.accent.lerp_to_gamma(Color32::BLACK, 0.14)
            } else if hot {
                p.accent.lerp_to_gamma(Color32::WHITE, 0.12)
            } else {
                p.accent
            };
            ui.painter().rect_filled(rect, r, fill);
        }
        Btn::Secondary => {
            let (fill, stroke) = if !enabled {
                (v.widgets.inactive.weak_bg_fill.gamma_multiply(0.5), Stroke::new(theme::hairline(ppp), p.border.gamma_multiply(0.6)))
            } else if down {
                (v.widgets.active.weak_bg_fill, v.widgets.active.bg_stroke)
            } else if hot {
                (v.widgets.hovered.weak_bg_fill, v.widgets.hovered.bg_stroke)
            } else {
                (v.widgets.inactive.weak_bg_fill, v.widgets.inactive.bg_stroke)
            };
            ui.painter().rect_filled(rect, r, fill);
            ui.painter().rect_stroke(rect, r, stroke, StrokeKind::Inside);
        }
    }
    let mut x = rect.left() + 12.0;
    if let Some(ic) = icon {
        icons::paint(ui.painter(), Rect::from_center_size(egui::pos2(x + 7.5, rect.center().y), Vec2::splat(15.0)), ic, icon_col);
        x += icon_w;
    }
    ui.painter().galley(egui::pos2(x, rect.center().y - galley.size().y / 2.0), galley, text_col);
    if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    }
}

fn primary_button(ui: &mut egui::Ui, text: &str, dark: bool) -> egui::Response {
    button(ui, None, text, Btn::Primary, dark)
}

/// Card surface for panels
fn card_frame(p: &Palette, ppp: f32, outer: egui::Margin) -> egui::Frame {
    let dark = p.card.r() < 128;
    egui::Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(theme::hairline(ppp), p.border))
        .corner_radius(CornerRadius::same(12))
        .shadow(theme::card_shadow(dark))
        .inner_margin(egui::Margin::same(10))
        .outer_margin(outer)
}

/// Shared modal dialog frame
fn modal_frame(ctx: &egui::Context, p: &Palette) -> egui::Frame {
    egui::Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(theme::hairline(ctx.pixels_per_point()), p.border))
        .corner_radius(CornerRadius::same(14))
        .shadow(ctx.global_style().visuals.window_shadow)
        .inner_margin(egui::Margin::same(20))
}

/// Segmented control (pill track, raised selected segment).
/// `icon_only`: show only the icon, label becomes the tooltip.
fn segmented<T: PartialEq + Copy>(ui: &mut egui::Ui, id: &str, value: &mut T, opts: &[(T, Option<Icon>, &str)], icon_only: bool, dark: bool) -> bool {
    segmented_inner(ui, id, value, opts, icon_only, false, dark)
}

/// Full-width segmented control whose segments divide available width evenly.
fn segmented_fill<T: PartialEq + Copy>(ui: &mut egui::Ui, id: &str, value: &mut T, opts: &[(T, Option<Icon>, &str)], dark: bool) -> bool {
    segmented_inner(ui, id, value, opts, false, true, dark)
}

fn segmented_inner<T: PartialEq + Copy>(
    ui: &mut egui::Ui,
    id: &str,
    value: &mut T,
    opts: &[(T, Option<Icon>, &str)],
    icon_only: bool,
    fill: bool,
    dark: bool,
) -> bool {
    let p = palette(dark);
    let ppp = ui.ctx().pixels_per_point();
    let hl = theme::hairline(ppp);
    let h = ui.spacing().interact_size.y;
    let inset = 3.0;
    let font = theme::font(13.0, ppp);
    let segs: Vec<(Option<std::sync::Arc<egui::Galley>>, f32)> = opts
        .iter()
        .map(|(_, ic, t)| {
            if icon_only && ic.is_some() {
                (None, h - inset * 2.0 + 4.0)
            } else {
                let g = ui.painter().layout_no_wrap(t.to_string(), font.clone(), Color32::PLACEHOLDER);
                let w = g.size().x + 24.0 + if ic.is_some() { 20.0 } else { 0.0 };
                (Some(g), w)
            }
        })
        .collect();
    let nat_total = segs.iter().map(|s| s.1).sum::<f32>() + inset * 2.0;
    let total = if fill { ui.available_width().max(nat_total) } else { nat_total };
    let equal_w = (total - inset * 2.0) / opts.len().max(1) as f32;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(total, h), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(9), p.track);
    let mut x = rect.left() + inset;
    let mut changed = false;
    for (k, ((v, ic, label), (g, nat_w))) in opts.iter().zip(segs).enumerate() {
        let w = if fill { equal_w } else { nat_w };
        let r = Rect::from_min_size(egui::pos2(x, rect.top() + inset), egui::vec2(w, h - inset * 2.0));
        let mut resp = ui.interact(r, ui.scope_id().with((id, k)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        let sel = *value == *v;
        if sel {
            ui.painter().rect_filled(r.translate(egui::vec2(0.0, 0.5)), CornerRadius::same(7), Color32::from_black_alpha(if dark { 60 } else { 18 }));
            ui.painter().rect_filled(r, CornerRadius::same(7), p.seg_on);
            ui.painter().rect_stroke(r, CornerRadius::same(7), Stroke::new(hl, p.border.gamma_multiply(if dark { 0.9 } else { 0.6 })), StrokeKind::Inside);
        } else if resp.hovered() {
            ui.painter().rect_filled(r, CornerRadius::same(7), p.seg_on.gamma_multiply(if dark { 0.35 } else { 0.5 }));
        }
        let col = if sel {
            ui.visuals().strong_text_color()
        } else if resp.hovered() {
            ui.visuals().text_color()
        } else {
            p.muted
        };
        match (ic, g) {
            (Some(ic), None) => icons::paint(ui.painter(), Rect::from_center_size(r.center(), Vec2::splat(15.0)), *ic, col),
            (ic, Some(g)) => {
                let content_w = g.size().x + if ic.is_some() { 20.0 } else { 0.0 };
                let mut gx = r.center().x - content_w / 2.0;
                if let Some(ic) = ic {
                    icons::paint(ui.painter(), Rect::from_center_size(egui::pos2(gx + 7.0, r.center().y), Vec2::splat(14.0)), *ic, col);
                    gx += 20.0;
                }
                ui.painter().galley(egui::pos2(gx, r.center().y - g.size().y / 2.0), g, col);
            }
            (None, None) => {}
        }
        if icon_only {
            resp = resp.on_hover_text(*label);
        }
        if resp.clicked() && !sel {
            *value = *v;
            changed = true;
        }
        x += w;
    }
    changed
}

/// Full-width clickable settings row with a capsule toggle switch on the right.
fn toggle_row(ui: &mut egui::Ui, id: &str, on: &mut bool, label: &str, dark: bool) -> bool {
    let p = palette(dark);
    let ppp = ui.ctx().pixels_per_point();
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 28.0), Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.hovered() {
        ui.painter().rect_filled(rect.expand2(egui::vec2(6.0, 2.0)), CornerRadius::same(7), p.hover);
    }
    let switch_sz = egui::vec2(34.0, 19.0);
    let switch_rect = Rect::from_center_size(egui::pos2(rect.right() - switch_sz.x / 2.0, rect.center().y), switch_sz);
    let text_col = if resp.hovered() { ui.visuals().strong_text_color() } else { ui.visuals().text_color() };
    let mut job = LayoutJob::simple_singleline(label.to_string(), theme::font(13.0, ppp), text_col);
    job.wrap = egui::text::TextWrapping { max_width: (rect.width() - switch_sz.x - 12.0).max(40.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(egui::pos2(rect.left(), rect.center().y - galley.size().y / 2.0), galley, text_col);

    let t = ui.ctx().animate_bool_responsive(ui.scope_id().with(id), *on);
    let track_col = p.track.lerp_to_gamma(p.accent, t);
    ui.painter().rect_filled(switch_rect, CornerRadius::same(10), track_col);
    if t < 0.99 {
        ui.painter().rect_stroke(switch_rect, CornerRadius::same(10), Stroke::new(theme::hairline(ppp), p.border.gamma_multiply(1.0 - t)), StrokeKind::Inside);
    }
    let thumb_x = egui::lerp((switch_rect.left() + 9.5)..=(switch_rect.right() - 9.5), t);
    let thumb_c = egui::pos2(thumb_x, switch_rect.center().y);
    ui.painter().circle_filled(thumb_c + egui::vec2(0.0, 0.5), 6.5, Color32::from_black_alpha(if dark { 70 } else { 32 }));
    let thumb_col = if *on || !dark { Color32::WHITE } else { Color32::from_rgb(214, 214, 222) };
    ui.painter().circle_filled(thumb_c, 6.5, thumb_col);

    if resp.clicked() {
        *on = !*on;
        return true;
    }
    false
}

/// Selectable pill chip for wrapped option groups (e.g., OCR languages).
fn choice_chip(ui: &mut egui::Ui, selected: bool, label: &str, err: bool, dark: bool) -> egui::Response {
    let p = palette(dark);
    let ppp = ui.ctx().pixels_per_point();
    let text_col = if err {
        p.err
    } else if selected {
        p.accent
    } else {
        ui.visuals().text_color()
    };
    let max_text_w = (ui.available_width() - 20.0).max(40.0);
    let mut job = LayoutJob::simple_singleline(label.to_string(), theme::font(12.5, ppp), text_col);
    job.wrap = egui::text::TextWrapping { max_width: max_text_w, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let galley = ui.painter().layout_job(job);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(galley.size().x + 20.0, 26.0), Sense::click());
    let hot = resp.hovered();
    let (fill, stroke_col) = if err {
        (p.err.gamma_multiply(if dark { 0.20 } else { 0.10 }), p.err)
    } else if selected {
        (p.accent_soft, p.accent)
    } else if hot {
        (p.hover, if dark { Color32::from_rgb(64, 64, 70) } else { Color32::from_rgb(206, 206, 214) })
    } else {
        (ui.visuals().faint_bg_color, p.border)
    };
    let r = CornerRadius::same(7);
    ui.painter().rect_filled(rect, r, fill);
    ui.painter().rect_stroke(rect, r, Stroke::new(theme::hairline(ppp), stroke_col), StrokeKind::Inside);
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, text_col);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Stepped slider for OCR DPI (150..=400, step 50).
fn dpi_slider(ui: &mut egui::Ui, id: &str, dpi: &mut u32, dark: bool) -> bool {
    let p = palette(dark);
    let w = ui.available_width();
    let (_, rect) = ui.allocate_space(egui::vec2(w, 22.0));
    let resp = ui.interact(rect, ui.scope_id().with(id), Sense::click_and_drag());
    let pad = 8.0;
    let left = rect.left() + pad;
    let right = rect.right() - pad;
    let track_w = (right - left).max(1.0);
    let cy = rect.center().y;
    let track = Rect::from_min_max(egui::pos2(left, cy - 2.0), egui::pos2(right, cy + 2.0));
    ui.painter().rect_filled(track, CornerRadius::same(2), p.track);

    let norm = ((*dpi as f32 - 150.0) / 250.0).clamp(0.0, 1.0);
    let thumb_x = left + track_w * norm;
    let active = Rect::from_min_max(track.min, egui::pos2(thumb_x, track.max.y));
    ui.painter().rect_filled(active, CornerRadius::same(2), p.accent);

    for k in 0..=5 {
        let tx = left + track_w * (k as f32 / 5.0);
        let on_active = tx <= thumb_x + 0.5;
        let dot_col = if on_active { Color32::from_white_alpha(180) } else { p.muted.gamma_multiply(0.5) };
        ui.painter().circle_filled(egui::pos2(tx, cy), 1.5, dot_col);
    }

    let hot = resp.hovered() || resp.dragged();
    let radius = if hot { 7.5 } else { 6.5 };
    let center = egui::pos2(thumb_x, cy);
    ui.painter().circle_filled(center + egui::vec2(0.0, 1.0), radius, Color32::from_black_alpha(if dark { 90 } else { 35 }));
    ui.painter().circle_filled(center, radius, Color32::WHITE);
    ui.painter().circle_stroke(center, radius, Stroke::new(1.5, p.accent));

    let mut changed = false;
    if (resp.is_pointer_button_down_on() || resp.dragged())
        && let Some(pos) = resp.interact_pointer_pos()
    {
        let t = ((pos.x - left) / track_w).clamp(0.0, 1.0);
        let next = 150 + ((t * 5.0).round() as u32) * 50;
        if next != *dpi {
            *dpi = next;
            changed = true;
        }
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(if resp.dragged() { egui::CursorIcon::Grabbing } else { egui::CursorIcon::PointingHand });
    }
    changed
}

/// Thin horizontal hairline divider for settings cards.
fn hdivider(ui: &mut egui::Ui, dark: bool) {
    let p = palette(dark);
    let hl = theme::hairline(ui.ctx().pixels_per_point());
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 5.0), Sense::hover());
    let y = rect.center().y;
    ui.painter().line_segment([egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)], Stroke::new(hl, p.border));
}

/// Labeled card group for the settings popover.
fn settings_section(ui: &mut egui::Ui, title: &str, dark: bool, body: impl FnOnce(&mut egui::Ui)) {
    let p = palette(dark);
    let hl = theme::hairline(ui.ctx().pixels_per_point());
    ui.horizontal(|ui| {
        ui.add_space(4.0);
        ui.label(RichText::new(title).small().strong().color(p.muted));
    });
    ui.add_space(4.0);
    egui::Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(hl, p.border))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(egui::Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            body(ui);
        });
}

/// Compact text toggle inside the search field (.* / Aa / $1)
fn chip_toggle(ui: &mut egui::Ui, on: &mut bool, label: &str, tip: &str, dark: bool) {
    let p = palette(dark);
    let ppp = ui.ctx().pixels_per_point();
    let galley = ui.painter().layout_no_wrap(label.to_string(), theme::mono(12.0, ppp), Color32::PLACEHOLDER);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(galley.size().x + 10.0, 22.0), Sense::click());
    if *on {
        ui.painter().rect_filled(rect, CornerRadius::same(5), p.accent_soft);
        ui.painter().rect_stroke(rect, CornerRadius::same(5), Stroke::new(theme::hairline(ppp), p.accent.gamma_multiply(0.35)), StrokeKind::Inside);
    } else if resp.hovered() {
        ui.painter().rect_filled(rect, CornerRadius::same(5), ui.visuals().widgets.hovered.weak_bg_fill);
    }
    let col = if *on { p.accent } else if resp.hovered() { ui.visuals().text_color() } else { p.muted };
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, col);
    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip).clicked() {
        *on = !*on;
    }
}

/// Lightweight spinner: asks for ~30 fps instead of a repaint every frame like `ui.spinner()`,
/// which kept the whole UI redrawing at full refresh rate during long OCR runs.
fn paint_spinner(ui: &egui::Ui, center: Pos2, r: f32, color: Color32) {
    let t = ui.input(|i| i.time) as f32;
    let start = t * 5.0;
    let points: Vec<Pos2> = (0..=20)
        .map(|i| center + Vec2::angled(start + i as f32 / 20.0 * std::f32::consts::PI * 1.5) * r)
        .collect();
    ui.painter().add(egui::Shape::line(points, Stroke::new(2.0, color)));
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
}

fn spinner(ui: &mut egui::Ui, color: Color32) {
    let size = ui.spacing().interact_size.y;
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    paint_spinner(ui, rect.center(), rect.height() / 2.5, color);
}

fn vdivider(ui: &mut egui::Ui, dark: bool) {
    let p = palette(dark);
    let hl = theme::hairline(ui.ctx().pixels_per_point());
    let (rect, _) = ui.allocate_exact_size(egui::vec2(9.0, 18.0), Sense::hover());
    ui.painter().line_segment([rect.center_top(), rect.center_bottom()], Stroke::new(hl, p.border));
}

// ---------------------------------------------------------------- App

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let prefs: Prefs = cc.storage.and_then(|s| eframe::get_value(s, "prefs")).unwrap_or_default();
        i18n::set(prefs.lang.unwrap_or_else(i18n::system_lang));
        theme::apply(&cc.egui_ctx, prefs.dark);
        let worker = pdf::spawn(cc.egui_ctx.clone());
        let _ = worker.tx.send(Cmd::SetOcr(prefs.ocr.clone()));
        crate::ocr::init_thread();
        let ocr_langs = crate::ocr::available_languages();
        let mut app = Self {
            prefs,
            worker,
            ocr_langs,
            caption: (Rect::NOTHING, Vec::new()),
            last_ppp: 0.0,
            pdf_path: None,
            doc_id: 0,
            pages: vec![],
            current: 0,
            textures: HashMap::new(),
            pending_render: HashMap::new(),
            pdf_refine: None,
            processing: false,
            zoom: 1.0,
            drag_start: None,
            flash: None,
            scroll_to_hit: false,
            selected: BTreeSet::new(),
            selection_text: String::new(),
            selection_dirty: false,
            selection_mode: SelectionMode::Split,
            selection_expanded: true,
            focus_selection_edit: false,
            anchor: None,
            filter: String::new(),
            filter_regex: false,
            filter_case: false,
            filter_extract: false,
            filter_all: true,
            filter_error: None,
            hits_cache: None,
            target: None,
            word_heights: vec![],
            word_heights_width: 0.0,
            word_edit_heights: vec![],
            word_edit_heights_width: 0.0,
            word_table_heights: HashMap::new(),
            word_prev_table_heights: HashMap::new(),
            word_doc_gen: 0,
            word_mode: WordMode::Split,
            word_focus: None,
            word_cursor_char: 0,
            word_focus_req: None,
            mappings: vec![],
            old_cache_key: (0, 0, 0, vec![]),
            old_cache_vals: vec![],
            active: None,
            pending_target: None,
            hovered_mapping: None,
            next_hovered_mapping: None,
            hovered_pdf_line: None,
            next_hovered_pdf_line: None,
            hovered_excel_cell: None,
            next_hovered_excel_cell: None,
            hovered_word_pick: None,
            next_hovered_word_pick: None,
            focus_search: false,
            tab: CenterTab::Pdf,
            toasts: vec![],
            password: None,
            report: None,
            licenses_dialog: false,
            licenses_selected: 0,
            licenses_query: String::new(),
            pending_rules: false,
            updater: crate::update::Updater::new(),
        };
        crate::update::cleanup();
        // Dev builds would always see the published release as "newer"
        if app.prefs.auto_update && !cfg!(debug_assertions) {
            app.updater.check(&cc.egui_ctx, false);
        }
        // Open from command line / file dropped on the exe
        for arg in std::env::args().skip(1) {
            app.open_any(PathBuf::from(arg));
        }
        app
    }

    fn toast(&mut self, text: impl Into<String>, err: bool, now: f64) {
        self.toasts.push(Toast { text: text.into(), err, until: now + if err { 6.0 } else { 3.5 } });
    }

    fn now(ctx: &egui::Context) -> f64 {
        ctx.input(|i| i.time)
    }

    fn remember_dir(&mut self, p: &Path) {
        self.prefs.last_dir = p.parent().map(|d| d.to_path_buf());
    }

    fn dialog(&self) -> rfd::FileDialog {
        let d = rfd::FileDialog::new();
        match &self.prefs.last_dir {
            Some(dir) if dir.exists() => d.set_directory(dir),
            _ => d,
        }
    }

    // ------------------------------------------------ File open

    fn open_any(&mut self, p: PathBuf) {
        match ext_of(&p).as_str() {
            "pdf" => self.open_pdf(p, None),
            "docx" | "xlsx" | "xlsm" => {
                let _ = self.open_target(p);
            }
            "json" => {
                let _ = self.load_template(&p);
            }
            _ => {}
        }
    }

    fn open_pdf(&mut self, p: PathBuf, password: Option<String>) {
        self.remember_dir(&p);
        let _ = self.worker.tx.send(Cmd::SetOcr(self.prefs.ocr.clone()));
        let _ = self.worker.tx.send(Cmd::Open { path: p, password });
        self.processing = true;
    }

    fn open_target(&mut self, p: PathBuf) -> Result<(), String> {
        self.remember_dir(&p);
        let t = match ext_of(&p).as_str() {
            "docx" => Target::Word { doc: docx::load(&p)?, path: p },
            "xlsx" | "xlsm" => Target::Excel { doc: xlsx::load(&p)?, path: p, sheet: 0 },
            _ => return Err(tr("仅支持 .docx / .xlsx / .xlsm").into()),
        };
        // Adjust mapping kinds when the document type changes
        let excel = t.is_excel();
        for m in &mut self.mappings {
            if excel && m.kind != FillKind::ExcelCell {
                m.kind = FillKind::ExcelCell;
                m.target.clear();
            } else if !excel && m.kind == FillKind::ExcelCell {
                m.kind = FillKind::WordReplace;
                m.target.clear();
            }
        }
        self.word_heights.clear();
        self.word_edit_heights.clear();
        self.word_table_heights.clear();
        self.word_prev_table_heights.clear();
        self.word_doc_gen = self.word_doc_gen.wrapping_add(1);
        self.old_cache_vals.clear();
        self.word_focus = None;
        self.word_cursor_char = 0;
        self.word_focus_req = first_word_focus(&t);
        self.pending_target = None;
        let is_word = matches!(t, Target::Word { .. });
        self.target = Some(t);
        if !self.pages.is_empty() {
            self.tab = CenterTab::Split;
            if is_word && self.word_mode == WordMode::Split {
                self.word_mode = WordMode::Preview;
            }
        } else if self.tab != CenterTab::Split {
            self.tab = CenterTab::Target;
        }
        Ok(())
    }

    fn reload_target(&mut self) {
        if let Some(t) = &self.target {
            let p = t.path().to_path_buf();
            let sheet = if let Target::Excel { sheet, .. } = t { *sheet } else { 0 };
            if self.open_target(p).is_ok() {
                if let Some(Target::Excel { sheet: s, doc, .. }) = &mut self.target {
                    *s = sheet.min(doc.sheets.len().saturating_sub(1));
                }
            }
        }
    }

    // ------------------------------------------------ Events

    fn poll_worker(&mut self, ctx: &egui::Context) {
        let now = Self::now(ctx);
        while let Ok(evt) = self.worker.rx.try_recv() {
            match evt {
                Evt::Opened { doc_id, path, sizes } => {
                    self.doc_id = doc_id;
                    self.pages = sizes.into_iter().map(|s| PageState { size: s, ..Default::default() }).collect();
                    self.pdf_path = Some(path);
                    self.current = 0;
                    self.textures.clear();
                    self.pending_render.clear();
                    self.pdf_refine = None;
                    self.clear_selection();
                    self.anchor = None;
                    self.hits_cache = None;
                    self.pending_target = None;
                    for m in &mut self.mappings {
                        m.source_lines.clear();
                    }
                    if self.target.is_some() {
                        self.tab = CenterTab::Split;
                        if matches!(&self.target, Some(Target::Word { .. })) && self.word_mode == WordMode::Split {
                            self.word_mode = WordMode::Preview;
                        }
                    } else if self.tab != CenterTab::Split {
                        self.tab = CenterTab::Pdf;
                    }
                    self.pending_rules = self.mappings.iter().any(|m| !m.rule.trim().is_empty());
                }
                Evt::NeedPassword { path, wrong } => {
                    self.processing = false;
                    self.password = Some((path, String::new(), wrong, true));
                }
                Evt::Page { doc_id, page, lines, ocr_lang, note } => {
                    if doc_id != self.doc_id {
                        continue;
                    }
                    if let Some(ps) = self.pages.get_mut(page) {
                        ps.lines = lines;
                        ps.done = true;
                        ps.ocr_lang = ocr_lang;
                        if let Some(n) = &note {
                            self.toasts.push(Toast { text: trf("第 {} 页：{}", &[&(page + 1), &n]), err: true, until: now + 6.0 });
                        }
                        ps.note = note;
                    }
                    let prev_selected = self.selected.clone();
                    self.selected.retain(|(p, _)| *p != page);
                    self.sync_selection_after_change(&prev_selected, false);
                    self.update_page_hits(page);
                }
                Evt::Rendered { doc_id, page, width, image } => {
                    if doc_id != self.doc_id {
                        continue;
                    }
                    // A newer, different size may still be on its way
                    if self.pending_render.get(&page) == Some(&width) {
                        self.pending_render.remove(&page);
                    }
                    let cur = self.current;
                    if page.abs_diff(cur) > 1 {
                        continue;
                    }
                    let tex = ctx.load_texture(format!("page-{doc_id}-{page}"), image, egui::TextureOptions::LINEAR);
                    self.textures.insert(page, (width, tex));
                    // Keep only the visible page and its neighbours to limit VRAM
                    self.textures.retain(|p, _| p.abs_diff(cur) <= 1);
                }
                Evt::RenderFailed { doc_id, page, width } => {
                    if doc_id == self.doc_id && self.pending_render.get(&page) == Some(&width) {
                        self.pending_render.remove(&page);
                    }
                }
                Evt::Finished { doc_id } => {
                    if doc_id == self.doc_id {
                        self.processing = false;
                        if self.pending_rules {
                            self.pending_rules = false;
                            let n = self.apply_rules();
                            if n > 0 {
                                self.toast(trf("已按模板规则自动提取 {} 项", &[&n]), false, now);
                            }
                        }
                    }
                }
                Evt::Error(e) => {
                    self.processing = false;
                    self.toast(e, true, now);
                }
            }
        }
    }

    fn handle_drops(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect());
        let now = Self::now(ctx);
        for p in dropped {
            match ext_of(&p).as_str() {
                "pdf" => self.open_pdf(p, None),
                "docx" | "xlsx" | "xlsm" => {
                    if let Err(e) = self.open_target(p) {
                        self.toast(e, true, now);
                    }
                }
                "json" => {
                    if let Err(e) = self.load_template(&p) {
                        self.toast(e, true, now);
                    }
                }
                _ => self.toast(trf("不支持的文件：{}", &[&(file_name(&p))]), true, now),
            }
        }
    }

    // ------------------------------------------------ Filter

    fn compute_hits(&mut self) {
        let unchanged = self.hits_cache.as_ref().is_some_and(|c| {
            let k = &c.key;
            k.q == self.filter
                && k.regex == self.filter_regex
                && k.case == self.filter_case
                && k.extract == self.filter_extract
                && k.all_pages == self.filter_all
                && (k.all_pages || k.page == self.current)
        });
        if unchanged {
            return;
        }
        self.anchor = None;
        let key = FilterKey {
            q: self.filter.clone(),
            regex: self.filter_regex,
            case: self.filter_case,
            extract: self.filter_extract,
            all_pages: self.filter_all,
            page: self.current,
        };
        self.filter_error = None;
        let q = self.filter.trim();
        let re = if q.is_empty() {
            None
        } else {
            let pat = if self.filter_regex { q.to_string() } else { regex::escape(q) };
            let pat = if self.filter_case { pat } else { format!("(?i){pat}") };
            match Regex::new(&pat) {
                Ok(r) => Some(r),
                Err(e) => {
                    self.filter_error = Some(trf("正则错误：{}", &[&(e.to_string().lines().last().unwrap_or(""))]));
                    None
                }
            }
        };
        let mut hits = Vec::new();
        let q_empty = q.is_empty();
        for (pi, ps) in self.pages.iter().enumerate() {
            if self.filter_all || pi == self.current {
                collect_page_hits(&ps.lines, pi, q_empty, re.as_ref(), self.filter_extract, &mut hits);
            }
        }
        self.hits_cache = Some(HitsCache { key, re, hits });
        if !self.selection_dirty && !self.selected.is_empty() {
            self.reset_selection_text();
        }
    }

    /// A page's text arrived: recompute only that page's hits (instead of the whole document)
    fn update_page_hits(&mut self, page: usize) {
        let Some(cache) = &mut self.hits_cache else { return };
        if !cache.key.all_pages && cache.key.page != page {
            return;
        }
        let Some(ps) = self.pages.get(page) else { return };
        let mut fresh = Vec::new();
        let q_empty = cache.key.q.trim().is_empty();
        collect_page_hits(&ps.lines, page, q_empty, cache.re.as_ref(), cache.key.extract, &mut fresh);
        let lo = cache.hits.partition_point(|h| h.page < page);
        let hi = cache.hits.partition_point(|h| h.page <= page);
        cache.hits.splice(lo..hi, fresh);
        if !self.selection_dirty && !self.selected.is_empty() {
            self.reset_selection_text();
        }
    }

    fn hits(&self) -> &[Hit] {
        self.hits_cache.as_ref().map(|c| c.hits.as_slice()).unwrap_or(&[])
    }

    /// Index of the hit for a line (hits are sorted by (page, idx))
    fn hit_index(&self, page: usize, idx: usize) -> Option<usize> {
        self.hits().binary_search_by(|h| (h.page, h.idx).cmp(&(page, idx))).ok()
    }

    /// Range of hits on one page
    fn page_hits(&self, page: usize) -> &[Hit] {
        let h = self.hits();
        let lo = h.partition_point(|x| x.page < page);
        let hi = h.partition_point(|x| x.page <= page);
        &h[lo..hi]
    }

    /// Line value: the matched part if "match only" is on and the line matches
    fn value_of(&self, page: usize, idx: usize) -> String {
        if self.filter_extract && !self.filter.trim().is_empty() {
            if let Some(v) = self.hit_index(page, idx).and_then(|i| self.hits()[i].value.as_ref()) {
                return v.clone();
            }
        }
        self.pages.get(page).and_then(|p| p.lines.get(idx)).map(|l| l.text.clone()).unwrap_or_default()
    }

    fn raw_selected_values(&self) -> Vec<String> {
        self.selected.iter().map(|(p, i)| self.value_of(*p, *i)).collect()
    }

    fn raw_selection_joined(&self) -> String {
        self.raw_selected_values().join("\n")
    }

    fn reset_selection_text(&mut self) {
        self.selection_text = self.raw_selection_joined();
        self.selection_dirty = false;
    }

    fn clear_selection(&mut self) {
        self.selected.clear();
        self.selection_text.clear();
        self.selection_dirty = false;
    }

    fn sync_selection_after_change(&mut self, prev_selected: &BTreeSet<(usize, usize)>, replaced: bool) {
        if self.selected.is_empty() {
            self.selection_text.clear();
            self.selection_dirty = false;
            return;
        }
        if !self.selection_dirty || replaced {
            self.reset_selection_text();
            return;
        }
        let added: Vec<(usize, usize)> = self.selected.difference(prev_selected).copied().collect();
        if !added.is_empty() {
            let suffix = added.iter().map(|&(p, i)| self.value_of(p, i)).collect::<Vec<_>>().join("\n");
            if !suffix.is_empty() {
                if !self.selection_text.is_empty() {
                    self.selection_text.push('\n');
                }
                self.selection_text.push_str(&suffix);
            }
            self.selection_dirty = self.selection_text != self.raw_selection_joined();
        }
    }

    fn selected_values(&self) -> Vec<String> {
        if self.selected.is_empty() {
            return Vec::new();
        }
        if !self.selection_dirty {
            return self.raw_selected_values();
        }
        self.selection_text.split('\n').map(|s| s.to_string()).collect()
    }

    fn selected_joined_text(&self) -> String {
        if self.selected.is_empty() {
            return String::new();
        }
        self.selection_text.clone()
    }

    fn selection_mapping_items(&self, keys: &[(usize, usize)]) -> Vec<(Vec<(usize, usize)>, String)> {
        if self.selection_dirty {
            map_edited_lines_to_sources(keys, &self.selection_text)
        } else {
            keys.iter().copied().map(|k| (vec![k], self.value_of(k.0, k.1))).collect()
        }
    }

    /// Export/copy scope: selection if any, else the filtered lines
    fn scope_lines(&self) -> Vec<(usize, TextLine)> {
        if self.selected.is_empty() {
            return self
                .hits()
                .iter()
                .filter_map(|h| {
                    let mut l = self.pages.get(h.page)?.lines.get(h.idx)?.clone();
                    l.text = self.value_of(h.page, h.idx);
                    Some((h.page, l))
                })
                .collect();
        }
        if !self.selection_dirty {
            return self
                .selected
                .iter()
                .filter_map(|&(p, i)| {
                    let mut l = self.pages.get(p)?.lines.get(i)?.clone();
                    l.text = self.value_of(p, i);
                    Some((p, l))
                })
                .collect();
        }
        let keys: Vec<(usize, usize)> = self.selected.iter().copied().collect();
        let edited: Vec<&str> = self.selection_text.split('\n').collect();
        if edited.len() == keys.len() {
            keys.into_iter()
                .zip(edited)
                .filter_map(|((p, i), txt)| {
                    let mut l = self.pages.get(p)?.lines.get(i)?.clone();
                    l.text = txt.to_string();
                    Some((p, l))
                })
                .collect()
        } else {
            let fallback = keys
                .first()
                .and_then(|&(p, i)| self.pages.get(p).and_then(|pg| pg.lines.get(i)).map(|l| (p, l.clone())))
                .unwrap_or_else(|| (0, TextLine { text: String::new(), rect: NormRect::default(), source: TextSource::Native }));
            edited
                .into_iter()
                .map(|txt| {
                    let mut l = fallback.1.clone();
                    l.text = txt.to_string();
                    (fallback.0, l)
                })
                .collect()
        }
    }

    fn full_text(&self) -> String {
        let mut s = String::new();
        for p in &self.pages {
            for l in &p.lines {
                s.push_str(&l.text);
                s.push('\n');
            }
        }
        s
    }

    // ------------------------------------------------ Mappings

    fn default_kind(&self) -> FillKind {
        match &self.target {
            Some(Target::Word { .. }) => FillKind::WordReplace,
            _ => FillKind::ExcelCell,
        }
    }

    fn pick_to_mapping(&self, pick: &Pick, offset: usize) -> Option<(FillKind, String)> {
        let down = self.prefs.fill_down;
        match (pick, &self.target) {
            (Pick::Excel { sheet, col, row }, Some(Target::Excel { doc, .. })) => {
                let (c, r) = if down { (*col, *row + offset as u32) } else { (*col + offset as u32, *row) };
                let name = doc.sheets.get(*sheet).cloned().unwrap_or_default();
                Some((FillKind::ExcelCell, format!("{}!{}{}", sheet_ref(&name), col_letter(c), r)))
            }
            (Pick::Placeholder(i), Some(Target::Word { doc, .. })) => {
                doc.placeholders.get(i + offset).map(|p| (FillKind::WordReplace, p.clone()))
            }
            (Pick::Table { t, r, c }, _) => {
                let (r, c) = if down { (r + offset, *c) } else { (*r, c + offset) };
                Some((FillKind::WordTable, format!("{t},{r},{c}")))
            }
            (Pick::Para { block, append }, _) => {
                let idx = block + 1 + offset;
                let suffix = if *append && offset == 0 { "+" } else { "" };
                Some((FillKind::WordPara, format!("{idx}{suffix}")))
            }
            (Pick::Append, _) => Some((FillKind::WordAppend, String::new())),
            _ => None,
        }
    }

    fn pick_label(&self, pick: &Pick) -> String {
        match (pick, &self.target) {
            (Pick::Excel { sheet, col, row }, Some(Target::Excel { doc, .. })) => {
                let name = doc.sheets.get(*sheet).cloned().unwrap_or_default();
                format!("{}!{}{}", sheet_ref(&name), col_letter(*col), row)
            }
            (Pick::Placeholder(i), Some(Target::Word { doc, .. })) => {
                doc.placeholders.get(*i).cloned().unwrap_or_default()
            }
            (Pick::Table { t, r, c }, _) => format!("{} ({r},{c})", trf("表格 {}", &[t])),
            (Pick::Para { block, append }, _) => {
                if *append {
                    trf("段落 {}（段末追加）", &[&(block + 1)])
                } else {
                    trf("段落 {}（替换）", &[&(block + 1)])
                }
            }
            (Pick::Append, _) => tr("文末追加").to_string(),
            _ => String::new(),
        }
    }

    fn pair_with_pick(&mut self, pick: Pick, keys: Vec<(usize, usize)>, now: f64) {
        if keys.is_empty() {
            self.pending_target = Some(pick);
            return;
        }
        let use_edited = self.selection_dirty && keys.iter().copied().collect::<BTreeSet<_>>() == self.selected;
        let items: Vec<(Vec<(usize, usize)>, String)> = if use_edited {
            self.selection_mapping_items(&keys)
        } else {
            keys.iter().copied().map(|k| (vec![k], self.value_of(k.0, k.1))).collect()
        };
        let first_idx = self.mappings.len();
        let n = items.len();
        let mut added = 0usize;
        // Single-slot targets (WordPara / WordAppend, or WordPlaceholder when not enough consecutive placeholders)
        let merge_single = match (&pick, &self.target) {
            (Pick::Para { .. } | Pick::Append, _) if n > 1 => Some("\n"),
            (Pick::Placeholder(i), Some(Target::Word { doc, .. })) if n > 1 && i + n > doc.placeholders.len() => Some(" "),
            _ => None,
        };
        if let Some(sep) = merge_single {
            if let Some((kind, target)) = self.pick_to_mapping(&pick, 0) {
                let value = if use_edited && matches!(pick, Pick::Para { .. } | Pick::Append) {
                    self.selection_text.clone()
                } else {
                    items.iter().map(|(_, v)| v.as_str()).collect::<Vec<_>>().join(sep)
                };
                self.mappings.push(Mapping { enabled: true, kind, target, value, rule: String::new(), source_lines: keys });
                added = 1;
            }
        } else {
            for (k, (source_lines, v)) in items.into_iter().enumerate() {
                if let Some((kind, target)) = self.pick_to_mapping(&pick, k) {
                    self.mappings.push(Mapping {
                        enabled: true,
                        kind,
                        target,
                        value: v,
                        rule: String::new(),
                        source_lines,
                    });
                    added += 1;
                }
            }
        }
        self.clear_selection();
        self.pending_target = None;
        if added == 0 {
            return;
        }
        if merge_single.is_none() && added < n {
            self.toast(trf("可用位置不足，已添加 {}/{} 条", &[&added, &n]), true, now);
        } else if added == 1 {
            self.toast(trf("已配对 #{}", &[&(first_idx + 1)]), false, now);
        } else {
            self.toast(trf("已添加 {} 条映射", &[&added]), false, now);
        }
    }

    fn commit_pdf_selection_if_pending(&mut self, keys: Vec<(usize, usize)>, now: f64) -> bool {
        let Some(pick) = self.pending_target.take() else { return false };
        if keys.is_empty() {
            self.pending_target = Some(pick);
            return false;
        }
        self.pair_with_pick(pick, keys, now);
        true
    }

    fn add_empty_for_pending_target(&mut self, now: f64) {
        let Some(pick) = self.pending_target.take() else { return };
        if let Some((kind, target)) = self.pick_to_mapping(&pick, 0) {
            self.mappings.push(Mapping { enabled: true, kind, target, value: String::new(), rule: String::new(), source_lines: vec![] });
            self.toast(tr("已添加映射"), false, now);
        }
    }

    fn apply_pick(&mut self, pick: Pick, now: f64) {
        if let Some(i) = self.active {
            if let Some((kind, target)) = self.pick_to_mapping(&pick, 0) {
                if let Some(m) = self.mappings.get_mut(i) {
                    m.kind = kind;
                    m.target = target;
                }
                // Jump to the next mapping without a target
                self.active = (i + 1..self.mappings.len())
                    .find(|&k| self.mappings[k].target.is_empty() && self.mappings[k].kind != FillKind::WordAppend);
            }
            self.pending_target = None;
            return;
        }
        if !self.selected.is_empty() {
            let keys: Vec<_> = self.selected.iter().copied().collect();
            self.pair_with_pick(pick, keys, now);
            return;
        }
        // No PDF content selected yet: arm this target position so the next PDF click pairs with it
        if self.pending_target.as_ref() == Some(&pick) {
            self.pending_target = None;
        } else {
            self.pending_target = Some(pick);
        }
    }

    fn add_selection_as_mappings(&mut self) {
        let kind = self.default_kind();
        let keys: Vec<(usize, usize)> = self.selected.iter().copied().collect();
        let items = self.selection_mapping_items(&keys);
        let first_new = self.mappings.len();
        for (source_lines, v) in items {
            self.mappings.push(Mapping {
                enabled: true,
                kind,
                target: String::new(),
                value: v,
                rule: String::new(),
                source_lines,
            });
        }
        if self.mappings.len() > first_new {
            self.clear_selection();
            self.pending_target = None;
            self.active = Some(first_new);
            if self.target.is_some() && self.tab == CenterTab::Pdf {
                self.tab = CenterTab::Target;
            }
        }
    }

    fn apply_rules(&mut self) -> usize {
        let text = self.full_text();
        let mut n = 0;
        for m in &mut self.mappings {
            let rule = m.rule.trim();
            if rule.is_empty() {
                continue;
            }
            if let Ok(re) = Regex::new(rule) {
                if let Some(caps) = re.captures(&text) {
                    let v = caps.get(1).unwrap_or_else(|| caps.get(0).unwrap()).as_str().trim().to_string();
                    m.value = v;
                    n += 1;
                } else {
                    m.value.clear();
                }
            }
        }
        n
    }

    fn old_value(&self, m: &Mapping) -> Option<String> {
        match &self.target {
            Some(Target::Excel { doc, sheet, .. }) => {
                if m.kind != FillKind::ExcelCell {
                    return None;
                }
                let (s, c, r) = doc.resolve(&m.target, *sheet)?;
                let v = doc.value(s, c, r);
                Some(if v.is_empty() { tr("（空）").into() } else { v })
            }
            Some(Target::Word { doc, .. }) => doc.describe_old(m),
            None => None,
        }
    }

    fn save_template(&mut self, now: f64) {
        let Some(p) = self.dialog().add_filter(tr("PDF Text Export 模板"), &["json"]).set_file_name(tr("填充模板.json")).save_file() else {
            return;
        };
        let t = Template {
            name: p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(),
            mappings: self.mappings.clone(),
        };
        match serde_json::to_string_pretty(&t).map_err(|e| e.to_string()).and_then(|s| std::fs::write(&p, s).map_err(|e| e.to_string())) {
            Ok(_) => self.toast(trf("模板已保存：{}", &[&(file_name(&p))]), false, now),
            Err(e) => self.toast(trf("保存模板失败：{}", &[&e]), true, now),
        }
    }

    fn load_template(&mut self, p: &Path) -> Result<(), String> {
        let s = std::fs::read_to_string(p).map_err(|e| e.to_string())?;
        let t: Template = serde_json::from_str(&s).map_err(|e| trf("模板格式错误：{}", &[&e]))?;
        self.mappings = t.mappings;
        self.active = None;
        if !self.pages.is_empty() {
            self.apply_rules();
        }
        Ok(())
    }

    fn ready_mapping_count(&self) -> usize {
        self.mappings
            .iter()
            .filter(|m| m.enabled && (!m.target.trim().is_empty() || m.kind == FillKind::WordAppend))
            .count()
    }

    fn can_fill(&self) -> bool {
        let word_dirty = matches!(&self.target, Some(Target::Word { doc, .. }) if doc.is_dirty());
        self.target.is_some() && (self.ready_mapping_count() > 0 || word_dirty)
    }

    fn default_filled_path(&self, src: &Path) -> PathBuf {
        let ext = ext_of(src);
        let stem = src.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let dir = src.parent().unwrap_or_else(|| Path::new("."));
        let base_name = trf("{}_已填充.{}", &[&stem, &ext]);
        let candidate = dir.join(&base_name);
        if candidate != src {
            return candidate;
        }
        for n in 2..=999 {
            let alt = dir.join(format!("{stem}_{n}.{ext}"));
            if alt != src {
                return alt;
            }
        }
        candidate
    }

    fn execute_fill(&mut self, out: PathBuf, now: f64) {
        let Some(t) = &self.target else {
            self.toast(tr("请先打开要填入的 Word / Excel 文件"), true, now);
            return;
        };
        let src = t.path().to_path_buf();
        let result = match t {
            Target::Word { doc, .. } => {
                let edits = doc.pending_edits();
                docx::fill_with_edits(&src, &out, &self.mappings, Some(&edits))
            }
            Target::Excel { sheet, .. } => xlsx::fill(&src, &out, &self.mappings, *sheet, self.prefs.numeric),
        };
        match result {
            Ok(mut lines) => {
                let ok = lines.iter().filter(|l| l.starts_with('✔')).count();
                let total = lines.len();
                lines.insert(0, trf("输出文件：{}", &[&out.display()]));
                self.report = Some(Report { title: trf("写入完成：成功 {} / {} 条", &[&ok, &total]), lines, out: Some(out.clone()) });
                if out == src {
                    self.reload_target();
                }
            }
            Err(e) => self.report = Some(Report { title: tr("写入失败").into(), lines: vec![e], out: None }),
        }
    }

    fn do_quick_fill(&mut self, now: f64) {
        let Some(t) = &self.target else {
            self.toast(tr("请先打开要填入的 Word / Excel 文件"), true, now);
            return;
        };
        if !self.can_fill() {
            self.toast(tr("请先为待填项指定目标位置"), true, now);
            return;
        }
        let out = self.default_filled_path(t.path());
        self.execute_fill(out, now);
    }

    fn do_fill(&mut self, now: f64) {
        let Some(t) = &self.target else {
            self.toast(tr("请先打开要填入的 Word / Excel 文件"), true, now);
            return;
        };
        let src = t.path().to_path_buf();
        let ext = ext_of(&src);
        let stem = src.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let mut d = rfd::FileDialog::new().set_file_name(trf("{}_已填充.{}", &[&stem, &ext])).add_filter(ext.to_uppercase(), &[ext.as_str()]);
        if let Some(dir) = src.parent() {
            d = d.set_directory(dir);
        }
        let Some(out) = d.save_file() else { return };
        self.execute_fill(out, now);
    }

    fn export(&mut self, kind: &str, now: f64) {
        let lines = self.scope_lines();
        if lines.is_empty() {
            self.toast(tr("没有可导出的内容"), true, now);
            return;
        }
        let stem = self.pdf_path.as_ref().and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().to_string()).unwrap_or(tr("导出").into());
        let Some(path) = self.dialog().add_filter(kind.to_uppercase(), &[kind]).set_file_name(trf("{}_提取.{}", &[&stem, &kind])).save_file() else {
            return;
        };
        let refs: Vec<(usize, &TextLine)> = lines.iter().map(|(p, l)| (*p, l)).collect();
        let r = match kind {
            "txt" => std::fs::write(&path, lines.iter().map(|(_, l)| l.text.as_str()).collect::<Vec<_>>().join("\r\n")).map_err(|e| e.to_string()),
            "docx" => docx::export_new(&path, &refs),
            _ => xlsx::export_new(&path, &refs),
        };
        match r {
            Ok(_) => self.report = Some(Report { title: trf("已导出 {} 行", &[&lines.len()]), lines: vec![path.display().to_string()], out: Some(path) }),
            Err(e) => self.toast(trf("导出失败：{}", &[&e]), true, now),
        }
    }

    fn copy_selection(&mut self, ctx: &egui::Context) {
        let now = Self::now(ctx);
        if !self.selected.is_empty() {
            if self.selection_text.is_empty() {
                self.toast(tr("没有可复制的内容"), true, now);
                return;
            }
            let line_cnt = self.selection_text.split('\n').count();
            ctx.copy_text(self.selection_text.clone());
            self.toast(trf("已复制 {} 行到剪贴板", &[&line_cnt]), false, now);
            return;
        }
        let lines = self.scope_lines();
        if lines.is_empty() {
            self.toast(tr("没有可复制的内容"), true, now);
            return;
        }
        let text = lines.iter().map(|(_, l)| l.text.as_str()).collect::<Vec<_>>().join("\n");
        ctx.copy_text(text);
        self.toast(trf("已复制 {} 行到剪贴板", &[&lines.len()]), false, now);
    }

    fn reprocess(&mut self, pages: Vec<usize>, force_ocr: bool) {
        if self.pdf_path.is_none() {
            return;
        }
        let _ = self.worker.tx.send(Cmd::SetOcr(self.prefs.ocr.clone()));
        for p in &pages {
            if let Some(ps) = self.pages.get_mut(*p) {
                ps.done = false;
            }
        }
        let _ = self.worker.tx.send(Cmd::Reprocess { pages, force_ocr });
        self.processing = true;
    }

    // ================================================================ UI

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        let p = palette(self.prefs.dark);
        let dark = self.prefs.dark;
        let now = Self::now(ui.ctx());
        // Immersive title bar: the whole bar is the native caption (see chrome.rs), except the
        // controls in `holes`. Windows handles drag, snap and double-click maximize itself.
        let maximized = ui.ctx().input(|i| i.viewport().maximized.unwrap_or(false));
        let bar = ui.max_rect().with_min_x(ui.ctx().content_rect().left());
        if !crate::chrome::active() {
            // Fallback without the native subclass: whole bar is an egui drag area, registered
            // first so later widgets take priority
            let drag = ui.interact(bar, ui.scope_id().with("title_drag"), Sense::click_and_drag());
            if drag.double_clicked() {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
            } else if drag.drag_started_by(egui::PointerButton::Primary) {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }
        }
        let mut holes: Vec<Rect> = Vec::with_capacity(2);
        let before = self.prefs.ocr.clone();
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            // Logo
            let (logo, _) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::hover());
            ui.painter().rect_filled(logo, CornerRadius::same(7), p.accent);
            icons::paint(ui.painter(), logo.shrink(5.0), Icon::File, Color32::WHITE);
            ui.add_space(2.0);
            let ppp = ui.ctx().pixels_per_point();
            ui.label(RichText::new("PDF Text Export").strong().size(theme::snap_font(14.5, ppp)).color(ui.visuals().strong_text_color()));
            ui.add_space(14.0);
            let target_label = tr("目标文档");
            let split_label = tr("双栏");
            let tabs_left = ui.cursor().left();
            let prev_tab = self.tab;
            segmented(
                ui,
                "center_tab",
                &mut self.tab,
                &[
                    (CenterTab::Pdf, Some(Icon::File), "PDF"),
                    (CenterTab::Split, Some(Icon::Columns), split_label),
                    (CenterTab::Target, Some(Icon::Table), target_label),
                ],
                false,
                dark,
            );
            if self.tab != prev_tab
                && self.tab == CenterTab::Split
                && matches!(&self.target, Some(Target::Word { .. }))
                && self.word_mode == WordMode::Split
            {
                self.word_mode = WordMode::Preview;
            }
            holes.push(Rect::from_x_y_ranges(tabs_left..=ui.cursor().left(), bar.y_range()));
            if self.processing {
                let bar_w = if ui.available_width() < 620.0 { 52.0 } else { 88.0 };
                ui.add_space(8.0);
                let done = self.pages.iter().filter(|p| p.done).count();
                let total = self.pages.len().max(1);
                let frac = (done as f32 / total as f32).clamp(0.0, 1.0);
                let (track, _) = ui.allocate_exact_size(egui::vec2(bar_w, 6.0), Sense::hover());
                ui.painter().rect_filled(track, CornerRadius::same(3), p.track);
                if frac > 0.0 {
                    let fill_rect = Rect::from_min_size(track.min, egui::vec2((track.width() * frac).max(6.0), track.height()));
                    ui.painter().rect_filled(fill_rect, CornerRadius::same(3), p.accent);
                }
                ui.add_space(2.0);
                ui.label(RichText::new(format!("{done}/{total}")).small().color(p.muted));
            }

            let right = ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                if icons::window_button(ui, WinCtl::Close, tr("关闭")).clicked() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
                let (kind, tip) = if maximized { (WinCtl::Restore, tr("向下还原")) } else { (WinCtl::Maximize, tr("最大化")) };
                if icons::window_button(ui, kind, tip).clicked() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
                }
                if icons::window_button(ui, WinCtl::Minimize, tr("最小化")).clicked() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                }
                ui.add_space(10.0);
                ui.spacing_mut().item_spacing.x = 4.0;
                let settings_id = ui.scope_id().with("settings_btn");
                let settings_open = egui::Popup::is_id_open(ui.ctx(), settings_id.with("popup"));
                let settings = icons::button_active(ui, settings_id, Icon::Settings, settings_open, tr("设置"));
                self.settings_menu(&settings);
                let (icon, tip) = if dark { (Icon::Sun, tr("切换到浅色")) } else { (Icon::Moon, tr("切换到深色")) };
                if icons::button(ui, icon, tip).clicked() {
                    self.prefs.dark = !self.prefs.dark;
                    theme::apply(ui.ctx(), self.prefs.dark);
                }
                icons::toggle(ui, Icon::PanelRight, &mut self.prefs.show_text_panel, tr("显示/隐藏右侧文字列表"));
                // Top bar icon notification when an update is available, downloading, or ready to restart
                match &self.updater.state {
                    crate::update::State::Available(r) => {
                        let tip = trf("新版本 v{}", &[&r.version]);
                        if icons::notify_button(ui, Icon::Bell, p.accent, p.accent_soft, Some(p.accent), p.canvas, &tip).clicked() {
                            self.updater.dialog = true;
                        }
                    }
                    crate::update::State::Downloading(_) => {
                        let box_size = ui.spacing().interact_size.y;
                        let (rect, resp) = ui.allocate_exact_size(Vec2::splat(box_size), Sense::click());
                        let bg = if resp.hovered() { p.accent_soft.lerp_to_gamma(p.accent, 0.12) } else { p.accent_soft };
                        ui.painter().rect_filled(rect, CornerRadius::same(8), bg);
                        paint_spinner(ui, rect.center(), 7.0, p.accent);
                        if resp.on_hover_text(tr("正在下载更新…")).clicked() {
                            self.updater.dialog = true;
                        }
                    }
                    crate::update::State::Ready { .. } => {
                        let soft = p.ok.gamma_multiply(if dark { 0.18 } else { 0.14 });
                        if icons::notify_button(ui, Icon::Bell, p.ok, soft, Some(p.ok), p.canvas, tr("重启以完成更新")).clicked() {
                            self.updater.dialog = true;
                        }
                    }
                    _ => {}
                }
                ui.add_space(6.0);
                vdivider(ui, dark);
                ui.add_space(6.0);
                ui.spacing_mut().item_spacing.x = 8.0;
                if button(ui, Some(Icon::Table), "Word / Excel", Btn::Secondary, dark).on_hover_text(tr("打开 Word / Excel")).clicked() {
                    if let Some(f) = self.dialog().add_filter("Word / Excel", &["docx", "xlsx", "xlsm"]).pick_file() {
                        if let Err(e) = self.open_target(f) {
                            self.toast(e, true, now);
                        }
                    }
                }
                if button(ui, Some(Icon::Folder), tr("打开 PDF"), Btn::Primary, dark).on_hover_text("Ctrl+O").clicked() {
                    if let Some(f) = self.dialog().add_filter("PDF", &["pdf"]).pick_file() {
                        self.open_pdf(f, None);
                    }
                }
                // Only the buttons block dragging; the (possibly wide) file name stays draggable
                let controls = ui.min_rect();
                if let Some(path) = &self.pdf_path {
                    ui.add_space(4.0);
                    ui.add(egui::Label::new(RichText::new(file_name(path)).color(p.muted)).truncate().selectable(false));
                }
                controls
            });
            holes.push(right.inner);
        });
        self.caption = (bar, holes);
        if self.prefs.ocr != before && !self.pages.is_empty() {
            let only_dpi = self.prefs.ocr.mode == before.mode && self.prefs.ocr.lang == before.lang;
            if only_dpi {
                let _ = self.worker.tx.send(Cmd::SetOcr(self.prefs.ocr.clone()));
            } else {
                self.reprocess((0..self.pages.len()).collect(), false);
            }
        }
    }

    fn settings_menu(&mut self, settings: &egui::Response) {
        let ctx = settings.ctx.clone();
        let dark = self.prefs.dark;
        let p = palette(dark);
        let popup_frame = egui::Frame::new()
            .fill(p.canvas)
            .stroke(Stroke::new(theme::hairline(ctx.pixels_per_point()), if dark { Color32::from_rgb(54, 54, 62) } else { p.border }))
            .corner_radius(CornerRadius::same(12))
            .shadow(ctx.global_style().visuals.window_shadow)
            .inner_margin(egui::Margin::same(12));
        let max_h = (ctx.content_rect().height() - 116.0).max(240.0);
        egui::Popup::from_toggle_button_response(settings)
            .layout(Layout::top_down_justified(Align::Min))
            .align(egui::RectAlign::BOTTOM_END)
            .gap(6.0)
            .frame(popup_frame)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_width(368.0);
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.horizontal(|ui| {
                    icons::show(ui, Icon::Settings, 15.0, p.accent);
                    ui.add_space(2.0);
                    ui.label(RichText::new(tr("设置")).size(15.0).strong().color(ui.visuals().strong_text_color()));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if icons::small_button(ui, Icon::Close, tr("关闭")).clicked() {
                            ui.close();
                        }
                    });
                });
                ui.add_space(10.0);

                egui::ScrollArea::vertical().id_salt("settings_scroll").max_height(max_h).auto_shrink([false, true]).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 0.0;

                    settings_section(ui, tr("常规"), dark, |ui| {
                        ui.label(RichText::new(tr("界面语言")).size(13.0).color(ui.visuals().text_color()));
                        let mut lang_opts = Vec::with_capacity(1 + Lang::ALL.len());
                        lang_opts.push((None, None, tr("跟随系统")));
                        for l in Lang::ALL {
                            lang_opts.push((Some(l), None, l.native_name()));
                        }
                        if segmented_fill(ui, "ui_lang", &mut self.prefs.lang, &lang_opts, dark) {
                            i18n::set(self.prefs.lang.unwrap_or_else(i18n::system_lang));
                            ui.ctx().request_repaint();
                        }
                        hdivider(ui, dark);
                        toggle_row(ui, "show_boxes", &mut self.prefs.show_boxes, tr("预览中显示文字框"), dark);
                        hdivider(ui, dark);
                        toggle_row(ui, "excel_numeric", &mut self.prefs.numeric, tr("Excel：数字按数值写入"), dark);
                    });

                    ui.add_space(10.0);

                    settings_section(ui, "OCR", dark, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(tr("模式")).size(13.0).color(ui.visuals().text_color()));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                segmented(
                                    ui,
                                    "ocr_mode",
                                    &mut self.prefs.ocr.mode,
                                    &[(OcrMode::Auto, None, tr("自动")), (OcrMode::Always, None, tr("总是")), (OcrMode::Never, None, tr("不使用"))],
                                    false,
                                    dark,
                                );
                            });
                        });
                        hdivider(ui, dark);
                        ui.label(RichText::new(tr("识别语言")).size(13.0).color(ui.visuals().text_color()));
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                            let cur = self.prefs.ocr.lang.clone();
                            let mut pick_lang = |ui: &mut egui::Ui, tag: &str, label: &str, tip: Option<&str>, err: bool| {
                                let sel = self.prefs.ocr.lang == tag;
                                let mut resp = choice_chip(ui, sel, label, err, dark);
                                if let Some(t) = tip {
                                    resp = resp.on_hover_text(t);
                                }
                                if resp.clicked() && !sel {
                                    self.prefs.ocr.lang = tag.to_string();
                                }
                            };
                            pick_lang(ui, "auto", tr("自动"), None, false);
                            for (tag, name) in self.ocr_langs.clone() {
                                pick_lang(ui, &tag, &name, Some(&tag), false);
                            }
                            if cur != "auto" && !self.ocr_langs.iter().any(|(t, _)| *t == cur) {
                                let missing = trf("{}（未安装）", &[&cur]);
                                pick_lang(ui, &cur, &missing, Some(&cur), true);
                            }
                        });
                        if self.ocr_langs.is_empty() {
                            ui.horizontal(|ui| {
                                icons::show(ui, Icon::Alert, 13.0, p.err);
                                ui.label(RichText::new(tr("系统未安装 OCR 语言包")).small().color(p.err));
                            });
                        }
                        hdivider(ui, dark);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(tr("清晰度")).size(13.0).color(ui.visuals().text_color()));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                badge(ui, &format!("{} DPI", self.prefs.ocr.dpi), p.accent);
                            });
                        });
                        dpi_slider(ui, "ocr_dpi", &mut self.prefs.ocr.dpi, dark);
                    });

                    ui.add_space(10.0);

                    settings_section(ui, tr("关于"), dark, |ui| {
                        ui.horizontal(|ui| {
                            let (logo, _) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::hover());
                            ui.painter().rect_filled(logo, CornerRadius::same(6), p.accent);
                            icons::paint(ui.painter(), logo.shrink(4.5), Icon::File, Color32::WHITE);
                            ui.add_space(2.0);
                            ui.label(RichText::new("PDF Text Export").size(13.5).strong().color(ui.visuals().strong_text_color()));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                badge(ui, &format!("v{}", crate::update::CURRENT), p.muted);
                            });
                        });
                        hdivider(ui, dark);
                        toggle_row(ui, "auto_update", &mut self.prefs.auto_update, tr("启动时自动检查更新"), dark);
                        hdivider(ui, dark);
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
                            match &self.updater.state {
                                crate::update::State::Available(r) => {
                                    let label = trf("新版本 v{}", &[&r.version]);
                                    if button(ui, Some(Icon::Bell), &label, Btn::Primary, dark).clicked() {
                                        self.updater.dialog = true;
                                        ui.close();
                                    }
                                }
                                crate::update::State::Downloading(_) => {
                                    ui.add_enabled_ui(false, |ui| {
                                        button(ui, Some(Icon::Download), tr("正在下载更新…"), Btn::Secondary, dark);
                                    });
                                }
                                crate::update::State::Ready { .. } => {
                                    if button(ui, Some(Icon::Refresh), tr("重启以完成更新"), Btn::Primary, dark).clicked() {
                                        self.updater.dialog = true;
                                        ui.close();
                                    }
                                }
                                crate::update::State::Idle | crate::update::State::Checking => {
                                    let checking = matches!(self.updater.state, crate::update::State::Checking);
                                    let label = if checking { tr("正在检查…") } else { tr("检查更新") };
                                    let check_btn = ui.add_enabled_ui(!checking, |ui| button(ui, Some(Icon::Refresh), label, Btn::Secondary, dark)).inner;
                                    if check_btn.clicked() {
                                        self.updater.check(&ctx, true);
                                    }
                                }
                            }
                            if button(ui, Some(Icon::File), tr("开源许可"), Btn::Secondary, dark).clicked() {
                                self.licenses_dialog = true;
                                ui.close();
                            }
                            let issues_url = format!("https://github.com/{}/issues", crate::update::REPO);
                            if button(ui, Some(Icon::Bug), tr("BUG 报告"), Btn::Secondary, dark)
                                .on_hover_text(&issues_url)
                                .clicked()
                            {
                                crate::update::open_page(&issues_url);
                            }
                        });
                    });
                });
            });
    }

    fn pages_panel(&mut self, ui: &mut egui::Ui) {
        let p = palette(self.prefs.dark);
        let filtering = !self.filter.trim().is_empty();
        let mut goto = None;
        ui.horizontal(|ui| {
            ui.add_space(4.0);
            ui.label(RichText::new(tr("页面")).small().strong().color(p.muted));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(4.0);
                ui.label(RichText::new(self.pages.len().to_string()).small().color(p.muted));
            });
        });
        ui.add_space(4.0);
        egui::ScrollArea::vertical().auto_shrink([false, false]).show_rows(ui, 44.0, self.pages.len(), |ui, range| {
            ui.spacing_mut().item_spacing.y = 4.0;
            for i in range {
                let ps = &self.pages[i];
                let selected = i == self.current;
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 40.0), Sense::click());
                let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                let bg = if selected {
                    p.accent_soft
                } else if resp.hovered() {
                    p.hover
                } else {
                    Color32::TRANSPARENT
                };
                ui.painter().rect_filled(rect, CornerRadius::same(8), bg);
                if selected {
                    let bar = Rect::from_center_size(egui::pos2(rect.left() + 3.0, rect.center().y), egui::vec2(3.0, 20.0));
                    ui.painter().rect_filled(bar, CornerRadius::same(2), p.accent);
                }
                let ppp = ui.ctx().pixels_per_point();
                let title_color = if selected { p.accent } else { ui.visuals().strong_text_color() };
                ui.painter().text(
                    rect.left_center() + egui::vec2(12.0, -7.5),
                    Align2::LEFT_CENTER,
                    trf("第 {} 页", &[&(i + 1)]),
                    theme::font(13.0, ppp),
                    title_color,
                );
                let (sub, sub_col) = if !ps.done {
                    ("…".to_string(), p.accent)
                } else if ps.ocr_lang.is_some() {
                    (trf("OCR · {} 行", &[&ps.lines.len()]), p.muted)
                } else if ps.lines.is_empty() {
                    (tr("无文字").to_string(), p.muted)
                } else {
                    (trf("{} 行", &[&ps.lines.len()]), p.muted)
                };
                ui.painter().text(rect.left_center() + egui::vec2(12.0, 8.5), Align2::LEFT_CENTER, sub, theme::font(11.0, ppp), sub_col);
                let n = if filtering { self.page_hits(i).len() } else { 0 };
                if n > 0 {
                    let g = ui.painter().layout_no_wrap(n.to_string(), theme::font(10.5, ppp), Color32::WHITE);
                    let w = (g.size().x + 10.0).max(18.0);
                    let pill = Rect::from_center_size(rect.right_center() - egui::vec2(8.0 + w / 2.0, 0.0), egui::vec2(w, 16.0));
                    ui.painter().rect_filled(pill, CornerRadius::same(8), p.accent);
                    ui.painter().galley(pill.center() - g.size() / 2.0, g, Color32::WHITE);
                } else if let Some(note) = &ps.note {
                    let dot = Rect::from_center_size(rect.right_center() - egui::vec2(12.0, 0.0), Vec2::splat(13.0));
                    icons::paint(ui.painter(), dot, Icon::Alert, p.warn);
                    if resp.hovered() {
                        resp.clone().on_hover_text(note);
                    }
                }
                if resp.clicked() {
                    goto = Some(i);
                }
            }
        });
        if let Some(i) = goto {
            self.current = i;
            self.compute_hits();
            if self.tab == CenterTab::Target {
                self.tab = CenterTab::Pdf;
            }
        }
    }

    fn text_panel(&mut self, ui: &mut egui::Ui) {
        let p = palette(self.prefs.dark);
        let dark = self.prefs.dark;
        let ctx = ui.ctx().clone();
        let now = Self::now(&ctx);
        // Search field with inline toggles
        let search_id = ui.scope_id().with("filter_input");
        let focused = ctx.memory(|m| m.has_focus(search_id));
        let border_col = if self.filter_error.is_some() { p.err } else if focused { p.accent } else { p.border };
        egui::Frame::new()
            .fill(ui.visuals().extreme_bg_color)
            .stroke(Stroke::new(1.0, border_col))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(egui::Margin { left: 10, right: 5, top: 3, bottom: 3 })
            .show(ui, |ui| {
                let row_w = ui.available_width();
                ui.allocate_ui_with_layout(egui::vec2(row_w, 24.0), Layout::left_to_right(Align::Center), |ui| {
                    ui.spacing_mut().interact_size.y = 24.0;
                    ui.spacing_mut().item_spacing.x = 4.0;
                    icons::show(ui, Icon::Search, 14.0, if focused { p.accent } else { p.muted });
                    ui.add_space(2.0);
                    let mut error_resp: Option<egui::Response> = None;
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 3.0;
                        chip_toggle(ui, &mut self.filter_extract, "$1", tr("仅取匹配"), dark);
                        chip_toggle(ui, &mut self.filter_case, "Aa", tr("区分大小写"), dark);
                        chip_toggle(ui, &mut self.filter_regex, ".*", tr("正则"), dark);
                        if !self.filter.is_empty() && icons::small_button(ui, Icon::Close, tr("清空")).clicked() {
                            self.filter.clear();
                        }
                        let edit_w = (ui.available_width() - 2.0).max(40.0);
                        ui.allocate_ui_with_layout(egui::vec2(edit_w, 24.0), Layout::left_to_right(Align::Center), |ui| {
                            let r = ui.add(
                                egui::TextEdit::singleline(&mut self.filter)
                                    .id(search_id)
                                    .hint_text(format!("{} (Ctrl+F)", tr("搜索")))
                                    .frame(egui::Frame::NONE)
                                    .margin(egui::Margin::ZERO)
                                    .align(Align2::LEFT_CENTER)
                                    .min_size(egui::vec2(edit_w, 24.0))
                                    .desired_width(edit_w),
                            );
                            if self.focus_search {
                                r.request_focus();
                                self.focus_search = false;
                            }
                            error_resp = Some(r);
                        });
                    });
                    if let (Some(e), Some(r)) = (&self.filter_error, error_resp) {
                        r.on_hover_text(e);
                    }
                });
            });
        if let Some(err) = &self.filter_error {
            ui.add_space(3.0);
            ui.horizontal(|ui| {
                ui.add_space(2.0);
                icons::show(ui, Icon::Alert, 12.0, p.err);
                ui.add(egui::Label::new(RichText::new(err).small().color(p.err)).truncate());
            });
        }
        ui.add_space(3.0);
        let hits_len = self.hits().len();
        ui.horizontal(|ui| {
            segmented(ui, "scope", &mut self.filter_all, &[(false, None, tr("本页")), (true, None, tr("全部页"))], false, dark);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                if icons::button(ui, Icon::Check, &format!("{}  Ctrl+A", tr("全选"))).clicked() {
                    let prev_selected = self.selected.clone();
                    let keys: Vec<_> = self.hits().iter().map(|h| (h.page, h.idx)).collect();
                    self.selected.extend(keys);
                    self.sync_selection_after_change(&prev_selected, false);
                }
                if !self.selected.is_empty() {
                    if icons::button(ui, Icon::Close, tr("取消选择")).clicked() {
                        self.clear_selection();
                    }
                    badge_tinted(ui, &self.selected.len().to_string(), p.accent, p.accent_soft);
                } else if !self.pages.is_empty() {
                    let total: usize = if self.filter_all { self.pages.iter().map(|p| p.lines.len()).sum() } else { self.pages.get(self.current).map(|p| p.lines.len()).unwrap_or(0) };
                    let t = if self.filter.trim().is_empty() { total.to_string() } else { format!("{hits_len} / {total}") };
                    ui.label(RichText::new(t).small().color(p.muted));
                }
            });
        });
        ui.add_space(2.0);

        // Bottom actions (laid out first; selected editor and list take the rest)
        egui::Panel::bottom("text_actions").show_separator_line(false).frame(egui::Frame::new().inner_margin(egui::Margin { left: 0, right: 0, top: 8, bottom: 0 })).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                let label = if self.selected.is_empty() { tr("复制全部") } else { tr("复制选中") };
                if button(ui, Some(Icon::Copy), label, Btn::Primary, dark).on_hover_text("Ctrl+C").clicked() {
                    self.copy_selection(&ctx);
                }
                ui.add_enabled_ui(!self.selected.is_empty(), |ui| {
                    if button(ui, Some(Icon::Plus), tr("加入映射"), Btn::Secondary, dark).clicked() {
                        self.add_selection_as_mappings();
                    }
                });
                let export = button(ui, Some(Icon::Download), tr("导出"), Btn::Secondary, dark);
                egui::Popup::menu(&export).show(|ui| {
                    ui.set_min_width(180.0);
                    if ui.button(tr("文本文件 (.txt)")).clicked() {
                        ui.close();
                        self.export("txt", now);
                    }
                    if ui.button(tr("新 Word 文档 (.docx)")).clicked() {
                        ui.close();
                        self.export("docx", now);
                    }
                    if ui.button(tr("新 Excel 表格 (.xlsx)")).clicked() {
                        ui.close();
                        self.export("xlsx", now);
                    }
                });
            });
        });

        if !self.selected.is_empty() {
            if self.focus_selection_edit {
                self.selection_expanded = true;
                if self.selection_mode == SelectionMode::Preview {
                    self.selection_mode = SelectionMode::Split;
                }
            }
            let avail_h = ui.available_height();
            let card_h = if self.selection_expanded {
                (avail_h * 0.48).clamp(170.0, 330.0).min((avail_h - 90.0).max(120.0))
            } else {
                40.0
            };
            egui::Panel::bottom("selected_text_box")
                .exact_size(card_h)
                .show_separator_line(false)
                .frame(egui::Frame::new().inner_margin(egui::Margin { left: 0, right: 0, top: 6, bottom: 0 }))
                .show(ui, |ui| self.selected_text_card(ui));
        }

        // Empty states when no PDF or zero hits
        if self.pages.is_empty() {
            let r = ui.available_rect_before_wrap();
            ui.scope_builder(egui::UiBuilder::new().max_rect(r), |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space((r.height() * 0.5 - 52.0).max(12.0));
                    let (ic, _) = ui.allocate_exact_size(Vec2::splat(44.0), Sense::hover());
                    ui.painter().rect_filled(ic, CornerRadius::same(12), ui.visuals().faint_bg_color);
                    icons::paint(ui.painter(), ic.shrink(11.0), Icon::TextBox, p.muted);
                    ui.add_space(10.0);
                    ui.label(RichText::new(tr("打开 PDF 后在此查看与筛选提取的文字")).color(p.muted));
                    ui.add_space(2.0);
                    ui.label(RichText::new(tr("支持关键词、正则过滤与一键加入映射")).small().color(p.muted.gamma_multiply(0.8)));
                });
            });
            return;
        }

        let n = self.hits().len();
        if n == 0 {
            let r = ui.available_rect_before_wrap();
            ui.scope_builder(egui::UiBuilder::new().max_rect(r), |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space((r.height() * 0.5 - 52.0).max(12.0));
                    if !self.filter.trim().is_empty() {
                        icons::show(ui, Icon::Search, 26.0, p.muted);
                        ui.add_space(8.0);
                        ui.label(RichText::new(tr("没有匹配的内容")).color(p.muted));
                        ui.add_space(10.0);
                        if button(ui, Some(Icon::Close), tr("清空搜索"), Btn::Secondary, dark).clicked() {
                            self.filter.clear();
                        }
                    } else if let Some(ps) = self.pages.get(self.current)
                        && ps.done
                        && ps.lines.is_empty()
                    {
                        icons::show(ui, Icon::Scan, 26.0, p.muted);
                        ui.add_space(8.0);
                        ui.label(RichText::new(tr("本页未识别到文字")).color(p.muted));
                        ui.add_space(2.0);
                        ui.label(RichText::new(tr("可尝试对当前页执行强制 OCR 识别")).small().color(p.muted.gamma_multiply(0.8)));
                        ui.add_space(10.0);
                        if button(ui, Some(Icon::Scan), tr("本页强制 OCR"), Btn::Secondary, dark).clicked() {
                            self.reprocess(vec![self.current], true);
                        }
                    } else {
                        spinner(ui, p.muted);
                    }
                });
            });
            return;
        }

        // Map (page, line_idx) -> first active mapping index for hover synchronization
        let mut line_to_mapping: HashMap<(usize, usize), usize> = HashMap::new();
        for (mi, m) in self.mappings.iter().enumerate() {
            if !m.enabled {
                continue;
            }
            for &src in &m.source_lines {
                line_to_mapping.entry(src).or_insert(mi);
            }
        }

        // List
        let row_h = 30.0;
        let mut clicked: Option<(usize, bool, bool)> = None;
        let mut double: Option<usize> = None;
        let mut hov_pdf_line: Option<(usize, usize)> = None;
        let mut hov_mapping: Option<usize> = None;
        let scroll_to = if self.scroll_to_hit { self.flash.and_then(|(pg, li, _)| self.hit_index(pg, li)) } else { None };
        let mut sa = egui::ScrollArea::vertical().auto_shrink([false, false]);
        if let Some(i) = scroll_to {
            sa = sa.vertical_scroll_offset((i as f32 * (row_h + ui.spacing().item_spacing.y) - 120.0).max(0.0));
            self.scroll_to_hit = false;
        }
        sa.show_rows(ui, row_h, n, |ui, range| {
            let width = ui.available_width();
            for i in range {
                let h = &self.hits()[i];
                let key = (h.page, h.idx);
                let line = &self.pages[h.page].lines[h.idx];
                let is_sel = self.selected.contains(&key);
                let mapped_mi = line_to_mapping.get(&key).copied();
                let is_pdf_hov = self.hovered_pdf_line == Some(key)
                    || mapped_mi.is_some_and(|mi| self.hovered_mapping == Some(mi) || self.active == Some(mi));
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, row_h), Sense::click());
                let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                let hovered = resp.hovered();
                if hovered {
                    hov_pdf_line = Some(key);
                    if let Some(mi) = mapped_mi {
                        hov_mapping = Some(mi);
                    }
                }
                let bg = if is_sel {
                    p.accent_soft
                } else if hovered || is_pdf_hov {
                    p.hover
                } else {
                    Color32::TRANSPARENT
                };
                let ppp = ui.ctx().pixels_per_point();
                let hl = theme::hairline(ppp);
                ui.painter().rect_filled(rect, CornerRadius::same(8), bg);
                if is_pdf_hov && !hovered {
                    ui.painter().rect_stroke(rect, CornerRadius::same(8), Stroke::new(hl, p.accent.gamma_multiply(0.55)), StrokeKind::Inside);
                }
                // Checkbox
                let cb = Rect::from_center_size(rect.left_center() + egui::vec2(14.0, 0.0), egui::vec2(15.0, 15.0));
                if is_sel {
                    ui.painter().rect_filled(cb, CornerRadius::same(4), p.accent);
                    icons::paint(ui.painter(), cb.shrink(1.0), Icon::Check, Color32::WHITE);
                } else {
                    ui.painter().rect_stroke(cb, CornerRadius::same(4), Stroke::new(hl, p.muted.gamma_multiply(if hovered { 0.9 } else { 0.5 })), StrokeKind::Inside);
                }
                // Page / source
                let mut x = rect.left() + 30.0;
                let tag = if line.source == TextSource::Ocr { format!("P{} OCR", h.page + 1) } else { format!("P{}", h.page + 1) };
                let g = ui.painter().layout_no_wrap(tag, theme::font(10.5, ppp), p.muted);
                ui.painter().galley(egui::pos2(x, rect.center().y - g.size().y / 2.0), g.clone(), p.muted);
                x += g.size().x + 8.0;
                // Text (with match highlight)
                let text_color = ui.visuals().text_color();
                let mut job = LayoutJob::default();
                let font = theme::font(13.5, ppp);
                let mut pos = 0;
                for &(s, e) in &h.spans {
                    if s > pos {
                        job.append(&line.text[pos..s], 0.0, egui::TextFormat::simple(font.clone(), text_color));
                    }
                    let mut f = egui::TextFormat::simple(font.clone(), text_color);
                    f.background = p.hit;
                    job.append(&line.text[s..e], 0.0, f);
                    pos = e;
                }
                if pos < line.text.len() {
                    job.append(&line.text[pos..], 0.0, egui::TextFormat::simple(font.clone(), text_color));
                }
                job.wrap.max_width = (rect.right() - x - 8.0).max(10.0);
                job.wrap.max_rows = 1;
                job.wrap.break_anywhere = true;
                job.wrap.overflow_character = Some('…');
                let galley = ui.painter().layout_job(job);
                ui.painter().galley(egui::pos2(x, rect.center().y - galley.size().y / 2.0), galley, text_color);
                if let Some((fp, fl, t)) = self.flash {
                    if fp == h.page && fl == h.idx && now - t < 1.2 {
                        ui.painter().rect_stroke(rect, CornerRadius::same(8), Stroke::new(theme::px_stroke(1.5, ppp), p.accent), StrokeKind::Inside);
                    }
                }
                // Build the tooltip only for the hovered row, not for every visible row each frame
                let resp = if hovered {
                    resp.on_hover_text(match &h.value {
                        Some(v) if self.filter_extract => format!("{}\n→ {}", line.text, v),
                        _ => line.text.clone(),
                    })
                } else {
                    resp
                };
                if resp.double_clicked() {
                    double = Some(i);
                } else if resp.clicked() {
                    let m = ui.input(|i| i.modifiers);
                    clicked = Some((i, m.shift, m.command));
                }
            }
        });
        if let Some(k) = hov_pdf_line {
            self.next_hovered_pdf_line = Some(k);
        }
        if let Some(mi) = hov_mapping {
            self.next_hovered_mapping = Some(mi);
        }
        if let Some((i, shift, _cmd)) = clicked {
            let prev_selected = self.selected.clone();
            if shift {
                if let Some(a) = self.anchor {
                    let (lo, hi) = (a.min(i), a.max(i));
                    let keys: Vec<_> = self.hits()[lo..=hi.min(n - 1)].iter().map(|h| (h.page, h.idx)).collect();
                    if self.pending_target.is_some() {
                        self.commit_pdf_selection_if_pending(keys, now);
                    } else {
                        self.selected.extend(keys);
                        self.sync_selection_after_change(&prev_selected, false);
                    }
                }
            } else {
                let h = &self.hits()[i];
                let key = (h.page, h.idx);
                if self.pending_target.is_some() {
                    self.commit_pdf_selection_if_pending(vec![key], now);
                } else {
                    if !self.selected.remove(&key) {
                        self.selected.insert(key);
                    }
                    self.anchor = Some(i);
                    self.sync_selection_after_change(&prev_selected, false);
                }
            }
        }
        if let Some(i) = double {
            let (hp, hi) = { let h = &self.hits()[i]; (h.page, h.idx) };
            self.current = hp;
            self.flash = Some((hp, hi, now));
            if self.tab == CenterTab::Target {
                self.tab = CenterTab::Pdf;
            }
        }
    }

    fn selected_text_card(&mut self, ui: &mut egui::Ui) {
        let dark = self.prefs.dark;
        let p = palette(dark);
        let ppp = ui.ctx().pixels_per_point();
        let hl = theme::hairline(ppp);
        let line_cnt = self.selection_text.split('\n').count();
        let char_cnt = self.selection_text.chars().count();

        egui::Frame::new()
            .fill(ui.visuals().faint_bg_color)
            .stroke(Stroke::new(hl, if self.selection_dirty { p.accent.gamma_multiply(0.55) } else { p.border }))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(egui::Margin::same(8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let chev = if self.selection_expanded { Icon::ChevronDown } else { Icon::ChevronUp };
                    let tip = if self.selection_expanded { tr("收起选中文字面板") } else { tr("展开选中文字面板") };
                    if icons::small_button(ui, chev, tip).clicked() {
                        self.selection_expanded = !self.selection_expanded;
                    }
                    icons::show(ui, Icon::Edit, 13.5, p.accent);
                    ui.label(RichText::new(tr("已选文字")).small().strong().color(ui.visuals().strong_text_color()));
                    badge(ui, &trf("{} 行 · {} 字", &[&line_cnt, &char_cnt]), p.muted);
                    if self.selection_dirty {
                        badge_tinted(ui, tr("已修改"), p.warn, p.warn.gamma_multiply(if dark { 0.18 } else { 0.12 }));
                        if icons::small_button(ui, Icon::Refresh, tr("还原为提取原文")).clicked() {
                            self.reset_selection_text();
                        }
                    }
                    if self.selection_expanded {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let compact = ui.available_width() < 165.0;
                            segmented(
                                ui,
                                "sel_mode",
                                &mut self.selection_mode,
                                &[
                                    (SelectionMode::Edit, Some(Icon::Edit), tr("编辑")),
                                    (SelectionMode::Preview, Some(Icon::Eye), tr("预览")),
                                    (SelectionMode::Split, Some(Icon::Columns), tr("分栏")),
                                ],
                                compact,
                                dark,
                            );
                        });
                    }
                });

                if !self.selection_expanded {
                    return;
                }
                ui.add_space(6.0);
                let avail = ui.available_size();
                let body_w = avail.x.max(80.0);
                let body_h = avail.y.max(48.0);
                match self.selection_mode {
                    SelectionMode::Edit => self.selected_text_editor_box(ui, body_w, body_h),
                    SelectionMode::Preview => self.selected_text_preview_box(ui, body_w, body_h),
                    SelectionMode::Split => {
                        if body_w >= 440.0 {
                            let col_w = ((body_w - 6.0) * 0.5).max(110.0);
                            ui.allocate_ui_with_layout(egui::vec2(body_w, body_h), Layout::left_to_right(Align::Min), |ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                self.selected_text_editor_box(ui, col_w, body_h);
                                self.selected_text_preview_box(ui, col_w, body_h);
                            });
                        } else {
                            let half_h = ((body_h - 6.0) * 0.5).max(40.0);
                            self.selected_text_editor_box(ui, body_w, half_h);
                            ui.add_space(6.0);
                            self.selected_text_preview_box(ui, body_w, (body_h - half_h - 6.0).max(40.0));
                        }
                    }
                }
            });
    }

    fn selected_text_editor_box(&mut self, ui: &mut egui::Ui, w: f32, h: f32) {
        let p = palette(self.prefs.dark);
        let ctx = ui.ctx().clone();
        let ppp = ctx.pixels_per_point();
        let edit_id = ui.make_persistent_id("selected_text_edit");
        let focused = ctx.memory(|m| m.has_focus(edit_id));
        ui.allocate_ui_with_layout(egui::vec2(w, h), Layout::top_down(Align::Min), |ui| {
            egui::Frame::new()
                .fill(ui.visuals().extreme_bg_color)
                .stroke(Stroke::new(if focused { 1.2 } else { theme::hairline(ppp) }, if focused { p.accent } else { p.border }))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(egui::Margin::symmetric(8, 6))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let inner_h = (h - 14.0).max(28.0);
                    egui::ScrollArea::vertical()
                        .id_salt("sel_edit_scroll")
                        .min_scrolled_height(inner_h)
                        .max_height(inner_h)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            let edit_w = ui.available_width().max(24.0);
                            let r = ui.add(
                                egui::TextEdit::multiline(&mut self.selection_text)
                                    .id(edit_id)
                                    .frame(egui::Frame::NONE)
                                    .margin(egui::Margin::ZERO)
                                    .min_size(egui::vec2(edit_w, inner_h))
                                    .desired_width(edit_w)
                                    .desired_rows(2)
                                    .font(theme::font(13.0, ppp))
                                    .hint_text(tr("输入或编辑选中的文字…")),
                            );
                            if self.focus_selection_edit {
                                r.request_focus();
                                self.focus_selection_edit = false;
                            }
                            if r.changed() {
                                self.selection_dirty = self.selection_text != self.raw_selection_joined();
                            }
                        });
                });
        });
    }

    fn selected_text_preview_box(&self, ui: &mut egui::Ui, w: f32, h: f32) {
        let p = palette(self.prefs.dark);
        let ppp = ui.ctx().pixels_per_point();
        let hl = theme::hairline(ppp);
        let text_col = ui.visuals().text_color();
        let strong_col = ui.visuals().strong_text_color();
        ui.allocate_ui_with_layout(egui::vec2(w, h), Layout::top_down(Align::Min), |ui| {
            egui::Frame::new()
                .fill(p.card)
                .stroke(Stroke::new(hl, p.border))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(egui::Margin::symmetric(8, 6))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        icons::show(ui, Icon::Eye, 12.0, p.accent);
                        ui.label(RichText::new(tr("实时预览")).small().strong().color(p.muted));
                        if let Some(pk) = &self.pending_target {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                badge_max(ui, &format!("→ {}", self.pick_label(pk)), p.warn, (ui.available_width() - 4.0).max(40.0));
                            });
                        } else if let Some(ai) = self.active {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                badge(ui, &format!("#{}", ai + 1), p.accent);
                            });
                        }
                    });
                    ui.add_space(3.0);
                    let scroll_h = (ui.available_height() - 2.0).max(24.0);
                    egui::ScrollArea::vertical()
                        .id_salt("sel_prev_scroll")
                        .min_scrolled_height(scroll_h)
                        .max_height(scroll_h)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            let wrap_w = ui.available_width().max(24.0);
                            if self.selection_text.is_empty() {
                                ui.label(RichText::new(tr("（空内容）")).small().color(p.muted));
                            } else {
                                let lines: Vec<&str> = self.selection_text.split('\n').collect();
                                if lines.len() == 1 {
                                    let job = LayoutJob::simple(lines[0].to_string(), theme::font(13.0, ppp), strong_col, wrap_w);
                                    ui.add(egui::Label::new(job).selectable(true));
                                } else {
                                    let num_w = if lines.len() >= 100 { 26.0 } else { 18.0 };
                                    let line_wrap_w = (wrap_w - num_w - 6.0).max(20.0);
                                    for (idx, ln) in lines.iter().enumerate() {
                                        ui.horizontal_top(|ui| {
                                            ui.spacing_mut().item_spacing.x = 6.0;
                                            ui.allocate_ui_with_layout(egui::vec2(num_w, 16.0), Layout::right_to_left(Align::Center), |ui| {
                                                ui.label(RichText::new((idx + 1).to_string()).small().color(p.muted.gamma_multiply(0.75)));
                                            });
                                            if ln.is_empty() {
                                                ui.label(RichText::new("↵").small().color(p.muted.gamma_multiply(0.45)));
                                            } else {
                                                let job = LayoutJob::simple((*ln).to_string(), theme::font(13.0, ppp), text_col, line_wrap_w);
                                                ui.add(egui::Label::new(job).selectable(true));
                                            }
                                        });
                                    }
                                }
                            }
                        });
                });
        });
    }

    fn mapping_panel(&mut self, ui: &mut egui::Ui) {
        let p = palette(self.prefs.dark);
        let dark = self.prefs.dark;
        let now = Self::now(ui.ctx());
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.label(RichText::new(tr("填充映射")).strong().color(ui.visuals().strong_text_color()));
            if !self.mappings.is_empty() {
                ui.add_space(2.0);
                badge(ui, &self.mappings.len().to_string(), p.muted);
            }
            ui.add_space(6.0);
            vdivider(ui, dark);
            if icons::button(ui, Icon::Plus, tr("新增空行")).clicked() {
                let kind = self.default_kind();
                self.mappings.push(Mapping { enabled: true, kind, target: String::new(), value: String::new(), rule: String::new(), source_lines: vec![] });
            }
            if icons::button(ui, Icon::Wand, tr("按规则提取")).clicked() {
                let n = self.apply_rules();
                self.toast(trf("规则提取完成：{} 项", &[&n]), false, now);
            }
            let tpl = icons::button(ui, Icon::Bookmark, tr("模板"));
            egui::Popup::menu(&tpl).show(|ui| {
                ui.set_min_width(160.0);
                if ui.button(tr("保存为模板…")).clicked() {
                    ui.close();
                    self.save_template(now);
                }
                if ui.button(tr("载入模板…")).clicked() {
                    ui.close();
                    if let Some(f) = self.dialog().add_filter(tr("PDF Text Export 模板"), &["json"]).pick_file() {
                        match self.load_template(&f) {
                            Ok(_) => self.toast(tr("模板已载入"), false, now),
                            Err(e) => self.toast(e, true, now),
                        }
                    }
                }
            });
            let clear_btn = ui
                .add_enabled_ui(!self.mappings.is_empty(), |ui| icons::button(ui, Icon::Trash, tr("清空")))
                .inner;
            if !self.mappings.is_empty() {
                egui::Popup::from_toggle_button_response(&clear_btn)
                    .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                    .show(|ui| {
                        ui.set_min_width(190.0);
                        ui.label(RichText::new(trf("确认清空全部 {} 条映射？", &[&self.mappings.len()])).small());
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            if primary_button(ui, tr("确认清空"), dark).clicked() {
                                self.mappings.clear();
                                self.active = None;
                                ui.close();
                            }
                            if button(ui, None, tr("取消"), Btn::Secondary, dark).clicked() {
                                ui.close();
                            }
                        });
                    });
            }
            ui.add_space(4.0);
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.add_enabled_ui(!self.selected.is_empty(), |ui| {
                if button(ui, None, tr("加入选中文字"), Btn::Secondary, dark).clicked() {
                    self.add_selection_as_mappings();
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let enabled = self.can_fill();
                let ready = self.ready_mapping_count();
                ui.add_enabled_ui(enabled, |ui| {
                    let fill_label = if ready > 0 {
                        trf("一键填入 ({})", &[&ready])
                    } else {
                        tr("一键填入").to_string()
                    };
                    if button(ui, Some(Icon::Zap), &fill_label, Btn::Primary, dark)
                        .on_hover_text(tr("一键写入到默认输出文件（不覆盖原文件）"))
                        .clicked()
                    {
                        self.do_quick_fill(now);
                    }
                    if button(ui, Some(Icon::Download), tr("另存为…"), Btn::Secondary, dark)
                        .on_hover_text(tr("写入并另存为…"))
                        .clicked()
                    {
                        self.do_fill(now);
                    }
                });
                segmented(
                    ui,
                    "fill_dir",
                    &mut self.prefs.fill_down,
                    &[(true, Some(Icon::ArrowDown), tr("向下")), (false, Some(Icon::ArrowRight), tr("向右"))],
                    true,
                    dark,
                );
                // Target file name takes only the leftover width, so it can never push out the actions
                if let Some(t) = &self.target {
                    let max_w = ui.available_width() - 8.0;
                    if max_w >= 48.0 {
                        ui.add_space(4.0);
                        let text = format!("{} · {}", if t.is_excel() { "Excel" } else { "Word" }, file_name(t.path()));
                        badge_max(ui, &text, p.muted, max_w).on_hover_text(t.path().display().to_string());
                    }
                }
            });
        });
        ui.add_space(4.0);

        if self.mappings.is_empty() {
            let r = ui.available_rect_before_wrap();
            ui.scope_builder(egui::UiBuilder::new().max_rect(r), |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space((r.height() * 0.5 - 32.0).max(8.0));
                    ui.label(RichText::new(tr("在右侧选中文字后点击「加入映射」，或在目标文档中点击位置添加")).color(p.muted));
                    ui.add_space(4.0);
                    ui.label(RichText::new(tr("1. 选 PDF 文字  →  2. 点目标位置  →  3. 一键填入")).small().color(p.muted.gamma_multiply(0.8)));
                });
            });
            return;
        }

        let excel = self.target.as_ref().map(|t| t.is_excel());
        let mut remove = None;
        let mut take_value = None;
        let (edit_rev, excel_sheet) = match &self.target {
            Some(Target::Word { doc, .. }) => (doc.edit_rev(), 0),
            Some(Target::Excel { sheet, .. }) => (0, *sheet),
            None => (0, 0),
        };
        let key_targets: Vec<(FillKind, String)> = self.mappings.iter().map(|m| (m.kind, m.target.clone())).collect();
        let cache_hit = self.old_cache_vals.len() == self.mappings.len()
            && self.old_cache_key.0 == self.word_doc_gen
            && self.old_cache_key.1 == edit_rev
            && self.old_cache_key.2 == excel_sheet
            && self.old_cache_key.3 == key_targets;
        if !cache_hit {
            self.old_cache_vals = self.mappings.iter().map(|m| self.old_value(m)).collect();
            self.old_cache_key = (self.word_doc_gen, edit_rev, excel_sheet, key_targets);
        }
        let olds = &self.old_cache_vals;
        // The joined selection is only built when a tooltip or click needs it (not every frame)
        let has_sel = !self.selected.is_empty();
        let mut tip_resp: Option<egui::Response> = None;
        let mut jump_to_target: Option<String> = None;
        egui::ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| {
            let avail = ui.available_width();
            let flex = (avail - 288.0).max(560.0);
            let target_w = (flex * 0.21).clamp(140.0, 220.0);
            let old_w = (flex * 0.17).clamp(110.0, 220.0);
            let val_w = (flex * 0.38).clamp(220.0, 480.0);
            let rule_w = (flex * 0.24).clamp(130.0, 280.0);
            egui::Grid::new("mapgrid").num_columns(8).striped(true).spacing([8.0, 4.0]).min_row_height(24.0).show(ui, |ui| {
                for h in ["", tr("启用"), tr("类型"), tr("目标位置"), tr("原值"), tr("写入值"), tr("提取规则"), ""] {
                    ui.label(RichText::new(h).small().strong().color(p.muted));
                }
                ui.end_row();
                let mut jump_to_source: Option<(usize, usize)> = None;
                for (i, m) in self.mappings.iter_mut().enumerate() {
                    let is_active = self.active == Some(i);
                    let is_hov = self.hovered_mapping == Some(i);
                    let row_bg_idx = ui.painter().add(egui::Shape::Noop);
                    let (dr, dresp) = ui.allocate_exact_size(egui::vec2(34.0, 30.0), Sense::click());
                    let dresp = dresp.on_hover_cursor(egui::CursorIcon::PointingHand);
                    let pill_r = Rect::from_center_size(dr.center(), egui::vec2(30.0, 20.0));
                    let (pill_bg, pill_fg, pill_stroke) = if is_active {
                        (p.accent, Color32::WHITE, Stroke::NONE)
                    } else if is_hov || dresp.hovered() {
                        (p.accent_soft, p.accent, Stroke::new(1.0, p.accent.gamma_multiply(0.6)))
                    } else if !m.enabled {
                        (Color32::TRANSPARENT, p.muted.gamma_multiply(0.55), Stroke::new(1.0, p.border.gamma_multiply(0.6)))
                    } else {
                        (ui.visuals().faint_bg_color, p.muted, Stroke::new(1.0, p.border))
                    };
                    ui.painter().rect_filled(pill_r, CornerRadius::same(6), pill_bg);
                    if pill_stroke != Stroke::NONE {
                        ui.painter().rect_stroke(pill_r, CornerRadius::same(6), pill_stroke, StrokeKind::Inside);
                    }
                    ui.painter().text(pill_r.center(), Align2::CENTER_CENTER, format!("#{}", i + 1), FontId::proportional(11.0), pill_fg);
                    if dresp.hovered() {
                        self.next_hovered_mapping = Some(i);
                    }
                    if dresp.on_hover_text(format!("#{} · {}", i + 1, tr("点击激活此映射，并在预览中定位"))).clicked() {
                        self.active = if is_active { None } else { Some(i) };
                        if self.active.is_some() {
                            self.pending_target = None;
                            if let Some(&src) = m.source_lines.first() {
                                jump_to_source = Some(src);
                            }
                            if !m.target.trim().is_empty() {
                                jump_to_target = Some(m.target.clone());
                            }
                        }
                    }
                    ui.allocate_ui_with_layout(egui::vec2(26.0, 30.0), Layout::centered_and_justified(egui::Direction::LeftToRight), |ui| {
                        ui.checkbox(&mut m.enabled, "");
                    });
                    let kinds: &[FillKind] = match excel {
                        Some(true) => &[FillKind::ExcelCell],
                        Some(false) => &[FillKind::WordReplace, FillKind::WordPara, FillKind::WordTable, FillKind::WordAppend],
                        None => &[FillKind::ExcelCell, FillKind::WordReplace, FillKind::WordPara, FillKind::WordTable, FillKind::WordAppend],
                    };
                    if excel == Some(true) && m.kind == FillKind::ExcelCell {
                        ui.allocate_ui_with_layout(egui::vec2(108.0, 30.0), Layout::left_to_right(Align::Center), |ui| {
                            badge(ui, m.kind.label(), if m.enabled { ui.visuals().text_color() } else { p.muted });
                        });
                    } else {
                        egui::ComboBox::from_id_salt(("kind", i)).width(108.0).selected_text(m.kind.label()).show_ui(ui, |ui| {
                            for k in kinds {
                                ui.selectable_value(&mut m.kind, *k, k.label());
                            }
                        });
                    }
                    let mut te = grid_singleline_edit(&mut m.target, target_w).hint_text(m.kind.hint());
                    if !m.enabled {
                        te = te.text_color(p.muted);
                    }
                    let r = ui.add_enabled(m.kind != FillKind::WordAppend, te);
                    if is_active {
                        ui.painter().rect_stroke(r.rect, CornerRadius::same(8), Stroke::new(1.5, p.accent), StrokeKind::Inside);
                    } else if m.enabled && m.target.trim().is_empty() && m.kind != FillKind::WordAppend {
                        ui.painter().rect_stroke(r.rect, CornerRadius::same(8), Stroke::new(1.0, p.warn.gamma_multiply(0.55)), StrokeKind::Inside);
                    }
                    if r.hovered() {
                        self.next_hovered_mapping = Some(i);
                    }
                    if r.gained_focus() {
                        self.active = Some(i);
                        self.pending_target = None;
                    }
                    ui.allocate_ui_with_layout(egui::vec2(old_w, 30.0), Layout::left_to_right(Align::Center), |ui| {
                        match &olds[i] {
                            Some(o) => {
                                ui.add(egui::Label::new(RichText::new(o).color(p.muted)).truncate()).on_hover_text(o);
                            }
                            None if m.target.is_empty() && m.kind != FillKind::WordAppend => {
                                let pick_r = ui
                                    .add(egui::Label::new(RichText::new(tr("待指定")).color(p.warn).small()).sense(Sense::click()))
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .on_hover_text(tr("点击在目标文档中指定位置"));
                                if pick_r.clicked() {
                                    self.active = Some(i);
                                    self.pending_target = None;
                                }
                            }
                            None if excel.is_none() => {
                                ui.label("");
                            }
                            None => {
                                ui.label(RichText::new(tr("位置无效")).color(p.err).small());
                            }
                        }
                    });
                    let mut ve = grid_singleline_edit(&mut m.value, val_w);
                    if !m.enabled {
                        ve = ve.text_color(p.muted);
                    }
                    let vr = ui.add(ve);
                    if vr.hovered() {
                        self.next_hovered_mapping = Some(i);
                    }
                    let rule_err = !m.rule.trim().is_empty() && Regex::new(m.rule.trim()).is_err();
                    let mut re_edit = grid_singleline_edit(&mut m.rule, rule_w).hint_text("regex").font(egui::TextStyle::Monospace);
                    if !m.enabled {
                        re_edit = re_edit.text_color(p.muted);
                    }
                    let rr = ui.add(re_edit);
                    if rule_err {
                        ui.painter().rect_stroke(rr.rect, CornerRadius::same(8), Stroke::new(1.2, p.err), StrokeKind::Inside);
                        rr.on_hover_text(tr("正则格式有误"));
                    }
                    let act_resp = ui.allocate_ui_with_layout(egui::vec2(48.0, 30.0), Layout::left_to_right(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        ui.add_enabled_ui(has_sel, |ui| {
                            let r = icons::small_button(ui, Icon::ArrowDown, tr("取值"));
                            if r.clicked() {
                                take_value = Some(i);
                            }
                            if has_sel && r.hovered() {
                                tip_resp = Some(r);
                            }
                        });
                        if icons::small_button(ui, Icon::Trash, tr("删除")).clicked() {
                            remove = Some(i);
                        }
                    });
                    if is_active || is_hov {
                        let row_rect = Rect::from_min_max(
                            egui::pos2(dr.left() - 2.0, dr.top()),
                            egui::pos2(act_resp.response.rect.right() + 2.0, dr.bottom()),
                        );
                        let bg = if is_active { p.accent_soft.gamma_multiply(0.55) } else { p.accent_soft.gamma_multiply(0.30) };
                        ui.painter().set(row_bg_idx, egui::Shape::rect_filled(row_rect, CornerRadius::same(6), bg));
                    }
                    ui.end_row();
                }
                if let Some((pg, li)) = jump_to_source {
                    if pg < self.pages.len() {
                        self.current = pg;
                        self.flash = Some((pg, li, now));
                        self.scroll_to_hit = true;
                    }
                }
            });
        });
        if let Some(tgt) = jump_to_target
            && let Some(Target::Excel { doc, sheet, .. }) = &mut self.target
            && let Some((s, _, _)) = doc.resolve(&tgt, *sheet)
        {
            *sheet = s;
        }
        if let Some(r) = tip_resp {
            const MAX_TIP: usize = 20;
            let vals = self.selected_values();
            let mut tip: Vec<String> = vals.iter().take(MAX_TIP).cloned().collect();
            if vals.len() > MAX_TIP {
                tip.push(format!("… (+{})", vals.len() - MAX_TIP));
            }
            r.on_hover_text(tip.join("\n"));
        }
        if let Some(i) = take_value {
            self.mappings[i].value = self.selected_joined_text();
            self.mappings[i].source_lines = self.selected.iter().copied().collect();
        }
        if let Some(i) = remove {
            self.mappings.remove(i);
            self.active = match self.active {
                Some(a) if a == i => None,
                Some(a) if a > i => Some(a - 1),
                a => a,
            };
        }
    }

    fn pdf_nav_and_zoom(&mut self, ui: &mut egui::Ui, n: usize) {
        let p = palette(self.prefs.dark);
        let dark = self.prefs.dark;
        ui.spacing_mut().item_spacing.x = 2.0;
        ui.add_enabled_ui(self.current > 0, |ui| {
            if icons::button(ui, Icon::ChevronLeft, tr("上一页")).clicked() {
                self.current -= 1;
            }
        });
        ui.add_space(3.0);
        let mut page_no = self.current + 1;
        ui.add(egui::DragValue::new(&mut page_no).range(1..=n).speed(0.1));
        self.current = page_no - 1;
        ui.add_space(3.0);
        ui.label(RichText::new(format!("/ {n} ")).color(p.muted));
        ui.add_enabled_ui(self.current + 1 < n, |ui| {
            if icons::button(ui, Icon::ChevronRight, tr("下一页")).clicked() {
                self.current += 1;
            }
        });
        vdivider(ui, dark);
        if icons::button(ui, Icon::Minus, tr("缩小")).clicked() {
            self.zoom = (self.zoom / 1.2).max(0.3);
        }
        let zoom_col = if (self.zoom - 1.0).abs() > 0.01 { p.accent } else { ui.visuals().text_color() };
        let zoom_tip = format!("{}\n{}", tr("恢复适应宽度"), tr("拖动框选文字 · 中键或空格拖动平移 · Ctrl+滚轮缩放"));
        if ui
            .add(
                egui::Button::new(RichText::new(format!("{:.0}%", self.zoom * 100.0)).color(zoom_col))
                    .frame(false)
                    .min_size(egui::vec2(50.0, ui.spacing().interact_size.y)),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(zoom_tip)
            .clicked()
        {
            self.zoom = 1.0;
        }
        if icons::button(ui, Icon::Plus, tr("放大")).clicked() {
            self.zoom = (self.zoom * 1.2).min(5.0);
        }
    }

    fn pdf_status_and_ocr(&mut self, ui: &mut egui::Ui) {
        let p = palette(self.prefs.dark);
        icons::toggle(ui, Icon::TextBox, &mut self.prefs.show_boxes, tr("文字框"));
        ui.add_space(6.0);
        let ps = &self.pages[self.current];
        let note = ps.note.clone();
        let mut right_w = 72.0;
        if note.is_some() {
            right_w += 22.0;
        }
        let badge_space = ui.available_width() - right_w;
        if ps.done {
            if badge_space >= 44.0 {
                match &ps.ocr_lang {
                    Some(l) => badge_max(ui, &format!("OCR · {l}"), p.muted, badge_space),
                    None if ps.lines.is_empty() => badge_max(ui, tr("无文字"), p.muted, badge_space),
                    None => badge_max(ui, tr("原生文字"), p.muted, badge_space),
                };
            }
        } else {
            spinner(ui, p.muted);
        }
        if let Some(note) = &note {
            ui.add_space(4.0);
            icons::show(ui, Icon::Alert, 16.0, p.warn).on_hover_text(note);
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if icons::button(ui, Icon::Scan, tr("本页强制 OCR")).clicked() {
                self.reprocess(vec![self.current], true);
            }
            if icons::button(ui, Icon::Refresh, tr("重新提取")).clicked() {
                self.reprocess(vec![self.current], false);
            }
        });
    }

    fn pdf_view(&mut self, ui: &mut egui::Ui) {
        let p = palette(self.prefs.dark);
        let dark = self.prefs.dark;
        let ctx = ui.ctx().clone();
        let now = Self::now(&ctx);
        if self.pages.is_empty() {
            self.empty_state(
                ui,
                Icon::File,
                tr("打开或拖拽 PDF 文件"),
                tr("支持拖拽 PDF 到此处，或点击下方按钮打开 · Ctrl+O"),
                tr("打开 PDF"),
                |app| {
                    if let Some(f) = app.dialog().add_filter("PDF", &["pdf"]).pick_file() {
                        app.open_pdf(f, None);
                    }
                },
            );
            return;
        }
        let n = self.pages.len();
        self.current = self.current.min(n - 1);
        let ppp = ctx.pixels_per_point().max(0.5);
        // Floating toolbar card (wraps gracefully in narrow split panes)
        card_frame(&p, ppp, egui::Margin::ZERO).inner_margin(egui::Margin::symmetric(6, 4)).show(ui, |ui| {
            let narrow = ui.available_width() < 430.0;
            if narrow {
                ui.horizontal(|ui| self.pdf_nav_and_zoom(ui, n));
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    self.pdf_status_and_ocr(ui);
                });
            } else {
                ui.horizontal(|ui| {
                    self.pdf_nav_and_zoom(ui, n);
                    vdivider(ui, dark);
                    self.pdf_status_and_ocr(ui);
                });
            }
        });
        ui.add_space(4.0);

        // Render size: exact 1:1 physical pixel width so PDF text renders without bilinear blur
        let avail = ui.available_size();
        let avail_x = avail.x.max(44.0);
        let avail_y = avail.y.max(20.0);
        let (pw, ph) = self.pages[self.current].size;
        let aspect = if pw > 0.0 { ph / pw } else { 1.414 };
        let fit_w = (avail_x - 24.0).min((avail_y - 16.0) / aspect * 1.0_f32.max(avail_x / avail_y / 1.6)).max(200.0);
        let fit_w = fit_w.min(avail_x - 24.0).max(20.0);
        let disp_w = fit_w * self.zoom;
        let max_tex = ctx.input(|i| i.max_texture_side).min(6144) as f32;
        let want = (disp_w * ppp).round().clamp(320.0, max_tex) as u32;
        let disp = egui::vec2(want as f32 / ppp, (want as f32 * aspect).round() / ppp);
        let cur = self.current;
        // The worker drops queued renders for pages away from the view; forget them here too
        self.pending_render.retain(|p, _| p.abs_diff(cur) <= 1);
        self.textures.retain(|p, _| p.abs_diff(cur) <= 1);
        let have = self.textures.get(&cur).map(|(w, _)| *w);
        // Immediate re-render if missing or >15% off; otherwise briefly debounce to exact 1:1 px
        // once window resize / zoom settles so interactive dragging stays fluid.
        let need_immediate = have.is_none_or(|w| w < (want * 85 / 100) || w > (want * 125 / 100));
        if need_immediate {
            self.pdf_refine = None;
            if self.pending_render.get(&cur) != Some(&want) {
                let _ = self.worker.tx.send(Cmd::Render { page: cur, width: want, prefetch: false });
                self.pending_render.insert(cur, want);
            }
        } else if have != Some(want) && self.pending_render.get(&cur) != Some(&want) {
            const REFINE_DELAY: f64 = 0.12;
            match self.pdf_refine {
                Some((pg, w, since)) if pg == cur && w == want => {
                    let rem = REFINE_DELAY - (now - since);
                    if rem <= 0.0 {
                        self.pdf_refine = None;
                        let _ = self.worker.tx.send(Cmd::Render { page: cur, width: want, prefetch: false });
                        self.pending_render.insert(cur, want);
                    } else {
                        ctx.request_repaint_after(std::time::Duration::from_millis((rem * 1000.0).ceil().max(1.0) as u64));
                    }
                }
                _ => {
                    self.pdf_refine = Some((cur, want, now));
                    ctx.request_repaint_after(std::time::Duration::from_millis((REFINE_DELAY * 1000.0) as u64));
                }
            }
        } else {
            self.pdf_refine = None;
        }
        // Prefetch adjacent pages
        for adj in [cur + 1, cur.wrapping_sub(1)] {
            if adj < n && !self.textures.contains_key(&adj) && !self.pending_render.contains_key(&adj) {
                let _ = self.worker.tx.send(Cmd::Render { page: adj, width: want, prefetch: true });
                self.pending_render.insert(adj, want);
            }
        }

        // Zoom & pan gestures
        let zoom_delta = ui.input(|i| i.zoom_delta());
        let space_pan = ui.input(|i| i.key_down(Key::Space)) && !ctx.egui_wants_keyboard_input();

        let hit_set: HashSet<usize> = if self.filter.trim().is_empty() {
            HashSet::new()
        } else {
            self.page_hits(cur).iter().map(|h| h.idx).collect()
        };
        let mut mapped_lines: HashMap<usize, Vec<usize>> = HashMap::new();
        for (mi, m) in self.mappings.iter().enumerate() {
            if !m.enabled {
                continue;
            }
            for &(pg, li) in &m.source_lines {
                if pg == cur {
                    mapped_lines.entry(li).or_default().push(mi);
                }
            }
        }
        let armed_target = self.pending_target.is_some();

        let mut toggle: Option<usize> = None;
        let mut box_select: Option<(NormRect, bool)> = None;
        let scroll = egui::ScrollArea::both()
            .auto_shrink([false, false])
            .scroll_source(egui::scroll_area::ScrollSource::SCROLL_BAR | egui::scroll_area::ScrollSource::MOUSE_WHEEL)
            .id_salt("pdfscroll");
        let flash_target = self.flash.filter(|(pg, _, t)| *pg == cur && now - *t < 1.5);
        scroll.show(ui, |ui| {
            let total_w = ui.available_width().max(disp.x + 24.0);
            let total_h = ui.available_height().max(disp.y + 24.0);
            let (outer, _) = ui.allocate_exact_size(egui::vec2(total_w, total_h), Sense::hover());
            // Pixel-align both origin and 1:1 texture size so every PDFium texel maps onto an exact physical pixel
            let img_sz = match self.textures.get(&cur) {
                Some((w, tex)) if *w == want => egui::vec2(tex.size()[0] as f32 / ppp, tex.size()[1] as f32 / ppp),
                _ => disp,
            };
            let img_x = ((outer.center().x - img_sz.x / 2.0) * ppp).round() / ppp;
            let img_y = ((outer.top() + 8.0) * ppp).round() / ppp;
            let img_rect = Rect::from_min_size(egui::pos2(img_x, img_y), img_sz);
            let resp = ui.interact(outer, ui.scope_id().with("pdfimg"), Sense::click_and_drag());
            let painter = ui.painter_at(outer);
            // Shadow + paper
            painter.rect_filled(img_rect.translate(egui::vec2(0.0, 2.0)).expand(2.0), CornerRadius::same(3), Color32::from_black_alpha(if dark { 95 } else { 24 }));
            painter.rect_filled(img_rect, CornerRadius::ZERO, Color32::WHITE);
            painter.rect_stroke(img_rect, CornerRadius::ZERO, Stroke::new(theme::hairline(ppp), p.border), StrokeKind::Outside);
            if let Some((_, tex)) = self.textures.get(&cur) {
                painter.image(tex.id(), img_rect, Rect::from_min_max(Pos2::ZERO, egui::pos2(1.0, 1.0)), Color32::WHITE);
            } else {
                paint_spinner(ui, img_rect.center() - egui::vec2(0.0, 14.0), 11.0, p.accent);
                painter.text(img_rect.center() + egui::vec2(0.0, 12.0), Align2::CENTER_CENTER, tr("正在渲染…"), theme::font(14.5, ppp), p.muted);
            }
            let to_screen = |r: &NormRect| {
                Rect::from_min_max(
                    egui::pos2(img_rect.left() + r.x0 * img_sz.x, img_rect.top() + r.y0 * img_sz.y),
                    egui::pos2(img_rect.left() + r.x1 * img_sz.x, img_rect.top() + r.y1 * img_sz.y),
                )
                .expand(1.5)
            };
            let to_norm = |r: Rect| NormRect {
                x0: (r.left() - img_rect.left()) / img_sz.x,
                y0: (r.top() - img_rect.top()) / img_sz.y,
                x1: (r.right() - img_rect.left()) / img_sz.x,
                y1: (r.bottom() - img_rect.top()) / img_sz.y,
            };
            let panning = resp.dragged_by(egui::PointerButton::Middle)
                || resp.dragged_by(egui::PointerButton::Secondary)
                || (space_pan && resp.dragged_by(egui::PointerButton::Primary));
            if panning {
                self.drag_start = None;
                let delta = ui.input(|i| i.pointer.delta());
                ui.scroll_with_delta_animation(delta, egui::style::ScrollAnimation::none());
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            } else if space_pan && resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
            }

            let hover_pos = if panning { None } else { resp.hover_pos() };
            let mut hovered_line = None;
            let mut pill_draws: Vec<(Pos2, String, Color32)> = Vec::new();
            for (li, line) in self.pages[cur].lines.iter().enumerate() {
                let r = to_screen(&line.rect);
                let sel = self.selected.contains(&(cur, li));
                let hit = hit_set.contains(&li);
                let mapped = mapped_lines.get(&li);
                let map_hot = mapped.is_some_and(|ms| ms.iter().any(|&mi| self.hovered_mapping == Some(mi) || self.active == Some(mi)));
                let list_hot = self.hovered_pdf_line == Some((cur, li));
                let is_hover = hover_pos.is_some_and(|hp| r.contains(hp));
                if is_hover {
                    hovered_line = Some(li);
                    self.next_hovered_pdf_line = Some((cur, li));
                    if let Some(ms) = mapped
                        && let Some(&first_mi) = ms.first()
                    {
                        self.next_hovered_mapping = Some(first_mi);
                    }
                }
                if sel {
                    painter.rect_filled(r, CornerRadius::same(2), p.accent.gamma_multiply(0.28));
                    painter.rect_stroke(r, CornerRadius::same(2), Stroke::new(1.5, p.accent), StrokeKind::Outside);
                } else if map_hot {
                    painter.rect_filled(r, CornerRadius::same(2), p.accent.gamma_multiply(0.30));
                    painter.rect_stroke(r, CornerRadius::same(2), Stroke::new(2.0, p.accent), StrokeKind::Outside);
                } else if is_hover || list_hot {
                    let c = if armed_target { p.warn } else if mapped.is_some() { p.ok } else { p.accent };
                    painter.rect_filled(r, CornerRadius::same(2), c.gamma_multiply(0.20));
                    painter.rect_stroke(r, CornerRadius::same(2), Stroke::new(1.5, c), StrokeKind::Outside);
                } else if mapped.is_some() {
                    painter.rect_filled(r, CornerRadius::same(2), p.ok.gamma_multiply(0.18));
                    painter.rect_stroke(r, CornerRadius::same(2), Stroke::new(1.2, p.ok.gamma_multiply(0.85)), StrokeKind::Outside);
                } else if hit {
                    painter.rect_filled(r, CornerRadius::same(2), p.hit);
                } else if self.prefs.show_boxes {
                    painter.rect_stroke(r, CornerRadius::same(2), Stroke::new(1.0, Color32::from_rgba_unmultiplied(37, 99, 235, 55)), StrokeKind::Outside);
                }
                if let Some(ms) = mapped {
                    let lbl = if ms.len() == 1 {
                        format!("#{}", ms[0] + 1)
                    } else {
                        format!("#{}…", ms[0] + 1)
                    };
                    let px = r.left().max(img_rect.left());
                    let py = (r.top() - 14.0).max(img_rect.top());
                    pill_draws.push((egui::pos2(px, py), lbl, if map_hot { p.accent } else { p.ok }));
                }
                if let Some((_, fl, _)) = flash_target {
                    if fl == li {
                        painter.rect_stroke(r.expand(3.0), CornerRadius::same(3), Stroke::new(2.0, p.accent), StrokeKind::Outside);
                    }
                }
            }
            for (pos, lbl, bg) in pill_draws {
                paint_tag_pill(&painter, pos, &lbl, bg, Color32::WHITE);
            }
            if let Some(li) = hovered_line {
                if !space_pan {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if self.drag_start.is_none() {
                    let orig = &self.pages[cur].lines[li].text;
                    let mut tip = if self.selection_dirty && self.selected.len() == 1 && self.selected.contains(&(cur, li)) {
                        format!("{} {}\n{}", self.selection_text, tr("（已编辑）"), trf("原文：{}", &[orig]))
                    } else {
                        orig.clone()
                    };
                    if let Some(ms) = mapped_lines.get(&li) {
                        for &mi in ms {
                            if let Some(m) = self.mappings.get(mi) {
                                let tgt = if m.target.is_empty() { m.kind.label() } else { m.target.as_str() };
                                tip.push_str(&format!("\n→ #{} {}", mi + 1, tgt));
                            }
                        }
                    }
                    resp.clone().on_hover_text_at_pointer(tip);
                }
            }
            // Box selection (primary button drag when not holding Space)
            if !space_pan && resp.drag_started_by(egui::PointerButton::Primary) {
                self.drag_start = resp.interact_pointer_pos();
            }
            if !panning
                && let (Some(start), Some(now_pos)) = (self.drag_start, resp.interact_pointer_pos())
            {
                let r = Rect::from_two_pos(start, now_pos);
                let col = if armed_target { p.warn } else { p.accent };
                painter.rect_filled(r, CornerRadius::same(2), col.gamma_multiply(0.14));
                painter.rect_stroke(r, CornerRadius::same(2), Stroke::new(1.2, col), StrokeKind::Inside);
                if r.width() > 6.0 || r.height() > 6.0 {
                    let nr = to_norm(r);
                    let cnt = self.pages[cur].lines.iter().filter(|l| l.rect.intersects(&nr)).count();
                    if cnt > 0 {
                        paint_tag_pill(&painter, now_pos + egui::vec2(10.0, 10.0), &trf("正在框选 {} 行", &[&cnt]), col, Color32::WHITE);
                    }
                }
                if resp.drag_stopped() {
                    let add = ui.input(|i| i.modifiers.command || i.modifiers.shift);
                    box_select = Some((to_norm(r), add));
                }
            }
            if resp.drag_stopped() {
                if !panning
                    && box_select.is_none()
                    && let (Some(start), Some(end)) = (self.drag_start, resp.interact_pointer_pos())
                {
                    let add = ui.input(|i| i.modifiers.command || i.modifiers.shift);
                    box_select = Some((to_norm(Rect::from_two_pos(start, end)), add));
                }
                self.drag_start = None;
            }
            if !space_pan && resp.clicked_by(egui::PointerButton::Primary) {
                toggle = hovered_line;
            }
            if resp.hovered() && zoom_delta != 1.0 {
                self.zoom = (self.zoom * zoom_delta).clamp(0.3, 5.0);
            }
        });
        if let Some(li) = toggle {
            let key = (cur, li);
            if !self.commit_pdf_selection_if_pending(vec![key], now) {
                let prev_selected = self.selected.clone();
                if !self.selected.remove(&key) {
                    self.selected.insert(key);
                }
                self.sync_selection_after_change(&prev_selected, false);
            }
            self.flash = Some((cur, li, now));
            self.scroll_to_hit = true;
        }
        if let Some((nr, add)) = box_select {
            if (nr.x1 - nr.x0) > 0.003 || (nr.y1 - nr.y0) > 0.003 {
                let hit_keys: Vec<(usize, usize)> = self.pages[cur]
                    .lines
                    .iter()
                    .enumerate()
                    .filter(|(_, line)| line.rect.intersects(&nr))
                    .map(|(li, _)| (cur, li))
                    .collect();
                if self.pending_target.is_some() {
                    if !hit_keys.is_empty() {
                        self.commit_pdf_selection_if_pending(hit_keys, now);
                    }
                } else {
                    let prev_selected = self.selected.clone();
                    if !add {
                        self.selected.retain(|(pg, _)| *pg != cur);
                    }
                    self.selected.extend(hit_keys);
                    self.sync_selection_after_change(&prev_selected, !add);
                }
            }
        }
    }

    fn empty_state(
        &mut self,
        ui: &mut egui::Ui,
        icon: Icon,
        title: &str,
        subtitle: &str,
        button_label: &str,
        on_click: impl FnOnce(&mut Self),
    ) {
        let p = palette(self.prefs.dark);
        let dark = self.prefs.dark;
        let rect = ui.available_rect_before_wrap();
        let hovering = ui.ctx().input(|i| !i.raw.hovered_files.is_empty());
        ui.painter().rect_filled(rect, CornerRadius::same(12), if hovering { p.accent_soft } else { p.card });
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(12),
            Stroke::new(if hovering { 1.5 } else { 1.0 }, if hovering { p.accent } else { p.border }),
            StrokeKind::Inside,
        );
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space((rect.height() * 0.5 - 104.0).max(16.0));
                let (r, _) = ui.allocate_exact_size(Vec2::splat(68.0), Sense::hover());
                let icon_bg = if hovering { p.accent.gamma_multiply(0.18) } else { p.accent_soft.gamma_multiply(0.65) };
                ui.painter().rect_filled(r, CornerRadius::same(18), icon_bg);
                ui.painter().rect_stroke(
                    r,
                    CornerRadius::same(18),
                    Stroke::new(1.0, if hovering { p.accent } else { p.accent.gamma_multiply(if dark { 0.35 } else { 0.22 }) }),
                    StrokeKind::Inside,
                );
                icons::paint(ui.painter(), r.shrink(18.0), icon, p.accent);
                ui.add_space(16.0);
                ui.label(RichText::new(title).size(16.0).strong().color(ui.visuals().strong_text_color()));
                ui.add_space(4.0);
                ui.add(
                    egui::Label::new(RichText::new(subtitle).size(12.5).color(p.muted))
                        .wrap()
                        .selectable(false),
                );
                ui.add_space(18.0);
                if button(ui, Some(Icon::Folder), button_label, Btn::Primary, dark).clicked() {
                    on_click(self);
                }
            });
        });
    }

    fn target_view(&mut self, ui: &mut egui::Ui) {
        let p = palette(self.prefs.dark);
        let dark = self.prefs.dark;
        let now = Self::now(ui.ctx());
        let Some(mut target) = self.target.take() else {
            self.empty_state(
                ui,
                Icon::Table,
                tr("打开或拖拽目标文档"),
                tr("支持 .docx / .xlsx / .xlsm，支持直接拖拽到窗口"),
                tr("打开 Word / Excel"),
                |app| {
                    if let Some(f) = app.dialog().add_filter("Word / Excel", &["docx", "xlsx", "xlsm"]).pick_file() {
                        if let Err(e) = app.open_target(f) {
                            app.toast(e, true, 0.0);
                        }
                    }
                },
            );
            return;
        };
        let mut actions = (false, false, false);
        let ppp = ui.ctx().pixels_per_point();
        let toolbar = card_frame(&p, ppp, egui::Margin::ZERO).inner_margin(egui::Margin::symmetric(6, 4));
        let mut pick = None;
        let mut do_save = false;
        match &mut target {
            Target::Excel { doc, sheet, .. } => {
                toolbar.show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let opts: Vec<(usize, Option<Icon>, &str)> = doc.sheets.iter().enumerate().map(|(i, n)| (i, None, n.as_str())).collect();
                        // Width-limited so many / long sheet names never push out the target actions
                        let reserve = if self.active.is_some() { 148.0 } else { 112.0 };
                        let w = (ui.available_width() - reserve).max(60.0);
                        let h = ui.spacing().interact_size.y;
                        ui.allocate_ui_with_layout(egui::vec2(w, h), Layout::left_to_right(Align::Center), |ui| {
                            egui::ScrollArea::horizontal().id_salt("sheets_scroll").show(ui, |ui| {
                                segmented(ui, "sheets", sheet, &opts, false, dark);
                            });
                        });
                        actions = target_actions(ui, self.active, dark);
                    });
                });
                ui.add_space(6.0);

                let s = *sheet;
                let mut targeted: HashMap<(u32, u32), (usize, String)> = HashMap::new();
                for (i, m) in self.mappings.iter().enumerate() {
                    if m.kind == FillKind::ExcelCell && m.enabled {
                        if let Some((ms, c, r)) = doc.resolve(&m.target, s) {
                            if ms == s {
                                targeted.insert((c, r), (i, m.value.clone()));
                            }
                        }
                    }
                }
                let (mc, mr) = doc.dims(s);
                let max_tc = targeted.keys().map(|k| k.0).max().unwrap_or(0);
                let max_tr = targeted.keys().map(|k| k.1).max().unwrap_or(0);
                let cols = (mc.max(max_tc) + 3).clamp(8, 60);
                let rows = (mr.max(max_tr) + 10).clamp(30, 5000);
                let (cw, rh, hw) = (112.0, 26.0, 46.0);
                let grid_line = p.border;
                let grid_w = theme::grid_stroke(ppp);
                let text_col = ui.visuals().text_color();
                let preview_lines: Vec<String> = if !self.selected.is_empty() && self.active.is_none() {
                    self.selected_values()
                } else {
                    Vec::new()
                };
                card_frame(&p, ppp, egui::Margin::ZERO).inner_margin(egui::Margin::same(1)).show(ui, |ui| {
                    egui::ScrollArea::both().auto_shrink([false, false]).id_salt("xlsgrid").show_rows(ui, rh, rows as usize + 1, |ui, range| {
                        ui.spacing_mut().item_spacing = Vec2::ZERO;
                        let clip = ui.clip_rect();
                        let header_bg = ui.visuals().faint_bg_color;
                        let mut grid_x0 = clip.left() + hw;
                        let mut vis_cols = 1..=cols;
                        let mut row_nums: Vec<(Rect, usize)> = Vec::new();
                        for ri in range {
                            let (row_rect, _) = ui.allocate_exact_size(egui::vec2(hw + cw * cols as f32, rh), Sense::hover());
                            // Only the horizontally visible columns are laid out / hit-tested
                            let x0 = row_rect.left() + hw;
                            grid_x0 = x0;
                            let first_col = ((clip.left() - x0) / cw).floor().max(0.0) as u32 + 1;
                            let last_col = (((clip.right() - x0) / cw).ceil().max(0.0) as u32).min(cols);
                            vis_cols = first_col..=last_col;
                            let painter = ui.painter();
                            if ri == 0 {
                                continue;
                            }
                            row_nums.push((Rect::from_min_size(egui::pos2(clip.left().max(row_rect.left()), row_rect.top()), egui::vec2(hw, rh)), ri));
                            for ci in first_col..=last_col {
                                let r = Rect::from_min_size(row_rect.min + egui::vec2(hw + cw * (ci - 1) as f32, 0.0), egui::vec2(cw, rh));
                                let id = ui.scope_id().with(("cell", ci, ri));
                                let resp = ui.interact(r, id, Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                                let tg = targeted.get(&(ci, ri as u32));
                                let is_pending = matches!(
                                    self.pending_target,
                                    Some(Pick::Excel { sheet: ps, col: pc, row: pr }) if ps == s && pc == ci && pr == ri as u32
                                );
                                let preview_txt = self
                                    .hovered_excel_cell
                                    .filter(|_| !preview_lines.is_empty())
                                    .and_then(|(hc, hr)| preview_grid_offset(self.prefs.fill_down, ci as usize, ri, hc as usize, hr as usize))
                                    .and_then(|k| preview_lines.get(k).map(|s| s.as_str()));
                                let old = doc.value(s, ci, ri as u32);
                                let mut badge_str: Option<(String, Color32)> = None;
                                if is_pending {
                                    painter.rect_filled(r, CornerRadius::ZERO, p.warn.gamma_multiply(0.22));
                                } else if preview_txt.is_some() {
                                    painter.rect_filled(r, CornerRadius::ZERO, p.accent_soft.gamma_multiply(0.75));
                                } else if let Some((mi, _)) = tg {
                                    let hot = self.active == Some(*mi) || self.hovered_mapping == Some(*mi);
                                    painter.rect_filled(r, CornerRadius::ZERO, if hot { p.accent.gamma_multiply(0.42) } else { p.accent_soft });
                                    badge_str = Some((format!("#{}", mi + 1), if hot { p.accent } else { p.accent.gamma_multiply(0.85) }));
                                } else if resp.hovered() {
                                    painter.rect_filled(r, CornerRadius::ZERO, ui.visuals().widgets.hovered.weak_bg_fill);
                                }
                                painter.rect_stroke(r, CornerRadius::ZERO, Stroke::new(grid_w, grid_line), StrokeKind::Inside);
                                if is_pending {
                                    painter.rect_stroke(r, CornerRadius::ZERO, Stroke::new(theme::px_stroke(1.8, ppp), p.warn), StrokeKind::Inside);
                                } else if preview_txt.is_some() {
                                    painter.rect_stroke(r, CornerRadius::ZERO, Stroke::new(theme::px_stroke(1.4, ppp), p.accent), StrokeKind::Inside);
                                } else if let Some((mi, _)) = tg
                                    && (self.active == Some(*mi) || self.hovered_mapping == Some(*mi))
                                {
                                    painter.rect_stroke(r, CornerRadius::ZERO, Stroke::new(theme::px_stroke(1.5, ppp), p.accent), StrokeKind::Inside);
                                }
                                let (txt, col): (&str, _) = if let Some(ptxt) = preview_txt {
                                    (ptxt, p.accent)
                                } else {
                                    match tg {
                                        Some((_, v)) if !v.is_empty() => (v, p.accent),
                                        Some(_) => (&old, p.muted),
                                        None => (&old, text_col),
                                    }
                                };
                                let tag_reserve = if badge_str.is_some() { 26.0 } else { 0.0 };
                                if !txt.is_empty() {
                                    let mut job = LayoutJob::simple_singleline(txt.replace('\n', " "), theme::font(12.5, ppp), col);
                                    job.wrap.max_width = (cw - 8.0 - tag_reserve).max(16.0);
                                    job.wrap.max_rows = 1;
                                    job.wrap.break_anywhere = true;
                                    job.wrap.overflow_character = Some('…');
                                    let g = painter.layout_job(job);
                                    painter.galley(egui::pos2(r.left() + 4.0, r.center().y - g.size().y / 2.0), g, col);
                                }
                                if let Some((lbl, bg)) = badge_str {
                                    let g = painter.layout_no_wrap(lbl, theme::font(9.5, ppp), Color32::WHITE);
                                    let bw = (g.size().x + 6.0).max(16.0);
                                    let br = Rect::from_min_size(egui::pos2(r.right() - bw - 3.0, r.center().y - 7.0), egui::vec2(bw, 14.0));
                                    painter.rect_filled(br, CornerRadius::same(3), bg);
                                    painter.galley(br.center() - g.size() / 2.0, g, Color32::WHITE);
                                }
                                let in_data_area = resp
                                    .hover_pos()
                                    .or_else(|| resp.interact_pointer_pos())
                                    .is_none_or(|pt| pt.y >= clip.top() + rh && pt.x >= clip.left() + hw);
                                if resp.hovered() && in_data_area {
                                    self.next_hovered_excel_cell = Some((ci, ri as u32));
                                    if let Some((mi, _)) = tg {
                                        self.next_hovered_mapping = Some(*mi);
                                    }
                                    let addr = format!("{}{}", col_letter(ci), ri);
                                    let mut tip = match tg {
                                        Some((mi, v)) => trf("{}  ·  映射 #{}\n原值：{}\n新值：{}", &[&addr, &(mi + 1), &(if old.is_empty() { tr("（空）") } else { &old }), &v]),
                                        None => format!("{addr}\n{}", if old.is_empty() { tr("（空）") } else { &old }),
                                    };
                                    if let Some(ptxt) = preview_txt {
                                        tip.push('\n');
                                        tip.push_str(&trf("将填入：{}", &[&(if ptxt.is_empty() { tr("（空）") } else { ptxt })]));
                                    }
                                    resp.clone().on_hover_text(tip);
                                }
                                if resp.clicked() && in_data_area {
                                    pick = Some(Pick::Excel { sheet: s, col: ci, row: ri as u32 });
                                }
                            }
                        }
                        // Sticky row numbers & sticky column letters
                        let painter = ui.painter();
                        for (hr, ri) in row_nums {
                            painter.rect_filled(hr, CornerRadius::ZERO, header_bg);
                            painter.text(hr.center(), Align2::CENTER_CENTER, ri.to_string(), theme::font(11.0, ppp), p.muted);
                            painter.rect_stroke(hr, CornerRadius::ZERO, Stroke::new(grid_w, grid_line), StrokeKind::Inside);
                        }
                        let header_y = clip.top();
                        for ci in vis_cols {
                            let cr = Rect::from_min_size(egui::pos2(grid_x0 + cw * (ci - 1) as f32, header_y), egui::vec2(cw, rh));
                            painter.rect_filled(cr, CornerRadius::ZERO, header_bg);
                            painter.text(cr.center(), Align2::CENTER_CENTER, col_letter(ci), theme::font(11.5, ppp), p.muted);
                            painter.rect_stroke(cr, CornerRadius::ZERO, Stroke::new(grid_w, grid_line), StrokeKind::Inside);
                        }
                        let corner = Rect::from_min_size(egui::pos2(clip.left().max(grid_x0 - hw), header_y), egui::vec2(hw, rh));
                        painter.rect_filled(corner, CornerRadius::ZERO, header_bg);
                        painter.rect_stroke(corner, CornerRadius::ZERO, Stroke::new(grid_w, grid_line), StrokeKind::Inside);
                    });
                });
            }
            Target::Word { doc, .. } => {
                let mut placeholder_map: HashMap<String, usize> = HashMap::new();
                let mut table_map: HashMap<(usize, usize, usize), (usize, bool)> = HashMap::new();
                let mut para_map: HashMap<usize, (usize, bool, String)> = HashMap::new();
                let mut replaces: Vec<(usize, String, String)> = Vec::new();
                let mut appends: Vec<(usize, String)> = Vec::new();
                for (i, m) in self.mappings.iter().enumerate() {
                    match m.kind {
                        FillKind::WordReplace if !m.target.is_empty() => {
                            placeholder_map.insert(m.target.clone(), i);
                            if m.enabled {
                                replaces.push((i, m.target.clone(), m.value.clone()));
                            }
                        }
                        FillKind::WordTable => {
                            if let Some(k) = parse_table_target(&m.target) {
                                table_map.insert(k, (i, m.enabled));
                            }
                        }
                        FillKind::WordPara if m.enabled => {
                            if let Some((idx, append)) = parse_para_target(&m.target) {
                                para_map.insert(idx - 1, (i, append, m.value.clone()));
                            }
                        }
                        FillKind::WordAppend if m.enabled => {
                            appends.push((i, m.value.clone()));
                        }
                        _ => {}
                    }
                }
                let mapping_values: Vec<String> = self.mappings.iter().map(|m| m.value.clone()).collect();

                toolbar.show(ui, |ui| {
                    let single_row_actions = ui.available_width() >= 780.0;
                    let compact_mode = ui.available_width() < 380.0;
                    ui.horizontal(|ui| {
                        let prev_mode = self.word_mode;
                        segmented(
                            ui,
                            "word_mode",
                            &mut self.word_mode,
                            &[
                                (WordMode::Edit, Some(Icon::Edit), tr("编辑")),
                                (WordMode::Preview, Some(Icon::Eye), tr("预览")),
                                (WordMode::Split, Some(Icon::Columns), tr("分栏")),
                            ],
                            compact_mode,
                            dark,
                        );
                        if self.word_mode != prev_mode
                            && self.word_mode != WordMode::Preview
                            && self.word_focus.is_none()
                            && self.word_focus_req.is_none()
                        {
                            self.word_focus_req = first_word_focus_in_doc(doc);
                        }
                        if single_row_actions && self.word_mode != WordMode::Preview {
                            ui.add_space(4.0);
                            vdivider(ui, dark);
                            self.word_edit_actions(ui, doc, &mut do_save);
                        }
                        actions = target_actions(ui, self.active, dark);
                    });
                    if !single_row_actions && self.word_mode != WordMode::Preview {
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            self.word_edit_actions(ui, doc, &mut do_save);
                        });
                    }
                    if !doc.placeholders.is_empty() || self.word_mode != WordMode::Edit {
                        ui.add_space(4.0);
                        hdivider(ui, dark);
                        ui.add_space(2.0);
                        egui::ScrollArea::horizontal().id_salt("phs").show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 5.0;
                                for (i, ph) in doc.placeholders.iter().enumerate() {
                                    let used = placeholder_map.contains_key(ph);
                                    let pending = self.pending_target == Some(Pick::Placeholder(i));
                                    let resp = choice_chip(ui, used || pending, ph, false, dark);
                                    if pending {
                                        ui.painter().rect_stroke(resp.rect, CornerRadius::same(7), Stroke::new(1.5, p.warn), StrokeKind::Inside);
                                    }
                                    if resp.hovered() {
                                        self.next_hovered_word_pick = Some(Pick::Placeholder(i));
                                        if let Some(&mi) = placeholder_map.get(ph) {
                                            self.next_hovered_mapping = Some(mi);
                                        }
                                        if !self.selected.is_empty() && self.active.is_none() {
                                            let preview = self.selected_values().first().cloned().unwrap_or_default();
                                            resp.clone().on_hover_text(trf("将填入：{}", &[&(if preview.is_empty() { tr("（空）") } else { &preview })]));
                                        }
                                    }
                                    if resp.clicked() {
                                        pick = Some(Pick::Placeholder(i));
                                    }
                                }
                                let pending_app = self.pending_target == Some(Pick::Append);
                                let app_resp = choice_chip(ui, pending_app, tr("文末追加"), false, dark);
                                if pending_app {
                                    ui.painter().rect_stroke(app_resp.rect, CornerRadius::same(7), Stroke::new(1.5, p.warn), StrokeKind::Inside);
                                }
                                if app_resp.hovered() {
                                    self.next_hovered_word_pick = Some(Pick::Append);
                                }
                                if app_resp.clicked() {
                                    pick = Some(Pick::Append);
                                }
                            });
                        });
                    }
                });
                ui.add_space(6.0);

                let avail = ui.available_size();
                match self.word_mode {
                    WordMode::Edit => {
                        self.word_editor_pane(ui, doc, &table_map, false);
                    }
                    WordMode::Preview => {
                        self.word_preview_pane(ui, doc, &table_map, &para_map, &replaces, &appends, &mapping_values, &mut pick, false);
                    }
                    WordMode::Split => {
                        if avail.x >= 640.0 {
                            let col_w = ((avail.x - 8.0) * 0.5).max(200.0);
                            ui.allocate_ui_with_layout(avail, Layout::left_to_right(Align::Min), |ui| {
                                ui.allocate_ui_with_layout(egui::vec2(col_w, avail.y), Layout::top_down(Align::Min), |ui| {
                                    self.word_editor_pane(ui, doc, &table_map, true);
                                });
                                ui.add_space(8.0);
                                ui.allocate_ui_with_layout(egui::vec2(col_w, avail.y), Layout::top_down(Align::Min), |ui| {
                                    self.word_preview_pane(ui, doc, &table_map, &para_map, &replaces, &appends, &mapping_values, &mut pick, true);
                                });
                            });
                        } else {
                            let half_h = ((avail.y - 8.0) * 0.5).max(40.0);
                            ui.allocate_ui_with_layout(egui::vec2(avail.x, half_h), Layout::top_down(Align::Min), |ui| {
                                self.word_editor_pane(ui, doc, &table_map, true);
                            });
                            ui.add_space(8.0);
                            ui.allocate_ui_with_layout(egui::vec2(avail.x, half_h), Layout::top_down(Align::Min), |ui| {
                                self.word_preview_pane(ui, doc, &table_map, &para_map, &replaces, &appends, &mapping_values, &mut pick, true);
                            });
                        }
                    }
                }
            }
        }
        self.target = Some(target);
        if let Some(pk) = pick {
            self.apply_pick(pk, now);
        }
        if do_save {
            self.do_fill(now);
        }
        let (open, reload, close) = actions;
        if open {
            if let Some(t) = &self.target {
                open_external(t.path());
            }
        }
        if reload {
            self.reload_target();
        }
        if close {
            self.target = None;
            self.pending_target = None;
            self.word_focus = None;
            self.word_cursor_char = 0;
            self.word_focus_req = None;
        }
    }

    fn word_edit_actions(&mut self, ui: &mut egui::Ui, doc: &mut WordDoc, do_save: &mut bool) {
        let dark = self.prefs.dark;
        let p = palette(dark);
        if icons::button(ui, Icon::Plus, tr("新增段落")).clicked() {
            let bi = doc.add_para();
            self.word_focus_req = Some((WordFocus::Para(bi), Some(0)));
        }
        if !self.selected.is_empty() && self.word_focus.is_some() {
            if button(ui, Some(Icon::ArrowDown), tr("插入选中"), Btn::Secondary, dark).clicked() {
                let txt = self.selected_joined_text();
                insert_into_word_focus_state(
                    doc,
                    &mut self.word_focus,
                    &mut self.word_cursor_char,
                    &mut self.word_focus_req,
                    &txt,
                );
            }
        }
        if doc.is_dirty() {
            ui.add_space(2.0);
            badge(ui, tr("已修改"), p.warn);
            if icons::button(ui, Icon::Refresh, tr("还原编辑")).clicked() {
                doc.revert_edits();
                self.word_doc_gen = self.word_doc_gen.wrapping_add(1);
                self.word_heights.clear();
                self.word_edit_heights.clear();
                self.word_table_heights.clear();
                self.word_prev_table_heights.clear();
                if matches!(self.word_focus, Some(WordFocus::Para(bi)) if bi >= doc.orig_block_count()) {
                    self.word_focus = None;
                    self.word_cursor_char = 0;
                }
                clamp_word_cursor(doc, self.word_focus, &mut self.word_cursor_char);
                if self.word_focus.is_none() {
                    self.word_focus_req = first_word_focus_in_doc(doc);
                }
            }
            if button(ui, Some(Icon::Download), tr("保存…"), Btn::Primary, dark).clicked() {
                *do_save = true;
            }
        }
    }

    fn word_focus_label(&self) -> Option<String> {
        match self.word_focus? {
            WordFocus::Para(bi) => Some(trf("段落 {} · 光标 {}", &[&(bi + 1), &self.word_cursor_char])),
            WordFocus::Cell { t, r, c, .. } => Some(trf("表格 {} ({},{}) · 光标 {}", &[&t, &r, &c, &self.word_cursor_char])),
        }
    }

    fn word_editor_pane(
        &mut self,
        ui: &mut egui::Ui,
        doc: &mut WordDoc,
        table_map: &HashMap<(usize, usize, usize), (usize, bool)>,
        show_header: bool,
    ) {
        let p = palette(self.prefs.dark);
        let ctx = ui.ctx().clone();
        let ppp = ctx.pixels_per_point();
        let grid_w = theme::grid_stroke(ppp);
        card_frame(&p, ppp, egui::Margin::ZERO).inner_margin(egui::Margin::same(1)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            if show_header || self.word_focus.is_some() {
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(12, 6))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            icons::show(ui, Icon::Edit, 13.0, p.accent);
                            ui.label(RichText::new(tr("编辑文档")).small().strong().color(ui.visuals().strong_text_color()));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if let Some(lbl) = self.word_focus_label() {
                                    ui.label(RichText::new(lbl).small().color(p.muted));
                                }
                            });
                        });
                    });
                ui.painter().line_segment(
                    [egui::pos2(ui.min_rect().left(), ui.cursor().top()), egui::pos2(ui.min_rect().right(), ui.cursor().top())],
                    Stroke::new(theme::hairline(ppp), p.border),
                );
            }
            let h_pad = if ui.available_width() < 520.0 { 16 } else { 28 };
            egui::ScrollArea::vertical().auto_shrink([false, false]).id_salt("wordedit").show(ui, |ui| {
                egui::Frame::new().inner_margin(egui::Margin::symmetric(h_pad, 18)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let vis_blocks = visible_word_blocks(doc);
                    let width = ui.available_width();
                    if self.word_edit_heights.len() != vis_blocks.len() || (self.word_edit_heights_width - width).abs() > 0.5 {
                        self.word_edit_heights = vec![0.0; vis_blocks.len()];
                        self.word_edit_heights_width = width;
                        self.word_table_heights.clear();
                    }
                    let orig_count = doc.orig_block_count();
                    let clip = ui.clip_rect();
                    let mut tcount = 0usize;
                    let mut remove_para: Option<usize> = None;
                    for (vi, &bi) in vis_blocks.iter().enumerate() {
                        if matches!(doc.blocks[bi], Block::Table(_)) {
                            tcount += 1;
                        }
                        let force_show = self.word_focus_req.as_ref().is_some_and(|(f, _)| focus_in_block(*f, bi))
                            || self.word_focus.as_ref().is_some_and(|f| focus_in_block(*f, bi));
                        let top = ui.cursor().top();
                        let known = self.word_edit_heights[vi];
                        if !force_show && known > 0.0 && (top > clip.bottom() || top + known < clip.top()) {
                            ui.add_space(known);
                            continue;
                        }
                        let bid = doc.block_id(bi);
                        let mut para_edit: Option<String> = None;
                        let mut cell_edits: Vec<(usize, usize, String)> = Vec::new();
                        match &doc.blocks[bi] {
                            Block::Para { text, style } => {
                                let mut buf = text.clone();
                                let this_focus = WordFocus::Para(bi);
                                let edit_id = ui.make_persistent_id(("word_para_edit", self.word_doc_gen, bid));
                                let requested = apply_word_focus_req(&ctx, &mut self.word_focus_req, this_focus, edit_id, &buf);
                                let has_focus = ctx.memory(|m| m.has_focus(edit_id));
                                let is_last_focus = self.word_focus == Some(this_focus);
                                let is_added = bi >= orig_count;
                                let font_size = style.font_size.unwrap_or(if style.bold { 14.5 } else { 13.5 });
                                let text_col = if style.bold { ui.visuals().strong_text_color() } else { ui.visuals().text_color() };
                                let align2 = match style.align {
                                    ParaAlign::Left => Align2::LEFT_TOP,
                                    ParaAlign::Center => Align2::CENTER_TOP,
                                    ParaAlign::Right => Align2::RIGHT_TOP,
                                };
                                let stroke = if has_focus {
                                    Stroke::new(1.5, p.accent)
                                } else if is_last_focus {
                                    Stroke::new(1.0, p.accent.gamma_multiply(0.55))
                                } else if is_added {
                                    Stroke::new(1.0, p.border)
                                } else {
                                    Stroke::NONE
                                };
                                let fill = if has_focus { p.accent_soft.gamma_multiply(0.28) } else { Color32::TRANSPARENT };
                                let mut hovered_edit = false;
                                let frame_resp = egui::Frame::new()
                                    .fill(fill)
                                    .stroke(stroke)
                                    .corner_radius(CornerRadius::same(6))
                                    .inner_margin(egui::Margin::symmetric(6, 3))
                                    .show(ui, |ui| {
                                        let row_w = ui.available_width();
                                        let edit_w = if is_added { (row_w - 26.0).max(40.0) } else { row_w };
                                        let mut show_edit = |ui: &mut egui::Ui, w: f32| {
                                            let show_hint = buf.is_empty() && (is_added || has_focus);
                                            let mut te = egui::TextEdit::multiline(&mut buf)
                                                .id(edit_id)
                                                .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(2, 1)))
                                                .desired_rows(1)
                                                .desired_width(w)
                                                .font(FontId::proportional(font_size))
                                                .text_color(text_col)
                                                .align(align2);
                                            if show_hint {
                                                te = te.hint_text(tr("输入内容…"));
                                            }
                                            let out = te.show(ui);
                                            if out.response.response.changed() {
                                                para_edit = Some(buf.clone());
                                            }
                                            if out.response.response.has_focus() || requested {
                                                self.word_focus = Some(this_focus);
                                                if let Some(cr) = out.cursor_range {
                                                    self.word_cursor_char = cr.primary.index.into();
                                                }
                                            }
                                            if requested {
                                                ui.scroll_to_rect(out.response.response.rect, None);
                                            }
                                            out.response.response.hovered()
                                        };
                                        if is_added {
                                            ui.horizontal(|ui| {
                                                hovered_edit = show_edit(ui, edit_w);
                                                if icons::small_button(ui, Icon::Close, tr("删除")).clicked() {
                                                    remove_para = Some(bi);
                                                }
                                            });
                                        } else {
                                            hovered_edit = show_edit(ui, edit_w);
                                        }
                                    });
                                if !has_focus && !is_last_focus && (hovered_edit || frame_resp.response.hovered()) {
                                    ui.painter().rect_stroke(frame_resp.response.rect, CornerRadius::same(6), Stroke::new(1.0, p.border), StrokeKind::Inside);
                                }
                            }
                            Block::Table(rows) => {
                                ui.add_space(4.0);
                                ui.label(RichText::new(trf("表格 {}", &[&tcount])).small().color(p.muted));
                                let ncols = rows.iter().map(|r| r.len()).max().unwrap_or(0).max(1);
                                let cw = ((ui.available_width() - 4.0) / ncols as f32).clamp(80.0, 240.0);
                                let row_heights = self.word_table_heights.entry(bi).or_default();
                                if row_heights.len() != rows.len() {
                                    *row_heights = vec![0.0; rows.len()];
                                }
                                egui::ScrollArea::horizontal().id_salt(("wt_ed_scroll", self.word_doc_gen, bid)).show(ui, |ui| {
                                    for (ri, row) in rows.iter().enumerate() {
                                        let row_top_cur = ui.cursor().top();
                                        let force_row = self.word_focus_req.as_ref().is_some_and(|(f, _)| matches!(f, WordFocus::Cell { block, r, .. } if *block == bi && *r == ri + 1))
                                            || self.word_focus.as_ref().is_some_and(|f| matches!(f, WordFocus::Cell { block, r, .. } if *block == bi && *r == ri + 1));
                                        let known_rh = row_heights[ri];
                                        if !force_row && ((known_rh > 0.0 && (row_top_cur > clip.bottom() || row_top_cur + known_rh < clip.top())) || (known_rh == 0.0 && row_top_cur > clip.bottom() + 40.0)) {
                                            ui.allocate_exact_size(egui::vec2(cw * ncols as f32, if known_rh > 0.0 { known_rh } else { 28.0 }), Sense::hover());
                                            continue;
                                        }
                                        let bg_idx = ui.painter().add(egui::Shape::Noop);
                                        let mut cell_info = Vec::with_capacity(row.len());
                                        let row_resp = ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing = Vec2::ZERO;
                                            for (ci, cell) in row.iter().enumerate() {
                                                let key = (tcount, ri + 1, ci + 1);
                                                let this_focus = WordFocus::Cell { block: bi, t: key.0, r: key.1, c: key.2 };
                                                let edit_id = ui.make_persistent_id(("word_cell_edit", self.word_doc_gen, bid, ri, ci));
                                                let mut buf = cell.clone();
                                                let requested = apply_word_focus_req(&ctx, &mut self.word_focus_req, this_focus, edit_id, &buf);
                                                let has_focus = ctx.memory(|m| m.has_focus(edit_id));
                                                let is_last_focus = self.word_focus == Some(this_focus);
                                                let is_mapped = table_map.get(&key).is_some_and(|(_, en)| *en);
                                                let cell_ui = ui.allocate_ui_with_layout(egui::vec2(cw, 28.0), Layout::top_down(Align::Min), |ui| {
                                                    ui.set_min_width(cw);
                                                    ui.set_max_width(cw);
                                                    let te = egui::TextEdit::multiline(&mut buf)
                                                        .id(edit_id)
                                                        .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(6, 5)))
                                                        .desired_rows(1)
                                                        .desired_width(cw)
                                                        .font(FontId::proportional(12.5))
                                                        .text_color(if is_mapped { p.accent } else { ui.visuals().text_color() });
                                                    let out = te.show(ui);
                                                    if out.response.response.changed() {
                                                        cell_edits.push((key.1, key.2, buf));
                                                    }
                                                    if out.response.response.has_focus() || requested {
                                                        self.word_focus = Some(this_focus);
                                                        if let Some(cr) = out.cursor_range {
                                                            self.word_cursor_char = cr.primary.index.into();
                                                        }
                                                    }
                                                    if requested {
                                                        ui.scroll_to_rect(out.response.response.rect, None);
                                                    }
                                                    out.response.response.hovered()
                                                });
                                                cell_info.push((cell_ui.response.rect, has_focus, is_last_focus, is_mapped, cell_ui.inner));
                                            }
                                        });
                                        let row_h = row_resp.response.rect.height().max(28.0);
                                        row_heights[ri] = row_h;
                                        let row_top = row_resp.response.rect.top();
                                        let mut bg_shapes = Vec::new();
                                        let mut focus_rect: Option<(Rect, Stroke)> = None;
                                        for (crect, has_focus, is_last_focus, is_mapped, hovered) in cell_info {
                                            let r = Rect::from_min_size(egui::pos2(crect.left(), row_top), egui::vec2(cw, row_h));
                                            let fill = if has_focus {
                                                p.accent_soft.gamma_multiply(0.32)
                                            } else if is_mapped {
                                                p.accent_soft.gamma_multiply(0.45)
                                            } else if hovered {
                                                ui.visuals().widgets.hovered.weak_bg_fill
                                            } else {
                                                Color32::TRANSPARENT
                                            };
                                            if fill != Color32::TRANSPARENT {
                                                bg_shapes.push(egui::Shape::rect_filled(r, CornerRadius::ZERO, fill));
                                            }
                                            ui.painter().rect_stroke(r, CornerRadius::ZERO, Stroke::new(grid_w, p.border), StrokeKind::Inside);
                                            if has_focus {
                                                focus_rect = Some((r, Stroke::new(theme::px_stroke(1.5, ppp), p.accent)));
                                            } else if is_last_focus && focus_rect.is_none() {
                                                focus_rect = Some((r, Stroke::new(theme::px_stroke(1.2, ppp), p.accent.gamma_multiply(0.6))));
                                            }
                                        }
                                        ui.painter().set(bg_idx, bg_shapes);
                                        if let Some((r, st)) = focus_rect {
                                            ui.painter().rect_stroke(r, CornerRadius::ZERO, st, StrokeKind::Inside);
                                        }
                                    }
                                });
                                ui.add_space(6.0);
                            }
                        }
                        if let Some(new_text) = para_edit {
                            doc.edit_para(bi, new_text);
                        }
                        for (r, c, val) in cell_edits {
                            doc.edit_cell(bi, tcount, r, c, val);
                        }
                        self.word_edit_heights[vi] = ui.cursor().top() - top;
                    }
                    if let Some(bi) = remove_para
                        && doc.remove_added_para(bi)
                    {
                        self.word_edit_heights.clear();
                        self.word_heights.clear();
                        self.word_focus = match self.word_focus {
                            Some(WordFocus::Para(k)) if k == bi => None,
                            Some(WordFocus::Para(k)) if k > bi => Some(WordFocus::Para(k - 1)),
                            Some(WordFocus::Cell { block, t, r, c }) if block > bi => Some(WordFocus::Cell { block: block - 1, t, r, c }),
                            other => other,
                        };
                        clamp_word_cursor(doc, self.word_focus, &mut self.word_cursor_char);
                    }
                    if doc.orig_block_count() > 800 {
                        ui.label(RichText::new(tr("……（仅编辑前 800 段）")).color(p.muted));
                    }
                    ui.add_space(6.0);
                    if button(ui, Some(Icon::Plus), tr("新增段落"), Btn::Secondary, self.prefs.dark).clicked() {
                        let bi = doc.add_para();
                        self.word_focus_req = Some((WordFocus::Para(bi), Some(0)));
                    }
                });
            });
        });
    }

    fn word_preview_pane(
        &mut self,
        ui: &mut egui::Ui,
        doc: &WordDoc,
        table_map: &HashMap<(usize, usize, usize), (usize, bool)>,
        para_map: &HashMap<usize, (usize, bool, String)>,
        replaces: &[(usize, String, String)],
        appends: &[(usize, String)],
        mapping_values: &[String],
        pick: &mut Option<Pick>,
        show_header: bool,
    ) {
        let p = palette(self.prefs.dark);
        let ppp = ui.ctx().pixels_per_point();
        let grid_w = theme::grid_stroke(ppp);
        let text_col = ui.visuals().text_color();
        let strong_col = ui.visuals().strong_text_color();
        let ph_index: HashMap<&str, usize> = doc.placeholders.iter().enumerate().map(|(i, s)| (s.as_str(), i)).collect();
        let can_preview_sel = !self.selected.is_empty() && self.active.is_none();
        let preview_lines: Vec<String> = if can_preview_sel { self.selected_values() } else { Vec::new() };
        let hovered_pick = if can_preview_sel { self.hovered_word_pick.clone() } else { None };
        let effective_replaces_storage: Option<Vec<(usize, String, String)>> = if let Some(Pick::Placeholder(pi)) = hovered_pick
            && let Some(ph_name) = doc.placeholders.get(pi)
        {
            let val = if preview_lines.len() == 1 {
                preview_lines[0].clone()
            } else {
                preview_lines.join(" ")
            };
            let mut list: Vec<(usize, String, String)> = replaces.iter().filter(|(_, f, _)| f != ph_name).cloned().collect();
            list.push((usize::MAX, ph_name.clone(), val));
            Some(list)
        } else {
            None
        };
        let active_replaces: &[(usize, String, String)] = effective_replaces_storage.as_deref().unwrap_or(replaces);
        card_frame(&p, ppp, egui::Margin::ZERO).inner_margin(egui::Margin::same(1)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            if show_header {
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(12, 6))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            icons::show(ui, Icon::Eye, 13.0, p.accent);
                            ui.label(RichText::new(tr("实时预览")).small().strong().color(ui.visuals().strong_text_color()));
                        });
                    });
                ui.painter().line_segment(
                    [egui::pos2(ui.min_rect().left(), ui.cursor().top()), egui::pos2(ui.min_rect().right(), ui.cursor().top())],
                    Stroke::new(theme::hairline(ppp), p.border),
                );
            }
            let h_pad = if ui.available_width() < 520.0 { 16 } else { 28 };
            egui::ScrollArea::vertical().auto_shrink([false, false]).id_salt("wordprev").show(ui, |ui| {
                egui::Frame::new().inner_margin(egui::Margin::symmetric(h_pad, 18)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let vis_blocks = visible_word_blocks(doc);
                    let width = ui.available_width();
                    if self.word_heights.len() != vis_blocks.len() || (self.word_heights_width - width).abs() > 0.5 {
                        self.word_heights = vec![0.0; vis_blocks.len()];
                        self.word_heights_width = width;
                        self.word_prev_table_heights.clear();
                    }
                    let clip = ui.clip_rect();
                    let mut tcount = 0usize;
                    for (vi, &bi) in vis_blocks.iter().enumerate() {
                        if matches!(doc.blocks[bi], Block::Table(_)) {
                            tcount += 1;
                        }
                        let top = ui.cursor().top();
                        let known = self.word_heights[vi];
                        if known > 0.0 && (top > clip.bottom() || top + known < clip.top()) {
                            ui.add_space(known);
                            continue;
                        }
                        match &doc.blocks[bi] {
                            Block::Para { text, style } => {
                                let mapped_para = para_map.get(&bi);
                                let sel_para = match &hovered_pick {
                                    Some(Pick::Para { block, append }) if *block == bi => Some(*append),
                                    _ => None,
                                };
                                let is_pending = matches!(self.pending_target, Some(Pick::Para { block, .. }) if block == bi);
                                let font_size = style.font_size.unwrap_or(if style.bold { 14.5 } else { 13.5 });
                                let font = FontId::proportional(font_size);
                                let wrap_w = if mapped_para.is_some() { (width - 34.0).max(20.0) } else { width };
                                let (mut job, ph_spans, mut empty) = if let Some(false) = sel_para
                                    && !self.selection_text.is_empty()
                                {
                                    let mut j = LayoutJob::default();
                                    j.halign = match style.align {
                                        ParaAlign::Left => Align::LEFT,
                                        ParaAlign::Center => Align::Center,
                                        ParaAlign::Right => Align::RIGHT,
                                    };
                                    j.wrap.max_width = wrap_w.max(20.0);
                                    let mut fmt = egui::TextFormat::simple(font.clone(), p.accent);
                                    fmt.background = p.accent_soft;
                                    j.append(&self.selection_text, 0.0, fmt);
                                    (j, Vec::new(), false)
                                } else if let Some((_, false, val)) = mapped_para {
                                    let mut j = LayoutJob::default();
                                    j.halign = match style.align {
                                        ParaAlign::Left => Align::LEFT,
                                        ParaAlign::Center => Align::Center,
                                        ParaAlign::Right => Align::RIGHT,
                                    };
                                    j.wrap.max_width = wrap_w.max(20.0);
                                    if !val.is_empty() {
                                        let mut fmt = egui::TextFormat::simple(font.clone(), p.accent);
                                        fmt.background = p.accent_soft;
                                        j.append(val, 0.0, fmt);
                                    }
                                    (j, Vec::new(), val.is_empty())
                                } else {
                                    build_preview_job(
                                        text,
                                        style,
                                        wrap_w,
                                        &p,
                                        text_col,
                                        strong_col,
                                        active_replaces,
                                        &ph_index,
                                    )
                                };
                                if let Some((_, true, val)) = mapped_para
                                    && !val.is_empty()
                                {
                                    let mut fmt = egui::TextFormat::simple(font.clone(), p.accent);
                                    fmt.background = p.accent_soft;
                                    job.append(val, 0.0, fmt);
                                    empty = false;
                                }
                                if let Some(true) = sel_para
                                    && !self.selection_text.is_empty()
                                {
                                    let mut fmt = egui::TextFormat::simple(font.clone(), p.accent);
                                    fmt.background = p.accent_soft;
                                    job.append(&self.selection_text, 0.0, fmt);
                                    empty = false;
                                }

                                if empty {
                                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, 16.0), Sense::click());
                                    if is_pending {
                                        ui.painter().rect_filled(rect, CornerRadius::same(4), p.warn.gamma_multiply(0.18));
                                        ui.painter().rect_stroke(rect, CornerRadius::same(4), Stroke::new(1.5, p.warn), StrokeKind::Inside);
                                        ui.painter().text(
                                            rect.left_center() + egui::vec2(6.0, 0.0),
                                            Align2::LEFT_CENTER,
                                            tr("（已选目标）"),
                                            FontId::proportional(11.0),
                                            p.warn,
                                        );
                                    } else if let Some((mi, _, _)) = mapped_para {
                                        let hot = self.hovered_mapping == Some(*mi) || self.active == Some(*mi);
                                        ui.painter().rect_filled(rect, CornerRadius::same(4), if hot { p.accent.gamma_multiply(0.28) } else { p.accent_soft });
                                        paint_tag_pill(ui.painter(), egui::pos2(rect.right() - 28.0, rect.top() + 0.5), &format!("#{}", mi + 1), p.accent, Color32::WHITE);
                                    } else if resp.hovered() {
                                        ui.painter().rect_filled(rect, CornerRadius::same(4), p.hover);
                                        ui.painter().rect_stroke(rect, CornerRadius::same(4), Stroke::new(1.0, p.border), StrokeKind::Inside);
                                    }
                                    if resp.hovered() {
                                        self.next_hovered_word_pick = Some(Pick::Para { block: bi, append: false });
                                        if let Some((mi, _, _)) = mapped_para {
                                            self.next_hovered_mapping = Some(*mi);
                                        }
                                        resp.clone()
                                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                                            .on_hover_text(format!("{}\n{}", trf("段落 {}", &[&(bi + 1)]), tr("点击选择此空段落作为填入位置；双击编辑")));
                                    }
                                    if resp.double_clicked() {
                                        self.pending_target = None;
                                        if self.word_mode == WordMode::Preview {
                                            self.word_mode = WordMode::Split;
                                        }
                                        self.word_focus_req = Some((WordFocus::Para(bi), Some(0)));
                                    } else if resp.clicked() {
                                        *pick = Some(Pick::Para { block: bi, append: false });
                                    }
                                } else {
                                    let galley = ui.painter().layout_job(job);
                                    let h = galley.size().y.max(18.0);
                                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, h), Sense::click());
                                    let bg_rect = rect.expand2(egui::vec2(4.0, 2.0));
                                    if is_pending {
                                        ui.painter().rect_filled(bg_rect, CornerRadius::same(4), p.warn.gamma_multiply(0.16));
                                        ui.painter().rect_stroke(bg_rect, CornerRadius::same(4), Stroke::new(1.5, p.warn), StrokeKind::Inside);
                                    } else if sel_para.is_some() {
                                        ui.painter().rect_filled(bg_rect, CornerRadius::same(4), p.accent_soft.gamma_multiply(0.45));
                                        ui.painter().rect_stroke(bg_rect, CornerRadius::same(4), Stroke::new(1.2, p.accent), StrokeKind::Inside);
                                    } else if let Some((mi, _, _)) = mapped_para {
                                        let hot = self.hovered_mapping == Some(*mi) || self.active == Some(*mi);
                                        ui.painter().rect_filled(bg_rect, CornerRadius::same(4), if hot { p.accent.gamma_multiply(0.24) } else { p.accent_soft.gamma_multiply(0.45) });
                                        if hot {
                                            ui.painter().rect_stroke(bg_rect, CornerRadius::same(4), Stroke::new(1.2, p.accent), StrokeKind::Inside);
                                        }
                                    } else if resp.hovered() {
                                        ui.painter().rect_filled(bg_rect, CornerRadius::same(4), p.hover.gamma_multiply(0.75));
                                    }
                                    let origin = match style.align {
                                        ParaAlign::Left => rect.left_top(),
                                        ParaAlign::Center => egui::pos2(rect.center().x, rect.top()),
                                        ParaAlign::Right => egui::pos2(rect.right(), rect.top()),
                                    };
                                    ui.painter().galley(origin, galley.clone(), text_col);
                                    if let Some((mi, _, _)) = mapped_para {
                                        let lbl = format!("#{}", mi + 1);
                                        let g = ui.painter().layout_no_wrap(lbl.clone(), FontId::proportional(10.0), Color32::WHITE);
                                        let bw = (g.size().x + 8.0).max(18.0);
                                        paint_tag_pill(ui.painter(), egui::pos2(bg_rect.right() - bw - 2.0, bg_rect.top() + 2.0), &lbl, p.accent, Color32::WHITE);
                                    }
                                    let mut hovered_ph: Option<(usize, &str)> = None;
                                    if let Some(pos) = resp.hover_pos() {
                                        let c = galley.cursor_from_pos(pos - origin);
                                        let b_off = galley.text().char_indices().nth(c.index.into()).map(|(b, _)| b).unwrap_or(galley.text().len());
                                        for (bs, be, pi, ph_str) in &ph_spans {
                                            if b_off >= *bs && b_off < *be {
                                                hovered_ph = Some((*pi, ph_str.as_str()));
                                                break;
                                            }
                                        }
                                    }
                                    if let Some((pi, ph_str)) = hovered_ph {
                                        self.next_hovered_word_pick = Some(Pick::Placeholder(pi));
                                        let clicked = resp
                                            .clone()
                                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                                            .on_hover_text(trf("点击配对占位符 {}", &[&ph_str]))
                                            .clicked();
                                        if clicked {
                                            *pick = Some(Pick::Placeholder(pi));
                                        }
                                    } else {
                                        if resp.hovered() {
                                            self.next_hovered_word_pick = Some(Pick::Para { block: bi, append: !text.trim().is_empty() });
                                            if let Some((mi, _, _)) = mapped_para {
                                                self.next_hovered_mapping = Some(*mi);
                                            }
                                            resp.clone()
                                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                                .on_hover_text(format!("{}\n{}", trf("段落 {}", &[&(bi + 1)]), tr("点击选择此段落作为填入位置；双击编辑")));
                                        }
                                        if resp.double_clicked() {
                                            self.pending_target = None;
                                            let cpos: usize = resp
                                                .interact_pointer_pos()
                                                .map(|pos| galley.cursor_from_pos(pos - origin).index.into())
                                                .unwrap_or(0);
                                            if self.word_mode == WordMode::Preview {
                                                self.word_mode = WordMode::Split;
                                            }
                                            self.word_focus_req = Some((WordFocus::Para(bi), Some(cpos)));
                                        } else if resp.clicked() {
                                            *pick = Some(Pick::Para { block: bi, append: !text.trim().is_empty() });
                                        }
                                    }
                                }
                            }
                            Block::Table(rows) => {
                                ui.add_space(4.0);
                                ui.label(RichText::new(trf("表格 {}", &[&tcount])).small().color(p.muted));
                                let ncols = rows.iter().map(|r| r.len()).max().unwrap_or(0).max(1);
                                let cw = ((ui.available_width() - 4.0) / ncols as f32).clamp(70.0, 220.0);
                                let row_heights = self.word_prev_table_heights.entry(bi).or_default();
                                if row_heights.len() != rows.len() {
                                    *row_heights = vec![0.0; rows.len()];
                                }
                                egui::ScrollArea::horizontal().id_salt(("wt_prev_scroll", bi)).show(ui, |ui| {
                                    for (ri, row) in rows.iter().enumerate() {
                                        let row_top_cur = ui.cursor().top();
                                        let known_rh = row_heights[ri];
                                        if (known_rh > 0.0 && (row_top_cur > clip.bottom() || row_top_cur + known_rh < clip.top()))
                                            || (known_rh == 0.0 && row_top_cur > clip.bottom() + 40.0)
                                        {
                                            ui.allocate_exact_size(egui::vec2(cw * ncols as f32, if known_rh > 0.0 { known_rh } else { 28.0 }), Sense::hover());
                                            continue;
                                        }
                                        let mut row_galleys = Vec::with_capacity(row.len());
                                        let mut row_h = 28.0_f32;
                                        for (ci, cell) in row.iter().enumerate() {
                                            let key = (tcount, ri + 1, ci + 1);
                                            let mapped = table_map.get(&key).filter(|(_, en)| *en).map(|(i, _)| *i);
                                            let preview_val = if let Some(Pick::Table { t: ht, r: hr, c: hc }) = hovered_pick
                                                && !preview_lines.is_empty()
                                                && key.0 == ht
                                            {
                                                preview_grid_offset(self.prefs.fill_down, key.2, key.1, hc, hr)
                                                    .and_then(|k| preview_lines.get(k))
                                            } else {
                                                None
                                            };
                                            let g = if let Some(pv) = preview_val {
                                                let mut job = LayoutJob::simple(pv.replace('\n', " "), FontId::proportional(12.5), p.accent, (cw - 10.0).max(20.0));
                                                job.wrap.max_rows = 3;
                                                job.wrap.break_anywhere = true;
                                                job.wrap.overflow_character = Some('…');
                                                ui.painter().layout_job(job)
                                            } else if let Some(mi) = mapped {
                                                let mut job = LayoutJob::simple(mapping_values[mi].replace('\n', " "), FontId::proportional(12.5), p.accent, (cw - 10.0).max(20.0));
                                                job.wrap.max_rows = 3;
                                                job.wrap.break_anywhere = true;
                                                job.wrap.overflow_character = Some('…');
                                                ui.painter().layout_job(job)
                                            } else {
                                                let cell_clean = cell.replace('\n', " ");
                                                let (mut job, _, _) = build_preview_job(
                                                    &cell_clean,
                                                    &crate::docx::ParaStyle { align: ParaAlign::Left, bold: false, font_size: Some(12.5) },
                                                    (cw - 10.0).max(20.0),
                                                    &p,
                                                    text_col,
                                                    strong_col,
                                                    active_replaces,
                                                    &ph_index,
                                                );
                                                job.wrap.max_rows = 3;
                                                job.wrap.break_anywhere = true;
                                                job.wrap.overflow_character = Some('…');
                                                ui.painter().layout_job(job)
                                            };
                                            row_h = row_h.max(g.size().y + 10.0);
                                            row_galleys.push((key, mapped, preview_val, cell, g));
                                        }
                                        row_heights[ri] = row_h;
                                        let (row_rect, _) = ui.allocate_exact_size(egui::vec2(cw * ncols as f32, row_h), Sense::hover());
                                        if !ui.is_rect_visible(row_rect) {
                                            continue;
                                        }
                                        for (ci, (key, mapped, preview_val, cell, g)) in row_galleys.into_iter().enumerate() {
                                            let r = Rect::from_min_size(row_rect.min + egui::vec2(cw * ci as f32, 0.0), egui::vec2(cw, row_h));
                                            let resp = ui.interact(r, ui.scope_id().with(("wt", key)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                                            let is_pending = matches!(
                                                self.pending_target,
                                                Some(Pick::Table { t, r: pr, c: pc }) if (t, pr, pc) == key
                                            );
                                            if is_pending {
                                                ui.painter().rect_filled(r, CornerRadius::ZERO, p.warn.gamma_multiply(0.22));
                                            } else if preview_val.is_some() {
                                                ui.painter().rect_filled(r, CornerRadius::ZERO, p.accent_soft.gamma_multiply(0.75));
                                            } else if let Some(mi) = mapped {
                                                let hot = self.hovered_mapping == Some(mi) || self.active == Some(mi);
                                                ui.painter().rect_filled(r, CornerRadius::ZERO, if hot { p.accent.gamma_multiply(0.38) } else { p.accent_soft });
                                            } else if resp.hovered() {
                                                ui.painter().rect_filled(r, CornerRadius::ZERO, ui.visuals().widgets.hovered.weak_bg_fill);
                                            }
                                            ui.painter().rect_stroke(r, CornerRadius::ZERO, Stroke::new(grid_w, p.border), StrokeKind::Inside);
                                            if is_pending {
                                                ui.painter().rect_stroke(r, CornerRadius::ZERO, Stroke::new(theme::px_stroke(1.8, ppp), p.warn), StrokeKind::Inside);
                                            } else if preview_val.is_some() {
                                                ui.painter().rect_stroke(r, CornerRadius::ZERO, Stroke::new(theme::px_stroke(1.4, ppp), p.accent), StrokeKind::Inside);
                                            } else if let Some(mi) = mapped
                                                && (self.hovered_mapping == Some(mi) || self.active == Some(mi))
                                            {
                                                ui.painter().rect_stroke(r, CornerRadius::ZERO, Stroke::new(theme::px_stroke(1.5, ppp), p.accent), StrokeKind::Inside);
                                            }
                                            let c = if preview_val.is_some() || mapped.is_some() { p.accent } else { text_col };
                                            ui.painter().galley(egui::pos2(r.left() + 5.0, r.center().y - g.size().y / 2.0), g, c);
                                            if let Some(mi) = mapped {
                                                let lbl = format!("#{}", mi + 1);
                                                let tg = ui.painter().layout_no_wrap(lbl.clone(), FontId::proportional(9.5), Color32::WHITE);
                                                let bw = (tg.size().x + 6.0).max(16.0);
                                                paint_tag_pill(ui.painter(), egui::pos2(r.right() - bw - 2.0, r.top() + 2.0), &lbl, p.accent, Color32::WHITE);
                                            }
                                            let resp = if resp.hovered() {
                                                self.next_hovered_word_pick = Some(Pick::Table { t: key.0, r: key.1, c: key.2 });
                                                if let Some(mi) = mapped {
                                                    self.next_hovered_mapping = Some(mi);
                                                }
                                                let mut tip = trf("表格{} 第{}行 第{}列\n{}", &[&key.0, &key.1, &key.2, &(if cell.is_empty() { tr("（空）") } else { cell })]);
                                                if let Some(pv) = preview_val {
                                                    tip.push('\n');
                                                    tip.push_str(&trf("将填入：{}", &[&(if pv.is_empty() { tr("（空）") } else { pv })]));
                                                }
                                                resp.on_hover_text(tip)
                                            } else {
                                                resp
                                            };
                                            if resp.double_clicked() {
                                                self.pending_target = None;
                                                if self.word_mode == WordMode::Preview {
                                                    self.word_mode = WordMode::Split;
                                                }
                                                self.word_focus_req = Some((WordFocus::Cell { block: bi, t: key.0, r: key.1, c: key.2 }, Some(0)));
                                            } else if resp.clicked() {
                                                *pick = Some(Pick::Table { t: key.0, r: key.1, c: key.2 });
                                            }
                                        }
                                    }
                                });
                                ui.add_space(6.0);
                            }
                        }
                        self.word_heights[vi] = ui.cursor().top() - top;
                    }
                    if doc.orig_block_count() > 800 {
                        ui.label(RichText::new(tr("……（仅预览前 800 段）")).color(p.muted));
                    }
                    let hover_append = hovered_pick == Some(Pick::Append) && !self.selection_text.is_empty();
                    if !appends.is_empty() || hover_append {
                        ui.add_space(8.0);
                        hdivider(ui, self.prefs.dark);
                        ui.add_space(4.0);
                        ui.label(RichText::new(tr("文末追加")).small().color(p.accent));
                        for (_, val) in appends {
                            if val.is_empty() {
                                continue;
                            }
                            egui::Frame::new()
                                .fill(p.accent_soft.gamma_multiply(0.5))
                                .corner_radius(CornerRadius::same(6))
                                .inner_margin(egui::Margin::symmetric(10, 6))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.label(RichText::new(val).color(p.accent));
                                });
                            ui.add_space(4.0);
                        }
                        if hover_append {
                            egui::Frame::new()
                                .fill(p.accent_soft.gamma_multiply(0.75))
                                .stroke(Stroke::new(theme::hairline(ppp), p.accent))
                                .corner_radius(CornerRadius::same(6))
                                .inner_margin(egui::Margin::symmetric(10, 6))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.label(RichText::new(&self.selection_text).color(p.accent));
                                });
                            ui.add_space(4.0);
                        }
                    }
                });
            });
        });
    }

    fn overlays(&mut self, ctx: &egui::Context) {
        let p = palette(self.prefs.dark);
        let dark = self.prefs.dark;
        let now = Self::now(ctx);
        let mframe = modal_frame(ctx, &p);

        // Drop-file hint
        if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            let screen = ctx.content_rect();
            let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("drop")));
            painter.rect_filled(screen, CornerRadius::ZERO, Color32::from_black_alpha(130));
            let box_rect = Rect::from_center_size(screen.center(), egui::vec2(340.0, 156.0));
            painter.rect_filled(box_rect, CornerRadius::same(16), p.card);
            painter.rect_stroke(box_rect, CornerRadius::same(16), Stroke::new(2.0, p.accent), StrokeKind::Inside);
            let icon_r = Rect::from_center_size(egui::pos2(box_rect.center().x, box_rect.top() + 48.0), Vec2::splat(44.0));
            painter.rect_filled(icon_r, CornerRadius::same(12), p.accent_soft);
            icons::paint(&painter, icon_r.shrink(10.0), Icon::Folder, p.accent);
            painter.text(
                egui::pos2(box_rect.center().x, box_rect.top() + 94.0),
                Align2::CENTER_CENTER,
                tr("松开以打开"),
                FontId::proportional(17.0),
                if dark { Color32::WHITE } else { Color32::from_rgb(20, 20, 26) },
            );
            painter.text(
                egui::pos2(box_rect.center().x, box_rect.top() + 122.0),
                Align2::CENTER_CENTER,
                tr("支持 .pdf / .docx / .xlsx / .xlsm / 模板 .json"),
                FontId::proportional(12.0),
                p.muted,
            );
        }
        // Toast
        self.toasts.retain(|t| t.until > now);
        if !self.toasts.is_empty() {
            let mut dismiss = None;
            let mut fading = false;
            egui::Area::new(egui::Id::unique("toasts"))
                .anchor(Align2::RIGHT_BOTTOM, egui::vec2(-16.0, -16.0))
                .order(egui::Order::Foreground)
                .show(ctx, |ui| {
                    for (idx, t) in self.toasts.iter().enumerate() {
                        let rem = (t.until - now).max(0.0);
                        let alpha = if rem < 0.35 {
                            fading = true;
                            (rem / 0.35) as f32
                        } else {
                            1.0
                        };
                        let accent_col = if t.err { p.err } else { p.ok };
                        let r = egui::Frame::new()
                            .fill(ui.visuals().window_fill.gamma_multiply(alpha))
                            .stroke(Stroke::new(1.0, p.border.gamma_multiply(alpha)))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(egui::Margin::symmetric(12, 9))
                            .shadow(ui.visuals().popup_shadow)
                            .show(ui, |ui| {
                                ui.set_max_width(420.0);
                                ui.horizontal(|ui| {
                                    let (pill, _) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
                                    ui.painter().rect_filled(pill, CornerRadius::same(6), accent_col.gamma_multiply(0.16 * alpha));
                                    icons::paint(
                                        ui.painter(),
                                        pill.shrink(4.0),
                                        if t.err { Icon::Alert } else { Icon::Check },
                                        accent_col.gamma_multiply(alpha),
                                    );
                                    ui.label(RichText::new(&t.text).color(ui.visuals().text_color().gamma_multiply(alpha)));
                                });
                            })
                            .response
                            .interact(Sense::click())
                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                        if r.clicked() {
                            dismiss = Some(idx);
                        }
                        ui.add_space(6.0);
                    }
                });
            if let Some(i) = dismiss {
                self.toasts.remove(i);
            }
            if fading {
                ctx.request_repaint_after(std::time::Duration::from_millis(16));
            } else if let Some(next_fade) = self.toasts.iter().map(|t| (t.until - 0.35).max(now + 0.01)).reduce(f64::min) {
                ctx.request_repaint_after(std::time::Duration::from_secs_f64((next_fade - now).max(0.01)));
            }
        }
        // Clear the flash highlight when it ends even if nothing else repaints
        if let Some((_, _, t)) = self.flash {
            let left = t + 1.5 - now;
            if left > 0.0 {
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(left));
            }
        }
        // Password
        if let Some((path, mut pw, wrong, mut focus_once)) = self.password.take() {
            let mut submit = false;
            let mut cancel = false;
            let modal = egui::Modal::new(egui::Id::unique("pw")).frame(mframe).show(ctx, |ui| {
                ui.set_width(360.0);
                ui.horizontal(|ui| {
                    let (ic_r, _) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover());
                    ui.painter().rect_filled(ic_r, CornerRadius::same(8), p.accent_soft);
                    icons::paint(ui.painter(), ic_r.shrink(6.0), Icon::Alert, p.accent);
                    ui.add_space(2.0);
                    ui.heading(tr("需要密码"));
                });
                ui.add_space(4.0);
                ui.label(RichText::new(file_name(&path)).color(p.muted));
                if wrong {
                    ui.add_space(2.0);
                    ui.label(RichText::new(tr("密码错误，请重试")).color(p.err));
                }
                ui.add_space(8.0);
                let r = ui.add(singleline_edit(&mut pw).password(true).hint_text(tr("输入 PDF 打开密码")).desired_width(f32::INFINITY));
                if focus_once {
                    r.request_focus();
                    focus_once = false;
                }
                if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    submit = true;
                }
                ui.add_space(14.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if primary_button(ui, tr("打开"), dark).clicked() {
                        submit = true;
                    }
                    if button(ui, None, tr("取消"), Btn::Secondary, dark).clicked() {
                        cancel = true;
                    }
                });
            });
            if submit {
                self.open_pdf(path, Some(pw));
            } else if !cancel && !modal.should_close() {
                self.password = Some((path, pw, wrong, focus_once));
            }
        }
        // Result report
        if let Some(rep) = &self.report {
            let mut close = false;
            let out = rep.out.clone();
            let is_err = out.is_none();
            let modal = egui::Modal::new(egui::Id::unique("report")).frame(mframe).show(ctx, |ui| {
                ui.set_width(480.0);
                ui.horizontal(|ui| {
                    let (ic_r, _) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover());
                    let col = if is_err { p.err } else { p.ok };
                    ui.painter().rect_filled(ic_r, CornerRadius::same(8), col.gamma_multiply(0.15));
                    icons::paint(ui.painter(), ic_r.shrink(6.0), if is_err { Icon::Alert } else { Icon::Check }, col);
                    ui.add_space(2.0);
                    ui.heading(&rep.title);
                });
                ui.add_space(10.0);
                egui::Frame::new()
                    .fill(ui.visuals().faint_bg_color)
                    .stroke(Stroke::new(1.0, p.border))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(egui::Margin::symmetric(10, 8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        egui::ScrollArea::vertical().max_height(280.0).show(ui, |ui| {
                            for l in &rep.lines {
                                ui.horizontal(|ui| {
                                    if let Some(rest) = l.strip_prefix('✔') {
                                        icons::show(ui, Icon::Check, 14.0, p.ok);
                                        ui.label(rest.trim_start());
                                    } else if let Some(rest) = l.strip_prefix('✘') {
                                        icons::show(ui, Icon::Close, 14.0, p.err);
                                        ui.label(RichText::new(rest.trim_start()).color(p.err));
                                    } else {
                                        ui.label(RichText::new(l).color(p.muted));
                                    }
                                });
                            }
                        });
                    });
                ui.add_space(14.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if let Some(o) = &out {
                        if primary_button(ui, tr("打开文件"), dark).clicked() {
                            open_external(o);
                            close = true;
                        }
                        if button(ui, Some(Icon::Folder), tr("打开所在文件夹"), Btn::Secondary, dark).clicked() {
                            reveal(o);
                            close = true;
                        }
                    }
                    if button(ui, None, tr("关闭"), Btn::Secondary, dark).clicked() {
                        close = true;
                    }
                });
            });
            if close || modal.should_close() {
                self.report = None;
            }
        }
        self.update_dialog(ctx);
        self.licenses_dialog(ctx);
    }

    fn licenses_dialog(&mut self, ctx: &egui::Context) {
        if !self.licenses_dialog {
            return;
        }
        let p = palette(self.prefs.dark);
        let dark = self.prefs.dark;
        let now = Self::now(ctx);
        let entries = &*LICENSE_ENTRIES;
        let modal_w = (ctx.content_rect().width() - 96.0).clamp(560.0, 860.0);
        let body_h = (ctx.content_rect().height() - 220.0).clamp(260.0, 480.0);
        let left_w = (modal_w * 0.32).clamp(210.0, 270.0);
        let right_w = (modal_w - left_w - 14.0).max(260.0);
        let mut close = false;
        let mut copy_toast = false;

        let mframe = modal_frame(ctx, &p);
        let modal = egui::Modal::new(egui::Id::unique("licenses")).frame(mframe).show(ctx, |ui| {
            ui.set_width(modal_w);
            // Header
            ui.horizontal(|ui| {
                let (ic_r, _) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover());
                ui.painter().rect_filled(ic_r, CornerRadius::same(8), p.accent_soft);
                icons::paint(ui.painter(), ic_r.shrink(6.0), Icon::File, p.accent);
                ui.add_space(2.0);
                ui.heading(tr("开源许可"));
                badge(ui, &entries.len().to_string(), p.muted);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icons::small_button(ui, Icon::Close, tr("关闭")).clicked() {
                        close = true;
                    }
                });
            });
            ui.add_space(10.0);

            let q = self.licenses_query.trim().to_ascii_lowercase();
            let filtered: Vec<usize> = entries
                .iter()
                .enumerate()
                .filter(|(_, e)| {
                    q.is_empty()
                        || e.title.to_ascii_lowercase().contains(&q)
                        || e.subtitle.to_ascii_lowercase().contains(&q)
                        || e.group.to_ascii_lowercase().contains(&q)
                })
                .map(|(i, _)| i)
                .collect();
            if !filtered.contains(&self.licenses_selected)
                && let Some(&first) = filtered.first()
            {
                self.licenses_selected = first;
            }
            let active_idx = filtered.contains(&self.licenses_selected).then_some(self.licenses_selected);

            // Split body: filterable list on the left, selected license text on the right
            ui.allocate_ui_with_layout(egui::vec2(modal_w, body_h), Layout::left_to_right(Align::Min), |ui| {
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                ui.allocate_ui_with_layout(egui::vec2(left_w, body_h), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(left_w);
                    let search_id = ui.scope_id().with("lic_search");
                    let focused = ctx.memory(|m| m.has_focus(search_id));
                    egui::Frame::new()
                        .fill(ui.visuals().extreme_bg_color)
                        .stroke(Stroke::new(1.0, if focused { p.accent } else { p.border }))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(egui::Margin { left: 8, right: 4, top: 3, bottom: 3 })
                        .show(ui, |ui| {
                            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 24.0), Layout::left_to_right(Align::Center), |ui| {
                                ui.spacing_mut().interact_size.y = 24.0;
                                ui.spacing_mut().item_spacing.x = 4.0;
                                icons::show(ui, Icon::Search, 13.5, if focused { p.accent } else { p.muted });
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if !self.licenses_query.is_empty() && icons::small_button(ui, Icon::Close, tr("清空")).clicked() {
                                        self.licenses_query.clear();
                                    }
                                    let ew = (ui.available_width() - 2.0).max(40.0);
                                    ui.add(
                                        egui::TextEdit::singleline(&mut self.licenses_query)
                                            .id(search_id)
                                            .hint_text(tr("筛选组件或协议…"))
                                            .frame(egui::Frame::NONE)
                                            .margin(egui::Margin::ZERO)
                                            .align(Align2::LEFT_CENTER)
                                            .min_size(egui::vec2(ew, 24.0))
                                            .desired_width(ew),
                                    );
                                });
                            });
                        });
                    ui.add_space(6.0);

                    if filtered.is_empty() {
                        let rem = ui.available_rect_before_wrap();
                        ui.scope_builder(egui::UiBuilder::new().max_rect(rem), |ui| {
                            ui.centered_and_justified(|ui| {
                                ui.label(RichText::new(tr("没有匹配的许可条目")).color(p.muted));
                            });
                        });
                    } else {
                        let row_h = 42.0;
                        egui::ScrollArea::vertical()
                            .id_salt("lic_list")
                            .auto_shrink([false, false])
                            .show_rows(ui, row_h + 3.0, filtered.len(), |ui, range| {
                                ui.spacing_mut().item_spacing.y = 3.0;
                                let row_w = ui.available_width();
                                for pos in range {
                                    let idx = filtered[pos];
                                    let entry = &entries[idx];
                                    let sel = active_idx == Some(idx);
                                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(row_w, row_h), Sense::click());
                                    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                                    let bg = if sel {
                                        p.accent_soft
                                    } else if resp.hovered() {
                                        p.hover
                                    } else {
                                        Color32::TRANSPARENT
                                    };
                                    ui.painter().rect_filled(rect, CornerRadius::same(8), bg);
                                    if sel {
                                        let bar = Rect::from_center_size(egui::pos2(rect.left() + 3.0, rect.center().y), egui::vec2(3.0, 20.0));
                                        ui.painter().rect_filled(bar, CornerRadius::same(2), p.accent);
                                    }
                                    let title_col = if sel { p.accent } else { ui.visuals().strong_text_color() };
                                    let mut tjob = LayoutJob::simple_singleline(entry.title.clone(), FontId::proportional(12.5), title_col);
                                    tjob.wrap = egui::text::TextWrapping {
                                        max_width: (rect.width() - 20.0).max(20.0),
                                        max_rows: 1,
                                        break_anywhere: true,
                                        overflow_character: Some('…'),
                                    };
                                    let tg = ui.painter().layout_job(tjob);
                                    ui.painter().galley(egui::pos2(rect.left() + 11.0, rect.top() + 6.0), tg, title_col);

                                    let mut sjob = LayoutJob::simple_singleline(entry.subtitle.clone(), FontId::proportional(11.0), p.muted);
                                    sjob.wrap = egui::text::TextWrapping {
                                        max_width: (rect.width() - 20.0).max(20.0),
                                        max_rows: 1,
                                        break_anywhere: true,
                                        overflow_character: Some('…'),
                                    };
                                    let sg = ui.painter().layout_job(sjob);
                                    ui.painter().galley(egui::pos2(rect.left() + 11.0, rect.top() + 23.0), sg, p.muted);

                                    if resp.clicked() {
                                        self.licenses_selected = idx;
                                    }
                                }
                            });
                    }
                });

                // Vertical separator
                let (sep, _) = ui.allocate_exact_size(egui::vec2(14.0, body_h), Sense::hover());
                ui.painter().line_segment([sep.center_top(), sep.center_bottom()], Stroke::new(1.0, p.border));

                // Right license detail pane
                ui.allocate_ui_with_layout(egui::vec2(right_w, body_h), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(right_w);
                    egui::Frame::new()
                        .fill(ui.visuals().faint_bg_color)
                        .stroke(Stroke::new(1.0, p.border))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(egui::Margin::same(12))
                        .show(ui, |ui| {
                            ui.set_min_size(egui::vec2((right_w - 24.0).max(40.0), (body_h - 24.0).max(40.0)));
                            ui.set_max_size(egui::vec2((right_w - 24.0).max(40.0), (body_h - 24.0).max(40.0)));
                            if let Some(idx) = active_idx {
                                let entry = &entries[idx];
                                let hdr_h = ui.spacing().interact_size.y;
                                ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), hdr_h), Layout::right_to_left(Align::Center), |ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    if button(ui, Some(Icon::Copy), tr("复制"), Btn::Secondary, dark).clicked() {
                                        let full = if entry.group == "Rust crates" && !entry.subtitle.is_empty() {
                                            format!("{}\nUsed by: {}\n\n{}", entry.title, entry.subtitle, entry.body)
                                        } else {
                                            format!("{}\n\n{}", entry.title, entry.body)
                                        };
                                        ctx.copy_text(full);
                                        copy_toast = true;
                                    }
                                    badge(ui, entry.group, p.muted);
                                    let title_w = (ui.available_width() - 4.0).max(40.0);
                                    ui.allocate_ui_with_layout(egui::vec2(title_w, hdr_h), Layout::left_to_right(Align::Center), |ui| {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(&entry.title).size(14.0).strong().color(ui.visuals().strong_text_color()),
                                            )
                                            .truncate(),
                                        );
                                    });
                                });
                                if entry.group == "Rust crates" && !entry.subtitle.is_empty() {
                                    ui.add_space(4.0);
                                    ui.add(egui::Label::new(RichText::new(trf("适用组件：{}", &[&entry.subtitle])).small().color(p.muted)).wrap());
                                }
                                ui.add_space(6.0);
                                hdivider(ui, dark);
                                ui.add_space(6.0);
                                egui::ScrollArea::vertical()
                                    .id_salt(("lic_body", idx))
                                    .auto_shrink([false, false])
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.add(egui::Label::new(RichText::new(&entry.body).monospace().size(11.8)).wrap().selectable(true));
                                    });
                            } else {
                                ui.centered_and_justified(|ui| {
                                    ui.label(RichText::new(tr("没有匹配的许可条目")).color(p.muted));
                                });
                            }
                        });
                });
            });

            ui.add_space(12.0);
            let foot_h = ui.spacing().interact_size.y;
            ui.allocate_ui_with_layout(egui::vec2(modal_w, foot_h), Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if primary_button(ui, tr("关闭"), dark).clicked() {
                    close = true;
                }
                if button(ui, Some(Icon::Copy), tr("复制全部许可"), Btn::Secondary, dark).clicked() {
                    let all = format!("PDF Text Export v{}\n\n{OWN_LICENSE}\n\n{THIRD_PARTY_LICENSES}", crate::update::CURRENT);
                    ctx.copy_text(all);
                    copy_toast = true;
                }
                let note_w = (ui.available_width() - 4.0).max(40.0);
                ui.allocate_ui_with_layout(egui::vec2(note_w, foot_h), Layout::left_to_right(Align::Center), |ui| {
                    ui.add(
                        egui::Label::new(RichText::new(tr("包含主程序、PDFium 及全部 Rust 依赖库的开源许可")).small().color(p.muted))
                            .truncate(),
                    );
                });
            });
        });
        if copy_toast {
            self.toast(tr("已复制许可文本"), false, now);
        }
        if close || modal.should_close() {
            self.licenses_dialog = false;
        }
    }

    fn update_dialog(&mut self, ctx: &egui::Context) {
        use crate::update::{self, State};
        if !self.updater.dialog {
            return;
        }
        let p = palette(self.prefs.dark);
        let dark = self.prefs.dark;
        let mut close = false;
        let mut install = false;
        let mut restart = None;
        let mframe = modal_frame(ctx, &p);
        let modal = egui::Modal::new(egui::Id::unique("update")).frame(mframe).show(ctx, |ui| {
            ui.set_width(440.0);
            match &self.updater.state {
                State::Available(r) | State::Downloading(r) => {
                    ui.horizontal(|ui| {
                        let (ic_r, _) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover());
                        ui.painter().rect_filled(ic_r, CornerRadius::same(8), p.accent_soft);
                        icons::paint(ui.painter(), ic_r.shrink(6.0), Icon::Bell, p.accent);
                        ui.add_space(2.0);
                        ui.heading(trf("发现新版本 v{}", &[&r.version]));
                    });
                    ui.add_space(4.0);
                    ui.label(RichText::new(trf("当前版本 v{}", &[&update::CURRENT])).color(p.muted));
                    if !r.notes.is_empty() {
                        ui.add_space(8.0);
                        egui::Frame::new()
                            .fill(ui.visuals().faint_bg_color)
                            .stroke(Stroke::new(1.0, p.border))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(egui::Margin::symmetric(10, 8))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                egui::ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
                                    ui.label(&r.notes);
                                });
                            });
                    }
                    ui.add_space(14.0);
                    if matches!(self.updater.state, State::Downloading(_)) {
                        ui.horizontal(|ui| {
                            spinner(ui, p.accent);
                            ui.label(tr("正在下载更新…"));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if button(ui, None, tr("后台下载"), Btn::Secondary, dark).clicked() {
                                    close = true;
                                }
                            });
                        });
                    } else {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if primary_button(ui, tr("立即更新"), dark).clicked() {
                                install = true;
                            }
                            if button(ui, Some(Icon::External), tr("查看发布页"), Btn::Secondary, dark).clicked() {
                                update::open_page(&r.page);
                            }
                            if button(ui, None, tr("稍后"), Btn::Secondary, dark).clicked() {
                                close = true;
                            }
                        });
                    }
                }
                State::Ready { version, exe } => {
                    ui.horizontal(|ui| {
                        let (ic_r, _) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover());
                        ui.painter().rect_filled(ic_r, CornerRadius::same(8), p.ok.gamma_multiply(0.15));
                        icons::paint(ui.painter(), ic_r.shrink(6.0), Icon::Check, p.ok);
                        ui.add_space(2.0);
                        ui.heading(trf("v{} 已下载完成", &[version]));
                    });
                    ui.add_space(4.0);
                    ui.label(tr("重启程序后即可使用新版本。"));
                    ui.add_space(14.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if primary_button(ui, tr("立即重启"), dark).clicked() {
                            restart = Some(exe.clone());
                        }
                        if button(ui, None, tr("稍后"), Btn::Secondary, dark).clicked() {
                            close = true;
                        }
                    });
                }
                State::Idle | State::Checking => close = true,
            }
        });
        if install {
            self.updater.install(ctx);
        }
        if let Some(exe) = restart {
            update::restart(ctx, &exe);
        }
        if close || modal.should_close() {
            self.updater.dialog = false;
        }
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        let modal_open = ctx.any_popup_open()
            || ctx.memory(|m| m.top_modal_layer().is_some())
            || self.password.is_some()
            || self.report.is_some()
            || self.updater.dialog
            || self.licenses_dialog;
        if modal_open {
            return;
        }
        if ctx.input(|i| i.modifiers.command && i.key_pressed(Key::F)) {
            self.prefs.show_text_panel = true;
            self.focus_search = true;
            return;
        }
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        let (copy, select_all, open, next, prev, zoom_reset, zoom_in, zoom_out, esc) = ctx.input(|i| {
            (
                i.events.iter().any(|e| matches!(e, egui::Event::Copy)),
                i.modifiers.command && i.key_pressed(Key::A),
                i.modifiers.command && i.key_pressed(Key::O),
                i.key_pressed(Key::PageDown) || (!i.modifiers.any() && i.key_pressed(Key::ArrowRight)),
                i.key_pressed(Key::PageUp) || (!i.modifiers.any() && i.key_pressed(Key::ArrowLeft)),
                i.modifiers.command && i.key_pressed(Key::Num0),
                i.modifiers.command && (i.key_pressed(Key::Equals) || i.key_pressed(Key::Plus)),
                i.modifiers.command && i.key_pressed(Key::Minus),
                i.key_pressed(Key::Escape),
            )
        });
        if copy {
            self.copy_selection(ctx);
        }
        if select_all {
            let prev_selected = self.selected.clone();
            let keys: Vec<_> = self.hits().iter().map(|h| (h.page, h.idx)).collect();
            self.selected.extend(keys);
            self.sync_selection_after_change(&prev_selected, false);
        }
        if open {
            if let Some(f) = self.dialog().add_filter("PDF", &["pdf"]).pick_file() {
                self.open_pdf(f, None);
            }
        }
        if next && self.current + 1 < self.pages.len() {
            self.current += 1;
        }
        if prev && self.current > 0 {
            self.current -= 1;
        }
        if !self.pages.is_empty() {
            if zoom_reset {
                self.zoom = 1.0;
            } else if zoom_in {
                self.zoom = (self.zoom * 1.2).min(5.0);
            } else if zoom_out {
                self.zoom = (self.zoom / 1.2).max(0.3);
            }
        }
        if esc {
            self.clear_selection();
            self.active = None;
            self.pending_target = None;
        }
    }

    fn pairing_bar(&mut self, ui: &mut egui::Ui) {
        let p = palette(self.prefs.dark);
        let dark = self.prefs.dark;
        let now = Self::now(ui.ctx());
        let ready = self.ready_mapping_count();
        let can_fill = self.can_fill();
        let show = self.tab == CenterTab::Split
            || self.pending_target.is_some()
            || !self.selected.is_empty()
            || self.active.is_some()
            || !self.mappings.is_empty();
        if !show {
            return;
        }
        let (bar_fill, bar_border) = if self.pending_target.is_some() {
            (p.card.lerp_to_gamma(p.warn, if dark { 0.09 } else { 0.05 }), p.warn.gamma_multiply(0.60))
        } else if self.active.is_some() || !self.selected.is_empty() {
            (p.card.lerp_to_gamma(p.accent, if dark { 0.09 } else { 0.05 }), p.accent.gamma_multiply(0.55))
        } else {
            (p.card, p.border)
        };
        let ppp = ui.ctx().pixels_per_point();
        card_frame(&p, ppp, egui::Margin::ZERO)
            .fill(bar_fill)
            .stroke(Stroke::new(theme::hairline(ppp), bar_border))
            .inner_margin(egui::Margin::symmetric(10, 6))
            .show(ui, |ui| {
                let row_h = ui.spacing().interact_size.y;
                ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), row_h), Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.add_enabled_ui(can_fill, |ui| {
                        let fill_label = if ready > 0 {
                            trf("一键填入 ({})", &[&ready])
                        } else {
                            tr("一键填入").to_string()
                        };
                        if button(ui, Some(Icon::Zap), &fill_label, Btn::Primary, dark)
                            .on_hover_text(tr("一键写入到默认输出文件（不覆盖原文件）"))
                            .clicked()
                        {
                            self.do_quick_fill(now);
                        }
                        if icons::button(ui, Icon::Download, tr("另存为…")).clicked() {
                            self.do_fill(now);
                        }
                    });
                    if self.tab != CenterTab::Split && !self.pages.is_empty() && self.target.is_some() {
                        if icons::button(ui, Icon::Columns, tr("PDF 与目标文档双栏对照")).clicked() {
                            self.tab = CenterTab::Split;
                            if matches!(&self.target, Some(Target::Word { .. })) && self.word_mode == WordMode::Split {
                                self.word_mode = WordMode::Preview;
                            }
                        }
                    }
                    let left_w = (ui.available_width() - 4.0).max(40.0);
                    ui.allocate_ui_with_layout(egui::vec2(left_w, row_h), Layout::left_to_right(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        if let Some(ai) = self.active {
                            badge_tinted(ui, &format!("#{}", ai + 1), p.accent, p.accent_soft);
                            if icons::small_button(ui, Icon::Close, tr("取消")).clicked() {
                                self.active = None;
                            }
                            ui.add(
                                egui::Label::new(
                                    RichText::new(trf("正在为映射 #{} 指定位置 → 点击目标位置", &[&(ai + 1)])).color(ui.visuals().text_color()),
                                )
                                .truncate(),
                            );
                        } else if let Some(pk) = self.pending_target.clone() {
                            let lbl = self.pick_label(&pk);
                            badge_tinted(ui, &trf("已选位置：{}", &[&lbl]), p.warn, p.warn.gamma_multiply(if dark { 0.18 } else { 0.12 }));
                            if icons::small_button(ui, Icon::Plus, tr("新增空行（仅此位置）")).clicked() {
                                self.add_empty_for_pending_target(now);
                            }
                            if icons::small_button(ui, Icon::Close, tr("取消")).clicked() {
                                self.pending_target = None;
                            }
                            ui.add(
                                egui::Label::new(RichText::new(tr("→ 点击左侧 PDF 文字以配对")).color(ui.visuals().text_color()))
                                    .truncate(),
                            );
                        } else if !self.selected.is_empty() {
                            let cnt = self.selected.len();
                            badge_tinted(ui, &trf("已选 {} 项内容", &[&cnt]), p.accent, p.accent_soft);
                            if self.selection_dirty {
                                badge_tinted(ui, tr("已修改"), p.warn, p.warn.gamma_multiply(if dark { 0.18 } else { 0.12 }));
                            }
                            if icons::small_button(ui, Icon::Edit, tr("编辑选中文字")).clicked() {
                                self.prefs.show_text_panel = true;
                                self.selection_expanded = true;
                                self.focus_selection_edit = true;
                                if self.selection_mode == SelectionMode::Preview {
                                    self.selection_mode = SelectionMode::Split;
                                }
                            }
                            if icons::small_button(ui, Icon::Close, tr("取消选择")).clicked() {
                                self.clear_selection();
                            }
                            let sample = self.selection_text.replace('\n', " ");
                            let hint = if sample.is_empty() {
                                tr("→ 点击目标文档中的位置以配对").to_string()
                            } else {
                                format!("“{}” {}", sample, tr("→ 点击目标文档中的位置以配对"))
                            };
                            ui.add(egui::Label::new(RichText::new(hint).color(ui.visuals().text_color())).truncate());
                        } else if ready > 0 {
                            badge_tinted(ui, &format!("{ready}"), p.ok, p.ok.gamma_multiply(if dark { 0.18 } else { 0.13 }));
                            ui.add(
                                egui::Label::new(
                                    RichText::new(trf("已待填 {} 项 · 可继续配对，或点击「一键填入」", &[&ready])).color(p.muted),
                                )
                                .truncate(),
                            );
                        } else {
                            icons::show(ui, Icon::Columns, 14.0, p.accent);
                            ui.add(
                                egui::Label::new(
                                    RichText::new(tr("先点击 PDF 内容和目标位置以配对待填项，最后点击「一键填入」")).color(p.muted),
                                )
                                .truncate(),
                            );
                        }
                    });
                });
            });
        ui.add_space(6.0);
    }

    fn split_view(&mut self, ui: &mut egui::Ui) {
        let p = palette(self.prefs.dark);
        let avail = ui.available_size();
        let splitter_w = 10.0;
        let usable_w = (avail.x - splitter_w).max(200.0);
        let ratio = self.prefs.split_ratio.clamp(0.25, 0.75);
        let min_pane = (usable_w * 0.25).min(240.0);
        let left_w = (usable_w * ratio).clamp(min_pane, (usable_w - min_pane).max(min_pane));
        let right_w = (usable_w - left_w).max(100.0);
        let origin_x = ui.cursor().left();

        ui.allocate_ui_with_layout(avail, Layout::left_to_right(Align::Min), |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            ui.allocate_ui_with_layout(egui::vec2(left_w, avail.y), Layout::top_down(Align::Min), |ui| {
                ui.set_min_width(left_w);
                ui.set_max_width(left_w);
                ui.push_id("split_pdf", |ui| self.pdf_view(ui));
            });

            let (split_rect, split_resp) = ui.allocate_exact_size(egui::vec2(splitter_w, avail.y), Sense::click_and_drag());
            let hot = split_resp.hovered() || split_resp.dragged();
            let line_col = if hot { p.accent.gamma_multiply(0.45) } else { p.border.gamma_multiply(0.45) };
            let hl = theme::hairline(ui.ctx().pixels_per_point());
            ui.painter().line_segment([split_rect.center_top(), split_rect.center_bottom()], Stroke::new(hl, line_col));
            let grip_col = if hot { p.accent } else { p.muted.gamma_multiply(0.5) };
            let grip = Rect::from_center_size(split_rect.center(), egui::vec2(if hot { 4.0 } else { 3.0 }, if hot { 52.0 } else { 36.0 }));
            ui.painter().rect_filled(grip, CornerRadius::same(2), grip_col);
            let split_resp = split_resp.on_hover_cursor(egui::CursorIcon::ResizeHorizontal).on_hover_text(tr("双击恢复等宽"));
            if split_resp.double_clicked() {
                self.prefs.split_ratio = 0.5;
            } else if split_resp.dragged()
                && let Some(pos) = split_resp.interact_pointer_pos()
            {
                self.prefs.split_ratio = ((pos.x - origin_x - splitter_w * 0.5) / usable_w).clamp(0.25, 0.75);
            }

            ui.allocate_ui_with_layout(egui::vec2(right_w, avail.y), Layout::top_down(Align::Min), |ui| {
                ui.set_min_width(right_w);
                ui.set_max_width(right_w);
                ui.push_id("split_target", |ui| self.target_view(ui));
            });
        });
    }
}

impl App {
    fn draw_ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        theme::sync_dpi(&ctx, self.prefs.dark, &mut self.last_ppp);
        let ppp = ctx.pixels_per_point();
        self.next_hovered_mapping = None;
        self.next_hovered_pdf_line = None;
        self.next_hovered_excel_cell = None;
        self.next_hovered_word_pick = None;
        self.poll_worker(&ctx);
        if let Some((msg, err)) = self.updater.poll() {
            self.toast(msg, err, Self::now(&ctx));
        }
        self.handle_drops(&ctx);
        self.compute_hits();
        self.shortcuts(&ctx);
        self.compute_hits();
        let p = palette(self.prefs.dark);
        let m = |l: i8, r: i8, t: i8, b: i8| egui::Margin { left: l, right: r, top: t, bottom: b };
        const G: i8 = 10; // outer gap
        const H: i8 = 4; // half gap between cards
        // Canvas behind the cards (panel outer margins are not painted)
        ui.painter().rect_filled(ctx.content_rect(), CornerRadius::ZERO, p.canvas);

        egui::Panel::top("top")
            .exact_size(48.0)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(p.canvas).inner_margin(m(16, 0, 0, 0)))
            .show(ui, |ui| self.top_bar(ui));
        egui::Panel::bottom("mapping")
            .resizable(true)
            .default_size(240.0)
            .min_size(120.0)
            .max_size(420.0)
            .show_separator_line(false)
            .frame(card_frame(&p, ppp, m(G, G, H, G)).inner_margin(egui::Margin::symmetric(12, 10)))
            .show(ui, |ui| self.mapping_panel(ui));
        let has_pdf = !self.pages.is_empty();
        if has_pdf {
            egui::Panel::left("pages")
                .resizable(true)
                .default_size(160.0)
                .min_size(120.0)
                .max_size(280.0)
                .show_separator_line(false)
                .frame(card_frame(&p, ppp, m(G, H, 0, H)).inner_margin(egui::Margin::same(6)))
                .show(ui, |ui| self.pages_panel(ui));
        }
        let show_text = self.prefs.show_text_panel;
        if show_text {
            egui::Panel::right("text")
                .resizable(true)
                .default_size(400.0)
                .min_size(290.0)
                .max_size(560.0)
                .show_separator_line(false)
                .frame(card_frame(&p, ppp, m(H, G, 0, H)))
                .show(ui, |ui| self.text_panel(ui));
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(p.canvas).inner_margin(m(if has_pdf { H } else { G }, if show_text { H } else { G }, 0, H)))
            .show(ui, |ui| {
                self.pairing_bar(ui);
                match self.tab {
                    CenterTab::Pdf => self.pdf_view(ui),
                    CenterTab::Split => self.split_view(ui),
                    CenterTab::Target => self.target_view(ui),
                }
            });
        self.hovered_mapping = self.next_hovered_mapping.take();
        self.hovered_pdf_line = self.next_hovered_pdf_line.take();
        self.hovered_excel_cell = self.next_hovered_excel_cell.take();
        self.hovered_word_pick = self.next_hovered_word_pick.take();
        self.overlays(&ctx);
        if crate::chrome::active() {
            // After every panel and overlay, so all popups shown this pass are registered.
            // While a menu or modal is open every click must reach egui (e.g. to close it).
            let blocked = ctx.any_popup_open() || ctx.memory(|m| m.top_modal_layer().is_some());
            let (bar, holes) = &self.caption;
            crate::chrome::set_caption(&ctx, (!blocked).then_some(*bar), holes);
        } else {
            resize_edges(&ctx);
        }
    }
}

impl eframe::App for App {
    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, "prefs", &self.prefs);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.draw_ui(ui);
    }
}

/// Right side of the target toolbar: returns (open original, reload, close)
fn target_actions(ui: &mut egui::Ui, active: Option<usize>, dark: bool) -> (bool, bool, bool) {
    let p = palette(dark);
    let mut out = (false, false, false);
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        out.2 = icons::button(ui, Icon::Close, tr("关闭目标文档")).clicked();
        out.1 = icons::button(ui, Icon::Refresh, tr("重新载入")).clicked();
        out.0 = icons::button(ui, Icon::External, tr("打开原文件")).clicked();
        if let Some(i) = active {
            ui.add_space(6.0);
            badge_tinted(ui, &format!("#{}", i + 1), p.accent, p.accent_soft);
        }
    });
    out
}

/// Resize edges driven by egui, only used when the native subclass could not be installed
/// (not needed when maximized)
fn resize_edges(ctx: &egui::Context) {
    use egui::{CursorIcon, ResizeDirection as D};
    if ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
        return;
    }
    let r = ctx.content_rect();
    let (e, c) = (5.0, 10.0); // Edge and corner widths
    let zones = [
        (Rect::from_min_max(r.min, r.min + Vec2::splat(c)), D::NorthWest, CursorIcon::ResizeNorthWest),
        (Rect::from_min_max(Pos2::new(r.right() - c, r.top()), Pos2::new(r.right(), r.top() + c)), D::NorthEast, CursorIcon::ResizeNorthEast),
        (Rect::from_min_max(Pos2::new(r.left(), r.bottom() - c), Pos2::new(r.left() + c, r.bottom())), D::SouthWest, CursorIcon::ResizeSouthWest),
        (Rect::from_min_max(r.max - Vec2::splat(c), r.max), D::SouthEast, CursorIcon::ResizeSouthEast),
        (Rect::from_min_max(r.min, Pos2::new(r.right(), r.top() + e)), D::North, CursorIcon::ResizeNorth),
        (Rect::from_min_max(Pos2::new(r.left(), r.bottom() - e), r.max), D::South, CursorIcon::ResizeSouth),
        (Rect::from_min_max(r.min, Pos2::new(r.left() + e, r.bottom())), D::West, CursorIcon::ResizeWest),
        (Rect::from_min_max(Pos2::new(r.right() - e, r.top()), r.max), D::East, CursorIcon::ResizeEast),
    ];
    egui::Area::new(egui::Id::unique("window_resize_edges"))
        .order(egui::Order::Foreground)
        .fixed_pos(r.min)
        .show(ctx, |ui| {
            for (i, (rect, dir, cursor)) in zones.into_iter().enumerate() {
                let resp = ui.interact(rect, ui.scope_id().with(i), Sense::drag()).on_hover_cursor(cursor);
                if resp.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_pressed()) {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::BeginResize(dir));
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_licenses_parse() {
        let entries = parse_licenses();
        assert!(entries.len() > 50, "expected >50 license entries, got {}", entries.len());
        assert_eq!(entries[0].group, "App");
        assert!(entries[0].title.contains("PDF Text Export"));
        assert!(entries.iter().any(|e| e.group == "PDFium" && e.title == "PDFium"));
        assert!(entries.iter().any(|e| e.group == "Rust crates" && e.subtitle.contains("eframe")));
        assert!(entries.iter().all(|e| !e.title.is_empty() && !e.body.is_empty()));
    }

    #[test]
    fn edited_selection_mapping_alignment() {
        let keys = vec![(0, 1), (0, 2), (0, 3)];
        assert_eq!(
            map_edited_lines_to_sources(&keys, "a\nb\nc"),
            vec![(vec![(0, 1)], "a".into()), (vec![(0, 2)], "b".into()), (vec![(0, 3)], "c".into())]
        );
        assert_eq!(
            map_edited_lines_to_sources(&keys, "merged"),
            vec![(vec![(0, 1), (0, 2), (0, 3)], "merged".into())]
        );
        assert_eq!(
            map_edited_lines_to_sources(&keys, "x\ny"),
            vec![(vec![(0, 1), (0, 2), (0, 3)], "x".into()), (vec![], "y".into())]
        );
    }

    #[test]
    fn ui_smoke_selected_edit_and_preview() {
        let (tx, _rx_cmd) = std::sync::mpsc::channel();
        let (_tx_evt, rx) = std::sync::mpsc::channel();
        let mut app = App {
            prefs: Prefs::default(),
            worker: Worker { tx, rx },
            ocr_langs: vec![],
            caption: (Rect::NOTHING, vec![]),
            last_ppp: 0.0,
            pdf_path: Some(PathBuf::from("test.pdf")),
            doc_id: 1,
            pages: vec![PageState {
                size: (600.0, 800.0),
                lines: vec![
                    TextLine {
                        text: "support@anthropic.com".into(),
                        rect: NormRect { x0: 0.1, y0: 0.1, x1: 0.5, y1: 0.15 },
                        source: TextSource::Native,
                    },
                    TextLine {
                        text: "October 31, 2026".into(),
                        rect: NormRect { x0: 0.1, y0: 0.2, x1: 0.5, y1: 0.25 },
                        source: TextSource::Native,
                    },
                ],
                done: true,
                ocr_lang: None,
                note: None,
            }],
            current: 0,
            textures: HashMap::new(),
            pending_render: HashMap::new(),
            pdf_refine: None,
            processing: false,
            zoom: 1.0,
            drag_start: None,
            flash: None,
            scroll_to_hit: false,
            selected: BTreeSet::from([(0, 0), (0, 1)]),
            selection_text: "support@anthropic.com\nOctober 31, 2026".into(),
            selection_dirty: true,
            selection_mode: SelectionMode::Split,
            selection_expanded: true,
            focus_selection_edit: true,
            anchor: Some(0),
            filter: String::new(),
            filter_regex: false,
            filter_case: false,
            filter_extract: false,
            filter_all: true,
            filter_error: None,
            hits_cache: None,
            target: None,
            word_heights: vec![],
            word_heights_width: 0.0,
            word_edit_heights: vec![],
            word_edit_heights_width: 0.0,
            word_table_heights: HashMap::new(),
            word_prev_table_heights: HashMap::new(),
            word_doc_gen: 0,
            word_mode: WordMode::Split,
            word_focus: None,
            word_cursor_char: 0,
            word_focus_req: None,
            mappings: vec![Mapping {
                enabled: true,
                kind: FillKind::ExcelCell,
                target: "Sheet1!B3".into(),
                value: "October 31, 2026".into(),
                rule: String::new(),
                source_lines: vec![(0, 1)],
            }],
            old_cache_key: (0, 0, 0, vec![]),
            old_cache_vals: vec![],
            active: None,
            pending_target: None,
            hovered_mapping: None,
            next_hovered_mapping: None,
            hovered_pdf_line: None,
            next_hovered_pdf_line: None,
            hovered_excel_cell: None,
            next_hovered_excel_cell: None,
            hovered_word_pick: None,
            next_hovered_word_pick: None,
            focus_search: false,
            tab: CenterTab::Pdf,
            toasts: vec![],
            password: None,
            report: None,
            licenses_dialog: false,
            licenses_selected: 0,
            licenses_query: String::new(),
            pending_rules: false,
            updater: crate::update::Updater::new(),
        };
        let ctx = egui::Context::default();
        for (w, h) in [(1280.0_f32, 800.0_f32), (800.0, 420.0), (500.0, 260.0), (360.0, 200.0), (360.0, 140.0)] {
            for mode in [SelectionMode::Split, SelectionMode::Edit, SelectionMode::Preview] {
                app.selection_mode = mode;
                let mut raw = egui::RawInput::default();
                raw.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(w, h)));
                raw.events.push(egui::Event::Text("X".into()));
                let mut out = ctx.run_ui(raw, |ui| app.draw_ui(ui));
                out.textures_delta.clear();
            }
        }
        // Test Excel Split view with hovered cell preview
        let tmp_xlsx = std::env::temp_dir().join("pdft_smoke_test.xlsx");
        let _ = crate::xlsx::export_new(&tmp_xlsx, &[]);
        if let Ok(doc) = crate::xlsx::load(&tmp_xlsx) {
            app.target = Some(Target::Excel { path: tmp_xlsx.clone(), doc, sheet: 0 });
            app.tab = CenterTab::Split;
            app.hovered_excel_cell = Some((2, 3));
            let mut raw = egui::RawInput::default();
            raw.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1280.0, 800.0)));
            let mut out = ctx.run_ui(raw, |ui| app.draw_ui(ui));
            out.textures_delta.clear();
        }
        let _ = std::fs::remove_file(&tmp_xlsx);
        // Test Word Split view with hovered paragraph/table/placeholder preview
        let tmp_docx = std::env::temp_dir().join("pdft_smoke_test.docx");
        let _ = crate::docx::export_new(&tmp_docx, &[(0, &TextLine {
            text: "{{姓名}} 测试".into(),
            rect: NormRect::default(),
            source: TextSource::Native,
        })]);
        if let Ok(mut doc) = crate::docx::load(&tmp_docx) {
            doc.blocks.push(Block::Table(vec![
                vec!["A1".into(), "B1".into()],
                vec!["A2".into(), "B2".into()],
            ]));
            app.target = Some(Target::Word { path: tmp_docx.clone(), doc });
            app.tab = CenterTab::Split;
            app.word_mode = WordMode::Split;
            for pick in [
                Pick::Para { block: 0, append: true },
                Pick::Table { t: 1, r: 2, c: 2 },
                Pick::Placeholder(0),
                Pick::Append,
            ] {
                app.hovered_word_pick = Some(pick);
                let mut raw = egui::RawInput::default();
                raw.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1280.0, 800.0)));
                let mut out = ctx.run_ui(raw, |ui| app.draw_ui(ui));
                out.textures_delta.clear();
            }
        }
        let _ = std::fs::remove_file(&tmp_docx);
        app.selection_expanded = false;
        let mut raw = egui::RawInput::default();
        raw.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1280.0, 800.0)));
        let mut out = ctx.run_ui(raw, |ui| app.draw_ui(ui));
        out.textures_delta.clear();
    }
}
