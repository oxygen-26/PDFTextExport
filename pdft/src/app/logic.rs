use super::*;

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
            word_mode: WordMode::Preview,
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
            rule_editing: false,
            updater: crate::update::Updater::new(),
            frame_now: 0.0,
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

    pub(super) fn toast(&mut self, text: impl Into<String>, err: bool, now: f64) {
        self.toasts.push(Toast { text: text.into(), err, until: now + if err { 6.0 } else { 3.5 }, out: None });
    }

    /// Success toast for a written file, with "open file" / "open folder" actions
    pub(super) fn toast_file(&mut self, text: String, out: PathBuf, now: f64) {
        self.toasts.push(Toast { text, err: false, until: now + 8.0, out: Some(out) });
    }

    pub(super) fn now(ctx: &egui::Context) -> f64 {
        ctx.input(|i| i.time)
    }

    pub(super) fn remember_dir(&mut self, p: &Path) {
        self.prefs.last_dir = p.parent().map(|d| d.to_path_buf());
    }

    pub(super) fn dialog(&self) -> rfd::FileDialog {
        let d = rfd::FileDialog::new();
        match &self.prefs.last_dir {
            Some(dir) if dir.exists() => d.set_directory(dir),
            _ => d,
        }
    }

    // ------------------------------------------------ File open

    /// Open a PDF, target document or template by extension; errors become toasts
    pub(super) fn open_any(&mut self, p: PathBuf) {
        let now = self.frame_now;
        let r = match ext_of(&p).as_str() {
            "pdf" => {
                self.open_pdf(p, None);
                Ok(())
            }
            "docx" | "xlsx" | "xlsm" => self.open_target(p),
            "json" => self.load_template(&p),
            _ => Err(trf("不支持的文件：{}", &[&(file_name(&p))])),
        };
        if let Err(e) = r {
            self.toast(e, true, now);
        }
    }

    pub(super) fn open_pdf(&mut self, p: PathBuf, password: Option<String>) {
        self.remember_dir(&p);
        let _ = self.worker.tx.send(Cmd::SetOcr(self.prefs.ocr.clone()));
        let _ = self.worker.tx.send(Cmd::Open { path: p, password });
        self.processing = true;
    }

    /// Open a target document; with no mappings yet, re-apply the template last used with it
    pub(super) fn open_target(&mut self, p: PathBuf) -> Result<(), String> {
        self.load_target(p)?;
        if self.mappings.is_empty()
            && let Some(key) = self.target.as_ref().map(|t| template_key(t.path()))
            && let Some(tp) = self.prefs.target_templates.get(&key).cloned()
        {
            if !tp.is_file() {
                // The paired template is gone: forget the pairing
                self.prefs.target_templates.shift_remove(&key);
            } else {
                match self.load_template(&tp) {
                    Ok(()) => self.toast(trf("已自动套用模板：{}", &[&file_name(&tp)]), false, self.frame_now),
                    Err(e) => self.toast(trf("自动套用模板失败：{}", &[&e]), true, self.frame_now),
                }
            }
        }
        Ok(())
    }

    /// Mapping kinds must match the open document type (Excel cells vs Word positions)
    pub(super) fn normalize_mapping_kinds(&mut self) {
        let Some(excel) = self.target.as_ref().map(|t| t.is_excel()) else { return };
        for m in &mut self.mappings {
            if excel && m.kind != FillKind::ExcelCell {
                m.kind = FillKind::ExcelCell;
                m.target.clear();
            } else if !excel && m.kind == FillKind::ExcelCell {
                m.kind = FillKind::WordReplace;
                m.target.clear();
            }
        }
    }

    pub(super) fn load_target(&mut self, p: PathBuf) -> Result<(), String> {
        self.remember_dir(&p);
        let t = match ext_of(&p).as_str() {
            "docx" => Target::Word { doc: docx::load(&p)?, path: p },
            "xlsx" | "xlsm" => Target::Excel { doc: xlsx::load(&p)?, path: p, sheet: 0 },
            _ => return Err(tr("仅支持 .docx / .xlsx / .xlsm").into()),
        };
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
        self.target = Some(t);
        self.normalize_mapping_kinds();
        if !self.pages.is_empty() {
            self.tab = CenterTab::Split;
        } else if self.tab != CenterTab::Split {
            self.tab = CenterTab::Target;
        }
        Ok(())
    }

    pub(super) fn reload_target(&mut self) {
        if let Some(t) = &self.target {
            let p = t.path().to_path_buf();
            let sheet = if let Target::Excel { sheet, .. } = t { *sheet } else { 0 };
            if self.load_target(p).is_ok() {
                if let Some(Target::Excel { sheet: s, doc, .. }) = &mut self.target {
                    *s = sheet.min(doc.sheets.len().saturating_sub(1));
                }
            }
        }
    }

    // ------------------------------------------------ Events

    pub(super) fn poll_worker(&mut self, ctx: &egui::Context) {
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
                    } else if self.tab != CenterTab::Split {
                        self.tab = CenterTab::Pdf;
                    }
                    self.pending_rules = self.mappings.iter().any(|m| !m.rule.trim().is_empty());
                }
                Evt::NeedPassword { path, wrong } => {
                    self.processing = false;
                    self.flush_pending_rules(now);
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
                            self.toasts.push(Toast { text: trf("第 {} 页：{}", &[&(page + 1), &n]), err: true, until: now + 6.0, out: None });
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
                        self.flush_pending_rules(now);
                    }
                }
                Evt::Error(e) => {
                    self.processing = false;
                    self.flush_pending_rules(now);
                    self.toast(e, true, now);
                }
            }
        }
    }

    /// Run template rules deferred while extraction was in flight, on whatever text is loaded now
    fn flush_pending_rules(&mut self, now: f64) {
        if !std::mem::take(&mut self.pending_rules) || self.pages.is_empty() {
            return;
        }
        let n = self.apply_rules();
        if n > 0 {
            self.toast(trf("已按模板规则自动提取 {} 项", &[&n]), false, now);
        }
    }

    pub(super) fn handle_drops(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect());
        for p in dropped {
            self.open_any(p);
        }
    }

    // ------------------------------------------------ Filter

    pub(super) fn compute_hits(&mut self) {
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
    pub(super) fn update_page_hits(&mut self, page: usize) {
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

    pub(super) fn hits(&self) -> &[Hit] {
        self.hits_cache.as_ref().map(|c| c.hits.as_slice()).unwrap_or(&[])
    }

    /// Index of the hit for a line (hits are sorted by (page, idx))
    pub(super) fn hit_index(&self, page: usize, idx: usize) -> Option<usize> {
        self.hits().binary_search_by(|h| (h.page, h.idx).cmp(&(page, idx))).ok()
    }

    /// Range of hits on one page
    pub(super) fn page_hits(&self, page: usize) -> &[Hit] {
        let h = self.hits();
        let lo = h.partition_point(|x| x.page < page);
        let hi = h.partition_point(|x| x.page <= page);
        &h[lo..hi]
    }

    /// Line value: the matched part if "match only" is on and the line matches
    pub(super) fn value_of(&self, page: usize, idx: usize) -> String {
        if self.filter_extract && !self.filter.trim().is_empty() {
            if let Some(v) = self.hit_index(page, idx).and_then(|i| self.hits()[i].value.as_ref()) {
                return v.clone();
            }
        }
        self.pages.get(page).and_then(|p| p.lines.get(idx)).map(|l| l.text.clone()).unwrap_or_default()
    }

    pub(super) fn raw_selected_values(&self) -> Vec<String> {
        self.selected.iter().map(|(p, i)| self.value_of(*p, *i)).collect()
    }

    pub(super) fn raw_selection_joined(&self) -> String {
        self.raw_selected_values().join("\n")
    }

    pub(super) fn reset_selection_text(&mut self) {
        self.selection_text = self.raw_selection_joined();
        self.selection_dirty = false;
    }

    pub(super) fn clear_selection(&mut self) {
        self.selected.clear();
        self.selection_text.clear();
        self.selection_dirty = false;
    }

    pub(super) fn sync_selection_after_change(&mut self, prev_selected: &BTreeSet<(usize, usize)>, replaced: bool) {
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

    pub(super) fn selected_values(&self) -> Vec<String> {
        if self.selected.is_empty() {
            return Vec::new();
        }
        if !self.selection_dirty {
            return self.raw_selected_values();
        }
        self.selection_text.split('\n').map(|s| s.to_string()).collect()
    }

    pub(super) fn selected_joined_text(&self) -> String {
        if self.selected.is_empty() {
            return String::new();
        }
        self.selection_text.clone()
    }

    pub(super) fn selection_mapping_items(&self, keys: &[(usize, usize)]) -> Vec<(Vec<(usize, usize)>, String)> {
        if self.selection_dirty {
            map_edited_lines_to_sources(keys, &self.selection_text)
        } else {
            keys.iter().copied().map(|k| (vec![k], self.value_of(k.0, k.1))).collect()
        }
    }

    /// Export/copy scope: selection if any, else the filtered lines
    pub(super) fn scope_lines(&self) -> Vec<(usize, TextLine)> {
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

    pub(super) fn full_text(&self) -> String {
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

    pub(super) fn default_kind(&self) -> FillKind {
        match &self.target {
            Some(Target::Word { .. }) => FillKind::WordReplace,
            _ => FillKind::ExcelCell,
        }
    }

    pub(super) fn pick_to_mapping(&self, pick: &Pick, offset: usize) -> Option<(FillKind, String)> {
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

    pub(super) fn pick_label(&self, pick: &Pick) -> String {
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

    pub(super) fn pair_with_pick(&mut self, pick: Pick, keys: Vec<(usize, usize)>, now: f64) {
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

    pub(super) fn commit_pdf_selection_if_pending(&mut self, keys: Vec<(usize, usize)>, now: f64) -> bool {
        let Some(pick) = self.pending_target.take() else { return false };
        if keys.is_empty() {
            self.pending_target = Some(pick);
            return false;
        }
        self.pair_with_pick(pick, keys, now);
        true
    }

    pub(super) fn add_empty_for_pending_target(&mut self, now: f64) {
        let Some(pick) = self.pending_target.take() else { return };
        if let Some((kind, target)) = self.pick_to_mapping(&pick, 0) {
            self.mappings.push(Mapping { enabled: true, kind, target, value: String::new(), rule: String::new(), source_lines: vec![] });
            self.toast(tr("已添加映射"), false, now);
        }
    }

    pub(super) fn apply_pick(&mut self, pick: Pick, now: f64) {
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

    pub(super) fn add_selection_as_mappings(&mut self) {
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

    pub(super) fn apply_rules(&mut self) -> usize {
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

    pub(super) fn old_value(&self, m: &Mapping) -> Option<String> {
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

    pub(super) fn save_template(&mut self, now: f64) {
        let Some(p) = self.dialog().add_filter(tr("PDF Text Export 模板"), &["json"]).set_file_name(tr("填充模板.json")).save_file() else {
            return;
        };
        let t = Template {
            name: p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(),
            mappings: self.mappings.clone(),
            font: Some(self.prefs.fill_font.clone()),
        };
        match serde_json::to_string_pretty(&t).map_err(|e| e.to_string()).and_then(|s| std::fs::write(&p, s).map_err(|e| e.to_string())) {
            Ok(_) => {
                self.remember_template(&p);
                self.toast(trf("模板已保存：{}", &[&(file_name(&p))]), false, now)
            }
            Err(e) => self.toast(trf("保存模板失败：{}", &[&e]), true, now),
        }
    }

    pub(super) fn load_template(&mut self, p: &Path) -> Result<(), String> {
        let s = std::fs::read_to_string(p).map_err(|e| e.to_string())?;
        let t: Template = serde_json::from_str(&s).map_err(|e| trf("模板格式错误：{}", &[&e]))?;
        self.mappings = t.mappings;
        if let Some(font) = t.font {
            self.prefs.fill_font = font;
        }
        self.active = None;
        self.pending_target = None;
        self.normalize_mapping_kinds();
        if self.processing {
            // Text is still arriving: run the rules once extraction finishes, not on partial text
            self.pending_rules = self.mappings.iter().any(|m| !m.rule.trim().is_empty());
        } else if !self.pages.is_empty() {
            self.apply_rules();
        }
        self.remember_template(p);
        Ok(())
    }

    /// Track a template in the recent list and pair it with the open target document
    pub(super) fn remember_template(&mut self, p: &Path) {
        const MAX_RECENT: usize = 8;
        const MAX_PAIRINGS: usize = 200;
        let key = template_key(p);
        self.prefs.recent_templates.retain(|r| template_key(r) != key);
        self.prefs.recent_templates.insert(0, p.to_path_buf());
        self.prefs.recent_templates.truncate(MAX_RECENT);
        if let Some(t) = &self.target {
            let pairs = &mut self.prefs.target_templates;
            let tk = template_key(t.path());
            // Re-insert at the end so the map stays ordered by last use, then evict the oldest
            pairs.shift_remove(&tk);
            pairs.insert(tk, p.to_path_buf());
            if pairs.len() > MAX_PAIRINGS {
                pairs.retain(|_, tp| tp.is_file());
            }
            while pairs.len() > MAX_PAIRINGS {
                pairs.shift_remove_index(0);
            }
        }
    }

    pub(super) fn ready_mapping_count(&self) -> usize {
        self.mappings
            .iter()
            .filter(|m| m.enabled && (!m.target.trim().is_empty() || m.kind == FillKind::WordAppend))
            .count()
    }

    pub(super) fn can_fill(&self) -> bool {
        let word_dirty = matches!(&self.target, Some(Target::Word { doc, .. }) if doc.is_dirty());
        self.target.is_some() && (self.ready_mapping_count() > 0 || word_dirty)
    }

    pub(super) fn default_filled_path(&self, src: &Path) -> PathBuf {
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

    pub(super) fn execute_fill(&mut self, out: PathBuf, now: f64) {
        let Some(t) = &self.target else {
            self.toast(tr("请先打开要填入的 Word / Excel 文件"), true, now);
            return;
        };
        let src = t.path().to_path_buf();
        let result = match t {
            Target::Word { doc, .. } => {
                let edits = doc.pending_edits();
                docx::fill_with_edits(&src, &out, &self.mappings, Some(&edits), &self.prefs.fill_font)
            }
            Target::Excel { sheet, .. } => xlsx::fill(&src, &out, &self.mappings, *sheet, self.prefs.numeric, &self.prefs.fill_font),
        };
        match result {
            Ok(mut lines) => {
                let ok = lines.iter().filter(|l| l.starts_with('✔')).count();
                let total = lines.len();
                let title = trf("写入完成：成功 {} / {} 条", &[&ok, &total]);
                if ok == total {
                    // Everything written: a toast with file actions, no dialog to dismiss
                    self.toast_file(format!("{title}\n{}", file_name(&out)), out.clone(), now);
                } else {
                    lines.insert(0, trf("输出文件：{}", &[&out.display()]));
                    self.report = Some(Report { title, lines, out: Some(out.clone()) });
                }
                if out == src {
                    self.reload_target();
                }
            }
            Err(e) => self.report = Some(Report { title: tr("写入失败").into(), lines: vec![e], out: None }),
        }
    }

    pub(super) fn do_quick_fill(&mut self, now: f64) {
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

    pub(super) fn do_fill(&mut self, now: f64) {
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

    pub(super) fn export(&mut self, kind: &str, now: f64) {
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
            "docx" => docx::export_new(&path, &refs, &self.prefs.fill_font),
            _ => xlsx::export_new(&path, &refs, &self.prefs.fill_font),
        };
        match r {
            Ok(_) => self.toast_file(format!("{}\n{}", trf("已导出 {} 行", &[&lines.len()]), file_name(&path)), path, now),
            Err(e) => self.toast(trf("导出失败：{}", &[&e]), true, now),
        }
    }

    pub(super) fn copy_selection(&mut self, ctx: &egui::Context) {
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

    pub(super) fn reprocess(&mut self, pages: Vec<usize>, force_ocr: bool) {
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
}
