//! Word (.docx) preview and fill. Edits OOXML directly to keep formatting.
use crate::i18n::{tr, trf};
use crate::model::{FillFont, FillKind, Mapping, TextLine, TextSource, parse_para_target, parse_table_target};
use regex::Regex;
use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU64, Ordering};
use zip::write::SimpleFileOptions;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);
static TOKEN_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?s)<w:t(?:\s+(?:[^>/]|/[^>])*)?>(.*?)</w:t>|<w:(br|cr)(?:\s+(?:[^>/]|/[^>])*)?(?:/|></w:(?:br|cr)>)|<w:tab(?:\s+(?:[^>/]|/[^>])*)?(?:/|></w:tab>)").unwrap()
});
pub static PLACEHOLDER_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\{\{[^{}\n]{1,60}\}\}|\$\{[^{}\n]{1,60}\}|«[^«»\n]{1,60}»|【[^【】\n]{1,40}】").unwrap());

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ParaAlign {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParaStyle {
    pub align: ParaAlign,
    pub bold: bool,
    pub font_size: Option<f32>,
}

#[derive(Clone, Debug)]
pub enum Block {
    Para { text: String, style: ParaStyle },
    Table(Vec<Vec<String>>),
}

#[derive(Clone, Debug, Default)]
pub struct DirectEdits {
    pub paras: Vec<(usize, String)>,
    pub cells: Vec<(usize, usize, usize, String)>,
    pub appended_paras: Vec<String>,
}

impl DirectEdits {
    pub fn is_empty(&self) -> bool {
        self.paras.is_empty() && self.cells.is_empty() && self.appended_paras.is_empty()
    }
}

pub struct WordDoc {
    pub blocks: Vec<Block>,
    pub placeholders: Vec<String>,
    /// Plain text of all replaceable parts (for counting replacements)
    plain_parts: Vec<String>,
    header_footer_parts: Vec<String>,
    orig_blocks: Vec<Block>,
    orig_block_count: usize,
    block_ids: Vec<u64>,
    next_block_id: u64,
    edit_rev: u64,
    edited_paras: BTreeSet<usize>,
    edited_cells: BTreeSet<(usize, usize, usize)>,
    document_xml: String,
}

// ---------- XML helpers ----------

pub fn xml_unescape(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        if let Some(j) = rest.find(';') {
            let ent = &rest[1..j];
            let rep = match ent {
                "lt" => Some('<'),
                "gt" => Some('>'),
                "amp" => Some('&'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                    u32::from_str_radix(&ent[2..], 16).ok().and_then(char::from_u32)
                }
                _ if ent.starts_with('#') => ent[1..].parse::<u32>().ok().and_then(char::from_u32),
                _ => None,
            };
            if let Some(c) = rep {
                out.push(c);
                rest = &rest[j + 1..];
                continue;
            }
        }
        out.push('&');
        rest = &rest[1..];
    }
    out.push_str(rest);
    out
}

pub fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            c if (c as u32) < 0x20 && c != '\t' && c != '\n' && c != '\r' => {}
            c => out.push(c),
        }
    }
    out
}

/// w:t content: newline -> <w:br/>, tab -> <w:tab/>
fn run_text_markup(s: &str) -> String {
    let s = s.replace("\r\n", "\n");
    let mut out = String::new();
    for (i, seg) in s.split('\n').enumerate() {
        if i > 0 {
            out.push_str("</w:t><w:br/><w:t xml:space=\"preserve\">");
        }
        for (k, part) in seg.split('\t').enumerate() {
            if k > 0 {
                out.push_str("</w:t><w:tab/><w:t xml:space=\"preserve\">");
            }
            out.push_str(&xml_escape(part));
        }
    }
    out
}

/// Find start tag `<tag` after `from` (followed by whitespace, `>` or `/`)
fn find_open(xml: &str, tag: &str, from: usize, limit: usize) -> Option<usize> {
    let pat = format!("<{tag}");
    let mut pos = from;
    while pos < limit {
        let i = pos + xml[pos..limit].find(&pat)?;
        let after = xml.as_bytes().get(i + pat.len()).copied();
        if matches!(after, Some(b' ' | b'>' | b'/' | b'\t' | b'\r' | b'\n')) {
            return Some(i);
        }
        pos = i + pat.len();
    }
    None
}

/// Given a start tag position, return the element end (handles nesting and self-closing)
fn element_end(xml: &str, tag: &str, start: usize) -> usize {
    let gt = match xml[start..].find('>') {
        Some(g) => start + g,
        None => return xml.len(),
    };
    if gt > start && xml.as_bytes()[gt - 1] == b'/' {
        return gt + 1;
    }
    let close = format!("</{tag}>");
    let mut depth = 1;
    let mut pos = gt + 1;
    loop {
        let next_close = match xml[pos..].find(&close) {
            Some(c) => pos + c,
            None => return xml.len(),
        };
        match find_open(xml, tag, pos, next_close) {
            Some(o) => {
                let g = o + xml[o..].find('>').unwrap_or(0);
                if g > o && xml.as_bytes()[g - 1] != b'/' {
                    depth += 1;
                }
                pos = g + 1;
            }
            None => {
                depth -= 1;
                pos = next_close + close.len();
                if depth == 0 {
                    return pos;
                }
            }
        }
    }
}

/// Range of the first direct child `<tag>` inside `from..to` (never matches nested elements)
fn direct_child_range(xml: &str, tag: &str, from: usize, to: usize) -> Option<(usize, usize)> {
    let mut pos = from;
    while pos < to {
        let rel = xml[pos..to].find('<')?;
        let s = pos + rel;
        let rest = &xml[s..to];
        if rest.starts_with("<!--") {
            pos = rest.find("-->").map(|e| s + e + 3).unwrap_or(to);
            continue;
        }
        if rest.starts_with("<?") {
            pos = rest.find("?>").map(|e| s + e + 2).unwrap_or(to);
            continue;
        }
        if rest.starts_with("</") {
            return None;
        }
        let name_end = rest[1..]
            .find(|c: char| matches!(c, ' ' | '>' | '/' | '\t' | '\r' | '\n'))
            .map(|i| 1 + i)
            .unwrap_or(rest.len());
        let child_tag = &rest[1..name_end];
        if child_tag.is_empty() {
            pos = s + 1;
            continue;
        }
        let e = element_end(xml, child_tag, s).min(to);
        if child_tag == tag {
            return Some((s, e));
        }
        pos = e;
    }
    None
}

fn direct_child<'a>(xml: &'a str, tag: &str, from: usize, to: usize) -> Option<&'a str> {
    let (s, e) = direct_child_range(xml, tag, from, to)?;
    Some(&xml[s..e])
}

/// Top-level element ranges of a tag within `range`
fn top_level(xml: &str, tag: &str, from: usize, to: usize) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut pos = from;
    while let Some(s) = find_open(xml, tag, pos, to) {
        let e = element_end(xml, tag, s).min(to);
        out.push((s, e));
        pos = e;
    }
    out
}

fn token_text(cap: &regex::Captures<'_>) -> String {
    if let Some(m) = cap.get(1) {
        return xml_unescape(m.as_str());
    }
    if cap.get(2).is_some() {
        let full = cap.get(0).map(|m| m.as_str()).unwrap_or("");
        if matches!(attr_val(full, "w:type"), Some("page" | "column")) {
            return String::new();
        }
        return "\n".to_string();
    }
    "\t".to_string()
}

fn inner_text(xml: &str) -> String {
    let mut s = String::new();
    // Newline between paragraphs
    let paras = top_level(xml, "w:p", 0, xml.len());
    if paras.len() > 1 {
        let parts: Vec<String> = paras.iter().map(|(a, b)| inner_text_flat(&xml[*a..*b])).collect();
        return parts.join("\n");
    }
    s.push_str(&inner_text_flat(xml));
    s
}

fn inner_text_flat(xml: &str) -> String {
    let mut s = String::new();
    for cap in TOKEN_RE.captures_iter(xml) {
        s.push_str(&token_text(&cap));
    }
    s
}

fn body_range(xml: &str) -> (usize, usize) {
    if let Some(bs) = find_open(xml, "w:body", 0, xml.len())
        && let Some(rel_gt) = xml[bs..].find('>')
    {
        let gt = bs + rel_gt;
        if gt > bs && xml.as_bytes()[gt - 1] == b'/' {
            return (gt + 1, gt + 1);
        }
        let e = xml.rfind("</w:body>").unwrap_or(xml.len()).max(gt + 1);
        return (gt + 1, e);
    }
    let e = xml.rfind("</w:body>").unwrap_or(xml.len());
    (0, e)
}

/// Top-level body blocks (paragraphs and tables)
fn blocks_ranges(xml: &str) -> Vec<(bool, usize, usize)> {
    let (bs, be) = body_range(xml);
    let mut out = Vec::new();
    let mut pos = bs;
    loop {
        let p = find_open(xml, "w:p", pos, be);
        let t = find_open(xml, "w:tbl", pos, be);
        match (p, t) {
            (None, None) => break,
            (Some(p), t) if t.is_none_or(|t| p < t) => {
                let e = element_end(xml, "w:p", p);
                out.push((false, p, e));
                pos = e;
            }
            (_, Some(t)) => {
                let e = element_end(xml, "w:tbl", t);
                out.push((true, t, e));
                pos = e;
            }
            _ => break,
        }
    }
    out
}

fn table_cells(xml: &str, s: usize, e: usize) -> Vec<Vec<(usize, usize)>> {
    top_level(xml, "w:tr", s, e)
        .into_iter()
        .map(|(rs, re)| top_level(xml, "w:tc", rs, re))
        .collect()
}

fn attr_val<'a>(xml: &'a str, attr: &str) -> Option<&'a str> {
    let mut pos = 0;
    while let Some(rel) = xml[pos..].find(attr) {
        let i = pos + rel;
        let prev = i.checked_sub(1).and_then(|k| xml.as_bytes().get(k).copied());
        if prev.is_some_and(|b| !matches!(b, b' ' | b'\t' | b'\r' | b'\n')) {
            pos = i + attr.len();
            continue;
        }
        let rest = xml[i + attr.len()..].trim_start();
        let Some(rest) = rest.strip_prefix('=') else {
            pos = i + attr.len();
            continue;
        };
        let rest = rest.trim_start();
        let quote = rest.as_bytes().first().copied()?;
        if quote != b'"' && quote != b'\'' {
            return None;
        }
        let inner = &rest[1..];
        let end = inner.find(quote as char)?;
        return Some(&inner[..end]);
    }
    None
}

fn apply_rpr(rpr: &str, style: &mut ParaStyle) {
    if let Some(bs) = find_open(rpr, "w:b", 0, rpr.len()) {
        let be = element_end(rpr, "w:b", bs).min(rpr.len());
        let val = attr_val(&rpr[bs..be], "w:val");
        if !matches!(val, Some("0" | "false" | "FALSE")) {
            style.bold = true;
        }
    }
    if let Some(szs) = find_open(rpr, "w:sz", 0, rpr.len()) {
        let sze = element_end(rpr, "w:sz", szs).min(rpr.len());
        if let Some(half) = attr_val(&rpr[szs..sze], "w:val").and_then(|v| v.parse::<f32>().ok()) {
            let pt = half / 2.0;
            style.font_size = Some((pt * 1.15).clamp(11.5, 24.0));
        }
    }
}

fn body_inner_start(xml: &str, start: usize, end: usize) -> usize {
    xml[start..end].find('>').map(|g| start + g + 1).unwrap_or(start)
}

pub fn parse_para_style(p_xml: &str) -> ParaStyle {
    let mut style = ParaStyle::default();
    let inner_start = body_inner_start(p_xml, 0, p_xml.len());
    let (p_pr, after_ppr) = match direct_child_range(p_xml, "w:pPr", inner_start, p_xml.len()) {
        Some((s, e)) => (&p_xml[s..e], e),
        None => ("", inner_start),
    };
    if !p_pr.is_empty() {
        let ppr_inner = body_inner_start(p_pr, 0, p_pr.len());
        if let Some(jc) = direct_child(p_pr, "w:jc", ppr_inner, p_pr.len()) {
            match attr_val(jc, "w:val") {
                Some("center") => style.align = ParaAlign::Center,
                Some("right" | "end") => style.align = ParaAlign::Right,
                _ => {}
            }
        }
        if let Some(ps) = direct_child(p_pr, "w:pStyle", ppr_inner, p_pr.len())
            && let Some(v) = attr_val(ps, "w:val")
        {
            match v {
                "Title" => {
                    style.bold = true;
                    style.font_size.get_or_insert(22.0);
                }
                "Heading1" | "1" => {
                    style.bold = true;
                    style.font_size.get_or_insert(19.0);
                }
                "Heading2" | "2" => {
                    style.bold = true;
                    style.font_size.get_or_insert(16.5);
                }
                "Heading3" | "3" => {
                    style.bold = true;
                    style.font_size.get_or_insert(14.5);
                }
                _ => {}
            }
        }
        if let Some(rpr) = direct_child(p_pr, "w:rPr", ppr_inner, p_pr.len()) {
            apply_rpr(rpr, &mut style);
        }
    }
    if let Some(r_xml) = direct_child(p_xml, "w:r", after_ppr, p_xml.len()) {
        let r_inner = body_inner_start(r_xml, 0, r_xml.len());
        if let Some(rpr) = direct_child(r_xml, "w:rPr", r_inner, r_xml.len()) {
            apply_rpr(rpr, &mut style);
        }
    }
    style
}

// ---------- Read ----------

fn read_zip(path: &Path) -> Result<zip::ZipArchive<std::fs::File>, String> {
    let f = std::fs::File::open(path).map_err(|e| trf("无法打开文件：{}", &[&e]))?;
    zip::ZipArchive::new(f).map_err(|e| trf("不是有效的 docx 文件：{}", &[&e]))
}

fn read_entry(zip: &mut zip::ZipArchive<std::fs::File>, name: &str) -> Option<String> {
    let mut f = zip.by_name(name).ok()?;
    let mut s = String::new();
    f.read_to_string(&mut s).ok()?;
    Some(s)
}

fn replaceable_parts(names: &[String]) -> Vec<String> {
    names
        .iter()
        .filter(|n| {
            *n == "word/document.xml"
                || (n.starts_with("word/header") && n.ends_with(".xml"))
                || (n.starts_with("word/footer") && n.ends_with(".xml"))
        })
        .cloned()
        .collect()
}

pub fn load(path: &Path) -> Result<WordDoc, String> {
    let mut zip = read_zip(path)?;
    let names: Vec<String> = zip.file_names().map(|s| s.to_string()).collect();
    let document_xml = read_entry(&mut zip, "word/document.xml").ok_or(tr("docx 中缺少 word/document.xml"))?;
    let mut blocks = Vec::new();
    for (is_tbl, s, e) in blocks_ranges(&document_xml) {
        if is_tbl {
            let rows = table_cells(&document_xml, s, e)
                .into_iter()
                .map(|cells| cells.into_iter().map(|(a, b)| inner_text(&document_xml[a..b])).collect())
                .collect();
            blocks.push(Block::Table(rows));
        } else {
            let slice = &document_xml[s..e];
            blocks.push(Block::Para { text: inner_text_flat(slice), style: parse_para_style(slice) });
        }
    }
    let mut header_footer_parts = Vec::new();
    for name in replaceable_parts(&names) {
        if name != "word/document.xml"
            && let Some(x) = read_entry(&mut zip, &name)
        {
            header_footer_parts.push(plain_with_separators(&x));
        }
    }
    let orig_block_count = blocks.len();
    let orig_blocks = blocks.clone();
    let mut doc = WordDoc {
        blocks,
        placeholders: Vec::new(),
        plain_parts: Vec::new(),
        header_footer_parts,
        orig_blocks,
        orig_block_count,
        block_ids: (0..orig_block_count as u64).collect(),
        next_block_id: orig_block_count as u64,
        edit_rev: 0,
        edited_paras: BTreeSet::new(),
        edited_cells: BTreeSet::new(),
        document_xml,
    };
    doc.refresh_derived();
    Ok(doc)
}

impl WordDoc {
    fn refresh_derived(&mut self) {
        self.edit_rev = self.edit_rev.wrapping_add(1);
        let mut doc_plain = String::new();
        let mut push_seg = |seg: &str| {
            if !doc_plain.is_empty() {
                doc_plain.push('\0');
            }
            doc_plain.push_str(seg);
        };
        for b in &self.blocks {
            match b {
                Block::Para { text, .. } => push_seg(text),
                Block::Table(rows) => {
                    for row in rows {
                        for cell in row {
                            for seg in cell.split('\n') {
                                push_seg(seg);
                            }
                        }
                    }
                }
            }
        }
        self.plain_parts.clear();
        self.plain_parts.push(doc_plain);
        self.plain_parts.extend(self.header_footer_parts.iter().cloned());

        self.placeholders.clear();
        for p in &self.plain_parts {
            for m in PLACEHOLDER_RE.find_iter(p) {
                if !self.placeholders.iter().any(|x| x == m.as_str()) {
                    self.placeholders.push(m.as_str().to_string());
                }
            }
        }
    }

    pub fn orig_block_count(&self) -> usize {
        self.orig_block_count
    }

    pub fn block_id(&self, bi: usize) -> u64 {
        self.block_ids.get(bi).copied().unwrap_or(bi as u64)
    }

    pub fn edit_rev(&self) -> u64 {
        self.edit_rev
    }

    pub fn is_dirty(&self) -> bool {
        !self.edited_paras.is_empty() || !self.edited_cells.is_empty() || self.blocks.len() > self.orig_block_count
    }

    pub fn edit_para(&mut self, block_idx: usize, new_text: String) {
        let Some(Block::Para { text, .. }) = self.blocks.get_mut(block_idx) else { return };
        *text = new_text;
        if block_idx < self.orig_block_count {
            let same = matches!(self.orig_blocks.get(block_idx), Some(Block::Para { text: orig, .. }) if orig == text);
            if same {
                self.edited_paras.remove(&block_idx);
            } else {
                self.edited_paras.insert(block_idx);
            }
        }
        self.refresh_derived();
    }

    pub fn edit_cell(&mut self, block_idx: usize, table_idx: usize, r: usize, c: usize, new_text: String) {
        let (Some(ri), Some(ci)) = (r.checked_sub(1), c.checked_sub(1)) else { return };
        if table_idx == 0 {
            return;
        }
        let Some(Block::Table(rows)) = self.blocks.get_mut(block_idx) else { return };
        let Some(cell) = rows.get_mut(ri).and_then(|row| row.get_mut(ci)) else {
            return;
        };
        *cell = new_text;
        let same = match self.orig_blocks.get(block_idx) {
            Some(Block::Table(orig_rows)) => orig_rows
                .get(ri)
                .and_then(|row| row.get(ci))
                .is_some_and(|orig| orig == cell),
            _ => false,
        };
        if same {
            self.edited_cells.remove(&(table_idx, r, c));
        } else {
            self.edited_cells.insert((table_idx, r, c));
        }
        self.refresh_derived();
    }

    pub fn add_para(&mut self) -> usize {
        let idx = self.blocks.len();
        self.blocks.push(Block::Para { text: String::new(), style: ParaStyle::default() });
        self.block_ids.push(self.next_block_id);
        self.next_block_id += 1;
        self.refresh_derived();
        idx
    }

    pub fn remove_added_para(&mut self, block_idx: usize) -> bool {
        if block_idx < self.orig_block_count || block_idx >= self.blocks.len() {
            return false;
        }
        if !matches!(self.blocks[block_idx], Block::Para { .. }) {
            return false;
        }
        self.blocks.remove(block_idx);
        self.block_ids.remove(block_idx);
        self.refresh_derived();
        true
    }

    pub fn revert_edits(&mut self) {
        self.blocks = self.orig_blocks.clone();
        self.block_ids = (0..self.orig_block_count as u64).collect();
        self.edited_paras.clear();
        self.edited_cells.clear();
        self.refresh_derived();
    }

    pub fn pending_edits(&self) -> DirectEdits {
        let mut out = DirectEdits::default();
        for &bi in &self.edited_paras {
            if let Some(Block::Para { text, .. }) = self.blocks.get(bi) {
                out.paras.push((bi, text.clone()));
            }
        }
        for &(t, r, c) in &self.edited_cells {
            let (Some(ri), Some(ci)) = (r.checked_sub(1), c.checked_sub(1)) else { continue };
            let mut k = 0;
            for b in self.blocks.iter().take(self.orig_block_count) {
                if let Block::Table(rows) = b {
                    k += 1;
                    if k == t
                        && let Some(val) = rows.get(ri).and_then(|row| row.get(ci))
                    {
                        out.cells.push((t, r, c, val.clone()));
                        break;
                    }
                }
            }
        }
        for b in self.blocks.iter().skip(self.orig_block_count) {
            if let Block::Para { text, .. } = b {
                out.appended_paras.push(text.clone());
            }
        }
        out
    }

    #[cfg(test)]
    pub fn table_count(&self) -> usize {
        self.blocks.iter().filter(|b| matches!(b, Block::Table(_))).count()
    }
    pub fn count_occurrences(&self, find: &str) -> usize {
        if find.is_empty() {
            return 0;
        }
        self.plain_parts.iter().map(|p| p.matches(find).count()).sum()
    }
    pub fn table_cell(&self, t: usize, r: usize, c: usize) -> Option<String> {
        let (ri, ci) = (r.checked_sub(1)?, c.checked_sub(1)?);
        if t == 0 {
            return None;
        }
        let mut k = 0;
        for b in &self.blocks {
            if let Block::Table(rows) = b {
                k += 1;
                if k == t {
                    return rows.get(ri)?.get(ci).cloned();
                }
            }
        }
        None
    }
    pub fn para_text(&self, block_num: usize) -> Option<String> {
        let bi = block_num.checked_sub(1)?;
        match self.blocks.get(bi)? {
            Block::Para { text, .. } => Some(text.clone()),
            Block::Table(_) => None,
        }
    }
    /// Preview: the original value before writing; None if the target is invalid
    pub fn describe_old(&self, m: &Mapping) -> Option<String> {
        match m.kind {
            FillKind::WordReplace => {
                let n = self.count_occurrences(&m.target);
                if n == 0 { None } else { Some(trf("{} 处匹配", &[&n])) }
            }
            FillKind::WordTable => {
                let (t, r, c) = parse_table_target(&m.target)?;
                self.table_cell(t, r, c).map(|s| if s.is_empty() { tr("（空）").into() } else { s })
            }
            FillKind::WordPara => {
                let (idx, _) = parse_para_target(&m.target)?;
                self.para_text(idx).map(|s| if s.is_empty() { tr("（空）").into() } else { s })
            }
            FillKind::WordAppend => Some(tr("（文末）").into()),
            FillKind::ExcelCell => None,
        }
    }
    #[allow(dead_code)]
    pub fn document_len(&self) -> usize {
        self.document_xml.len()
    }
}

fn has_para_boundary(gap: &str) -> bool {
    gap.contains("</w:p>") || find_open(gap, "w:p", 0, gap.len()).is_some()
}

/// Concatenated w:t/br/tab text, paragraphs separated by \0 (no cross-paragraph matches)
fn plain_with_separators(xml: &str) -> String {
    let mut s = String::new();
    let mut last = 0;
    for cap in TOKEN_RE.captures_iter(xml) {
        let m = cap.get(0).unwrap();
        if !s.is_empty() && has_para_boundary(&xml[last..m.start()]) {
            s.push('\0');
        }
        s.push_str(&token_text(&cap));
        last = m.end();
    }
    s
}

// ---------- Write ----------

fn split_segs_at(segs: &[(String, bool)], byte_pos: usize) -> (Vec<(String, bool)>, Vec<(String, bool)>) {
    let mut left = Vec::new();
    let mut right = Vec::new();
    let mut acc = 0usize;
    for (text, rep) in segs {
        let end = acc + text.len();
        if end <= byte_pos {
            left.push((text.clone(), *rep));
        } else if acc >= byte_pos {
            right.push((text.clone(), *rep));
        } else {
            let cut = byte_pos - acc;
            if cut > 0 {
                left.push((text[..cut].to_string(), *rep));
            }
            if cut < text.len() {
                right.push((text[cut..].to_string(), *rep));
            }
        }
        acc = end;
    }
    (left, right)
}

fn segs_text(segs: &[(String, bool)]) -> String {
    let mut s = String::new();
    for (t, _) in segs {
        s.push_str(t);
    }
    s
}

/// Find the innermost enclosing `<w:r>` containing `start..end` and return its direct `<w:rPr>` (or `""`).
fn enclosing_run_rpr<'a>(xml: &'a str, start: usize, end: usize) -> Option<&'a str> {
    let mut search_end = start;
    while let Some(rs) = xml[..search_end].rfind("<w:r") {
        let after = xml.as_bytes().get(rs + 4).copied();
        if matches!(after, Some(b' ' | b'>' | b'\t' | b'\r' | b'\n')) {
            let re = element_end(xml, "w:r", rs);
            if re >= end {
                let r_inner = body_inner_start(xml, rs, re);
                return Some(direct_child(xml, "w:rPr", r_inner, re).unwrap_or(""));
            }
        }
        search_end = rs;
    }
    None
}

/// Remove all direct child `<tag ...>` elements from an XML fragment.
fn strip_direct_child(inner: &str, tag: &str) -> String {
    let mut out = String::with_capacity(inner.len());
    let mut pos = 0;
    while pos < inner.len() {
        if let Some((s, e)) = direct_child_range(inner, tag, pos, inner.len()) {
            out.push_str(&inner[pos..s]);
            pos = e;
        } else {
            out.push_str(&inner[pos..]);
            break;
        }
    }
    out
}

/// Extract only font-family and font-size children (`w:rFonts`, `w:sz`, `w:szCs`) from a `<w:rPr>`,
/// so fallback formatting from sibling cells/paragraphs does not leak bold, underline, or colors.
fn extract_font_only_rpr(rpr: &str) -> String {
    if rpr.is_empty() {
        return String::new();
    }
    let gt = match rpr.find('>') {
        Some(g) => g,
        None => return String::new(),
    };
    if gt > 0 && rpr.as_bytes()[gt - 1] == b'/' {
        return String::new();
    }
    let end = rpr.rfind("</w:rPr>").unwrap_or(rpr.len());
    let from = (gt + 1).min(end);
    let mut kept = String::new();
    if let Some(rf) = direct_child(rpr, "w:rFonts", from, end) {
        kept.push_str(rf);
    }
    if let Some(sz) = direct_child(rpr, "w:sz", from, end) {
        kept.push_str(sz);
    }
    if let Some(sz_cs) = direct_child(rpr, "w:szCs", from, end) {
        kept.push_str(sz_cs);
    }
    if kept.is_empty() {
        String::new()
    } else {
        format!("<w:rPr>{kept}</w:rPr>")
    }
}

/// Merge a `FillFont` override into an existing `<w:rPr>` (preserving bold, color, etc. and ECMA-376 order).
pub fn merge_rpr(base_rpr: &str, font: &FillFont) -> String {
    if !font.is_active() {
        return base_rpr.to_string();
    }
    let mut inner = if base_rpr.is_empty() {
        String::new()
    } else if let Some(gt) = base_rpr.find('>') {
        if gt > 0 && base_rpr.as_bytes()[gt - 1] == b'/' {
            String::new()
        } else {
            let end = base_rpr.rfind("</w:rPr>").unwrap_or(base_rpr.len());
            base_rpr[(gt + 1).min(end)..end].to_string()
        }
    } else {
        String::new()
    };

    if let Some(name) = font.effective_name() {
        inner = strip_direct_child(&inner, "w:rFonts");
        let esc = xml_escape(name);
        let rfonts = format!(r#"<w:rFonts w:ascii="{esc}" w:hAnsi="{esc}" w:eastAsia="{esc}" w:cs="{esc}"/>"#);
        let insert_at = direct_child_range(&inner, "w:rStyle", 0, inner.len()).map(|(_, e)| e).unwrap_or(0);
        inner.insert_str(insert_at, &rfonts);
    }

    if let Some(pt) = font.effective_size() {
        inner = strip_direct_child(&inner, "w:sz");
        inner = strip_direct_child(&inner, "w:szCs");
        let hp = (pt * 2.0).round().clamp(2.0, 400.0) as u32;
        let sz_xml = format!(r#"<w:sz w:val="{hp}"/><w:szCs w:val="{hp}"/>"#);
        const POST_SZ_TAGS: &[&str] = &[
            "w:highlight",
            "w:u",
            "w:effect",
            "w:bdr",
            "w:shd",
            "w:fitText",
            "w:vertAlign",
            "w:rtl",
            "w:cs",
            "w:em",
            "w:lang",
            "w:eastAsianLayout",
            "w:specVanish",
            "w:oMath",
            "w:rPrChange",
        ];
        let insert_at = POST_SZ_TAGS
            .iter()
            .filter_map(|t| direct_child_range(&inner, t, 0, inner.len()).map(|(s, _)| s))
            .min()
            .unwrap_or(inner.len());
        inner.insert_str(insert_at, &sz_xml);
    }

    format!("<w:rPr>{inner}</w:rPr>")
}

fn para_rpr<'a>(xml: &'a str, ps: usize, pe: usize, last_run: bool) -> &'a str {
    let gt = match xml[ps..pe].find('>') {
        Some(g) => ps + g,
        None => return "",
    };
    if gt > ps && xml.as_bytes()[gt - 1] == b'/' {
        return "";
    }
    let inner_start = (gt + 1).min(pe);
    let (p_pr, after_ppr) = match direct_child_range(xml, "w:pPr", inner_start, pe) {
        Some((s, e)) => (&xml[s..e], e),
        None => ("", inner_start),
    };
    if last_run {
        last_run_rpr(xml, p_pr, after_ppr, pe)
    } else {
        run_rpr(xml, p_pr, after_ppr, pe)
    }
}

fn cell_rpr<'a>(xml: &'a str, cs: usize, ce: usize) -> &'a str {
    let gt = match xml[cs..ce].find('>') {
        Some(g) => cs + g,
        None => return "",
    };
    if gt > cs && xml.as_bytes()[gt - 1] == b'/' {
        return "";
    }
    let inner_start = (gt + 1).min(ce);
    if let Some((ps, pe)) = direct_child_range(xml, "w:p", inner_start, ce) {
        return para_rpr(xml, ps, pe, false);
    }
    ""
}

fn is_heading_para(p_xml: &str) -> bool {
    let st = parse_para_style(p_xml);
    st.bold && st.font_size.is_some_and(|s| s >= 16.0)
}

fn tally_font_rpr(counts: &mut Vec<(String, usize)>, rpr: &str) {
    let f = extract_font_only_rpr(rpr);
    if f.is_empty() {
        return;
    }
    if let Some(entry) = counts.iter_mut().find(|(k, _)| *k == f) {
        entry.1 += 1;
    } else {
        counts.push((f, 1));
    }
}

/// Predominant font-only `<w:rPr>` across the document body (skipping headings/titles).
fn doc_default_font_rpr(xml: &str) -> String {
    let mut counts: Vec<(String, usize)> = Vec::new();
    for (is_tbl, s, e) in blocks_ranges(xml) {
        if !is_tbl && !is_heading_para(&xml[s..e]) {
            tally_font_rpr(&mut counts, para_rpr(xml, s, e, false));
        }
    }
    if counts.is_empty() {
        for (is_tbl, s, e) in blocks_ranges(xml) {
            if is_tbl {
                for row in table_cells(xml, s, e) {
                    for (cs, ce) in row {
                        tally_font_rpr(&mut counts, cell_rpr(xml, cs, ce));
                    }
                }
            }
        }
    }
    counts.into_iter().max_by_key(|(_, n)| *n).map(|(k, _)| k).unwrap_or_default()
}

/// Font-only `<w:rPr>` of the last styled body paragraph, falling back to the document default.
fn last_para_font_rpr(xml: &str) -> String {
    for (is_tbl, s, e) in blocks_ranges(xml).into_iter().rev() {
        if !is_tbl && !is_heading_para(&xml[s..e]) {
            let f = extract_font_only_rpr(para_rpr(xml, s, e, true));
            if !f.is_empty() {
                return f;
            }
        }
    }
    doc_default_font_rpr(xml)
}

/// Fallback font-only `<w:rPr>` for an unstyled empty table cell: same column -> same row -> table -> doc.
fn table_fallback_font_rpr(xml: &str, rows: &[Vec<(usize, usize)>], ri: usize, ci: usize) -> String {
    let cell_font = |r: usize, c: usize| -> Option<String> {
        let &(cs, ce) = rows.get(r)?.get(c)?;
        let f = extract_font_only_rpr(cell_rpr(xml, cs, ce));
        (!f.is_empty()).then_some(f)
    };
    // 1. Same column, non-header rows (closest first)
    for dist in 1..rows.len() {
        if let Some(r) = ri.checked_sub(dist)
            && r > 0
            && let Some(f) = cell_font(r, ci)
        {
            return f;
        }
        if ri + dist < rows.len()
            && let Some(f) = cell_font(ri + dist, ci)
        {
            return f;
        }
    }
    // 2. Same row, other columns (closest first)
    if let Some(row) = rows.get(ri) {
        for dist in 1..row.len() {
            if let Some(c) = ci.checked_sub(dist)
                && let Some(f) = cell_font(ri, c)
            {
                return f;
            }
            if ci + dist < row.len()
                && let Some(f) = cell_font(ri, ci + dist)
            {
                return f;
            }
        }
    }
    // 3. Any other non-header cell in this table
    for (r, row) in rows.iter().enumerate().skip(1) {
        for c in 0..row.len() {
            if (r, c) != (ri, ci)
                && let Some(f) = cell_font(r, c)
            {
                return f;
            }
        }
    }
    // 4. Header row (same column first, then any column)
    if ri != 0
        && let Some(f) = cell_font(0, ci)
    {
        return f;
    }
    if let Some(row0) = rows.first() {
        for c in 0..row0.len() {
            if (0, c) != (ri, ci)
                && let Some(f) = cell_font(0, c)
            {
                return f;
            }
        }
    }
    // 5. Document default
    doc_default_font_rpr(xml)
}

/// Replace text across runs; returns (new xml, count)
#[cfg(test)]
pub fn replace_text(xml: &str, find: &str, value: &str) -> (String, usize) {
    replace_text_with_font(xml, find, value, &FillFont::default())
}

/// Replace text across runs, optionally applying a custom `FillFont` to the inserted text.
pub fn replace_text_with_font(xml: &str, find: &str, value: &str, font: &FillFont) -> (String, usize) {
    if find.is_empty() {
        return (xml.to_string(), 0);
    }
    struct Node {
        start: usize,
        end: usize,
        text: String,
        segs: Vec<(String, bool)>,
        is_wt: bool,
        sep_before: bool,
        modified: bool,
    }
    let mut nodes: Vec<Node> = Vec::new();
    let mut last = 0;
    for cap in TOKEN_RE.captures_iter(xml) {
        let m = cap.get(0).unwrap();
        let sep_before = !nodes.is_empty() && has_para_boundary(&xml[last..m.start()]);
        let txt = token_text(&cap);
        let segs = if txt.is_empty() { vec![] } else { vec![(txt.clone(), false)] };
        nodes.push(Node {
            start: m.start(),
            end: m.end(),
            text: txt,
            segs,
            is_wt: cap.get(1).is_some(),
            sep_before,
            modified: false,
        });
        last = m.end();
    }
    let mut count = 0;
    let mut search_from = 0usize;
    loop {
        let mut concat = String::new();
        let mut offs = Vec::with_capacity(nodes.len());
        for n in &nodes {
            if n.sep_before {
                concat.push('\0');
            }
            offs.push(concat.len());
            concat.push_str(&n.text);
        }
        if search_from > concat.len() {
            break;
        }
        let Some(rel) = concat[search_from..].find(find) else { break };
        let s = search_from + rel;
        let e = s + find.len();
        let i = (0..nodes.len()).find(|&k| offs[k] <= s && s < offs[k] + nodes[k].text.len());
        let j = (0..nodes.len()).find(|&k| offs[k] < e && e <= offs[k] + nodes[k].text.len());
        let (Some(i), Some(j)) = (i, j) else { break };
        let (mut head_segs, _) = split_segs_at(&nodes[i].segs, s - offs[i]);
        let (_, tail_segs) = split_segs_at(&nodes[j].segs, e - offs[j]);
        if !value.is_empty() {
            head_segs.push((value.to_string(), true));
        }
        if i == j {
            head_segs.extend(tail_segs);
            nodes[i].segs = head_segs;
            nodes[i].text = segs_text(&nodes[i].segs);
        } else {
            nodes[i].segs = head_segs;
            nodes[i].text = segs_text(&nodes[i].segs);
            for k in i + 1..j {
                nodes[k].segs.clear();
                nodes[k].text.clear();
                nodes[k].modified = true;
            }
            nodes[j].segs = tail_segs;
            nodes[j].text = segs_text(&nodes[j].segs);
            nodes[j].modified = true;
        }
        nodes[i].modified = true;
        count += 1;
        search_from = s + value.len();
    }
    if count == 0 {
        return (xml.to_string(), 0);
    }
    let custom_font = font.is_active();
    let mut out = String::with_capacity(xml.len() + 64);
    let mut pos = 0;
    for n in &nodes {
        out.push_str(&xml[pos..n.start]);
        if n.modified {
            let has_rep = custom_font && n.segs.iter().any(|(t, r)| *r && !t.is_empty());
            if has_rep && let Some(orig_rpr) = enclosing_run_rpr(xml, n.start, n.end) {
                let new_rpr = merge_rpr(orig_rpr, font);
                for (seg_text, is_rep) in &n.segs {
                    if seg_text.is_empty() {
                        continue;
                    }
                    if *is_rep {
                        out.push_str("</w:r><w:r>");
                        out.push_str(&new_rpr);
                        out.push_str("<w:t xml:space=\"preserve\">");
                        out.push_str(&run_text_markup(seg_text));
                        out.push_str("</w:t></w:r><w:r>");
                        out.push_str(orig_rpr);
                    } else {
                        out.push_str("<w:t xml:space=\"preserve\">");
                        out.push_str(&run_text_markup(seg_text));
                        out.push_str("</w:t>");
                    }
                }
            } else if n.is_wt || !n.text.is_empty() {
                out.push_str("<w:t xml:space=\"preserve\">");
                out.push_str(&run_text_markup(&n.text));
                out.push_str("</w:t>");
            }
        } else {
            out.push_str(&xml[n.start..n.end]);
        }
        pos = n.end;
    }
    out.push_str(&xml[pos..]);
    (out, count)
}

fn run_rpr<'a>(xml: &'a str, p_pr: &'a str, after_ppr: usize, pe: usize) -> &'a str {
    if let Some((rs, re)) = direct_child_range(xml, "w:r", after_ppr, pe) {
        let r_inner = body_inner_start(xml, rs, re);
        if let Some(rpr) = direct_child(xml, "w:rPr", r_inner, re) {
            return rpr;
        }
    }
    if !p_pr.is_empty() {
        let ppr_inner = body_inner_start(p_pr, 0, p_pr.len());
        if let Some(rpr) = direct_child(p_pr, "w:rPr", ppr_inner, p_pr.len()) {
            return rpr;
        }
    }
    ""
}

fn last_run_rpr<'a>(xml: &'a str, p_pr: &'a str, after_ppr: usize, pe: usize) -> &'a str {
    let mut last_found = "";
    let mut pos = after_ppr;
    while let Some((rs, re)) = direct_child_range(xml, "w:r", pos, pe) {
        let r_inner = body_inner_start(xml, rs, re);
        if let Some(rpr) = direct_child(xml, "w:rPr", r_inner, re) {
            last_found = rpr;
        }
        pos = re;
    }
    if !last_found.is_empty() {
        return last_found;
    }
    run_rpr(xml, p_pr, after_ppr, pe)
}

/// Set table cell text (1-based table/row/col), keeping cell/paragraph/font formatting
pub fn set_table_cell(xml: &str, t: usize, r: usize, c: usize, value: &str) -> Result<String, String> {
    set_table_cell_with_font(xml, t, r, c, value, &FillFont::default())
}

pub fn set_table_cell_with_font(
    xml: &str,
    t: usize,
    r: usize,
    c: usize,
    value: &str,
    font: &FillFont,
) -> Result<String, String> {
    let ti = t.checked_sub(1).ok_or_else(|| trf("文档中没有第 {} 个表格", &[&t]))?;
    let ri = r.checked_sub(1).ok_or_else(|| trf("表格 {} 没有第 {} 行", &[&t, &r]))?;
    let ci = c.checked_sub(1).ok_or_else(|| trf("表格 {} 第 {} 行没有第 {} 列", &[&t, &r, &c]))?;
    let tables: Vec<(usize, usize)> =
        blocks_ranges(xml).into_iter().filter(|b| b.0).map(|b| (b.1, b.2)).collect();
    let &(ts, te) = tables.get(ti).ok_or_else(|| trf("文档中没有第 {} 个表格", &[&t]))?;
    let rows = table_cells(xml, ts, te);
    let row = rows.get(ri).ok_or_else(|| trf("表格 {} 没有第 {} 行", &[&t, &r]))?;
    let &(cs, ce) = row.get(ci).ok_or_else(|| trf("表格 {} 第 {} 行没有第 {} 列", &[&t, &r, &c]))?;
    let gt = cs + xml[cs..ce].find('>').ok_or_else(|| trf("表格 {} 第 {} 行没有第 {} 列", &[&t, &r, &c]))?;
    let self_closing = gt > cs && xml.as_bytes()[gt - 1] == b'/';
    let (open_tag, tc_pr, p_pr, r_pr) = if self_closing {
        (format!("{}>", xml[cs..gt - 1].trim_end()), "", "", "")
    } else {
        let inner_start = gt + 1;
        let tc_pr = direct_child(xml, "w:tcPr", inner_start, ce).unwrap_or("");
        let (mut p_pr, mut r_pr) = ("", "");
        if let Some((ps, pe)) = direct_child_range(xml, "w:p", inner_start, ce) {
            let p_gt = ps + xml[ps..pe].find('>').unwrap_or(0);
            let p_sc = p_gt > ps && xml.as_bytes()[p_gt - 1] == b'/';
            if !p_sc {
                let p_inner = (p_gt + 1).min(pe);
                let after_ppr = match direct_child_range(xml, "w:pPr", p_inner, pe) {
                    Some((s, e)) => {
                        p_pr = &xml[s..e];
                        e
                    }
                    None => p_inner,
                };
                r_pr = run_rpr(xml, p_pr, after_ppr, pe);
            }
        }
        (xml[cs..=gt].to_string(), tc_pr, p_pr, r_pr)
    };
    let base_rpr = if !r_pr.is_empty() {
        r_pr.to_string()
    } else {
        table_fallback_font_rpr(xml, &rows, ri, ci)
    };
    let final_rpr = merge_rpr(&base_rpr, font);
    let new_cell = format!(
        "{open_tag}{tc_pr}<w:p>{p_pr}<w:r>{final_rpr}<w:t xml:space=\"preserve\">{}</w:t></w:r></w:p></w:tc>",
        run_text_markup(value)
    );
    Ok(format!("{}{}{}", &xml[..cs], new_cell, &xml[ce..]))
}

/// Replace paragraph text (0-based top-level body block index), keeping paragraph and first-run formatting
pub fn set_paragraph(xml: &str, block_idx: usize, value: &str) -> Result<String, String> {
    set_paragraph_with_font(xml, block_idx, value, &FillFont::default())
}

pub fn set_paragraph_with_font(xml: &str, block_idx: usize, value: &str, font: &FillFont) -> Result<String, String> {
    let blocks = blocks_ranges(xml);
    let &(is_tbl, ps, pe) = blocks
        .get(block_idx)
        .ok_or_else(|| trf("文档中没有第 {} 个段落", &[&(block_idx + 1)]))?;
    if is_tbl {
        return Err(trf("第 {} 个块不是段落", &[&(block_idx + 1)]));
    }
    let gt = ps + xml[ps..pe].find('>').ok_or_else(|| trf("第 {} 个块不是段落", &[&(block_idx + 1)]))?;
    let self_closing = gt > ps && xml.as_bytes()[gt - 1] == b'/';
    let (open_tag, p_pr, r_pr) = if self_closing {
        (format!("{}>", xml[ps..gt - 1].trim_end()), "", "")
    } else {
        let inner_start = (gt + 1).min(pe);
        let (p_pr, after_ppr) = match direct_child_range(xml, "w:pPr", inner_start, pe) {
            Some((s, e)) => (&xml[s..e], e),
            None => ("", inner_start),
        };
        let r_pr = run_rpr(xml, p_pr, after_ppr, pe);
        (xml[ps..=gt].to_string(), p_pr, r_pr)
    };
    let new_para = if value.is_empty() {
        format!("{open_tag}{p_pr}</w:p>")
    } else {
        let base_rpr = if !r_pr.is_empty() {
            r_pr.to_string()
        } else {
            doc_default_font_rpr(xml)
        };
        let final_rpr = merge_rpr(&base_rpr, font);
        format!(
            "{open_tag}{p_pr}<w:r>{final_rpr}<w:t xml:space=\"preserve\">{}</w:t></w:r></w:p>",
            run_text_markup(value)
        )
    };
    Ok(format!("{}{}{}", &xml[..ps], new_para, &xml[pe..]))
}

/// Append text to the end of an existing paragraph (0-based top-level body block index), preserving existing runs & formatting
#[cfg(test)]
pub fn append_to_paragraph(xml: &str, block_idx: usize, value: &str) -> Result<String, String> {
    append_to_paragraph_with_font(xml, block_idx, value, &FillFont::default())
}

pub fn append_to_paragraph_with_font(xml: &str, block_idx: usize, value: &str, font: &FillFont) -> Result<String, String> {
    if value.is_empty() {
        return Ok(xml.to_string());
    }
    let blocks = blocks_ranges(xml);
    let &(is_tbl, ps, pe) = blocks
        .get(block_idx)
        .ok_or_else(|| trf("文档中没有第 {} 个段落", &[&(block_idx + 1)]))?;
    if is_tbl {
        return Err(trf("第 {} 个块不是段落", &[&(block_idx + 1)]));
    }
    let gt = ps + xml[ps..pe].find('>').ok_or_else(|| trf("第 {} 个块不是段落", &[&(block_idx + 1)]))?;
    let self_closing = gt > ps && xml.as_bytes()[gt - 1] == b'/';
    if self_closing {
        let open_tag = format!("{}>", xml[ps..gt - 1].trim_end());
        let base_rpr = doc_default_font_rpr(xml);
        let final_rpr = merge_rpr(&base_rpr, font);
        let new_para = format!(
            "{open_tag}<w:r>{final_rpr}<w:t xml:space=\"preserve\">{}</w:t></w:r></w:p>",
            run_text_markup(value)
        );
        return Ok(format!("{}{}{}", &xml[..ps], new_para, &xml[pe..]));
    }
    let inner_start = (gt + 1).min(pe);
    let (p_pr, after_ppr) = match direct_child_range(xml, "w:pPr", inner_start, pe) {
        Some((s, e)) => (&xml[s..e], e),
        None => ("", inner_start),
    };
    let r_pr = last_run_rpr(xml, p_pr, after_ppr, pe);
    let base_rpr = if !r_pr.is_empty() {
        r_pr.to_string()
    } else {
        doc_default_font_rpr(xml)
    };
    let final_rpr = merge_rpr(&base_rpr, font);
    let close_tag = "</w:p>";
    let insert_at = xml[ps..pe]
        .rfind(close_tag)
        .map(|rel| ps + rel)
        .unwrap_or(pe);
    let run = format!("<w:r>{final_rpr}<w:t xml:space=\"preserve\">{}</w:t></w:r>", run_text_markup(value));
    Ok(format!("{}{}{}", &xml[..insert_at], run, &xml[insert_at..]))
}

pub fn append_paragraphs(xml: &str, value: &str) -> String {
    append_paragraphs_with_font(xml, value, &FillFont::default())
}

pub fn append_paragraphs_with_font(xml: &str, value: &str, font: &FillFont) -> String {
    let base_rpr = last_para_font_rpr(xml);
    let final_rpr = merge_rpr(&base_rpr, font);
    let mut paras = String::new();
    for line in value.replace("\r\n", "\n").split('\n') {
        paras.push_str("<w:p><w:r>");
        paras.push_str(&final_rpr);
        paras.push_str("<w:t xml:space=\"preserve\">");
        paras.push_str(&run_text_markup(line));
        paras.push_str("</w:t></w:r></w:p>");
    }
    if let Some(bs) = find_open(xml, "w:body", 0, xml.len())
        && let Some(rel_gt) = xml[bs..].find('>')
    {
        let gt = bs + rel_gt;
        if gt > bs && xml.as_bytes()[gt - 1] == b'/' {
            let open_tag = format!("{}>", xml[bs..gt - 1].trim_end());
            return format!("{}{open_tag}{paras}</w:body>{}", &xml[..bs], &xml[gt + 1..]);
        }
    }
    let (bs, be) = body_range(xml);
    let mut insert_at = be;
    if let Some(&(sp, se)) = top_level(xml, "w:sectPr", bs, be).last() {
        let se = se.min(be);
        if xml[se..be].trim().is_empty() {
            insert_at = sp;
        }
    }
    format!("{}{}{}", &xml[..insert_at], paras, &xml[insert_at..])
}

/// Write mappings into Word at out_path. Returns a result note per mapping.
#[allow(dead_code)]
pub fn fill(src: &Path, out_path: &Path, mappings: &[Mapping]) -> Result<Vec<String>, String> {
    fill_with_edits(src, out_path, mappings, None, &FillFont::default())
}

/// Write direct inline edits and mappings into Word at out_path. Returns a result note per action/mapping.
pub fn fill_with_edits(
    src: &Path,
    out_path: &Path,
    mappings: &[Mapping],
    edits: Option<&DirectEdits>,
    font: &FillFont,
) -> Result<Vec<String>, String> {
    let mut zip = read_zip(src)?;
    let names: Vec<String> = zip.file_names().map(|s| s.to_string()).collect();
    let parts = replaceable_parts(&names);
    let mut contents: Vec<(String, String)> = Vec::new();
    for n in &parts {
        if let Some(x) = read_entry(&mut zip, n) {
            contents.push((n.clone(), x));
        }
    }
    let mut report = Vec::new();
    if let Some(ed) = edits.filter(|e| !e.is_empty()) {
        let mut edit_count = 0usize;
        if let Some((_, doc_xml)) = contents.iter_mut().find(|(n, _)| n == "word/document.xml") {
            for (bi, text) in &ed.paras {
                match set_paragraph(doc_xml, *bi, text) {
                    Ok(nx) => {
                        *doc_xml = nx;
                        edit_count += 1;
                    }
                    Err(e) => report.push(format!("✘ {e}")),
                }
            }
            for (t, r, c, text) in &ed.cells {
                match set_table_cell(doc_xml, *t, *r, *c, text) {
                    Ok(nx) => {
                        *doc_xml = nx;
                        edit_count += 1;
                    }
                    Err(e) => report.push(format!("✘ {e}")),
                }
            }
            for p_text in &ed.appended_paras {
                *doc_xml = append_paragraphs(doc_xml, p_text);
                edit_count += 1;
            }
        }
        if edit_count > 0 {
            report.push(trf("✔ 已保存 {} 处文档编辑", &[&edit_count]));
        }
    }
    // Tables and paragraph indices first (rely on original structure), then replacements, then appends
    let mut order: Vec<&Mapping> = mappings.iter().filter(|m| m.enabled).collect();
    order.sort_by_key(|m| match m.kind {
        FillKind::WordTable | FillKind::WordPara => 0,
        FillKind::WordReplace => 1,
        _ => 2,
    });
    for m in order {
        match m.kind {
            FillKind::WordReplace => {
                let mut total = 0;
                for (_, x) in contents.iter_mut() {
                    let (nx, n) = replace_text_with_font(x, &m.target, &m.value, font);
                    if n > 0 {
                        *x = nx;
                        total += n;
                    }
                }
                report.push(if total > 0 {
                    trf("✔ 替换「{}」{} 处", &[&m.target, &total])
                } else {
                    trf("✘ 未找到「{}」", &[&m.target])
                });
            }
            FillKind::WordTable => {
                let Some((t, r, c)) = parse_table_target(&m.target) else {
                    report.push(trf("✘ 表格位置无效「{}」", &[&m.target]));
                    continue;
                };
                let doc = contents.iter_mut().find(|(n, _)| n == "word/document.xml");
                if let Some((_, x)) = doc {
                    match set_table_cell_with_font(x, t, r, c, &m.value, font) {
                        Ok(nx) => {
                            *x = nx;
                            report.push(trf("✔ 表格{} 第{}行第{}列", &[&t, &r, &c]));
                        }
                        Err(e) => report.push(format!("✘ {e}")),
                    }
                }
            }
            FillKind::WordPara => {
                let Some((idx, append)) = parse_para_target(&m.target) else {
                    report.push(trf("✘ 段落位置无效「{}」", &[&m.target]));
                    continue;
                };
                if let Some((_, x)) = contents.iter_mut().find(|(n, _)| n == "word/document.xml") {
                    let res = if append {
                        append_to_paragraph_with_font(x, idx - 1, &m.value, font)
                    } else {
                        set_paragraph_with_font(x, idx - 1, &m.value, font)
                    };
                    match res {
                        Ok(nx) => {
                            *x = nx;
                            report.push(if append {
                                trf("✔ 段落 {} 追加", &[&idx])
                            } else {
                                trf("✔ 段落 {} 替换", &[&idx])
                            });
                        }
                        Err(e) => report.push(format!("✘ {e}")),
                    }
                }
            }
            FillKind::WordAppend => {
                if let Some((_, x)) = contents.iter_mut().find(|(n, _)| n == "word/document.xml") {
                    *x = append_paragraphs_with_font(x, &m.value, font);
                    report.push(tr("✔ 文末追加 1 条").to_string());
                }
            }
            FillKind::ExcelCell => report.push(tr("✘ Excel 映射不能写入 Word").into()),
        }
    }
    write_zip_with(zip, out_path, &contents)?;
    Ok(report)
}

pub fn temp_path_for(out_path: &Path, suffix: &str) -> std::path::PathBuf {
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let name = out_path.file_name().and_then(|s| s.to_str()).unwrap_or("out");
    let dir = out_path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    dir.join(format!(".{name}.{pid}.{seq}.{suffix}"))
}

fn write_zip_with(
    mut zip: zip::ZipArchive<std::fs::File>,
    out_path: &Path,
    replaced: &[(String, String)],
) -> Result<(), String> {
    let tmp = temp_path_for(out_path, "pdft-tmp");
    let write_res = (|| -> Result<(), String> {
        let f = std::fs::File::create(&tmp).map_err(|e| trf("无法写入：{}", &[&e]))?;
        let mut w = zip::ZipWriter::new(f);
        let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for i in 0..zip.len() {
            let name = zip.by_index_raw(i).map_err(|e| e.to_string())?.name().to_string();
            if let Some((_, content)) = replaced.iter().find(|(n, _)| *n == name) {
                w.start_file(name, opts).map_err(|e| e.to_string())?;
                w.write_all(content.as_bytes()).map_err(|e| e.to_string())?;
            } else {
                let file = zip.by_index_raw(i).map_err(|e| e.to_string())?;
                w.raw_copy_file(file).map_err(|e| e.to_string())?;
            }
        }
        w.finish().map_err(|e| e.to_string())?;
        Ok(())
    })();
    // Close the source archive before replace_file so overwriting src succeeds on Windows
    drop(zip);
    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    replace_file(&tmp, out_path)
}

pub fn replace_file(tmp: &Path, out_path: &Path) -> Result<(), String> {
    let backup = if out_path.exists() {
        let bak = temp_path_for(out_path, "pdft-bak");
        if let Err(e) = std::fs::rename(out_path, &bak) {
            let _ = std::fs::remove_file(tmp);
            return Err(trf("无法覆盖目标文件（是否正在被 Word/Excel 打开？）：{}", &[&e]));
        }
        Some(bak)
    } else {
        None
    };
    match std::fs::rename(tmp, out_path) {
        Ok(()) => {
            if let Some(bak) = backup {
                let _ = std::fs::remove_file(&bak);
            }
            Ok(())
        }
        Err(e) => {
            if let Some(bak) = backup {
                let _ = std::fs::rename(&bak, out_path);
            }
            let _ = std::fs::remove_file(tmp);
            Err(trf("保存失败：{}", &[&e]))
        }
    }
}

/// Export text to a new Word document
pub fn export_new(path: &Path, lines: &[(usize, &TextLine)], font: &FillFont) -> Result<(), String> {
    let hdr_rpr = merge_rpr(r#"<w:rPr><w:b/><w:color w:val="4F6BED"/></w:rPr>"#, font);
    let ocr_rpr = merge_rpr(r#"<w:rPr><w:color w:val="444444"/></w:rPr>"#, font);
    let norm_rpr = merge_rpr("", font);
    let mut body = String::new();
    let mut last_page = usize::MAX;
    for (page, l) in lines {
        if *page != last_page {
            last_page = *page;
            body.push_str(&format!(
                "<w:p><w:pPr><w:spacing w:before=\"200\"/></w:pPr><w:r>{hdr_rpr}<w:t>{}</w:t></w:r></w:p>",
                trf("第 {} 页", &[&(page + 1)])
            ));
        }
        let mark = if l.source == TextSource::Ocr { ocr_rpr.as_str() } else { norm_rpr.as_str() };
        body.push_str(&format!(
            "<w:p><w:r>{mark}<w:t xml:space=\"preserve\">{}</w:t></w:r></w:p>",
            run_text_markup(&l.text)
        ));
    }
    let document = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>{body}<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr></w:body></w:document>"#
    );
    let content_types = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#;
    let rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#;
    let tmp = temp_path_for(path, "pdft-tmp");
    let write_res = (|| -> Result<(), String> {
        let f = std::fs::File::create(&tmp).map_err(|e| trf("无法写入：{}", &[&e]))?;
        let mut w = zip::ZipWriter::new(f);
        let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (name, data) in [
            ("[Content_Types].xml", content_types.to_string()),
            ("_rels/.rels", rels.to_string()),
            ("word/document.xml", document),
        ] {
            w.start_file(name, opts).map_err(|e| e.to_string())?;
            w.write_all(data.as_bytes()).map_err(|e| e.to_string())?;
        }
        w.finish().map_err(|e| e.to_string())?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    replace_file(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replace_across_runs() {
        let xml = r#"<w:body><w:p><w:r><w:t>姓名：{{</w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>name</w:t></w:r><w:r><w:t>}} 好</w:t></w:r></w:p><w:p><w:r><w:t>{{name}}</w:t></w:r></w:p></w:body>"#;
        let (out, n) = replace_text(xml, "{{name}}", "张三&李四");
        assert_eq!(n, 2);
        assert!(out.contains("姓名：张三&amp;李四"));
        assert!(!out.contains("name"));
        assert_eq!(plain_with_separators(&out), "姓名：张三&李四 好\0张三&李四");
    }

    #[test]
    fn no_match_across_paragraphs() {
        let xml = r#"<w:p><w:r><w:t>{{a</w:t></w:r></w:p><w:p><w:r><w:t>}}</w:t></w:r></w:p>"#;
        assert_eq!(replace_text(xml, "{{a}}", "x").1, 0);
    }

    #[test]
    fn table_cell() {
        let xml = r#"<w:document><w:body><w:p><w:r><w:t>t</w:t></w:r></w:p><w:tbl><w:tblPr/><w:tr><w:tc><w:tcPr><w:tcW w:w="1"/></w:tcPr><w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:rPr><w:b/></w:rPr><w:t>A</w:t></w:r></w:p></w:tc><w:tc><w:p/></w:tc></w:tr></w:tbl><w:sectPr/></w:body></w:document>"#;
        let out = set_table_cell(xml, 1, 1, 2, "新值").unwrap();
        assert!(out.contains("<w:tc><w:p><w:r><w:t xml:space=\"preserve\">新值</w:t></w:r></w:p></w:tc>"));
        let out = set_table_cell(&out, 1, 1, 1, "B").unwrap();
        assert!(out.contains("<w:jc w:val=\"center\"/>"));
        assert!(out.contains("<w:rPr><w:b/></w:rPr><w:t xml:space=\"preserve\">B</w:t>"));
        let blocks = blocks_ranges(&out);
        assert_eq!(blocks.len(), 2);
        let app = append_paragraphs(&out, "x\ny");
        assert!(app.contains("<w:t xml:space=\"preserve\">y</w:t></w:r></w:p><w:sectPr/>"));
    }

    #[test]
    fn set_paragraph_preserves_style_and_handles_self_closing() {
        let xml = r#"<w:document><w:body><w:p w:rsidR="001"><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:rPr><w:b/><w:sz w:val="32"/></w:rPr><w:t>旧标题</w:t></w:r></w:p><w:p/><w:sectPr/></w:body></w:document>"#;
        let out = set_paragraph(xml, 0, "新标题 & <1>").unwrap();
        assert!(out.contains(r#"<w:p w:rsidR="001"><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:rPr><w:b/><w:sz w:val="32"/></w:rPr><w:t xml:space="preserve">新标题 &amp; &lt;1&gt;</w:t></w:r></w:p>"#));
        let out2 = set_paragraph(&out, 1, "补行\n第二行").unwrap();
        assert!(out2.contains(r#"<w:p><w:r><w:t xml:space="preserve">补行</w:t><w:br/><w:t xml:space="preserve">第二行</w:t></w:r></w:p>"#));
        let empty = set_paragraph(&out2, 0, "").unwrap();
        assert!(empty.contains(r#"<w:p w:rsidR="001"><w:pPr><w:jc w:val="center"/></w:pPr></w:p>"#));
    }

    #[test]
    fn parse_para_style_variants() {
        let h1 = r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/><w:jc w:val="center"/></w:pPr><w:r><w:t>Title</w:t></w:r></w:p>"#;
        let s1 = parse_para_style(h1);
        assert_eq!(s1.align, ParaAlign::Center);
        assert!(s1.bold);
        assert_eq!(s1.font_size, Some(19.0));

        let custom = r#"<w:p><w:pPr><w:jc w:val="right"/></w:pPr><w:r><w:rPr><w:b w:val="0"/><w:sz w:val="28"/></w:rPr><w:t>R</w:t></w:r></w:p>"#;
        let s2 = parse_para_style(custom);
        assert_eq!(s2.align, ParaAlign::Right);
        assert!(!s2.bold);
        assert!((s2.font_size.unwrap() - 16.1).abs() < 0.01);
    }

    #[test]
    fn word_doc_edit_revert_and_save() {
        let dir = std::env::temp_dir().join("pdft_docx_edit_test");
        let _ = std::fs::create_dir_all(&dir);
        let src = dir.join("in.docx");
        let out = dir.join("out.docx");
        let doc_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>
<w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:rPr><w:b/></w:rPr><w:t>Hello {{name}}</w:t></w:r></w:p>
<w:tbl><w:tr><w:tc><w:p><w:r><w:t>A1</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
<w:sectPr/></w:body></w:document>"#;
        let ct = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#;
        let rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#;
        {
            let f = std::fs::File::create(&src).unwrap();
            let mut w = zip::ZipWriter::new(f);
            let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
            for (n, d) in [("[Content_Types].xml", ct), ("_rels/.rels", rels), ("word/document.xml", doc_xml)] {
                w.start_file(n, opts).unwrap();
                w.write_all(d.as_bytes()).unwrap();
            }
            w.finish().unwrap();
        }
        let mut doc = load(&src).unwrap();
        assert!(!doc.is_dirty());
        assert_eq!(doc.placeholders, vec!["{{name}}"]);
        doc.edit_para(0, "Hello {{who}}".into());
        assert!(doc.is_dirty());
        assert_eq!(doc.placeholders, vec!["{{who}}"]);
        doc.edit_cell(1, 1, 1, 1, "B1".into());
        let added = doc.add_para();
        doc.edit_para(added, "Tail".into());
        assert_eq!(doc.blocks.len(), 3);
        let edits = doc.pending_edits();
        assert_eq!(edits.paras.len(), 1);
        assert_eq!(edits.cells.len(), 1);
        assert_eq!(edits.appended_paras, vec!["Tail"]);

        let rep = fill_with_edits(
            &src,
            &out,
            &[Mapping { enabled: true, kind: FillKind::WordReplace, target: "{{who}}".into(), value: "World".into(), rule: String::new(), source_lines: vec![] }],
            Some(&edits),
            &FillFont::default(),
        )
        .unwrap();
        assert_eq!(rep.len(), 2);
        let saved = load(&out).unwrap();
        assert!(matches!(&saved.blocks[0], Block::Para { text, style } if text == "Hello World" && style.bold && style.align == ParaAlign::Center));
        assert_eq!(saved.table_cell(1, 1, 1).as_deref(), Some("B1"));
        assert!(matches!(&saved.blocks[2], Block::Para { text, .. } if text == "Tail"));

        doc.revert_edits();
        assert!(!doc.is_dirty());
        assert_eq!(doc.placeholders, vec!["{{name}}"]);

        // Save in-place (out_path == src) must succeed without losing src
        doc.edit_para(0, "In-place {{name}}".into());
        let edits2 = doc.pending_edits();
        let rep2 = fill_with_edits(&src, &src, &[], Some(&edits2), &FillFont::default()).unwrap();
        assert_eq!(rep2.len(), 1);
        let reloaded = load(&src).unwrap();
        assert!(matches!(&reloaded.blocks[0], Block::Para { text, .. } if text == "In-place {{name}}"));

        // WordPara mapping: append ("1+") and replace ("1")
        let out_para_app = dir.join("out_para_app.docx");
        let rep_app = fill_with_edits(
            &src,
            &out_para_app,
            &[Mapping { enabled: true, kind: FillKind::WordPara, target: "1+".into(), value: " OK".into(), rule: String::new(), source_lines: vec![] }],
            None,
            &FillFont::default(),
        )
        .unwrap();
        assert_eq!(rep_app.len(), 1);
        let loaded_app = load(&out_para_app).unwrap();
        assert!(matches!(&loaded_app.blocks[0], Block::Para { text, .. } if text == "In-place {{name}} OK"));

        let out_para_rep = dir.join("out_para_rep.docx");
        let rep_rep = fill_with_edits(
            &src,
            &out_para_rep,
            &[Mapping { enabled: true, kind: FillKind::WordPara, target: "1".into(), value: "Replaced".into(), rule: String::new(), source_lines: vec![] }],
            None,
            &FillFont::default(),
        )
        .unwrap();
        assert_eq!(rep_rep.len(), 1);
        let loaded_rep = load(&out_para_rep).unwrap();
        assert!(matches!(&loaded_rep.blocks[0], Block::Para { text, .. } if text == "Replaced"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn xml_edge_cases_and_roundtrip() {
        // Self-closing <w:t .../> must not swallow subsequent runs
        let sc_wt = r#"<w:p><w:r><w:t xml:space="preserve"/></w:r><w:r><w:t>Hello</w:t></w:r></w:p>"#;
        assert_eq!(inner_text_flat(sc_wt), "Hello");
        assert_eq!(plain_with_separators(sc_wt), "Hello");
        let (rep_sc, n_sc) = replace_text(sc_wt, "Hello", "World");
        assert_eq!(n_sc, 1);
        assert!(rep_sc.contains(r#"<w:t xml:space="preserve"/>"#));
        assert!(rep_sc.contains(r#"<w:t xml:space="preserve">World</w:t>"#));

        // <w:br/> and <w:tab/> round-trip
        let br_xml = r#"<w:p><w:r><w:t>A</w:t><w:br/><w:t>B</w:t><w:tab/><w:t>C</w:t></w:r></w:p>"#;
        assert_eq!(inner_text_flat(br_xml), "A\nB\tC");
        assert_eq!(plain_with_separators(br_xml), "A\nB\tC");
        let (rep_br, n_br) = replace_text(br_xml, "A\nB", "X");
        assert_eq!(n_br, 1);
        assert_eq!(inner_text_flat(&rep_br), "X\tC");

        // Self-closing <w:tc/>, unclosed pPr, and 0 indices
        let tbl_xml = r#"<w:document><w:body><w:tbl><w:tr><w:tc/><w:tc><w:p><w:pPr><w:jc w:val="center"/></w:pPr></w:p></w:tc></w:tr></w:tbl><w:sectPr/></w:body></w:document>"#;
        let cell_out = set_table_cell(tbl_xml, 1, 1, 1, "OK").unwrap();
        assert!(cell_out.contains(r#"<w:tc><w:p><w:r><w:t xml:space="preserve">OK</w:t></w:r></w:p></w:tc>"#));
        assert!(set_table_cell(tbl_xml, 0, 1, 1, "x").is_err());
        assert!(set_table_cell(tbl_xml, 1, 0, 1, "x").is_err());

        // Track changes <w:sectPrChange> and self-closing <w:body/>
        let sect_xml = r#"<w:document><w:body><w:p><w:r><w:t>A</w:t></w:r></w:p><w:sectPr><w:sectPrChange w:id="1"/></w:sectPr></w:body></w:document>"#;
        let app_sect = append_paragraphs(sect_xml, "Tail");
        assert!(app_sect.contains("</w:p><w:sectPr><w:sectPrChange"));
        let sc_body = r#"<w:document><w:body/></w:document>"#;
        let app_sc = append_paragraphs(sc_body, "First");
        assert!(app_sc.contains("<w:body><w:p>"));
        assert!(app_sc.contains("</w:body></w:document>"));

        // Nested <w:p> inside <w:pict> must not leak <w:pPr> to outer <w:p>
        let nested = r#"<w:p><w:r><w:pict><w:textbox><w:txbxContent><w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:rPr><w:b/></w:rPr><w:t>Inner</w:t></w:r></w:p></w:txbxContent></w:textbox></w:pict></w:r></w:p>"#;
        let st = parse_para_style(nested);
        assert_eq!(st.align, ParaAlign::Left);
        assert!(!st.bold);

        // <w:pPr><w:rPr> fallback when <w:r> is absent
        let ppr_rpr = r#"<w:document><w:body><w:p><w:pPr><w:rPr><w:b/></w:rPr></w:pPr></w:p></w:body></w:document>"#;
        let out_ppr = set_paragraph(ppr_rpr, 0, "Bold").unwrap();
        assert!(out_ppr.contains("<w:r><w:rPr><w:b/></w:rPr><w:t xml:space=\"preserve\">Bold</w:t></w:r>"));

        // append_to_paragraph preserves existing text & run formatting
        let app_para = r#"<w:document><w:body><w:p><w:r><w:rPr><w:b/></w:rPr><w:t>Name: </w:t></w:r></w:p></w:body></w:document>"#;
        let out_app = append_to_paragraph(app_para, 0, "Alice").unwrap();
        assert_eq!(inner_text_flat(&out_app), "Name: Alice");
        assert!(out_app.contains("<w:t>Name: </w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t xml:space=\"preserve\">Alice</w:t></w:r></w:p>"));
    }

    #[test]
    fn fill_font_override_and_target_inheritance() {
        // 1. merge_rpr strips theme font attrs, preserves bold/color/lang, keeps ECMA-376 order
        let base = r#"<w:rPr><w:rStyle w:val="Strong"/><w:rFonts w:asciiTheme="minorHAnsi" w:eastAsiaTheme="minorEastAsia"/><w:b/><w:color w:val="FF0000"/><w:sz w:val="24"/><w:lang w:eastAsia="zh-CN"/></w:rPr>"#;
        let custom = FillFont { custom: true, name: "宋体".into(), size: Some(10.5) };
        let merged = merge_rpr(base, &custom);
        assert!(merged.contains(r#"<w:rStyle w:val="Strong"/><w:rFonts w:ascii="宋体" w:hAnsi="宋体" w:eastAsia="宋体" w:cs="宋体"/><w:b/><w:color w:val="FF0000"/><w:sz w:val="21"/><w:szCs w:val="21"/><w:lang w:eastAsia="zh-CN"/>"#));
        assert!(!merged.contains("Theme"));

        // 2. replace_text_with_font only styles the replaced segment, leaving surrounding text untouched
        let rep_xml = r#"<w:p><w:r><w:rPr><w:b/></w:rPr><w:t>姓名：{{name}} 先生</w:t></w:r></w:p>"#;
        let (out_rep, n) = replace_text_with_font(rep_xml, "{{name}}", "张三", &custom);
        assert_eq!(n, 1);
        assert_eq!(inner_text_flat(&out_rep), "姓名：张三 先生");
        assert!(out_rep.contains(r#"<w:t xml:space="preserve">姓名：</w:t></w:r><w:r><w:rPr><w:rFonts w:ascii="宋体" w:hAnsi="宋体" w:eastAsia="宋体" w:cs="宋体"/><w:b/><w:sz w:val="21"/><w:szCs w:val="21"/></w:rPr><w:t xml:space="preserve">张三</w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve"> 先生</w:t>"#));

        // 3. Follow target format: empty table cell inherits font+size (not bold/color) from sibling cell
        let tbl = r#"<w:document><w:body><w:tbl><w:tr><w:tc><w:p><w:r><w:rPr><w:rFonts w:eastAsia="仿宋"/><w:b/><w:color w:val="0000FF"/><w:sz w:val="28"/></w:rPr><w:t>表头</w:t></w:r></w:p></w:tc><w:tc><w:p/></w:tc></w:tr></w:tbl></w:body></w:document>"#;
        let out_follow = set_table_cell_with_font(tbl, 1, 1, 2, "内容", &FillFont::default()).unwrap();
        assert!(out_follow.contains(r#"<w:rPr><w:rFonts w:eastAsia="仿宋"/><w:sz w:val="28"/></w:rPr><w:t xml:space="preserve">内容</w:t>"#));
        assert!(!out_follow.contains(r#"<w:color w:val="0000FF"/></w:rPr><w:t xml:space="preserve">内容"#));

        // 4. Follow target format: append_paragraphs inherits document body font
        let body = r#"<w:document><w:body><w:p><w:r><w:rPr><w:rFonts w:eastAsia="楷体"/><w:sz w:val="24"/></w:rPr><w:t>正文</w:t></w:r></w:p><w:sectPr/></w:body></w:document>"#;
        let out_app = append_paragraphs_with_font(body, "追加行", &FillFont::default());
        assert!(out_app.contains(r#"<w:p><w:r><w:rPr><w:rFonts w:eastAsia="楷体"/><w:sz w:val="24"/></w:rPr><w:t xml:space="preserve">追加行</w:t></w:r></w:p><w:sectPr/>"#));

        // 5. Custom font on append_paragraphs overrides inherited font
        let out_app_custom = append_paragraphs_with_font(body, "自定义行", &FillFont { custom: true, name: "微软雅黑".into(), size: None });
        assert!(out_app_custom.contains(r#"<w:rFonts w:ascii="微软雅黑" w:hAnsi="微软雅黑" w:eastAsia="微软雅黑" w:cs="微软雅黑"/><w:sz w:val="24"/>"#));
    }
}

#[cfg(test)]
mod e2e {
    use super::*;
    use crate::model::{FillKind, Mapping};
    fn m(kind: FillKind, target: &str, value: &str) -> Mapping {
        Mapping { enabled: true, kind, target: target.into(), value: value.into(), rule: String::new(), source_lines: vec![] }
    }
    /// PDFT_SAMPLE_DIR/template.docx
    #[test]
    #[ignore]
    fn fill_word_and_excel() {
        let dir = std::env::var("PDFT_SAMPLE_DIR").unwrap();
        let src = std::path::PathBuf::from(format!("{dir}/template.docx"));
        let doc = load(&src).unwrap();
        println!("placeholders={:?} tables={}", doc.placeholders, doc.table_count());
        let maps = vec![
            m(FillKind::WordReplace, "{{发票号码}}", "No.20261127001"),
            m(FillKind::WordReplace, "【客户名】", "山田太郎 & <ACME>"),
            m(FillKind::WordReplace, "${日期}", "2026年11月27日"),
            m(FillKind::WordTable, "1,2,2", "¥ 2,469.00"),
            m(FillKind::WordAppend, "", "备注第一行\n第二行"),
            m(FillKind::WordTable, "1,9,9", "x"),
        ];
        let out = std::path::PathBuf::from(format!("{dir}/filled.docx"));
        for l in fill(&src, &out, &maps).unwrap() {
            println!("{l}");
        }
        let d2 = load(&out).unwrap();
        println!("after placeholders={:?}", d2.placeholders);
        for b in &d2.blocks {
            match b {
                Block::Para { text: t, .. } => println!("P: {t}"),
                Block::Table(rows) => println!("T: {rows:?}"),
            }
        }
        assert!(d2.placeholders.is_empty());
        assert_eq!(d2.table_cell(1, 2, 2).as_deref(), Some("¥ 2,469.00"));

        // Excel
        let xsrc = std::path::PathBuf::from(format!("{dir}/template.xlsx"));
        let mut book = umya_spreadsheet::new_file();
        book.new_sheet("明细 2").unwrap();
        book.get_sheet_mut(&0).unwrap().get_cell_mut("A1").set_value_string("发票号");
        umya_spreadsheet::writer::xlsx::write(&book, &xsrc).unwrap();
        let xm = vec![
            m(FillKind::ExcelCell, "B1", "20261127001"),
            m(FillKind::ExcelCell, "B2", "1,234.50"),
            m(FillKind::ExcelCell, "B3", "00123"),
            m(FillKind::ExcelCell, "'明细 2'!C5", "ノートパソコン"),
            m(FillKind::ExcelCell, "不存在!A1", "x"),
        ];
        let xout = std::path::PathBuf::from(format!("{dir}/filled.xlsx"));
        for l in crate::xlsx::fill(&xsrc, &xout, &xm, 0, true, &FillFont::default()).unwrap() {
            println!("{l}");
        }
        let x = crate::xlsx::load(&xout).unwrap();
        for (s, c, r) in [(0, 2, 1), (0, 2, 2), (0, 2, 3), (1, 3, 5), (0, 1, 1)] {
            println!("{}!{}{} = {:?}", x.sheets[s], crate::model::col_letter(c), r, x.value(s, c, r));
        }
        assert_eq!(x.value(1, 3, 5), "ノートパソコン");
        assert_eq!(x.value(0, 2, 3), "00123");
    }
}
