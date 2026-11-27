//! Word (.docx) preview and fill. Edits OOXML directly to keep formatting.
use crate::i18n::{tr, trf};
use crate::model::{FillKind, Mapping, TextLine, TextSource, parse_table_target};
use regex::Regex;
use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::LazyLock;
use zip::write::SimpleFileOptions;

static WT_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<w:t(\s[^>]*)?>(.*?)</w:t>").unwrap());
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
    if xml.as_bytes()[gt - 1] == b'/' {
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
                if xml.as_bytes()[g - 1] != b'/' {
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
    for cap in WT_RE.captures_iter(xml) {
        s.push_str(&xml_unescape(cap.get(2).map(|m| m.as_str()).unwrap_or("")));
    }
    s
}

fn body_range(xml: &str) -> (usize, usize) {
    let s = find_open(xml, "w:body", 0, xml.len()).map(|i| i + xml[i..].find('>').unwrap_or(0) + 1).unwrap_or(0);
    let e = xml.rfind("</w:body>").unwrap_or(xml.len());
    (s, e)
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

pub fn parse_para_style(p_xml: &str) -> ParaStyle {
    let mut style = ParaStyle::default();
    let p_pr = sub_element(p_xml, "w:pPr", 0, p_xml.len()).unwrap_or("");
    if !p_pr.is_empty() {
        if let Some(jc_s) = find_open(p_pr, "w:jc", 0, p_pr.len()) {
            let jc_e = element_end(p_pr, "w:jc", jc_s).min(p_pr.len());
            match attr_val(&p_pr[jc_s..jc_e], "w:val") {
                Some("center") => style.align = ParaAlign::Center,
                Some("right" | "end") => style.align = ParaAlign::Right,
                _ => {}
            }
        }
        if let Some(ps_s) = find_open(p_pr, "w:pStyle", 0, p_pr.len()) {
            let ps_e = element_end(p_pr, "w:pStyle", ps_s).min(p_pr.len());
            if let Some(v) = attr_val(&p_pr[ps_s..ps_e], "w:val") {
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
        }
        if let Some(rpr) = sub_element(p_pr, "w:rPr", 0, p_pr.len()) {
            apply_rpr(rpr, &mut style);
        }
    }
    let after_ppr = find_open(p_xml, "w:pPr", 0, p_xml.len())
        .map(|s| element_end(p_xml, "w:pPr", s).min(p_xml.len()))
        .unwrap_or(0);
    if let Some(r_xml) = sub_element(p_xml, "w:r", after_ppr, p_xml.len())
        && let Some(rpr) = sub_element(r_xml, "w:rPr", 0, r_xml.len())
    {
        apply_rpr(rpr, &mut style);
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
        edited_paras: BTreeSet::new(),
        edited_cells: BTreeSet::new(),
        document_xml,
    };
    doc.refresh_derived();
    Ok(doc)
}

impl WordDoc {
    fn refresh_derived(&mut self) {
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
        let Some(Block::Table(rows)) = self.blocks.get_mut(block_idx) else { return };
        let Some(cell) = rows.get_mut(r.saturating_sub(1)).and_then(|row| row.get_mut(c.saturating_sub(1))) else {
            return;
        };
        *cell = new_text;
        let same = match self.orig_blocks.get(block_idx) {
            Some(Block::Table(orig_rows)) => orig_rows
                .get(r.saturating_sub(1))
                .and_then(|row| row.get(c.saturating_sub(1)))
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
        self.refresh_derived();
        true
    }

    pub fn revert_edits(&mut self) {
        self.blocks = self.orig_blocks.clone();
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
            let mut k = 0;
            for b in self.blocks.iter().take(self.orig_block_count) {
                if let Block::Table(rows) = b {
                    k += 1;
                    if k == t
                        && let Some(val) = rows.get(r - 1).and_then(|row| row.get(c - 1))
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
        let mut k = 0;
        for b in &self.blocks {
            if let Block::Table(rows) = b {
                k += 1;
                if k == t {
                    return rows.get(r - 1)?.get(c - 1).cloned();
                }
            }
        }
        None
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
            FillKind::WordAppend => Some(tr("（文末）").into()),
            FillKind::ExcelCell => None,
        }
    }
    #[allow(dead_code)]
    pub fn document_len(&self) -> usize {
        self.document_xml.len()
    }
}

/// Concatenated w:t text, paragraphs separated by \0 (no cross-paragraph matches)
fn plain_with_separators(xml: &str) -> String {
    let mut s = String::new();
    let mut last = 0;
    for cap in WT_RE.captures_iter(xml) {
        let m = cap.get(0).unwrap();
        if xml[last..m.start()].contains("</w:p>") {
            s.push('\0');
        }
        s.push_str(&xml_unescape(cap.get(2).map(|m| m.as_str()).unwrap_or("")));
        last = m.end();
    }
    s
}

// ---------- Write ----------

/// Replace text across runs; returns (new xml, count)
pub fn replace_text(xml: &str, find: &str, value: &str) -> (String, usize) {
    if find.is_empty() {
        return (xml.to_string(), 0);
    }
    struct Node {
        start: usize,
        end: usize,
        text: String,
        sep_before: bool,
        modified: bool,
    }
    let mut nodes: Vec<Node> = Vec::new();
    let mut last = 0;
    for cap in WT_RE.captures_iter(xml) {
        let m = cap.get(0).unwrap();
        nodes.push(Node {
            start: m.start(),
            end: m.end(),
            text: xml_unescape(cap.get(2).map(|m| m.as_str()).unwrap_or("")),
            sep_before: xml[last..m.start()].contains("</w:p>"),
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
        let head = nodes[i].text[..s - offs[i]].to_string();
        let tail = nodes[j].text[e - offs[j]..].to_string();
        if i == j {
            nodes[i].text = format!("{head}{value}{tail}");
        } else {
            nodes[i].text = format!("{head}{value}");
            for k in i + 1..j {
                nodes[k].text.clear();
                nodes[k].modified = true;
            }
            nodes[j].text = tail;
            nodes[j].modified = true;
        }
        nodes[i].modified = true;
        count += 1;
        search_from = s + value.len();
    }
    if count == 0 {
        return (xml.to_string(), 0);
    }
    let mut out = String::with_capacity(xml.len() + 64);
    let mut pos = 0;
    for n in &nodes {
        out.push_str(&xml[pos..n.start]);
        if n.modified {
            out.push_str("<w:t xml:space=\"preserve\">");
            out.push_str(&run_text_markup(&n.text));
            out.push_str("</w:t>");
        } else {
            out.push_str(&xml[n.start..n.end]);
        }
        pos = n.end;
    }
    out.push_str(&xml[pos..]);
    (out, count)
}

fn sub_element<'a>(xml: &'a str, tag: &str, from: usize, to: usize) -> Option<&'a str> {
    let s = find_open(xml, tag, from, to)?;
    let e = element_end(xml, tag, s).min(to);
    Some(&xml[s..e])
}

/// Set table cell text (1-based table/row/col), keeping cell/paragraph/font formatting
pub fn set_table_cell(xml: &str, t: usize, r: usize, c: usize, value: &str) -> Result<String, String> {
    let tables: Vec<(usize, usize)> =
        blocks_ranges(xml).into_iter().filter(|b| b.0).map(|b| (b.1, b.2)).collect();
    let &(ts, te) = tables.get(t - 1).ok_or(trf("文档中没有第 {} 个表格", &[&t]))?;
    let rows = table_cells(xml, ts, te);
    let row = rows.get(r - 1).ok_or(trf("表格 {} 没有第 {} 行", &[&t, &r]))?;
    let &(cs, ce) = row.get(c - 1).ok_or(trf("表格 {} 第 {} 行没有第 {} 列", &[&t, &r, &c]))?;
    let start_tag_end = cs + xml[cs..].find('>').unwrap_or(0) + 1;
    let tc_pr = sub_element(xml, "w:tcPr", cs, ce).unwrap_or("");
    let (mut p_pr, mut r_pr) = ("", "");
    if let Some(ps) = find_open(xml, "w:p", start_tag_end, ce) {
        let pe = element_end(xml, "w:p", ps).min(ce);
        p_pr = sub_element(xml, "w:pPr", ps, pe).unwrap_or("");
        let after_ppr = find_open(xml, "w:pPr", ps, pe)
            .map(|s| element_end(xml, "w:pPr", s))
            .unwrap_or(ps + 4);
        if let Some(rs) = find_open(xml, "w:r", after_ppr, pe) {
            let re = element_end(xml, "w:r", rs).min(pe);
            r_pr = sub_element(xml, "w:rPr", rs, re).unwrap_or("");
        }
    }
    let new_cell = format!(
        "{}{}<w:p>{}<w:r>{}<w:t xml:space=\"preserve\">{}</w:t></w:r></w:p></w:tc>",
        &xml[cs..start_tag_end],
        tc_pr,
        p_pr,
        r_pr,
        run_text_markup(value)
    );
    Ok(format!("{}{}{}", &xml[..cs], new_cell, &xml[ce..]))
}

/// Replace paragraph text (0-based top-level body block index), keeping paragraph and first-run formatting
pub fn set_paragraph(xml: &str, block_idx: usize, value: &str) -> Result<String, String> {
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
        let inner_start = gt + 1;
        let p_pr = sub_element(xml, "w:pPr", inner_start, pe).unwrap_or("");
        let after_ppr = find_open(xml, "w:pPr", inner_start, pe)
            .map(|s| element_end(xml, "w:pPr", s).min(pe))
            .unwrap_or(inner_start);
        let r_pr = if let Some(rs) = find_open(xml, "w:r", after_ppr, pe) {
            let re = element_end(xml, "w:r", rs).min(pe);
            sub_element(xml, "w:rPr", rs, re).unwrap_or("")
        } else {
            ""
        };
        (xml[ps..=gt].to_string(), p_pr, r_pr)
    };
    let new_para = if value.is_empty() {
        format!("{open_tag}{p_pr}</w:p>")
    } else {
        format!(
            "{open_tag}{p_pr}<w:r>{r_pr}<w:t xml:space=\"preserve\">{}</w:t></w:r></w:p>",
            run_text_markup(value)
        )
    };
    Ok(format!("{}{}{}", &xml[..ps], new_para, &xml[pe..]))
}

pub fn append_paragraphs(xml: &str, value: &str) -> String {
    let (_, be) = body_range(xml);
    let mut insert_at = be;
    if let Some(sp) = xml[..be].rfind("<w:sectPr") {
        let se = element_end(xml, "w:sectPr", sp);
        if xml[se..be].trim().is_empty() {
            insert_at = sp;
        }
    }
    let mut paras = String::new();
    for line in value.replace("\r\n", "\n").split('\n') {
        paras.push_str("<w:p><w:r><w:t xml:space=\"preserve\">");
        paras.push_str(&run_text_markup(line));
        paras.push_str("</w:t></w:r></w:p>");
    }
    format!("{}{}{}", &xml[..insert_at], paras, &xml[insert_at..])
}

/// Write mappings into Word at out_path. Returns a result note per mapping.
#[allow(dead_code)]
pub fn fill(src: &Path, out_path: &Path, mappings: &[Mapping]) -> Result<Vec<String>, String> {
    fill_with_edits(src, out_path, mappings, None)
}

/// Write direct inline edits and mappings into Word at out_path. Returns a result note per action/mapping.
pub fn fill_with_edits(
    src: &Path,
    out_path: &Path,
    mappings: &[Mapping],
    edits: Option<&DirectEdits>,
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
    // Tables first (rely on original structure), then replacements, then appends
    let mut order: Vec<&Mapping> = mappings.iter().filter(|m| m.enabled).collect();
    order.sort_by_key(|m| match m.kind {
        FillKind::WordTable => 0,
        FillKind::WordReplace => 1,
        _ => 2,
    });
    for m in order {
        match m.kind {
            FillKind::WordReplace => {
                let mut total = 0;
                for (_, x) in contents.iter_mut() {
                    let (nx, n) = replace_text(x, &m.target, &m.value);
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
                    match set_table_cell(x, t, r, c, &m.value) {
                        Ok(nx) => {
                            *x = nx;
                            report.push(trf("✔ 表格{} 第{}行第{}列", &[&t, &r, &c]));
                        }
                        Err(e) => report.push(format!("✘ {e}")),
                    }
                }
            }
            FillKind::WordAppend => {
                if let Some((_, x)) = contents.iter_mut().find(|(n, _)| n == "word/document.xml") {
                    *x = append_paragraphs(x, &m.value);
                    report.push(tr("✔ 文末追加 1 条").to_string());
                }
            }
            FillKind::ExcelCell => report.push(tr("✘ Excel 映射不能写入 Word").into()),
        }
    }
    write_zip_with(&mut zip, out_path, &contents)?;
    Ok(report)
}

fn write_zip_with(
    zip: &mut zip::ZipArchive<std::fs::File>,
    out_path: &Path,
    replaced: &[(String, String)],
) -> Result<(), String> {
    let tmp = out_path.with_extension("pdft-tmp");
    {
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
    }
    replace_file(&tmp, out_path)
}

pub fn replace_file(tmp: &Path, out_path: &Path) -> Result<(), String> {
    if out_path.exists() {
        std::fs::remove_file(out_path).map_err(|e| {
            let _ = std::fs::remove_file(tmp);
            trf("无法覆盖目标文件（是否正在被 Word/Excel 打开？）：{}", &[&e])
        })?;
    }
    std::fs::rename(tmp, out_path).map_err(|e| trf("保存失败：{}", &[&e]))
}

/// Export text to a new Word document
pub fn export_new(path: &Path, lines: &[(usize, &TextLine)]) -> Result<(), String> {
    let mut body = String::new();
    let mut last_page = usize::MAX;
    for (page, l) in lines {
        if *page != last_page {
            last_page = *page;
            body.push_str(&format!(
                "<w:p><w:pPr><w:spacing w:before=\"200\"/></w:pPr><w:r><w:rPr><w:b/><w:color w:val=\"4F6BED\"/></w:rPr><w:t>{}</w:t></w:r></w:p>",
                trf("第 {} 页", &[&(page + 1)])
            ));
        }
        let mark = if l.source == TextSource::Ocr { "<w:rPr><w:color w:val=\"444444\"/></w:rPr>" } else { "" };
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
    let tmp = path.with_extension("pdft-tmp");
    {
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
            &[Mapping { enabled: true, kind: FillKind::WordReplace, target: "{{who}}".into(), value: "World".into(), rule: String::new() }],
            Some(&edits),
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
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod e2e {
    use super::*;
    use crate::model::{FillKind, Mapping};
    fn m(kind: FillKind, target: &str, value: &str) -> Mapping {
        Mapping { enabled: true, kind, target: target.into(), value: value.into(), rule: String::new() }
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
        for l in crate::xlsx::fill(&xsrc, &xout, &xm, 0, true).unwrap() {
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
