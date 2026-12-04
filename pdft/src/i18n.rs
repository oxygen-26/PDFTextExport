//! UI localization (Simplified Chinese / English / Japanese)
//!
//! Source strings are written in Chinese: `tr("打开 PDF")`, `trf("第 {} 页", &[&n])`.
//! The Chinese text is the lookup key; shown as-is when no translation exists.
//! `trf` placeholders: `{}` takes args in order, `{0}` `{1}` by index (allows reordering), `{{` `}}` are literal braces.
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt::Display;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Lang {
    Zh,
    En,
    Ja,
}

impl Lang {
    pub const ALL: [Lang; 3] = [Lang::Zh, Lang::En, Lang::Ja];

    /// Language's own name (independent of UI language)
    pub fn native_name(self) -> &'static str {
        match self {
            Lang::Zh => "简体中文",
            Lang::En => "English",
            Lang::Ja => "日本語",
        }
    }
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

pub fn set(lang: Lang) {
    CURRENT.store(lang as u8, Ordering::Relaxed);
}

pub fn current() -> Lang {
    match CURRENT.load(Ordering::Relaxed) {
        1 => Lang::En,
        2 => Lang::Ja,
        _ => Lang::Zh,
    }
}

/// Pick from Windows display language: Chinese -> zh, Japanese -> ja, else English
pub fn system_lang() -> Lang {
    let id = unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() };
    match id & 0x3FF {
        0x04 => Lang::Zh,
        0x11 => Lang::Ja,
        _ => Lang::En,
    }
}

static INDEX: LazyLock<HashMap<&'static str, usize>> =
    LazyLock::new(|| TABLE.iter().enumerate().map(|(i, row)| (row[0], i)).collect());

/// Translate fixed text
pub fn tr(zh: &'static str) -> &'static str {
    let lang = current();
    if lang == Lang::Zh {
        return zh;
    }
    match INDEX.get(zh) {
        Some(&i) => TABLE[i][lang as usize],
        None => zh,
    }
}

/// Translate and fill in args
pub fn trf(zh: &'static str, args: &[&dyn Display]) -> String {
    format_with(tr(zh), args)
}

fn format_with(pattern: &str, args: &[&dyn Display]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(pattern.len() + 16);
    let mut next = 0;
    let mut chars = pattern.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match c {
            '{' if chars.peek().map(|&(_, n)| n) == Some('{') => {
                chars.next();
                out.push('{');
            }
            '}' if chars.peek().map(|&(_, n)| n) == Some('}') => {
                chars.next();
                out.push('}');
            }
            '{' => {
                let rest = &pattern[i + 1..];
                let Some(end) = rest.find('}') else {
                    out.push_str(&pattern[i..]);
                    break;
                };
                let inner = &rest[..end];
                let idx = if inner.is_empty() {
                    next += 1;
                    Some(next - 1)
                } else {
                    inner.parse::<usize>().ok()
                };
                match idx.and_then(|k| args.get(k)) {
                    Some(a) => {
                        let _ = write!(out, "{a}");
                    }
                    None => out.push_str(&pattern[i..i + end + 2]),
                }
                for _ in 0..rest[..=end].chars().count() {
                    chars.next();
                }
            }
            _ => out.push(c),
        }
    }
    out
}

/// [Chinese source, English, Japanese]
static TABLE: &[[&str; 3]] = &[
    // ---- Top bar / settings
    ["打开 PDF", "Open PDF", "PDF を開く"],
    ["打开 Word / Excel", "Open Word / Excel", "Word / Excel を開く"],
    ["系统未安装 OCR 语言包", "No OCR language pack installed", "OCR 言語パック未導入"],
    ["设置", "Settings", "設定"],
    ["常规", "General", "一般"],
    ["界面语言", "Language", "表示言語"],
    ["跟随系统", "System", "システム"],
    ["模式", "Mode", "モード"],
    ["识别语言", "Language", "認識言語"],
    ["清晰度", "Resolution", "解像度"],
    ["Excel：数字按数值写入", "Excel: write numbers as numeric values", "Excel：数値として書き込む"],
    ["最小化", "Minimize", "最小化"],
    ["最大化", "Maximize", "最大化"],
    ["向下还原", "Restore down", "元に戻す"],
    // ---- Page list
    ["第 {} 页", "Page {}", "{} ページ"],
    ["OCR · {} 行", "OCR · {} lines", "OCR · {} 行"],
    ["无文字", "No text", "文字なし"],
    ["{} 行", "{} lines", "{} 行"],
    // ---- Extracted text
    ["本页", "This page", "このページ"],
    ["全部页", "All pages", "全ページ"],
    ["清空", "Clear", "クリア"],
    ["正则", "Regex", "正規表現"],
    ["区分大小写", "Match case", "大文字/小文字を区別"],
    ["仅取匹配", "Matches only", "一致部分のみ"],
    ["取消选择", "Deselect", "選択解除"],
    ["全选", "Select all", "すべて選択"],
    ["复制全部", "Copy all", "すべてコピー"],
    ["复制选中", "Copy selected", "選択をコピー"],
    ["已选文字", "Selected text", "選択中のテキスト"],
    ["{} 行 · {} 字", "{} lines · {} chars", "{} 行 · {} 文字"],
    ["输入或编辑选中的文字…", "Edit selected text…", "選択したテキストを編集…"],
    ["还原为提取原文", "Revert to extracted text", "抽出テキストに戻す"],
    ["编辑选中文字", "Edit selected text", "選択テキストを編集"],
    ["将填入：{}", "Will fill: {}", "入力予定：{}"],
    ["（已编辑）", "(edited)", "（編集済み）"],
    ["原文：{}", "Original: {}", "元のテキスト：{}"],
    ["加入映射", "Add to mappings", "マッピングに追加"],
    ["导出", "Export", "エクスポート"],
    ["文本文件 (.txt)", "Text file (.txt)", "テキスト (.txt)"],
    ["新 Word 文档 (.docx)", "New Word document (.docx)", "新規 Word 文書 (.docx)"],
    ["新 Excel 表格 (.xlsx)", "New Excel workbook (.xlsx)", "新規 Excel (.xlsx)"],
    ["没有可导出的内容", "Nothing to export", "エクスポート対象なし"],
    ["{}_提取.{}", "{}_extracted.{}", "{}_抽出.{}"],
    ["已导出 {} 行", "Exported {} lines", "{} 行をエクスポート"],
    ["导出失败：{}", "Export failed: {}", "エクスポート失敗：{}"],
    ["没有可复制的内容", "Nothing to copy", "コピー対象なし"],
    ["已复制 {} 行到剪贴板", "Copied {} lines to the clipboard", "{} 行をコピーしました"],
    ["正则错误：{}", "Regex error: {}", "正規表現エラー：{}"],
    // ---- Fill mappings
    ["填充映射", "Fill mappings", "入力マッピング"],
    ["新增空行", "Add empty row", "空行を追加"],
    ["按规则提取", "Extract by rules", "ルールで抽出"],
    ["规则提取完成：{} 项", "Rule extraction done: {} items", "ルール抽出完了：{} 件"],
    ["模板", "Template", "テンプレート"],
    ["保存为模板…", "Save as template…", "テンプレート保存…"],
    ["载入模板…", "Load template…", "テンプレート読込…"],
    ["PDF Text Export 模板", "PDF Text Export template", "PDF Text Export テンプレート"],
    ["填充模板.json", "fill-template.json", "入力テンプレート.json"],
    ["模板已保存：{}", "Template saved: {}", "テンプレート保存：{}"],
    ["保存模板失败：{}", "Failed to save template: {}", "テンプレート保存失敗：{}"],
    ["模板格式错误：{}", "Invalid template format: {}", "テンプレート形式エラー：{}"],
    ["已按模板规则自动提取 {} 项", "Auto-extracted {} items using the template rules", "ルールで {} 件を自動抽出"],
    ["写入并另存为…", "Fill and save as…", "書き込んで別名保存…"],
    ["向右", "Right", "右へ"],
    ["向下", "Down", "下へ"],
    ["类型", "Type", "種類"],
    ["目标位置", "Target", "入力位置"],
    ["原值", "Current", "元の値"],
    ["写入值", "New value", "入力値"],
    ["待指定", "Not set", "未指定"],
    ["位置无效", "Invalid", "無効"],
    ["取值", "Use", "取得"],
    ["删除", "Delete", "削除"],
    ["可用位置不足，已添加 {}/{} 条", "Not enough free positions, added {}/{}", "空き不足：{}/{} 件追加"],
    ["已添加 {} 条映射", "Added {} mappings", "{} 件のマッピングを追加"],
    ["（空）", "(empty)", "（空）"],
    ["请先打开要填入的 Word / Excel 文件", "Open the Word / Excel file to fill in first", "先に入力先の Word / Excel を開いてください"],
    ["{}_已填充.{}", "{}_filled.{}", "{}_入力済み.{}"],
    ["写入完成：成功 {} / {} 条", "Done: {} / {} written", "書込完了：{} / {} 件"],
    ["写入失败", "Writing failed", "書き込み失敗"],
    // ---- PDF preview
    ["上一页", "Previous page", "前のページ"],
    ["下一页", "Next page", "次のページ"],
    ["缩小", "Zoom out", "縮小"],
    ["恢复适应宽度", "Fit to width", "幅に合わせる"],
    ["放大", "Zoom in", "拡大"],
    ["文字框", "Text boxes", "文字枠"],
    ["原生文字", "Native text", "埋め込みテキスト"],
    ["本页强制 OCR", "Force OCR on this page", "このページを強制 OCR"],
    ["本页强制 OCR（右键：重新提取原生文字）", "Force OCR on this page (right-click: re-extract native text)", "このページを強制 OCR（右クリック：埋め込みテキストを再抽出）"],
    ["本页重新提取（优先原生文字）", "Re-extract this page (prefer native text)", "このページを再抽出（埋め込みテキスト優先）"],
    ["正在渲染…", "Rendering…", "描画中…"],
    ["第 {} 页：{}", "Page {}: {}", "{} ページ：{}"],
    // ---- Target document
    ["关闭目标文档", "Close target document", "入力先を閉じる"],
    ["重新载入", "Reload", "再読み込み"],
    ["打开原文件", "Open original", "元のファイルを開く"],
    ["{}  ·  映射 #{}\n原值：{}\n新值：{}", "{}  ·  mapping #{}\nCurrent: {}\nNew: {}", "{}  ·  マッピング #{}\n元の値：{}\n新しい値：{}"],
    ["文末追加", "Append at end", "末尾に追加"],
    ["表格 {}", "Table {}", "表 {}"],
    ["表格{} 第{}行 第{}列\n{}", "Table {} row {} column {}\n{}", "表{} {}行 {}列\n{}"],
    ["……（仅预览前 800 段）", "… (only the first 800 paragraphs are previewed)", "……（先頭 800 段落のみプレビュー）"],
    ["……（仅编辑前 800 段）", "… (only the first 800 paragraphs are editable)", "……（先頭 800 段落のみ編集可能）"],
    ["编辑", "Edit", "編集"],
    ["预览", "Preview", "プレビュー"],
    ["新增段落", "Add paragraph", "段落を追加"],
    ["插入选中", "Insert selected", "選択を挿入"],
    ["已修改", "Modified", "変更あり"],
    ["还原编辑", "Revert edits", "変更を戻す"],
    ["保存…", "Save…", "保存…"],
    ["编辑文档", "Edit document", "文書編集"],
    ["实时预览", "Live preview", "ライブプレビュー"],
    ["段落 {} · 光标 {}", "Paragraph {} · Cursor {}", "段落 {} · カーソル {}"],
    ["表格 {} ({},{}) · 光标 {}", "Table {} ({},{}) · Cursor {}", "表 {} ({},{}) · カーソル {}"],
    ["输入内容…", "Type text…", "内容を入力…"],
    ["在右侧选中文字后点击「加入映射」，或在目标文档中点击位置添加", "Select text on the right and click “Add to mappings”, or pick a target in the document", "右側で文字を選択して「マッピングに追加」を押すか、文書内の位置を選択してください"],
    ["仅支持 .docx / .xlsx / .xlsm", "Only .docx / .xlsx / .xlsm are supported", ".docx / .xlsx / .xlsm のみ対応"],
    ["不支持的文件：{}", "Unsupported file: {}", "未対応のファイル：{}"],
    // ---- Dialogs / status bar
    ["需要密码", "Password required", "パスワードが必要です"],
    ["密码错误，请重试", "Wrong password, please try again", "パスワードが違います。再入力してください"],
    ["输入 PDF 打开密码", "Enter the PDF password", "PDF のパスワードを入力"],
    ["打开", "Open", "開く"],
    ["取消", "Cancel", "キャンセル"],
    ["打开文件", "Open file", "ファイルを開く"],
    ["打开所在文件夹", "Show in folder", "フォルダーを開く"],
    ["关闭", "Close", "閉じる"],
    ["目标文档", "Target document", "入力先文書"],
    // ---- Mapping kinds
    ["单元格", "Cell", "セル"],
    ["文本替换", "Replace text", "テキスト置換"],
    ["表格单元格", "Table cell", "表のセル"],
    ["末尾追加", "Append", "末尾に追加"],
    ["如 Sheet1!B3 或 B3", "e.g. Sheet1!B3 or B3", "例：Sheet1!B3 / B3"],
    ["如 {{姓名}}", "e.g. {{Name}}", "例：{{氏名}}"],
    ["表格,行,列 如 1,2,3", "table,row,col e.g. 1,2,3", "表,行,列 (例: 1,2,3)"],
    ["（无需填写）", "(not needed)", "（入力不要）"],
    // ---- Word
    ["无法打开文件：{}", "Cannot open file: {}", "ファイルを開けません：{}"],
    ["不是有效的 docx 文件：{}", "Not a valid docx file: {}", "有効な docx ファイルではありません：{}"],
    ["docx 中缺少 word/document.xml", "word/document.xml is missing from the docx", "docx に word/document.xml がありません"],
    ["{} 处匹配", "{} matches", "{} 件一致"],
    ["（文末）", "(end of document)", "（文末）"],
    ["文档中没有第 {} 个段落", "The document has no paragraph {}", "文書に {} 番目の段落がありません"],
    ["第 {} 个块不是段落", "Block {} is not a paragraph", "{} 番目のブロックは段落ではありません"],
    ["✔ 已保存 {} 处文档编辑", "✔ Saved {} document edits", "✔ {} 件の文書編集を保存"],
    ["文档中没有第 {} 个表格", "The document has no table {}", "文書に {} 番目の表がありません"],
    ["表格 {} 没有第 {} 行", "Table {} has no row {}", "表 {} に {} 行目がありません"],
    ["表格 {} 第 {} 行没有第 {} 列", "Table {} row {} has no column {}", "表 {} の {} 行目に {} 列目がありません"],
    ["✔ 替换「{}」{} 处", "✔ Replaced “{}” {} times", "✔「{}」を {} 箇所置換"],
    ["✘ 未找到「{}」", "✘ “{}” not found", "✘「{}」が見つかりません"],
    ["✘ 表格位置无效「{}」", "✘ Invalid table position “{}”", "✘ 表の位置が無効：「{}」"],
    ["✔ 表格{} 第{}行第{}列", "✔ Table {} row {} column {}", "✔ 表{} {}行{}列"],
    ["✔ 文末追加 1 条", "✔ Appended 1 item at the end", "✔ 末尾に 1 件追加"],
    ["✘ Excel 映射不能写入 Word", "✘ Excel mappings cannot be written to Word", "✘ Excel マッピングは Word に書込不可"],
    ["无法写入：{}", "Cannot write: {}", "書き込めません：{}"],
    ["无法覆盖目标文件（是否正在被 Word/Excel 打开？）：{}", "Cannot overwrite the target file (is it open in Word/Excel?): {}", "上書き保存できません（Word/Excel で開いていませんか？）：{}"],
    ["保存失败：{}", "Save failed: {}", "保存失敗：{}"],
    // ---- Excel
    ["无法读取 Excel：{}", "Cannot read Excel file: {}", "Excel を読み込めません：{}"],
    ["✘ 「{}」不是 Excel 单元格映射", "✘ “{}” is not an Excel cell mapping", "✘「{}」は Excel セルマッピングではありません"],
    ["✘ 单元格地址无效「{}」", "✘ Invalid cell address “{}”", "✘ セル番地が無効：「{}」"],
    ["✘ 工作表不存在「{}」", "✘ Sheet not found “{}”", "✘ シートがありません：「{}」"],
    ["保存 Excel 失败：{}", "Failed to save Excel file: {}", "Excel 保存失敗：{}"],
    ["创建工作表失败", "Failed to create worksheet", "ワークシートの作成失敗"],
    ["页码", "Page", "ページ"],
    ["来源", "Source", "ソース"],
    ["文本", "Text", "テキスト"],
    // ---- PDF / OCR
    ["无法创建目录 {}: {}", "Cannot create directory {}: {}", "ディレクトリを作成できません {}: {}"],
    ["无法写出 pdfium 组件: {}", "Cannot write the pdfium component: {}", "pdfium コンポーネントを書出不可: {}"],
    ["加载 pdfium 失败: {}", "Failed to load pdfium: {}", "pdfium 読込失敗: {}"],
    ["渲染失败: {}", "Rendering failed: {}", "描画失敗: {}"],
    ["读取页面失败: {}", "Failed to read page: {}", "ページ読込失敗: {}"],
    ["OCR 未识别到文字，已保留原生文字", "OCR found no text, kept the native text", "OCR で文字を認識できず、埋め込みテキストを使用"],
    ["无法打开 PDF：{}", "Cannot open PDF: {}", "PDF を開けません：{}"],
    ["无法启动工作线程", "Cannot start worker thread", "ワーカースレッドを起動できません"],
    ["系统未安装任何 OCR 语言包（设置 → 时间和语言 → 语言 → 添加语言并勾选“光学字符识别”）", "No OCR language pack is installed (Settings → Time & language → Language → add a language with “Optical character recognition”)", "OCR 言語パックがありません（設定 → 時刻と言語 → 言語 → 言語を追加し「光学式文字認識」を選択）"],
    ["无法使用 OCR 语言 {}，请确认已安装该语言的 OCR 组件", "Cannot use OCR language {}; make sure its OCR component is installed", "OCR 言語 {} を使用できません。OCR コンポーネントの導入を確認してください"],
    // ---- Redesigned UI
    ["搜索", "Search", "検索"],
    ["自动", "Auto", "自動"],
    ["总是", "Always", "常に"],
    ["不使用", "Off", "オフ"],
    ["{}（未安装）", "{} (not installed)", "{}（未導入）"],
    ["提取规则", "Rule", "抽出ルール"],
    ["松开以打开", "Release to open", "離して開く"],
    ["已添加映射", "Mapping added", "マッピングを追加"],
    // ---- About / updates
    ["关于", "About", "アプリ情報"],
    ["检查更新", "Check for updates", "更新を確認"],
    ["正在检查…", "Checking…", "確認中…"],
    ["开源许可", "Open-source licenses", "ライセンス"],
    ["BUG 报告", "Bug report", "バグ報告"],
    ["启动时自动检查更新", "Check for updates on startup", "起動時に更新を確認"],
    ["新版本 v{}", "New version v{}", "新バージョン v{}"],
    ["正在下载更新…", "Downloading update…", "更新をダウンロード中…"],
    ["重启以完成更新", "Restart to update", "再起動して更新"],
    ["发现新版本 v{}", "New version v{} available", "新バージョン v{} があります"],
    ["当前版本 v{}", "Current version v{}", "現在 v{}"],
    ["后台下载", "Continue in background", "バックグラウンドで続行"],
    ["立即更新", "Update now", "今すぐ更新"],
    ["查看发布页", "Release page", "リリースページ"],
    ["稍后", "Later", "後で"],
    ["v{} 已下载完成", "v{} is ready", "v{} の準備完了"],
    ["重启程序后即可使用新版本。", "Restart the app to use the new version.", "再起動すると新しいバージョンが適用されます。"],
    ["立即重启", "Restart now", "今すぐ再起動"],
    ["已是最新版本（v{}）", "You're up to date (v{})", "最新版です（v{}）"],
    ["检查更新失败：{}", "Update check failed: {}", "更新確認に失敗：{}"],
    ["更新失败：{}", "Update failed: {}", "更新失敗：{}"],
    ["发布缺少校验文件", "The release has no checksum", "チェックサムがありません"],
    ["下载的文件校验失败", "Downloaded file failed verification", "ファイルの検証に失敗"],
    ["找不到程序所在目录", "Can't find the program folder", "アプリフォルダーが見つかりません"],
    ["无法写入程序目录（{}），请手动下载新版本", "Can't write to the program folder ({}); please download the new version manually", "アプリフォルダーに書き込めません（{}）。手動でダウンロードしてください"],
    ["无法替换程序文件：{}", "Can't replace the program file: {}", "アプリファイルを置換できません：{}"],
    ["无法恢复原程序文件（备份位于 {}）：{}", "Failed to restore original program (backup at {}): {}", "元のプログラムを復元できません（バックアップ：{}）：{}"],
    ["请求超时", "Request timed out", "リクエストがタイムアウトしました"],
    ["无效的更新地址", "Invalid update URL", "無効な更新 URL です"],
    // ---- Split preview & staged one-click fill
    ["指定段落", "Paragraph", "段落指定"],
    ["段落号 如 3 或 3+", "para # e.g. 3 or 3+", "段落番号 (例: 3 / 3+)"],
    ["✘ 段落位置无效「{}」", "✘ Invalid paragraph “{}”", "✘ 段落位置が無効：「{}」"],
    ["✔ 段落 {} 追加", "✔ Appended to paragraph {}", "✔ 段落 {} に追記"],
    ["✔ 段落 {} 替换", "✔ Replaced paragraph {}", "✔ 段落 {} を置換"],
    ["双栏", "Split", "2画面"],
    ["显示/隐藏右侧文字列表", "Toggle extracted text panel", "抽出テキストパネルの表示切替"],
    ["一键填入", "Fill now", "一括入力"],
    ["一键填入 ({})", "Fill now ({})", "一括入力 ({})"],
    ["另存为…", "Save as…", "別名保存…"],
    ["一键写入到默认输出文件（不覆盖原文件）", "Write directly to a new filled file (keeps original)", "元ファイルを残して一括書き込み"],
    ["双击恢复等宽", "Double-click to reset split", "ダブルクリックで等幅に戻す"],
    ["先点击 PDF 内容和目标位置以配对待填项，最后点击「一键填入」", "Pick PDF text and target positions, then click “Fill now”", "PDF の内容と入力位置を選択し、「一括入力」をクリック"],
    ["已待填 {} 项 · 可继续配对，或点击「一键填入」", "{} items staged · Add more or click “Fill now”", "{} 件待機中 · 追加選択または「一括入力」"],
    ["已选 {} 项内容", "{} selected", "{} 件選択中"],
    ["→ 点击目标文档中的位置以配对", "→ Click a target position to pair", "→ 入力先の位置をクリックして紐付け"],
    ["已选位置：{}", "Target: {}", "選択位置：{}"],
    ["→ 点击左侧 PDF 文字以配对", "→ Click PDF text to pair", "→ 左の PDF 文字をクリックして紐付け"],
    ["正在为映射 #{} 指定位置 → 点击目标位置", "Picking target for #{} → Click a position", "マッピング #{} の位置を指定中 → 位置をクリック"],
    ["请先为待填项指定目标位置", "Assign a target position to at least one mapping first", "先に入力位置を指定してください"],
    ["已配对 #{}", "Paired #{}", "#{} を紐付けました"],
    ["段落 {}", "Paragraph {}", "段落 {}"],
    ["段落 {}（段末追加）", "Paragraph {} (append)", "段落 {}（末尾追記）"],
    ["段落 {}（替换）", "Paragraph {} (replace)", "段落 {}（置換）"],
    ["点击选择此段落作为填入位置；双击编辑", "Click to pick this paragraph as target; double-click to edit", "クリックで入力位置に指定／ダブルクリックで編集"],
    ["点击选择此空段落作为填入位置；双击编辑", "Click to pick this empty paragraph; double-click to edit", "クリックでこの空段落を指定／ダブルクリックで編集"],
    ["输出文件：{}", "Output: {}", "出力先：{}"],
    ["新增空行（仅此位置）", "Add empty row for this target", "この位置で空行を追加"],
    ["（已选目标）", "(target picked)", "（位置選択中）"],
    // ---- Visual & interaction polish
    ["页面", "Pages", "ページ"],
    ["打开 PDF 后在此查看与筛选提取的文字", "Extracted text will appear here once a PDF is opened", "PDF を開くと抽出テキストがここに表示されます"],
    ["支持关键词、正则过滤与一键加入映射", "Filter by keyword or regex, then copy or map", "キーワードや正規表現で絞り込み・コピー・マッピングできます"],
    ["没有匹配的内容", "No matching lines", "一致する行がありません"],
    ["清空搜索", "Clear search", "検索をクリア"],
    ["本页未识别到文字", "No text detected on this page", "このページにテキストがありません"],
    ["可尝试对当前页执行强制 OCR 识别", "Try running forced OCR on this page", "このページに強制 OCR を実行してみてください"],
    ["确认清空全部 {} 条映射？", "Clear all {} mappings?", "{} 件のマッピングをすべて削除しますか？"],
    ["确认清空", "Clear all", "すべて削除"],
    ["1. 选 PDF 文字  →  2. 点目标位置  →  3. 一键填入", "1. Pick PDF text  →  2. Click target  →  3. Fill now", "1. PDF 文字を選択  →  2. 入力先をクリック  →  3. 一括入力"],
    ["点击在目标文档中指定位置", "Click to pick target in document", "クリックで文書内の入力位置を指定"],
    ["正则格式有误", "Invalid regular expression", "正規表現が無効です"],
    ["打开或拖拽 PDF 文件", "Open or drop a PDF", "PDF ファイルを開く"],
    ["支持拖拽 PDF 到此处，或点击下方按钮打开 · Ctrl+O", "Drag & drop a PDF here, or click below to open · Ctrl+O", "PDF をここにドロップするか、下のボタンから開く · Ctrl+O"],
    ["拖动框选文字 · 中键或空格拖动平移 · Ctrl+滚轮缩放", "Drag to select · Middle or Space+drag to pan · Ctrl+Wheel to zoom", "ドラッグで選択 · 中ボタン/Space+ドラッグで移動 · Ctrl+ホイールで拡大縮小"],
    ["正在框选 {} 行", "Selecting {} lines", "{} 行を選択中"],
    ["打开或拖拽目标文档", "Open or drop a target document", "入力先の文書を開く"],
    ["支持 .docx / .xlsx / .xlsm，支持直接拖拽到窗口", "Supports .docx / .xlsx / .xlsm — drag & drop anywhere", ".docx / .xlsx / .xlsm に対応（ドラッグ＆ドロップ可）"],
    ["点击配对占位符 {}", "Click to pair placeholder {}", "クリックでプレースホルダー {} を紐付け"],
    ["支持 .pdf / .docx / .xlsx / .xlsm / 模板 .json", "Supports .pdf / .docx / .xlsx / .xlsm / template .json", ".pdf / .docx / .xlsx / .xlsm / テンプレート .json に対応"],
    ["筛选组件或协议…", "Filter crate or license…", "クレート・ライセンスを検索…"],
    ["适用组件：{}", "Used by: {}", "使用クレート：{}"],
    ["复制", "Copy", "コピー"],
    ["复制全部许可", "Copy all licenses", "すべてコピー"],
    ["已复制许可文本", "License text copied", "ライセンスをコピーしました"],
    ["没有匹配的许可条目", "No matching license entries", "一致するライセンスがありません"],
    ["包含主程序、PDFium 及全部 Rust 依赖库的开源许可", "Includes PDF Text Export, PDFium, and all Rust crate licenses", "本体・PDFium・全 Rust クレートのライセンスを収録"],
    ["1. 打开或拖拽 PDF 文件", "1. Open or drop a PDF", "1. PDF を開く / ドロップ"],
    ["2. 打开或拖拽要填写的 Word / Excel", "2. Open or drop the Word / Excel to fill", "2. 入力先の Word / Excel を開く / ドロップ"],
    ["提取 PDF 中的文字（扫描件自动 OCR） · Ctrl+O", "Extracts PDF text (scans are OCR'd automatically) · Ctrl+O", "PDF の文字を抽出（スキャンは自動 OCR） · Ctrl+O"],
    ["支持 .docx / .xlsx / .xlsm，也可拖入模板 .json", "Supports .docx / .xlsx / .xlsm; template .json can be dropped too", ".docx / .xlsx / .xlsm に対応。テンプレート .json もドロップ可"],
    ["外观", "Appearance", "外観"],
    ["浅色", "Light", "ライト"],
    ["深色", "Dark", "ダーク"],
    ["多行填充方向", "Multi-line direction", "複数行の方向"],
    ["已启用", "Enabled", "有効"],
    ["已停用", "Disabled", "無効"],
    ["点击激活并定位 · 右键或 Ctrl+点击启用/停用", "Click to activate and locate · Right-click or Ctrl+click to enable/disable", "クリックで選択して表示 · 右クリック / Ctrl+クリックで有効/無効"],
    ["显示提取规则（正则）列", "Show extraction rule (regex) column", "抽出ルール（正規表現）列を表示"],
    ["最近使用", "Recent", "最近使用"],
    ["模板已载入：{}", "Template loaded: {}", "テンプレート読込完了：{}"],
    ["已自动套用模板：{}", "Template applied automatically: {}", "テンプレートを自動適用：{}"],
    ["自动套用模板失败：{}", "Could not apply the template automatically: {}", "テンプレートの自動適用に失敗：{}"],
    // ---- Fill font
    ["填入字体", "Fill font", "入力フォント"],
    ["填入字体：{}", "Fill font: {}", "入力フォント：{}"],
    ["填入字体：跟随目标文档格式", "Fill font: match target document", "入力フォント：入力先文書の書式に合わせる"],
    ["跟随格式", "Match doc", "書式に合わせる"],
    ["跟随目标", "Match target", "入力先に合わせる"],
    ["跟随目标格式", "Match target format", "入力先の書式に合わせる"],
    ["自定义", "Custom", "カスタム"],
    ["自定义字体", "Custom font", "カスタムフォント"],
    ["保留目标文档原有字体与字号；空白位置自动继承周边格式。", "Keeps the target document's font and size; blank positions inherit nearby formatting.", "入力先文書のフォントとサイズを維持します。空欄は周辺の書式を自動継承します。"],
    ["字体", "Font", "フォント"],
    ["沿用目标字体", "Keep target font", "入力先フォントを維持"],
    ["输入或选择字体（留空跟随目标）", "Type or pick a font (blank = match target)", "フォントを入力または選択（空欄は入力先に合わせる）"],
    ["未匹配到系统字体，将直接使用输入的名称", "No matching system font; the typed name will be used directly", "システムフォントに一致なし（入力した名前をそのまま使用）"],
    ["字号", "Size", "サイズ"],
    ["沿用目标字号", "Keep target size", "入力先サイズを維持"],
    ["自定义字号", "Custom size", "カスタムサイズ"],
];

#[cfg(test)]
mod tests {
    use super::*;

    fn placeholders(s: &str) -> usize {
        s.replace("{{", "").replace("}}", "").matches('{').count()
    }

    /// Collect `tr("...")` / `trf("...")` literals from source (simple unescape)
    fn keys_in(src: &str) -> Vec<String> {
        let mut out = vec![];
        for pat in ["tr(\"", "trf(\""] {
            let mut rest = src;
            while let Some(p) = rest.find(pat) {
                let ok = p == 0 || !rest[..p].ends_with(|c: char| c.is_alphanumeric() || c == '_');
                rest = &rest[p + pat.len()..];
                if !ok {
                    continue;
                }
                let mut s = String::new();
                let mut it = rest.chars();
                while let Some(c) = it.next() {
                    match c {
                        '"' => break,
                        '\\' => match it.next() {
                            Some('n') => s.push('\n'),
                            Some(o) => s.push(o),
                            None => {}
                        },
                        _ => s.push(c),
                    }
                }
                out.push(s);
            }
        }
        out
    }

    #[test]
    fn every_key_translated() {
        let sources = [
            include_str!("app.rs"),
            include_str!("app/dialogs.rs"),
            include_str!("app/helpers.rs"),
            include_str!("app/layout.rs"),
            include_str!("app/logic.rs"),
            include_str!("app/mapping.rs"),
            include_str!("app/pdf_view.rs"),
            include_str!("app/target.rs"),
            include_str!("app/text_panel.rs"),
            include_str!("app/top_bar.rs"),
            include_str!("app/widgets.rs"),
            include_str!("model.rs"),
            include_str!("docx.rs"),
            include_str!("xlsx.rs"),
            include_str!("pdf.rs"),
            include_str!("ocr.rs"),
            include_str!("update.rs"),
        ];
        let mut missing = vec![];
        for src in sources {
            for k in keys_in(src) {
                if !INDEX.contains_key(k.as_str()) {
                    missing.push(k);
                }
            }
        }
        assert!(missing.is_empty(), "缺少译文: {missing:#?}");
    }

    #[test]
    fn table_consistent() {
        let mut seen = std::collections::HashSet::new();
        for row in TABLE {
            assert!(seen.insert(row[0]), "重复的键: {}", row[0]);
            let n = placeholders(row[0]);
            for t in &row[1..] {
                assert!(!t.is_empty());
                assert_eq!(placeholders(t), n, "占位符数量不一致: {} => {}", row[0], t);
            }
        }
    }

    #[test]
    fn formatting() {
        assert_eq!(format_with("第 {} 页：{}", &[&3, &"x"]), "第 3 页：x");
        assert_eq!(format_with("{1} then {0}", &[&"a", &"b"]), "b then a");
        assert_eq!(format_with("如 {{姓名}} {}", &[&1]), "如 {姓名} 1");
        assert_eq!(format_with("{} {}", &[&1]), "1 {}");
    }
}
