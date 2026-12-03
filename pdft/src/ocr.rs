//! Built-in Windows OCR (Windows.Media.Ocr); no extra models needed.
use crate::model::{NormRect, TextLine, TextSource};
use windows::{
    Globalization::Language,
    Graphics::Imaging::{BitmapAlphaMode, BitmapBufferAccessMode, BitmapPixelFormat, SoftwareBitmap},
    Media::Ocr::{OcrEngine, OcrResult},
    Win32::System::WinRT::IMemoryBufferByteAccess,
    core::{HSTRING, Interface},
};
use crate::i18n::{tr, trf};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::OnceLock;

/// Init WinRT on this thread (MTA). Safe to call repeatedly.
pub fn init_thread() {
    unsafe {
        let _ = windows::Win32::System::WinRT::RoInitialize(
            windows::Win32::System::WinRT::RO_INIT_MULTITHREADED,
        );
    }
}

/// Installed OCR languages (tag, display name)
pub fn available_languages() -> Vec<(String, String)> {
    let mut out = Vec::new();
    if let Ok(list) = OcrEngine::AvailableRecognizerLanguages() {
        if let Ok(n) = list.Size() {
            for i in 0..n {
                if let Ok(lang) = list.GetAt(i) {
                    let tag = lang.LanguageTag().map(|s| s.to_string()).unwrap_or_default();
                    let name = lang.DisplayName().map(|s| s.to_string()).unwrap_or_default();
                    out.push((tag, name));
                }
            }
        }
    }
    out
}

pub fn max_image_dimension() -> u32 {
    static MAX: OnceLock<u32> = OnceLock::new();
    *MAX.get_or_init(|| OcrEngine::MaxImageDimension().unwrap_or(2600).max(1000))
}

thread_local! {
    /// Installed languages, queried once per OCR thread instead of once per page
    static LANGS: RefCell<Option<Vec<(String, String)>>> = const { RefCell::new(None) };
    /// Engines are reusable; creating one per page per language is wasted work
    static ENGINES: RefCell<HashMap<String, Option<OcrEngine>>> = RefCell::new(HashMap::new());
}

fn installed_languages() -> Vec<(String, String)> {
    LANGS.with(|c| c.borrow_mut().get_or_insert_with(available_languages).clone())
}

fn engine_for(tag: &str) -> Option<OcrEngine> {
    ENGINES.with(|m| {
        m.borrow_mut()
            .entry(tag.to_string())
            .or_insert_with(|| {
                let lang = Language::CreateLanguage(&HSTRING::from(tag)).ok()?;
                if !OcrEngine::IsLanguageSupported(&lang).unwrap_or(false) {
                    return None;
                }
                OcrEngine::TryCreateFromLanguage(&lang).ok()
            })
            .clone()
    })
}

/// Find an installed language tag matching a prefix (e.g. "zh-Hans" -> "zh-Hans-CN")
fn resolve_tag(prefix: &str, installed: &[(String, String)]) -> Option<String> {
    let p = prefix.to_ascii_lowercase();
    installed
        .iter()
        .find(|(t, _)| t.to_ascii_lowercase().starts_with(&p))
        .map(|(t, _)| t.clone())
}

/// A page image ready for recognition
pub type Bitmap = SoftwareBitmap;

/// A `w`×`h` BGRA bitmap for OCR whose pixels are written by `fill(bytes, stride)` straight into
/// its own buffer, so the page image exists once instead of being copied through intermediate buffers.
/// The bitmap is built once per page and shared by every recognizer run on that page.
pub fn new_bitmap(
    w: u32,
    h: u32,
    fill: impl FnOnce(&mut [u8], usize) -> Result<(), String>,
) -> Result<SoftwareBitmap, String> {
    let err = |e: windows::core::Error| e.to_string();
    let bmp = SoftwareBitmap::CreateWithAlpha(BitmapPixelFormat::Bgra8, w as i32, h as i32, BitmapAlphaMode::Premultiplied)
        .map_err(err)?;
    {
        let buf = bmp.LockBuffer(BitmapBufferAccessMode::Write).map_err(err)?;
        let plane = buf.GetPlaneDescription(0).map_err(err)?;
        let reference = buf.CreateReference().map_err(err)?;
        let access: IMemoryBufferByteAccess = reference.cast().map_err(err)?;
        let (mut data, mut cap) = (std::ptr::null_mut(), 0u32);
        // SAFETY: the buffer stays valid while `reference` and the lock are held (until the end of this block).
        unsafe { access.GetBuffer(&mut data, &mut cap) }.map_err(err)?;
        if data.is_null() {
            return Err("OCR bitmap buffer unavailable".into());
        }
        let bytes = unsafe { std::slice::from_raw_parts_mut(data, cap as usize) };
        let start = (plane.StartIndex.max(0) as usize).min(bytes.len());
        let res = fill(&mut bytes[start..], plane.Stride.max(0) as usize);
        // Unlock before recognition reads the bitmap
        let _ = reference.Close();
        let _ = buf.Close();
        res?;
    }
    Ok(bmp)
}

fn is_cjk(c: char) -> bool {
    matches!(c as u32,
        0x3000..=0x303F | 0x3040..=0x30FF | 0x31F0..=0x31FF | 0x3400..=0x4DBF |
        0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF | 0xAC00..=0xD7AF)
}

/// Windows OCR puts spaces between CJK chars; remove them.
#[cfg(test)]
#[test]
fn tidy_numbers() {
    assert_eq!(tidy_ocr_text("1,234 · 50"), "1,234.50");
    assert_eq!(tidy_ocr_text("2026年1 1月27日"), "2026年11月27日");
    assert_eq!(tidy_ocr_text("lnvoice 1 , 234"), "Invoice 1,234");
}

pub fn tidy_cjk_spaces(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    for (i, &c) in chars.iter().enumerate() {
        if c == ' ' {
            let prev = out.chars().last();
            let next = chars[i + 1..].iter().find(|c| **c != ' ').copied();
            if let (Some(p), Some(n)) = (prev, next) {
                if is_cjk(p) || is_cjk(n) {
                    // No space between CJK and CJK/punctuation/digits
                    if (is_cjk(p) && is_cjk(n)) || is_cjk(p) && !n.is_ascii_alphabetic() || is_cjk(n) && !p.is_ascii_alphabetic() {
                        continue;
                    }
                }
            }
            if out.ends_with(' ') {
                continue;
            }
        }
        out.push(c);
    }
    out.trim().to_string()
}

fn result_to_lines(res: &OcrResult, w: u32, h: u32) -> Vec<TextLine> {
    let mut out = Vec::new();
    let Ok(lines) = res.Lines() else { return out };
    let n = lines.Size().unwrap_or(0);
    for i in 0..n {
        let Ok(line) = lines.GetAt(i) else { continue };
        let text = tidy_ocr_text(&tidy_cjk_spaces(&line.Text().map(|s| s.to_string()).unwrap_or_default()));
        if text.is_empty() {
            continue;
        }
        let mut rect: Option<NormRect> = None;
        if let Ok(words) = line.Words() {
            for j in 0..words.Size().unwrap_or(0) {
                if let Ok(word) = words.GetAt(j) {
                    if let Ok(r) = word.BoundingRect() {
                        let wr = NormRect {
                            x0: r.X / w as f32,
                            y0: r.Y / h as f32,
                            x1: (r.X + r.Width) / w as f32,
                            y1: (r.Y + r.Height) / h as f32,
                        };
                        rect = Some(match rect {
                            Some(a) => a.union(&wr),
                            None => wr,
                        });
                    }
                }
            }
        }
        out.push(TextLine {
            text,
            rect: rect.unwrap_or_default(),
            source: TextSource::Ocr,
        });
    }
    out
}

fn kana_ratio(lines: &[TextLine]) -> f32 {
    let mut total = 0usize;
    let mut kana = 0usize;
    for l in lines {
        for c in l.text.chars() {
            if c.is_whitespace() {
                continue;
            }
            total += 1;
            if matches!(c as u32, 0x3040..=0x30FF) {
                kana += 1;
            }
        }
    }
    if total == 0 { 0.0 } else { kana as f32 / total as f32 }
}

fn kana_count(s: &str) -> usize {
    s.chars().filter(|c| matches!(*c as u32, 0x3041..=0x3096 | 0x30A1..=0x30FA | 0x30FC)).count()
}

fn overlap(a: &NormRect, b: &NormRect) -> f32 {
    let w = (a.x1.min(b.x1) - a.x0.max(b.x0)).max(0.0);
    let h = (a.y1.min(b.y1) - a.y0.max(b.y0)).max(0.0);
    let area = |r: &NormRect| ((r.x1 - r.x0) * (r.y1 - r.y0)).max(1e-9);
    w * h / area(a).min(area(b))
}

/// Base on Chinese result; swap in overlapping Japanese lines with kana and add Japanese-only lines.
fn merge_zh_ja(zh: Vec<TextLine>, ja: Vec<TextLine>) -> Vec<TextLine> {
    let mut used = vec![false; ja.len()];
    let mut out = Vec::with_capacity(zh.len());
    for z in zh {
        let best = ja
            .iter()
            .enumerate()
            .filter(|(i, _)| !used[*i])
            .map(|(i, j)| (i, overlap(&z.rect, &j.rect)))
            .filter(|(_, o)| *o > 0.5)
            .max_by(|a, b| a.1.total_cmp(&b.1));
        match best {
            Some((i, _)) => {
                used[i] = true;
                let j = &ja[i];
                let jk = kana_count(&j.text);
                if jk > 0 && jk * 10 >= j.text.chars().filter(|c| !c.is_whitespace()).count() {
                    out.push(j.clone());
                } else {
                    out.push(z);
                }
            }
            None => out.push(z),
        }
    }
    for (i, j) in ja.into_iter().enumerate() {
        if !used[i] && kana_count(&j.text) > 0 && !out.iter().any(|o| overlap(&o.rect, &j.rect) > 0.3) {
            out.push(j);
        }
    }
    out.sort_by(|a, b| a.rect.y0.total_cmp(&b.rect.y0).then_with(|| a.rect.x0.total_cmp(&b.rect.x0)));
    let mut sorted = Vec::with_capacity(out.len());
    let mut row_start = 0usize;
    while row_start < out.len() {
        let mut row_y0 = out[row_start].rect.y0;
        let mut row_h = (out[row_start].rect.y1 - row_y0).max(0.0);
        let mut row_end = row_start + 1;
        while row_end < out.len() {
            let next = &out[row_end];
            let next_h = (next.rect.y1 - next.rect.y0).max(0.0);
            let tol = row_h.min(next_h) * 0.5;
            if (next.rect.y0 - row_y0).abs() < tol {
                row_h = row_h.min(next_h);
                row_y0 = row_y0.min(next.rect.y0);
                row_end += 1;
            } else {
                break;
            }
        }
        out[row_start..row_end].sort_by(|a, b| a.rect.x0.total_cmp(&b.rect.x0));
        sorted.extend_from_slice(&out[row_start..row_end]);
        row_start = row_end;
    }
    sorted
}

/// Fix common OCR digit/Latin errors
fn tidy_ocr_text(s: &str) -> String {
    use std::sync::LazyLock;
    static THOUSANDS: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(\d) ?[,，] ?(\d{3})\b").unwrap());
    static DECIMAL: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(\d) ?[.．·・] ?(\d)").unwrap());
    static DATE: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"(\d) (\d{1,3}[年月日時分秒号号])").unwrap());
    static LN: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"\bln([a-z]{2,})").unwrap());
    let s = THOUSANDS.replace_all(s, "$1,$2");
    let s = THOUSANDS.replace_all(&s, "$1,$2");
    let s = DECIMAL.replace_all(&s, "$1.$2");
    let s = DATE.replace_all(&s, "$1$2");
    LN.replace_all(&s, "In$1").into_owned()
}

/// Recognize an opaque BGRA bitmap made by [`new_bitmap`].
/// `lang` = "auto" picks Chinese or Japanese.
pub fn ocr_bitmap(bmp: &SoftwareBitmap, lang: &str) -> Result<(Vec<TextLine>, String), String> {
    let installed = installed_languages();
    if installed.is_empty() {
        return Err(tr("系统未安装任何 OCR 语言包（设置 → 时间和语言 → 语言 → 添加语言并勾选“光学字符识别”）").into());
    }
    let w = bmp.PixelWidth().map_err(|e| e.to_string())?.max(1) as u32;
    let h = bmp.PixelHeight().map_err(|e| e.to_string())?.max(1) as u32;
    let run = |tag: &str| -> Option<Vec<TextLine>> {
        let res = engine_for(tag)?.RecognizeAsync(bmp).ok()?.join().ok()?;
        Some(result_to_lines(&res, w, h))
    };

    if lang != "auto" {
        let tag = resolve_tag(lang, &installed).unwrap_or_else(|| lang.to_string());
        return run(&tag)
            .map(|l| (l, tag.clone()))
            .ok_or_else(|| trf("无法使用 OCR 语言 {}，请确认已安装该语言的 OCR 组件", &[&tag]));
    }

    // Auto: prefer Chinese, switch to Japanese if kana found; else system language
    let zh = resolve_tag("zh-Hans", &installed).or_else(|| resolve_tag("zh", &installed));
    let ja = resolve_tag("ja", &installed);
    let en = resolve_tag("en", &installed);

    if let Some(ja_tag) = &ja {
        // Start both recognizers before waiting on either: they run concurrently on the WinRT pool
        let ja_op = engine_for(ja_tag).and_then(|e| e.RecognizeAsync(bmp).ok());
        let zh_op = zh.as_deref().and_then(engine_for).and_then(|e| e.RecognizeAsync(bmp).ok());
        let ja_lines = ja_op.and_then(|op| op.join().ok()).map(|r| result_to_lines(&r, w, h));
        let zh_lines = zh_op.and_then(|op| op.join().ok()).map(|r| result_to_lines(&r, w, h));
        match (zh_lines, ja_lines) {
            (None, Some(ja_lines)) => return Ok((ja_lines, ja_tag.clone())),
            (Some(zh_lines), Some(ja_lines)) if kana_ratio(&ja_lines) > 0.0 => {
                // Mixed CJK: pick per line (kana lines from Japanese, rest from Chinese)
                let merged = merge_zh_ja(zh_lines, ja_lines);
                let tag = format!("{}+{}", zh.as_deref().unwrap_or("zh"), ja_tag);
                return Ok((merged, tag));
            }
            (Some(zh_lines), _) => return Ok((zh_lines, zh.clone().unwrap_or_default())),
            (None, None) => {}
        }
    }
    if let Some(zh_tag) = &zh {
        if let Some(lines) = run(zh_tag) {
            return Ok((lines, zh_tag.clone()));
        }
    }
    if let Some(en_tag) = &en {
        if let Some(lines) = run(en_tag) {
            return Ok((lines, en_tag.clone()));
        }
    }
    let engine = OcrEngine::TryCreateFromUserProfileLanguages().map_err(|e| e.to_string())?;
    let res = engine.RecognizeAsync(bmp).and_then(|op| op.join()).map_err(|e| e.to_string())?;
    Ok((result_to_lines(&res, w, h), "user".into()))
}

#[cfg(test)]
#[test]
fn merge_staggered_rows_total_order() {
    let line = |text: &str, x0: f32, y0: f32| TextLine {
        text: text.into(),
        rect: NormRect { x0, y0, x1: x0 + 0.1, y1: y0 + 0.1 },
        source: TextSource::Ocr,
    };
    let zh = vec![
        line("甲", 0.5, 0.10),
        line("乙", 0.1, 0.14),
        line("丙", 0.8, 0.18),
        line("丁", 0.2, 0.40),
    ];
    let merged = merge_zh_ja(zh, vec![]);
    assert_eq!(merged.len(), 4);
    assert_eq!(merged[3].text, "丁");
}
