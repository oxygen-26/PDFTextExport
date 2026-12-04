//! Excel (.xlsx) preview and fill
use crate::model::{FillFont, FillKind, Mapping, TextLine, TextSource, col_letter, parse_excel_target};
use std::path::Path;
use umya_spreadsheet::{Cell, Font, Spreadsheet, Worksheet};
use crate::i18n::{tr, trf};

pub struct ExcelDoc {
    book: Spreadsheet,
    pub sheets: Vec<String>,
}

pub fn load(path: &Path) -> Result<ExcelDoc, String> {
    let book = umya_spreadsheet::reader::xlsx::read(path).map_err(|e| trf("无法读取 Excel：{}", &[&e]))?;
    let sheets = book.get_sheet_collection().iter().map(|s| s.get_name().to_string()).collect();
    Ok(ExcelDoc { book, sheets })
}

impl ExcelDoc {
    /// (max col, max row)
    pub fn dims(&self, sheet: usize) -> (u32, u32) {
        self.book.get_sheet_collection().get(sheet).map(|s| s.get_highest_column_and_row()).unwrap_or((0, 0))
    }
    pub fn value(&self, sheet: usize, col: u32, row: u32) -> String {
        let Some(ws) = self.book.get_sheet_collection().get(sheet) else { return String::new() };
        // Numeric (col, row): no address string to build and parse for every visible cell every frame
        ws.get_cell((col, row)).map(|c| c.get_value().into_owned()).unwrap_or_default()
    }
    pub fn sheet_index(&self, name: &str) -> Option<usize> {
        self.sheets.iter().position(|s| s == name)
    }
    /// Parse mapping target -> (sheet index, col, row)
    pub fn resolve(&self, target: &str, default_sheet: usize) -> Option<(usize, u32, u32)> {
        let (sheet, (c, r)) = parse_excel_target(target)?;
        let idx = match sheet {
            Some(name) => self.sheet_index(&name)?,
            None => default_sheet,
        };
        Some((idx, c, r))
    }
}

/// Whether to write as a number (avoid losing leading zeros / long IDs)
pub fn as_number(v: &str) -> Option<f64> {
    let t = v.trim();
    if t.is_empty() {
        return None;
    }
    let plain = if t.contains(',') {
        static GROUPED: std::sync::LazyLock<regex::Regex> =
            std::sync::LazyLock::new(|| regex::Regex::new(r"^-?\d{1,3}(,\d{3})+(\.\d+)?$").unwrap());
        if !GROUPED.is_match(t) {
            return None;
        }
        t.replace(',', "")
    } else {
        t.to_string()
    };
    let digits = plain.trim_start_matches('-');
    if digits.chars().filter(|c| c.is_ascii_digit()).count() > 15 {
        return None;
    }
    if digits.len() > 1 && digits.starts_with('0') && !digits.starts_with("0.") {
        return None;
    }
    if !digits.chars().all(|c| c.is_ascii_digit() || c == '.') || digits.matches('.').count() > 1 {
        return None;
    }
    plain.parse::<f64>().ok().filter(|f| f.is_finite())
}

fn has_font_info(f: &Font) -> bool {
    !f.get_name().is_empty() || *f.get_size() > 0.0
}

/// Copy only font family / size / scheme / charset from a neighbor cell (never bold/color/underline).
fn base_font_from(src: &Font) -> Font {
    let mut f = Font::default();
    f.set_font_name(src.get_font_name().clone());
    f.set_font_size(src.get_font_size().clone());
    f.set_font_scheme(src.get_font_scheme().clone());
    f.set_font_family_numbering(src.get_font_family_numbering().clone());
    f.set_font_char_set(src.get_font_char_set().clone());
    f
}

/// Infer a base font (family + size) for a brand-new unstyled cell from nearby cells on the same sheet.
fn infer_neighbor_font_base(ws: &Worksheet, col: u32, row: u32) -> Option<Font> {
    let cell_font = |cell: &Cell| -> Option<Font> {
        cell.get_style().get_font().filter(|f| has_font_info(f)).map(base_font_from)
    };
    // 1. Same column: closest non-header row first
    let col_cells = ws.get_collection_by_column(&col);
    if let Some(f) = col_cells
        .iter()
        .filter(|c| {
            let r = *c.get_coordinate().get_row_num();
            r > 1 && r != row
        })
        .min_by_key(|c| {
            let r = *c.get_coordinate().get_row_num();
            (r.abs_diff(row), r > row)
        })
        .and_then(|c| cell_font(c))
    {
        return Some(f);
    }
    // 2. Same row: closest other column
    let row_cells = ws.get_collection_by_row(&row);
    if let Some(f) = row_cells
        .iter()
        .filter(|c| *c.get_coordinate().get_col_num() != col)
        .min_by_key(|c| {
            let ci = *c.get_coordinate().get_col_num();
            (ci.abs_diff(col), ci > col)
        })
        .and_then(|c| cell_font(c))
    {
        return Some(f);
    }
    // 3. Same column header row (row 1)
    if row != 1
        && let Some(f) = ws.get_cell((col, 1)).and_then(cell_font)
    {
        return Some(f);
    }
    // 4. Any styled cell on the sheet (preferring non-header rows)
    let mut header_fallback: Option<Font> = None;
    for c in ws.get_cell_collection() {
        let coord = c.get_coordinate();
        if *coord.get_col_num() == col && *coord.get_row_num() == row {
            continue;
        }
        if let Some(f) = cell_font(c) {
            if *coord.get_row_num() > 1 {
                return Some(f);
            }
            if header_fallback.is_none() {
                header_fallback = Some(f);
            }
        }
    }
    header_fallback
}

fn apply_fill_font(cell: &mut Cell, font: &FillFont, fallback: Option<Font>) {
    if !font.is_active() {
        return;
    }
    if cell.get_style().get_font().is_none()
        && let Some(base) = fallback
    {
        cell.get_style_mut().set_font(base);
    }
    let f = cell.get_style_mut().get_font_mut();
    if let Some(name) = font.effective_name() {
        f.set_name(name);
    }
    if let Some(size) = font.effective_size() {
        f.set_size(size as f64);
    }
}

pub fn fill(
    src: &Path,
    out_path: &Path,
    mappings: &[Mapping],
    default_sheet: usize,
    numeric: bool,
    font: &FillFont,
) -> Result<Vec<String>, String> {
    let mut book = umya_spreadsheet::reader::xlsx::read(src).map_err(|e| trf("无法读取 Excel：{}", &[&e]))?;
    let names: Vec<String> = book.get_sheet_collection().iter().map(|s| s.get_name().to_string()).collect();
    let mut report = Vec::new();
    for m in mappings.iter().filter(|m| m.enabled) {
        if m.kind != FillKind::ExcelCell {
            report.push(trf("✘ 「{}」不是 Excel 单元格映射", &[&m.target]));
            continue;
        }
        let Some((sheet, (c, r))) = parse_excel_target(&m.target) else {
            report.push(trf("✘ 单元格地址无效「{}」", &[&m.target]));
            continue;
        };
        let sheet_name = match sheet {
            Some(s) if names.contains(&s) => s,
            Some(s) => {
                report.push(trf("✘ 工作表不存在「{}」", &[&s]));
                continue;
            }
            None => names.get(default_sheet).cloned().unwrap_or_default(),
        };
        let Some(ws) = book.get_sheet_by_name_mut(&sheet_name) else {
            report.push(trf("✘ 工作表不存在「{}」", &[&sheet_name]));
            continue;
        };
        let existed = ws.get_cell((c, r)).is_some();
        let cell_has_font = ws.get_cell((c, r)).and_then(|cell| cell.get_style().get_font()).is_some();
        let neighbor_font = if !cell_has_font { infer_neighbor_font_base(ws, c, r) } else { None };
        let coord = format!("{}{}", col_letter(c), r);
        let cell = ws.get_cell_mut((c, r));
        match (numeric, as_number(&m.value)) {
            (true, Some(n)) => {
                cell.set_value_number(n);
            }
            _ => {
                cell.set_value_string(m.value.clone());
            }
        }
        if font.is_active() {
            apply_fill_font(cell, font, neighbor_font);
        } else if !existed
            && *cell.get_style() == umya_spreadsheet::Style::default()
            && let Some(base) = neighbor_font
        {
            cell.get_style_mut().set_font(base);
        }
        report.push(format!("✔ {sheet_name}!{coord}"));
    }
    let tmp = crate::docx::temp_path_for(out_path, "pdft-tmp.xlsx");
    if let Err(e) = umya_spreadsheet::writer::xlsx::write(&book, &tmp) {
        let _ = std::fs::remove_file(&tmp);
        return Err(trf("保存 Excel 失败：{}", &[&e]));
    }
    crate::docx::replace_file(&tmp, out_path)?;
    Ok(report)
}

/// Export to a new Excel: page / source / text
pub fn export_new(path: &Path, lines: &[(usize, &TextLine)], font: &FillFont) -> Result<(), String> {
    let mut book = umya_spreadsheet::new_file();
    let ws = book.get_sheet_mut(&0).ok_or(tr("创建工作表失败"))?;
    for (addr, label) in [("A1", tr("页码")), ("B1", tr("来源")), ("C1", tr("文本"))] {
        let cell = ws.get_cell_mut(addr);
        cell.set_value_string(label);
        apply_fill_font(cell, font, None);
    }
    for (i, (page, l)) in lines.iter().enumerate() {
        let r = i + 2;
        let ca = ws.get_cell_mut((1, r as u32));
        ca.set_value_number((*page + 1) as f64);
        apply_fill_font(ca, font, None);
        let cb = ws.get_cell_mut((2, r as u32));
        cb.set_value_string(if l.source == TextSource::Ocr { "OCR" } else { tr("文本") });
        apply_fill_font(cb, font, None);
        let cc = ws.get_cell_mut((3, r as u32));
        cc.set_value_string(l.text.clone());
        apply_fill_font(cc, font, None);
    }
    ws.get_column_dimension_mut("C").set_width(80.0);
    let tmp = crate::docx::temp_path_for(path, "pdft-tmp.xlsx");
    if let Err(e) = umya_spreadsheet::writer::xlsx::write(&book, &tmp) {
        let _ = std::fs::remove_file(&tmp);
        return Err(trf("保存 Excel 失败：{}", &[&e]));
    }
    crate::docx::replace_file(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn numbers() {
        assert_eq!(as_number("1,234.50"), Some(1234.5));
        assert_eq!(as_number("1,234,567,890.12"), Some(1234567890.12));
        assert_eq!(as_number("-1,234,567,890.12"), Some(-1234567890.12));
        assert_eq!(as_number("00123"), None);
        assert_eq!(as_number("0.5"), Some(0.5));
        assert_eq!(as_number("110101199001011234"), None);
        assert_eq!(as_number("12a"), None);
    }

    #[test]
    fn value_by_col_row() {
        let line = TextLine { text: "hello".into(), rect: Default::default(), source: TextSource::Native };
        let path = std::env::temp_dir().join(format!("pdft_value_test_{}.xlsx", std::process::id()));
        export_new(&path, &[(4, &line)], &FillFont::default()).unwrap();
        let doc = load(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        // Header row, then page / source / text in A2:C2 (col, row)
        assert_eq!(doc.value(3, 3, 1), "");
        assert_eq!(doc.value(0, 3, 2), "hello");
        assert_eq!(doc.value(0, 1, 2), "5");
        assert_eq!(doc.value(0, 2, 3), "");
    }

    #[test]
    fn fill_font_follow_and_custom() {
        let dir = std::env::temp_dir().join(format!("pdft_xlsx_font_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let src = dir.join("src.xlsx");
        let out_follow = dir.join("follow.xlsx");
        let out_custom = dir.join("custom.xlsx");

        let mut book = umya_spreadsheet::new_file();
        let ws = book.get_sheet_mut(&0).unwrap();
        // Row 1 bold header, Row 2 styled data cell (宋体 10pt)
        ws.get_cell_mut("A1").set_value_string("项目");
        ws.get_style_mut("A1").get_font_mut().set_name("黑体").set_size(12.0).set_bold(true);
        ws.get_cell_mut("A2").set_value_string("已有行");
        ws.get_style_mut("A2").get_font_mut().set_name("宋体").set_size(10.0);
        ws.get_cell_mut("B2").set_value_string("旧值");
        ws.get_style_mut("B2").get_font_mut().set_name("仿宋").set_size(11.0).set_bold(true);
        umya_spreadsheet::writer::xlsx::write(&book, &src).unwrap();

        let maps = vec![
            Mapping { enabled: true, kind: FillKind::ExcelCell, target: "B2".into(), value: "新值".into(), rule: String::new(), source_lines: vec![] },
            Mapping { enabled: true, kind: FillKind::ExcelCell, target: "A3".into(), value: "新增行".into(), rule: String::new(), source_lines: vec![] },
        ];

        // 1. Follow target format: B2 keeps its own font (仿宋 11pt bold), A3 inherits A2's base font (宋体 10pt, not bold)
        fill(&src, &out_follow, &maps, 0, true, &FillFont::default()).unwrap();
        let b_follow = umya_spreadsheet::reader::xlsx::read(&out_follow).unwrap();
        let ws_f = b_follow.get_sheet(&0).unwrap();
        let f_b2 = ws_f.get_cell("B2").unwrap().get_style().get_font().unwrap();
        assert_eq!(f_b2.get_name(), "仿宋");
        assert!((*f_b2.get_size() - 11.0).abs() < 0.01);
        assert!(*f_b2.get_bold());
        let f_a3 = ws_f.get_cell("A3").unwrap().get_style().get_font().unwrap();
        assert_eq!(f_a3.get_name(), "宋体");
        assert!((*f_a3.get_size() - 10.0).abs() < 0.01);
        assert!(!*f_a3.get_bold());

        // 2. Custom font: override name only -> B2 gets 微软雅黑 while keeping 11pt & bold; A3 gets 微软雅黑 10pt
        let custom_name = FillFont { custom: true, name: "微软雅黑".into(), size: None };
        fill(&src, &out_custom, &maps, 0, true, &custom_name).unwrap();
        let b_custom = umya_spreadsheet::reader::xlsx::read(&out_custom).unwrap();
        let ws_c = b_custom.get_sheet(&0).unwrap();
        let c_b2 = ws_c.get_cell("B2").unwrap().get_style().get_font().unwrap();
        assert_eq!(c_b2.get_name(), "微软雅黑");
        assert!((*c_b2.get_size() - 11.0).abs() < 0.01);
        assert!(*c_b2.get_bold());
        let c_a3 = ws_c.get_cell("A3").unwrap().get_style().get_font().unwrap();
        assert_eq!(c_a3.get_name(), "微软雅黑");
        assert!((*c_a3.get_size() - 10.0).abs() < 0.01);

        // 3. Custom size + name
        let out_both = dir.join("both.xlsx");
        let custom_both = FillFont { custom: true, name: "Arial".into(), size: Some(14.5) };
        fill(&src, &out_both, &maps, 0, true, &custom_both).unwrap();
        let b_both = umya_spreadsheet::reader::xlsx::read(&out_both).unwrap();
        let f_both = b_both.get_sheet(&0).unwrap().get_cell("A3").unwrap().get_style().get_font().unwrap();
        assert_eq!(f_both.get_name(), "Arial");
        assert!((*f_both.get_size() - 14.5).abs() < 0.01);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
