use super::*;

pub(super) fn file_name(p: &Path) -> String {
    p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()
}

/// Case-insensitive (Windows) key for per-document preferences
pub(super) fn template_key(p: &Path) -> String {
    p.to_string_lossy().to_lowercase()
}

pub(super) fn ext_of(p: &Path) -> String {
    p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

pub(super) fn sheet_ref(name: &str) -> String {
    if name.chars().all(|c| c.is_alphanumeric() || c == '_') && !name.is_empty() {
        name.to_string()
    } else {
        format!("'{}'", name.replace('\'', "''"))
    }
}

pub(super) fn open_external(p: &Path) {
    let _ = std::process::Command::new("explorer.exe").arg(p).spawn();
}

pub(super) fn reveal(p: &Path) {
    let _ = std::process::Command::new("explorer.exe").arg(format!("/select,{}", p.display())).spawn();
}

/// Enumerate installed Windows font family names (deduplicated, excluding `@` vertical fonts).
pub(super) fn installed_font_families() -> &'static [String] {
    static FONTS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    FONTS.get_or_init(|| {
        use std::collections::BTreeSet;
        use windows::Win32::Foundation::LPARAM;
        use windows::Win32::Graphics::Gdi::{
            DEFAULT_CHARSET, EnumFontFamiliesExW, GetDC, LOGFONTW, ReleaseDC, TEXTMETRICW,
        };

        unsafe extern "system" fn enum_proc(
            lpelfe: *const LOGFONTW,
            _lpntme: *const TEXTMETRICW,
            _font_type: u32,
            lparam: LPARAM,
        ) -> i32 {
            if lpelfe.is_null() || lparam.0 == 0 {
                return 1;
            }
            let set = unsafe { &mut *(lparam.0 as *mut BTreeSet<String>) };
            let raw = unsafe { &(*lpelfe).lfFaceName };
            let len = raw.iter().position(|&c| c == 0).unwrap_or(raw.len());
            if len > 0 {
                let name = String::from_utf16_lossy(&raw[..len]);
                if !name.is_empty() && !name.starts_with('@') {
                    set.insert(name);
                }
            }
            1
        }

        let mut set = BTreeSet::new();
        unsafe {
            let hdc = GetDC(None);
            if !hdc.is_invalid() {
                let mut lf = LOGFONTW::default();
                lf.lfCharSet = DEFAULT_CHARSET;
                let ptr = &mut set as *mut BTreeSet<String> as isize;
                EnumFontFamiliesExW(hdc, &lf, Some(enum_proc), LPARAM(ptr), 0);
                ReleaseDC(None, hdc);
            }
        }
        // Surface common Office / CJK fonts that are installed at the top, followed by the rest alphabetically
        const PREFERRED: &[&str] = &[
            "宋体",
            "微软雅黑",
            "黑体",
            "仿宋",
            "楷体",
            "等线",
            "SimSun",
            "Microsoft YaHei",
            "SimHei",
            "FangSong",
            "KaiTi",
            "DengXian",
            "游ゴシック",
            "游明朝",
            "メイリオ",
            "ＭＳ Ｐゴシック",
            "ＭＳ 明朝",
            "Yu Gothic",
            "Yu Mincho",
            "Meiryo",
            "Calibri",
            "Arial",
            "Times New Roman",
            "Aptos",
            "Segoe UI",
        ];
        let mut out = Vec::with_capacity(set.len());
        for &pref in PREFERRED {
            if set.remove(pref) {
                out.push(pref.to_string());
            }
        }
        out.extend(set);
        out
    })
}

pub(super) fn map_edited_lines_to_sources(keys: &[(usize, usize)], edited_text: &str) -> Vec<(Vec<(usize, usize)>, String)> {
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

pub(super) fn preview_grid_offset(fill_down: bool, col: usize, row: usize, hc: usize, hr: usize) -> Option<usize> {
    if fill_down {
        (col == hc).then(|| row.checked_sub(hr)).flatten()
    } else {
        (row == hr).then(|| col.checked_sub(hc)).flatten()
    }
}

/// Vertically centered single-line input matching 30px control height
pub(super) fn singleline_edit<'a>(text: &'a mut String) -> egui::TextEdit<'a> {
    egui::TextEdit::singleline(text)
        .align(Align2::LEFT_CENTER)
        .margin(egui::Margin::symmetric(8, 0))
}

/// Fixed-minimum-width single-line input for `egui::Grid` cells, where `desired_width`
/// alone gets clamped to the header label's width.
pub(super) fn grid_singleline_edit<'a>(text: &'a mut String, width: f32) -> egui::TextEdit<'a> {
    singleline_edit(text)
        .min_size(egui::vec2(width, 0.0))
        .desired_width(width)
}

pub(super) fn insert_into_word_focus_state(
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

pub(super) fn first_word_focus(t: &Target) -> Option<(WordFocus, Option<usize>)> {
    let Target::Word { doc, .. } = t else { return None };
    first_word_focus_in_doc(doc)
}

pub(super) fn first_word_focus_in_doc(doc: &WordDoc) -> Option<(WordFocus, Option<usize>)> {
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

pub(super) fn clamp_word_cursor(doc: &WordDoc, focus: Option<WordFocus>, cursor_char: &mut usize) {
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

pub(super) fn visible_word_blocks(doc: &WordDoc) -> Vec<usize> {
    let orig = doc.orig_block_count();
    (0..orig.min(800)).chain(orig..doc.blocks.len()).collect()
}

pub(super) fn focus_in_block(focus: WordFocus, bi: usize) -> bool {
    match focus {
        WordFocus::Para(p) => p == bi,
        WordFocus::Cell { block, .. } => block == bi,
    }
}

pub(super) fn apply_word_focus_req(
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

pub(super) fn apply_word_replaces(text: &str, replaces: &[(usize, String, String)]) -> Vec<(String, Option<usize>)> {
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

pub(super) fn build_preview_job(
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
