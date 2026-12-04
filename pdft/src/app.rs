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
    /// Always show the regex rule column in the mapping table
    show_rules: bool,
    /// Most recently saved / loaded templates, newest first
    recent_templates: Vec<PathBuf>,
    /// Target document path -> template last used with it (auto-applied on open), oldest first
    target_templates: indexmap::IndexMap<String, PathBuf>,
    /// Font override when filling Word / Excel (default: follow target document format)
    fill_font: FillFont,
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
            show_rules: false,
            recent_templates: Vec::new(),
            target_templates: indexmap::IndexMap::new(),
            fill_font: FillFont::default(),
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
    /// Written file: the toast offers "open file" / "open folder"
    out: Option<PathBuf>,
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
    /// A rule cell had focus last frame: keep the rule column shown (not persisted)
    rule_editing: bool,
    updater: crate::update::Updater,
    /// Input time of the current frame, for toasts raised outside a ctx-aware call
    frame_now: f64,
}

mod dialogs;
mod helpers;
mod layout;
mod logic;
mod mapping;
mod pdf_view;
mod target;
mod text_panel;
mod top_bar;
mod widgets;

use helpers::*;
use widgets::*;

impl eframe::App for App {
    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, "prefs", &self.prefs);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.draw_ui(ui);
    }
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
            word_mode: WordMode::Preview,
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
            rule_editing: false,
            updater: crate::update::Updater::new(),
            frame_now: 0.0,
        };
        let ctx = egui::Context::default();
        for (w, h) in [(1280.0_f32, 800.0_f32), (800.0, 420.0), (500.0, 260.0), (360.0, 200.0), (360.0, 140.0)] {
            let mut raw = egui::RawInput::default();
            raw.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(w, h)));
            raw.events.push(egui::Event::Text("X".into()));
            let mut out = ctx.run_ui(raw, |ui| app.draw_ui(ui));
            out.textures_delta.clear();
        }
        // Test Excel Split view with hovered cell preview
        let tmp_xlsx = std::env::temp_dir().join("pdft_smoke_test.xlsx");
        let _ = crate::xlsx::export_new(&tmp_xlsx, &[], &FillFont::default());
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
        })], &FillFont::default());
        if let Ok(mut doc) = crate::docx::load(&tmp_docx) {
            doc.blocks.push(Block::Table(vec![
                vec!["A1".into(), "B1".into()],
                vec!["A2".into(), "B2".into()],
            ]));
            app.target = Some(Target::Word { path: tmp_docx.clone(), doc });
            app.tab = CenterTab::Split;
            for mode in [WordMode::Preview, WordMode::Edit] {
                app.word_mode = mode;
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
        }
        let _ = std::fs::remove_file(&tmp_docx);
        // Welcome screen (nothing open) and the toast with file actions
        app.pages.clear();
        app.target = None;
        app.selected.clear();
        app.toasts.push(Toast { text: "ok".into(), err: false, until: 1e9, out: Some(PathBuf::from("out.xlsx")) });
        app.prefs.fill_font = FillFont { custom: true, name: "宋体".into(), size: Some(10.5) };
        for (w, h) in [(1280.0_f32, 800.0_f32), (420.0, 300.0)] {
            let mut raw = egui::RawInput::default();
            raw.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(w, h)));
            let mut out = ctx.run_ui(raw, |ui| app.draw_ui(ui));
            out.textures_delta.clear();
        }
        assert!(!installed_font_families().is_empty());
    }
}
