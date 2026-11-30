//! Shared data types
use serde::{Deserialize, Serialize};
use crate::i18n::{tr};

/// Normalized rect (0..1, origin at page top-left)
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NormRect {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl NormRect {
    pub fn union(&self, o: &NormRect) -> NormRect {
        NormRect {
            x0: self.x0.min(o.x0),
            y0: self.y0.min(o.y0),
            x1: self.x1.max(o.x1),
            y1: self.y1.max(o.y1),
        }
    }
    pub fn intersects(&self, o: &NormRect) -> bool {
        self.x0 < o.x1 && o.x0 < self.x1 && self.y0 < o.y1 && o.y0 < self.y1
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextSource {
    Native,
    Ocr,
}

#[derive(Clone, Debug)]
pub struct TextLine {
    pub text: String,
    pub rect: NormRect,
    pub source: TextSource,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum OcrMode {
    /// OCR only when the page has no text
    Auto,
    /// Always OCR
    Always,
    /// Never OCR
    Never,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OcrSettings {
    pub mode: OcrMode,
    /// "auto" or a language tag, e.g. "zh-Hans-CN" / "ja" / "en-US"
    pub lang: String,
    /// OCR render DPI
    pub dpi: u32,
}

impl Default for OcrSettings {
    fn default() -> Self {
        Self { mode: OcrMode::Auto, lang: "auto".into(), dpi: 300 }
    }
}

/// Fill target kind
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FillKind {
    /// Excel cell; target like "Sheet1!B3" or "B3"
    ExcelCell,
    /// Word text/placeholder replace; target is the text to replace, e.g. "{{name}}"
    WordReplace,
    /// Word table cell; target is "table,row,col" (1-based)
    WordTable,
    /// Word paragraph; target is "block" (1-based, replace) or "block+" (1-based, append)
    WordPara,
    /// Append a paragraph to the end of the Word doc
    WordAppend,
}

impl FillKind {
    pub fn label(&self) -> &'static str {
        match self {
            FillKind::ExcelCell => tr("单元格"),
            FillKind::WordReplace => tr("文本替换"),
            FillKind::WordTable => tr("表格单元格"),
            FillKind::WordPara => tr("指定段落"),
            FillKind::WordAppend => tr("末尾追加"),
        }
    }
    pub fn hint(&self) -> &'static str {
        match self {
            FillKind::ExcelCell => tr("如 Sheet1!B3 或 B3"),
            FillKind::WordReplace => tr("如 {{姓名}}"),
            FillKind::WordTable => tr("表格,行,列 如 1,2,3"),
            FillKind::WordPara => tr("段落号 如 3 或 3+"),
            FillKind::WordAppend => tr("（无需填写）"),
        }
    }
}

/// A fill mapping
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Mapping {
    pub enabled: bool,
    pub kind: FillKind,
    pub target: String,
    /// Value to write (editable)
    pub value: String,
    /// Optional extract regex for template reuse; uses group 1 if present
    #[serde(default)]
    pub rule: String,
    /// Optional PDF source line keys (page, line_idx) for visual linking
    #[serde(skip)]
    pub source_lines: Vec<(usize, usize)>,
}

/// Saveable/loadable fill template
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Template {
    pub name: String,
    pub mappings: Vec<Mapping>,
}

/// Excel column number (1-based) to letters
pub fn col_letter(mut col: u32) -> String {
    let mut s = Vec::new();
    while col > 0 {
        let r = ((col - 1) % 26) as u8;
        s.push(b'A' + r);
        col = (col - 1) / 26;
    }
    s.reverse();
    String::from_utf8(s).unwrap_or_default()
}

/// Parse "B3" -> (col, row), 1-based
pub fn parse_cell_ref(s: &str) -> Option<(u32, u32)> {
    let s = s.trim().replace('$', "");
    let letters: String = s.chars().take_while(|c| c.is_ascii_alphabetic()).collect();
    let digits = &s[letters.len()..];
    if letters.is_empty() || digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let mut col = 0u32;
    for c in letters.to_ascii_uppercase().bytes() {
        col = col.checked_mul(26)?.checked_add((c - b'A' + 1) as u32)?;
    }
    let row: u32 = digits.parse().ok()?;
    if col == 0 || row == 0 || col > 16384 || row > 1_048_576 {
        return None;
    }
    Some((col, row))
}

/// Parse "Sheet1!B3" -> (Some("Sheet1"), (col, row))
pub fn parse_excel_target(s: &str) -> Option<(Option<String>, (u32, u32))> {
    let s = s.trim();
    if let Some(pos) = s.rfind('!') {
        let raw = s[..pos].trim();
        let sheet = if raw.len() >= 2 && raw.starts_with('\'') && raw.ends_with('\'') {
            raw[1..raw.len() - 1].replace("''", "'")
        } else {
            raw.to_string()
        };
        let cell = parse_cell_ref(&s[pos + 1..])?;
        Some((if sheet.is_empty() { None } else { Some(sheet) }, cell))
    } else {
        Some((None, parse_cell_ref(s)?))
    }
}

/// Parse "1,2,3" -> (table, row, col), 1-based
pub fn parse_table_target(s: &str) -> Option<(usize, usize, usize)> {
    let parts: Vec<usize> = s
        .split([',', '，', ' ', '/'])
        .filter(|p| !p.trim().is_empty())
        .map(|p| p.trim().parse::<usize>())
        .collect::<Result<_, _>>()
        .ok()?;
    if parts.len() != 3 || parts.iter().any(|v| *v == 0) {
        return None;
    }
    Some((parts[0], parts[1], parts[2]))
}

/// Parse "3" -> (3, false) [replace] or "3+" -> (3, true) [append], 1-based block index
pub fn parse_para_target(s: &str) -> Option<(usize, bool)> {
    let t = s.trim();
    let (num, append) = match t.strip_suffix('+') {
        Some(rest) => (rest.trim(), true),
        None => (t, false),
    };
    let idx: usize = num.parse().ok()?;
    if idx == 0 {
        return None;
    }
    Some((idx, append))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cells() {
        assert_eq!(col_letter(1), "A");
        assert_eq!(col_letter(28), "AB");
        assert_eq!(parse_cell_ref("ab12"), Some((28, 12)));
        assert_eq!(parse_excel_target("'表 1'!C5"), Some((Some("表 1".into()), (3, 5))));
        assert_eq!(parse_excel_target("'John''s Data'!C5"), Some((Some("John's Data".into()), (3, 5))));
        assert_eq!(parse_table_target("1，2，3"), Some((1, 2, 3)));
        assert_eq!(parse_para_target("3"), Some((3, false)));
        assert_eq!(parse_para_target(" 12+ "), Some((12, true)));
        assert_eq!(parse_para_target("0"), None);
        assert_eq!(parse_para_target("abc"), None);
    }
}
