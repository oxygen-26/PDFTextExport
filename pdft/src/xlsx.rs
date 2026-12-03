//! Excel (.xlsx) preview and fill
use crate::model::{FillKind, Mapping, TextLine, TextSource, col_letter, parse_excel_target};
use std::path::Path;
use umya_spreadsheet::Spreadsheet;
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

pub fn fill(
    src: &Path,
    out_path: &Path,
    mappings: &[Mapping],
    default_sheet: usize,
    numeric: bool,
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
        let coord = format!("{}{}", col_letter(c), r);
        let cell = ws.get_cell_mut(coord.as_str());
        match (numeric, as_number(&m.value)) {
            (true, Some(n)) => {
                cell.set_value_number(n);
            }
            _ => {
                cell.set_value_string(m.value.clone());
            }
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
pub fn export_new(path: &Path, lines: &[(usize, &TextLine)]) -> Result<(), String> {
    let mut book = umya_spreadsheet::new_file();
    let ws = book.get_sheet_mut(&0).ok_or(tr("创建工作表失败"))?;
    ws.get_cell_mut("A1").set_value_string(tr("页码"));
    ws.get_cell_mut("B1").set_value_string(tr("来源"));
    ws.get_cell_mut("C1").set_value_string(tr("文本"));
    for (i, (page, l)) in lines.iter().enumerate() {
        let r = i + 2;
        ws.get_cell_mut(format!("A{r}").as_str()).set_value_number((*page + 1) as f64);
        ws.get_cell_mut(format!("B{r}").as_str())
            .set_value_string(if l.source == TextSource::Ocr { "OCR" } else { tr("文本") });
        ws.get_cell_mut(format!("C{r}").as_str()).set_value_string(l.text.clone());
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
        export_new(&path, &[(4, &line)]).unwrap();
        let doc = load(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        // Header row, then page / source / text in A2:C2 (col, row)
        assert_eq!(doc.value(3, 3, 1), "");
        assert_eq!(doc.value(0, 3, 2), "hello");
        assert_eq!(doc.value(0, 1, 2), "5");
        assert_eq!(doc.value(0, 2, 3), "");
    }
}
