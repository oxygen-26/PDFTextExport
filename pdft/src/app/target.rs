use super::*;

impl App {
    pub(super) fn target_view(&mut self, ui: &mut egui::Ui) {
        let p = palette(self.prefs.dark);
        let dark = self.prefs.dark;
        let now = Self::now(ui.ctx());
        let Some(mut target) = self.target.take() else {
            self.empty_state(
                ui,
                Icon::Table,
                tr("打开或拖拽目标文档"),
                tr("支持 .docx / .xlsx / .xlsm，支持直接拖拽到窗口"),
                tr("打开 Word / Excel"),
                |app| {
                    if let Some(f) = app.dialog().add_filter("Word / Excel", &["docx", "xlsx", "xlsm"]).pick_file() {
                        let now = app.frame_now;
                        if let Err(e) = app.open_target(f) {
                            app.toast(e, true, now);
                        }
                    }
                },
            );
            return;
        };
        let mut actions = (false, false, false);
        let ppp = ui.ctx().pixels_per_point();
        let toolbar = card_frame(&p, ppp, egui::Margin::ZERO).inner_margin(egui::Margin::symmetric(6, 4));
        let mut pick = None;
        let mut do_save = false;
        match &mut target {
            Target::Excel { doc, sheet, .. } => {
                toolbar.show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let opts: Vec<(usize, Option<Icon>, &str)> = doc.sheets.iter().enumerate().map(|(i, n)| (i, None, n.as_str())).collect();
                        // Width-limited so many / long sheet names never push out the target actions
                        let reserve = if self.active.is_some() { 148.0 } else { 112.0 };
                        let w = (ui.available_width() - reserve).max(60.0);
                        let h = ui.spacing().interact_size.y;
                        ui.allocate_ui_with_layout(egui::vec2(w, h), Layout::left_to_right(Align::Center), |ui| {
                            egui::ScrollArea::horizontal().id_salt("sheets_scroll").show(ui, |ui| {
                                segmented(ui, "sheets", sheet, &opts, false, dark);
                            });
                        });
                        actions = target_actions(ui, self.active, dark);
                    });
                });
                ui.add_space(6.0);

                let s = *sheet;
                let mut targeted: HashMap<(u32, u32), (usize, String)> = HashMap::new();
                for (i, m) in self.mappings.iter().enumerate() {
                    if m.kind == FillKind::ExcelCell && m.enabled {
                        if let Some((ms, c, r)) = doc.resolve(&m.target, s) {
                            if ms == s {
                                targeted.insert((c, r), (i, m.value.clone()));
                            }
                        }
                    }
                }
                let (mc, mr) = doc.dims(s);
                let max_tc = targeted.keys().map(|k| k.0).max().unwrap_or(0);
                let max_tr = targeted.keys().map(|k| k.1).max().unwrap_or(0);
                let cols = (mc.max(max_tc) + 3).clamp(8, 60);
                let rows = (mr.max(max_tr) + 10).clamp(30, 5000);
                let (cw, rh, hw) = (112.0, 26.0, 46.0);
                let grid_line = p.border;
                let grid_w = theme::grid_stroke(ppp);
                let text_col = ui.visuals().text_color();
                let preview_lines: Vec<String> = if !self.selected.is_empty() && self.active.is_none() {
                    self.selected_values()
                } else {
                    Vec::new()
                };
                card_frame(&p, ppp, egui::Margin::ZERO).inner_margin(egui::Margin::same(1)).show(ui, |ui| {
                    egui::ScrollArea::both().auto_shrink([false, false]).id_salt("xlsgrid").show_rows(ui, rh, rows as usize + 1, |ui, range| {
                        ui.spacing_mut().item_spacing = Vec2::ZERO;
                        let clip = ui.clip_rect();
                        let header_bg = ui.visuals().faint_bg_color;
                        let mut grid_x0 = clip.left() + hw;
                        let mut vis_cols = 1..=cols;
                        let mut row_nums: Vec<(Rect, usize)> = Vec::new();
                        for ri in range {
                            let (row_rect, _) = ui.allocate_exact_size(egui::vec2(hw + cw * cols as f32, rh), Sense::hover());
                            // Only the horizontally visible columns are laid out / hit-tested
                            let x0 = row_rect.left() + hw;
                            grid_x0 = x0;
                            let first_col = ((clip.left() - x0) / cw).floor().max(0.0) as u32 + 1;
                            let last_col = (((clip.right() - x0) / cw).ceil().max(0.0) as u32).min(cols);
                            vis_cols = first_col..=last_col;
                            let painter = ui.painter();
                            if ri == 0 {
                                continue;
                            }
                            row_nums.push((Rect::from_min_size(egui::pos2(clip.left().max(row_rect.left()), row_rect.top()), egui::vec2(hw, rh)), ri));
                            for ci in first_col..=last_col {
                                let r = Rect::from_min_size(row_rect.min + egui::vec2(hw + cw * (ci - 1) as f32, 0.0), egui::vec2(cw, rh));
                                let id = ui.scope_id().with(("cell", ci, ri));
                                let resp = ui.interact(r, id, Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                                let tg = targeted.get(&(ci, ri as u32));
                                let is_pending = matches!(
                                    self.pending_target,
                                    Some(Pick::Excel { sheet: ps, col: pc, row: pr }) if ps == s && pc == ci && pr == ri as u32
                                );
                                let preview_txt = self
                                    .hovered_excel_cell
                                    .filter(|_| !preview_lines.is_empty())
                                    .and_then(|(hc, hr)| preview_grid_offset(self.prefs.fill_down, ci as usize, ri, hc as usize, hr as usize))
                                    .and_then(|k| preview_lines.get(k).map(|s| s.as_str()));
                                let old = doc.value(s, ci, ri as u32);
                                let mut badge_str: Option<(String, Color32)> = None;
                                if is_pending {
                                    painter.rect_filled(r, CornerRadius::ZERO, p.warn.gamma_multiply(0.22));
                                } else if preview_txt.is_some() {
                                    painter.rect_filled(r, CornerRadius::ZERO, p.accent_soft.gamma_multiply(0.75));
                                } else if let Some((mi, _)) = tg {
                                    let hot = self.active == Some(*mi) || self.hovered_mapping == Some(*mi);
                                    painter.rect_filled(r, CornerRadius::ZERO, if hot { p.accent.gamma_multiply(0.42) } else { p.accent_soft });
                                    badge_str = Some((format!("#{}", mi + 1), if hot { p.accent } else { p.accent.gamma_multiply(0.85) }));
                                } else if resp.hovered() {
                                    painter.rect_filled(r, CornerRadius::ZERO, ui.visuals().widgets.hovered.weak_bg_fill);
                                }
                                painter.rect_stroke(r, CornerRadius::ZERO, Stroke::new(grid_w, grid_line), StrokeKind::Inside);
                                if is_pending {
                                    painter.rect_stroke(r, CornerRadius::ZERO, Stroke::new(theme::px_stroke(1.8, ppp), p.warn), StrokeKind::Inside);
                                } else if preview_txt.is_some() {
                                    painter.rect_stroke(r, CornerRadius::ZERO, Stroke::new(theme::px_stroke(1.4, ppp), p.accent), StrokeKind::Inside);
                                } else if let Some((mi, _)) = tg
                                    && (self.active == Some(*mi) || self.hovered_mapping == Some(*mi))
                                {
                                    painter.rect_stroke(r, CornerRadius::ZERO, Stroke::new(theme::px_stroke(1.5, ppp), p.accent), StrokeKind::Inside);
                                }
                                let (txt, col): (&str, _) = if let Some(ptxt) = preview_txt {
                                    (ptxt, p.accent)
                                } else {
                                    match tg {
                                        Some((_, v)) if !v.is_empty() => (v, p.accent),
                                        Some(_) => (&old, p.muted),
                                        None => (&old, text_col),
                                    }
                                };
                                let tag_reserve = if badge_str.is_some() { 26.0 } else { 0.0 };
                                if !txt.is_empty() {
                                    let mut job = LayoutJob::simple_singleline(txt.replace('\n', " "), theme::font(12.5, ppp), col);
                                    job.wrap.max_width = (cw - 8.0 - tag_reserve).max(16.0);
                                    job.wrap.max_rows = 1;
                                    job.wrap.break_anywhere = true;
                                    job.wrap.overflow_character = Some('…');
                                    let g = painter.layout_job(job);
                                    painter.galley(egui::pos2(r.left() + 4.0, r.center().y - g.size().y / 2.0), g, col);
                                }
                                if let Some((lbl, bg)) = badge_str {
                                    let g = painter.layout_no_wrap(lbl, theme::font(9.5, ppp), Color32::WHITE);
                                    let bw = (g.size().x + 6.0).max(16.0);
                                    let br = Rect::from_min_size(egui::pos2(r.right() - bw - 3.0, r.center().y - 7.0), egui::vec2(bw, 14.0));
                                    painter.rect_filled(br, CornerRadius::same(3), bg);
                                    painter.galley(br.center() - g.size() / 2.0, g, Color32::WHITE);
                                }
                                let in_data_area = resp
                                    .hover_pos()
                                    .or_else(|| resp.interact_pointer_pos())
                                    .is_none_or(|pt| pt.y >= clip.top() + rh && pt.x >= clip.left() + hw);
                                if resp.hovered() && in_data_area {
                                    self.next_hovered_excel_cell = Some((ci, ri as u32));
                                    if let Some((mi, _)) = tg {
                                        self.next_hovered_mapping = Some(*mi);
                                    }
                                    let addr = format!("{}{}", col_letter(ci), ri);
                                    let mut tip = match tg {
                                        Some((mi, v)) => trf("{}  ·  映射 #{}\n原值：{}\n新值：{}", &[&addr, &(mi + 1), &(if old.is_empty() { tr("（空）") } else { &old }), &v]),
                                        None => format!("{addr}\n{}", if old.is_empty() { tr("（空）") } else { &old }),
                                    };
                                    if let Some(ptxt) = preview_txt {
                                        tip.push('\n');
                                        tip.push_str(&trf("将填入：{}", &[&(if ptxt.is_empty() { tr("（空）") } else { ptxt })]));
                                    }
                                    resp.clone().on_hover_text(tip);
                                }
                                if resp.clicked() && in_data_area {
                                    pick = Some(Pick::Excel { sheet: s, col: ci, row: ri as u32 });
                                }
                            }
                        }
                        // Sticky row numbers & sticky column letters
                        let painter = ui.painter();
                        for (hr, ri) in row_nums {
                            painter.rect_filled(hr, CornerRadius::ZERO, header_bg);
                            painter.text(hr.center(), Align2::CENTER_CENTER, ri.to_string(), theme::font(11.0, ppp), p.muted);
                            painter.rect_stroke(hr, CornerRadius::ZERO, Stroke::new(grid_w, grid_line), StrokeKind::Inside);
                        }
                        let header_y = clip.top();
                        for ci in vis_cols {
                            let cr = Rect::from_min_size(egui::pos2(grid_x0 + cw * (ci - 1) as f32, header_y), egui::vec2(cw, rh));
                            painter.rect_filled(cr, CornerRadius::ZERO, header_bg);
                            painter.text(cr.center(), Align2::CENTER_CENTER, col_letter(ci), theme::font(11.5, ppp), p.muted);
                            painter.rect_stroke(cr, CornerRadius::ZERO, Stroke::new(grid_w, grid_line), StrokeKind::Inside);
                        }
                        let corner = Rect::from_min_size(egui::pos2(clip.left().max(grid_x0 - hw), header_y), egui::vec2(hw, rh));
                        painter.rect_filled(corner, CornerRadius::ZERO, header_bg);
                        painter.rect_stroke(corner, CornerRadius::ZERO, Stroke::new(grid_w, grid_line), StrokeKind::Inside);
                    });
                });
            }
            Target::Word { doc, .. } => {
                let mut placeholder_map: HashMap<String, usize> = HashMap::new();
                let mut table_map: HashMap<(usize, usize, usize), (usize, bool)> = HashMap::new();
                let mut para_map: HashMap<usize, (usize, bool, String)> = HashMap::new();
                let mut replaces: Vec<(usize, String, String)> = Vec::new();
                let mut appends: Vec<(usize, String)> = Vec::new();
                for (i, m) in self.mappings.iter().enumerate() {
                    match m.kind {
                        FillKind::WordReplace if !m.target.is_empty() => {
                            placeholder_map.insert(m.target.clone(), i);
                            if m.enabled {
                                replaces.push((i, m.target.clone(), m.value.clone()));
                            }
                        }
                        FillKind::WordTable => {
                            if let Some(k) = parse_table_target(&m.target) {
                                table_map.insert(k, (i, m.enabled));
                            }
                        }
                        FillKind::WordPara if m.enabled => {
                            if let Some((idx, append)) = parse_para_target(&m.target) {
                                para_map.insert(idx - 1, (i, append, m.value.clone()));
                            }
                        }
                        FillKind::WordAppend if m.enabled => {
                            appends.push((i, m.value.clone()));
                        }
                        _ => {}
                    }
                }
                let mapping_values: Vec<String> = self.mappings.iter().map(|m| m.value.clone()).collect();

                toolbar.show(ui, |ui| {
                    let single_row_actions = ui.available_width() >= 780.0;
                    let compact_mode = ui.available_width() < 380.0;
                    ui.horizontal(|ui| {
                        let prev_mode = self.word_mode;
                        segmented(
                            ui,
                            "word_mode",
                            &mut self.word_mode,
                            &[
                                (WordMode::Preview, Some(Icon::Eye), tr("预览")),
                                (WordMode::Edit, Some(Icon::Edit), tr("编辑")),
                            ],
                            compact_mode,
                            dark,
                        );
                        if self.word_mode != prev_mode
                            && self.word_mode != WordMode::Preview
                            && self.word_focus.is_none()
                            && self.word_focus_req.is_none()
                        {
                            self.word_focus_req = first_word_focus_in_doc(doc);
                        }
                        if single_row_actions && self.word_mode != WordMode::Preview {
                            ui.add_space(4.0);
                            vdivider(ui);
                            self.word_edit_actions(ui, doc, &mut do_save);
                        }
                        actions = target_actions(ui, self.active, dark);
                    });
                    if !single_row_actions && self.word_mode != WordMode::Preview {
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            self.word_edit_actions(ui, doc, &mut do_save);
                        });
                    }
                    if !doc.placeholders.is_empty() || self.word_mode != WordMode::Edit {
                        ui.add_space(4.0);
                        ui.separator();
                        ui.add_space(2.0);
                        egui::ScrollArea::horizontal().id_salt("phs").show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 5.0;
                                for (i, ph) in doc.placeholders.iter().enumerate() {
                                    let used = placeholder_map.contains_key(ph);
                                    let pending = self.pending_target == Some(Pick::Placeholder(i));
                                    let resp = choice_chip(ui, used || pending, ph, false, dark);
                                    if pending {
                                        ui.painter().rect_stroke(resp.rect, CornerRadius::same(7), Stroke::new(1.5, p.warn), StrokeKind::Inside);
                                    }
                                    if resp.hovered() {
                                        self.next_hovered_word_pick = Some(Pick::Placeholder(i));
                                        if let Some(&mi) = placeholder_map.get(ph) {
                                            self.next_hovered_mapping = Some(mi);
                                        }
                                        if !self.selected.is_empty() && self.active.is_none() {
                                            let preview = self.selected_values().first().cloned().unwrap_or_default();
                                            resp.clone().on_hover_text(trf("将填入：{}", &[&(if preview.is_empty() { tr("（空）") } else { &preview })]));
                                        }
                                    }
                                    if resp.clicked() {
                                        pick = Some(Pick::Placeholder(i));
                                    }
                                }
                                let pending_app = self.pending_target == Some(Pick::Append);
                                let app_resp = choice_chip(ui, pending_app, tr("文末追加"), false, dark);
                                if pending_app {
                                    ui.painter().rect_stroke(app_resp.rect, CornerRadius::same(7), Stroke::new(1.5, p.warn), StrokeKind::Inside);
                                }
                                if app_resp.hovered() {
                                    self.next_hovered_word_pick = Some(Pick::Append);
                                }
                                if app_resp.clicked() {
                                    pick = Some(Pick::Append);
                                }
                            });
                        });
                    }
                });
                ui.add_space(6.0);

                match self.word_mode {
                    WordMode::Edit => {
                        self.word_editor_pane(ui, doc, &table_map, false);
                    }
                    WordMode::Preview => {
                        self.word_preview_pane(ui, doc, &table_map, &para_map, &replaces, &appends, &mapping_values, &mut pick, false);
                    }
                }
            }
        }
        self.target = Some(target);
        if let Some(pk) = pick {
            self.apply_pick(pk, now);
        }
        if do_save {
            self.do_fill(now);
        }
        let (open, reload, close) = actions;
        if open {
            if let Some(t) = &self.target {
                open_external(t.path());
            }
        }
        if reload {
            self.reload_target();
        }
        if close {
            self.target = None;
            self.pending_target = None;
            self.word_focus = None;
            self.word_cursor_char = 0;
            self.word_focus_req = None;
        }
    }

    pub(super) fn word_edit_actions(&mut self, ui: &mut egui::Ui, doc: &mut WordDoc, do_save: &mut bool) {
        let dark = self.prefs.dark;
        let p = palette(dark);
        if icons::button(ui, Icon::Plus, tr("新增段落")).clicked() {
            let bi = doc.add_para();
            self.word_focus_req = Some((WordFocus::Para(bi), Some(0)));
        }
        if !self.selected.is_empty() && self.word_focus.is_some() {
            if button(ui, Some(Icon::ArrowDown), tr("插入选中"), Btn::Secondary, dark).clicked() {
                let txt = self.selected_joined_text();
                insert_into_word_focus_state(
                    doc,
                    &mut self.word_focus,
                    &mut self.word_cursor_char,
                    &mut self.word_focus_req,
                    &txt,
                );
            }
        }
        if doc.is_dirty() {
            ui.add_space(2.0);
            badge(ui, tr("已修改"), p.warn);
            if icons::button(ui, Icon::Refresh, tr("还原编辑")).clicked() {
                doc.revert_edits();
                self.word_doc_gen = self.word_doc_gen.wrapping_add(1);
                self.word_heights.clear();
                self.word_edit_heights.clear();
                self.word_table_heights.clear();
                self.word_prev_table_heights.clear();
                if matches!(self.word_focus, Some(WordFocus::Para(bi)) if bi >= doc.orig_block_count()) {
                    self.word_focus = None;
                    self.word_cursor_char = 0;
                }
                clamp_word_cursor(doc, self.word_focus, &mut self.word_cursor_char);
                if self.word_focus.is_none() {
                    self.word_focus_req = first_word_focus_in_doc(doc);
                }
            }
            if button(ui, Some(Icon::Download), tr("保存…"), Btn::Primary, dark).clicked() {
                *do_save = true;
            }
        }
    }

    pub(super) fn word_focus_label(&self) -> Option<String> {
        match self.word_focus? {
            WordFocus::Para(bi) => Some(trf("段落 {} · 光标 {}", &[&(bi + 1), &self.word_cursor_char])),
            WordFocus::Cell { t, r, c, .. } => Some(trf("表格 {} ({},{}) · 光标 {}", &[&t, &r, &c, &self.word_cursor_char])),
        }
    }

    pub(super) fn word_editor_pane(
        &mut self,
        ui: &mut egui::Ui,
        doc: &mut WordDoc,
        table_map: &HashMap<(usize, usize, usize), (usize, bool)>,
        show_header: bool,
    ) {
        let p = palette(self.prefs.dark);
        let ctx = ui.ctx().clone();
        let ppp = ctx.pixels_per_point();
        let grid_w = theme::grid_stroke(ppp);
        card_frame(&p, ppp, egui::Margin::ZERO).inner_margin(egui::Margin::same(1)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            if show_header || self.word_focus.is_some() {
                let focus_label = self.word_focus_label();
                pane_header(ui, &p, Icon::Edit, tr("编辑文档"), focus_label.as_deref());
            }
            let h_pad = if ui.available_width() < 520.0 { 16 } else { 28 };
            egui::ScrollArea::vertical().auto_shrink([false, false]).id_salt("wordedit").show(ui, |ui| {
                egui::Frame::new().inner_margin(egui::Margin::symmetric(h_pad, 18)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let vis_blocks = visible_word_blocks(doc);
                    let width = ui.available_width();
                    if self.word_edit_heights.len() != vis_blocks.len() || (self.word_edit_heights_width - width).abs() > 0.5 {
                        self.word_edit_heights = vec![0.0; vis_blocks.len()];
                        self.word_edit_heights_width = width;
                        self.word_table_heights.clear();
                    }
                    let orig_count = doc.orig_block_count();
                    let clip = ui.clip_rect();
                    let mut tcount = 0usize;
                    let mut remove_para: Option<usize> = None;
                    for (vi, &bi) in vis_blocks.iter().enumerate() {
                        if matches!(doc.blocks[bi], Block::Table(_)) {
                            tcount += 1;
                        }
                        let force_show = self.word_focus_req.as_ref().is_some_and(|(f, _)| focus_in_block(*f, bi))
                            || self.word_focus.as_ref().is_some_and(|f| focus_in_block(*f, bi));
                        let top = ui.cursor().top();
                        let known = self.word_edit_heights[vi];
                        if !force_show && known > 0.0 && (top > clip.bottom() || top + known < clip.top()) {
                            ui.add_space(known);
                            continue;
                        }
                        let bid = doc.block_id(bi);
                        let mut para_edit: Option<String> = None;
                        let mut cell_edits: Vec<(usize, usize, String)> = Vec::new();
                        match &doc.blocks[bi] {
                            Block::Para { text, style } => {
                                let mut buf = text.clone();
                                let this_focus = WordFocus::Para(bi);
                                let edit_id = ui.make_persistent_id(("word_para_edit", self.word_doc_gen, bid));
                                let requested = apply_word_focus_req(&ctx, &mut self.word_focus_req, this_focus, edit_id, &buf);
                                let has_focus = ctx.memory(|m| m.has_focus(edit_id));
                                let is_last_focus = self.word_focus == Some(this_focus);
                                let is_added = bi >= orig_count;
                                let font_size = style.font_size.unwrap_or(if style.bold { 14.5 } else { 13.5 });
                                let text_col = if style.bold { ui.visuals().strong_text_color() } else { ui.visuals().text_color() };
                                let align2 = match style.align {
                                    ParaAlign::Left => Align2::LEFT_TOP,
                                    ParaAlign::Center => Align2::CENTER_TOP,
                                    ParaAlign::Right => Align2::RIGHT_TOP,
                                };
                                let stroke = if has_focus {
                                    Stroke::new(1.5, p.accent)
                                } else if is_last_focus {
                                    Stroke::new(1.0, p.accent.gamma_multiply(0.55))
                                } else if is_added {
                                    Stroke::new(1.0, p.border)
                                } else {
                                    Stroke::NONE
                                };
                                let fill = if has_focus { p.accent_soft.gamma_multiply(0.28) } else { Color32::TRANSPARENT };
                                let mut hovered_edit = false;
                                let frame_resp = egui::Frame::new()
                                    .fill(fill)
                                    .stroke(stroke)
                                    .corner_radius(CornerRadius::same(6))
                                    .inner_margin(egui::Margin::symmetric(6, 3))
                                    .show(ui, |ui| {
                                        let row_w = ui.available_width();
                                        let edit_w = if is_added { (row_w - 26.0).max(40.0) } else { row_w };
                                        let mut show_edit = |ui: &mut egui::Ui, w: f32| {
                                            let show_hint = buf.is_empty() && (is_added || has_focus);
                                            let mut te = egui::TextEdit::multiline(&mut buf)
                                                .id(edit_id)
                                                .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(2, 1)))
                                                .desired_rows(1)
                                                .desired_width(w)
                                                .font(FontId::proportional(font_size))
                                                .text_color(text_col)
                                                .align(align2);
                                            if show_hint {
                                                te = te.hint_text(tr("输入内容…"));
                                            }
                                            let out = te.show(ui);
                                            if out.response.response.changed() {
                                                para_edit = Some(buf.clone());
                                            }
                                            if out.response.response.has_focus() || requested {
                                                self.word_focus = Some(this_focus);
                                                if let Some(cr) = out.cursor_range {
                                                    self.word_cursor_char = cr.primary.index.into();
                                                }
                                            }
                                            if requested {
                                                ui.scroll_to_rect(out.response.response.rect, None);
                                            }
                                            out.response.response.hovered()
                                        };
                                        if is_added {
                                            ui.horizontal(|ui| {
                                                hovered_edit = show_edit(ui, edit_w);
                                                if icons::small_button(ui, Icon::Close, tr("删除")).clicked() {
                                                    remove_para = Some(bi);
                                                }
                                            });
                                        } else {
                                            hovered_edit = show_edit(ui, edit_w);
                                        }
                                    });
                                if !has_focus && !is_last_focus && (hovered_edit || frame_resp.response.hovered()) {
                                    ui.painter().rect_stroke(frame_resp.response.rect, CornerRadius::same(6), Stroke::new(1.0, p.border), StrokeKind::Inside);
                                }
                            }
                            Block::Table(rows) => {
                                ui.add_space(4.0);
                                ui.label(RichText::new(trf("表格 {}", &[&tcount])).small().color(p.muted));
                                let ncols = rows.iter().map(|r| r.len()).max().unwrap_or(0).max(1);
                                let cw = ((ui.available_width() - 4.0) / ncols as f32).clamp(80.0, 240.0);
                                let row_heights = self.word_table_heights.entry(bi).or_default();
                                if row_heights.len() != rows.len() {
                                    *row_heights = vec![0.0; rows.len()];
                                }
                                egui::ScrollArea::horizontal().id_salt(("wt_ed_scroll", self.word_doc_gen, bid)).show(ui, |ui| {
                                    for (ri, row) in rows.iter().enumerate() {
                                        let row_top_cur = ui.cursor().top();
                                        let force_row = self.word_focus_req.as_ref().is_some_and(|(f, _)| matches!(f, WordFocus::Cell { block, r, .. } if *block == bi && *r == ri + 1))
                                            || self.word_focus.as_ref().is_some_and(|f| matches!(f, WordFocus::Cell { block, r, .. } if *block == bi && *r == ri + 1));
                                        let known_rh = row_heights[ri];
                                        if !force_row && ((known_rh > 0.0 && (row_top_cur > clip.bottom() || row_top_cur + known_rh < clip.top())) || (known_rh == 0.0 && row_top_cur > clip.bottom() + 40.0)) {
                                            ui.allocate_exact_size(egui::vec2(cw * ncols as f32, if known_rh > 0.0 { known_rh } else { 28.0 }), Sense::hover());
                                            continue;
                                        }
                                        let bg_idx = ui.painter().add(egui::Shape::Noop);
                                        let mut cell_info = Vec::with_capacity(row.len());
                                        let row_resp = ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing = Vec2::ZERO;
                                            for (ci, cell) in row.iter().enumerate() {
                                                let key = (tcount, ri + 1, ci + 1);
                                                let this_focus = WordFocus::Cell { block: bi, t: key.0, r: key.1, c: key.2 };
                                                let edit_id = ui.make_persistent_id(("word_cell_edit", self.word_doc_gen, bid, ri, ci));
                                                let mut buf = cell.clone();
                                                let requested = apply_word_focus_req(&ctx, &mut self.word_focus_req, this_focus, edit_id, &buf);
                                                let has_focus = ctx.memory(|m| m.has_focus(edit_id));
                                                let is_last_focus = self.word_focus == Some(this_focus);
                                                let is_mapped = table_map.get(&key).is_some_and(|(_, en)| *en);
                                                let cell_ui = ui.allocate_ui_with_layout(egui::vec2(cw, 28.0), Layout::top_down(Align::Min), |ui| {
                                                    ui.set_min_width(cw);
                                                    ui.set_max_width(cw);
                                                    let te = egui::TextEdit::multiline(&mut buf)
                                                        .id(edit_id)
                                                        .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(6, 5)))
                                                        .desired_rows(1)
                                                        .desired_width(cw)
                                                        .font(FontId::proportional(12.5))
                                                        .text_color(if is_mapped { p.accent } else { ui.visuals().text_color() });
                                                    let out = te.show(ui);
                                                    if out.response.response.changed() {
                                                        cell_edits.push((key.1, key.2, buf));
                                                    }
                                                    if out.response.response.has_focus() || requested {
                                                        self.word_focus = Some(this_focus);
                                                        if let Some(cr) = out.cursor_range {
                                                            self.word_cursor_char = cr.primary.index.into();
                                                        }
                                                    }
                                                    if requested {
                                                        ui.scroll_to_rect(out.response.response.rect, None);
                                                    }
                                                    out.response.response.hovered()
                                                });
                                                cell_info.push((cell_ui.response.rect, has_focus, is_last_focus, is_mapped, cell_ui.inner));
                                            }
                                        });
                                        let row_h = row_resp.response.rect.height().max(28.0);
                                        row_heights[ri] = row_h;
                                        let row_top = row_resp.response.rect.top();
                                        let mut bg_shapes = Vec::new();
                                        let mut focus_rect: Option<(Rect, Stroke)> = None;
                                        for (crect, has_focus, is_last_focus, is_mapped, hovered) in cell_info {
                                            let r = Rect::from_min_size(egui::pos2(crect.left(), row_top), egui::vec2(cw, row_h));
                                            let fill = if has_focus {
                                                p.accent_soft.gamma_multiply(0.32)
                                            } else if is_mapped {
                                                p.accent_soft.gamma_multiply(0.45)
                                            } else if hovered {
                                                ui.visuals().widgets.hovered.weak_bg_fill
                                            } else {
                                                Color32::TRANSPARENT
                                            };
                                            if fill != Color32::TRANSPARENT {
                                                bg_shapes.push(egui::Shape::rect_filled(r, CornerRadius::ZERO, fill));
                                            }
                                            ui.painter().rect_stroke(r, CornerRadius::ZERO, Stroke::new(grid_w, p.border), StrokeKind::Inside);
                                            if has_focus {
                                                focus_rect = Some((r, Stroke::new(theme::px_stroke(1.5, ppp), p.accent)));
                                            } else if is_last_focus && focus_rect.is_none() {
                                                focus_rect = Some((r, Stroke::new(theme::px_stroke(1.2, ppp), p.accent.gamma_multiply(0.6))));
                                            }
                                        }
                                        ui.painter().set(bg_idx, bg_shapes);
                                        if let Some((r, st)) = focus_rect {
                                            ui.painter().rect_stroke(r, CornerRadius::ZERO, st, StrokeKind::Inside);
                                        }
                                    }
                                });
                                ui.add_space(6.0);
                            }
                        }
                        if let Some(new_text) = para_edit {
                            doc.edit_para(bi, new_text);
                        }
                        for (r, c, val) in cell_edits {
                            doc.edit_cell(bi, tcount, r, c, val);
                        }
                        self.word_edit_heights[vi] = ui.cursor().top() - top;
                    }
                    if let Some(bi) = remove_para
                        && doc.remove_added_para(bi)
                    {
                        self.word_edit_heights.clear();
                        self.word_heights.clear();
                        self.word_focus = match self.word_focus {
                            Some(WordFocus::Para(k)) if k == bi => None,
                            Some(WordFocus::Para(k)) if k > bi => Some(WordFocus::Para(k - 1)),
                            Some(WordFocus::Cell { block, t, r, c }) if block > bi => Some(WordFocus::Cell { block: block - 1, t, r, c }),
                            other => other,
                        };
                        clamp_word_cursor(doc, self.word_focus, &mut self.word_cursor_char);
                    }
                    if doc.orig_block_count() > 800 {
                        ui.label(RichText::new(tr("……（仅编辑前 800 段）")).color(p.muted));
                    }
                    ui.add_space(6.0);
                    if button(ui, Some(Icon::Plus), tr("新增段落"), Btn::Secondary, self.prefs.dark).clicked() {
                        let bi = doc.add_para();
                        self.word_focus_req = Some((WordFocus::Para(bi), Some(0)));
                    }
                });
            });
        });
    }

    pub(super) fn word_preview_pane(
        &mut self,
        ui: &mut egui::Ui,
        doc: &WordDoc,
        table_map: &HashMap<(usize, usize, usize), (usize, bool)>,
        para_map: &HashMap<usize, (usize, bool, String)>,
        replaces: &[(usize, String, String)],
        appends: &[(usize, String)],
        mapping_values: &[String],
        pick: &mut Option<Pick>,
        show_header: bool,
    ) {
        let p = palette(self.prefs.dark);
        let ppp = ui.ctx().pixels_per_point();
        let grid_w = theme::grid_stroke(ppp);
        let text_col = ui.visuals().text_color();
        let strong_col = ui.visuals().strong_text_color();
        let ph_index: HashMap<&str, usize> = doc.placeholders.iter().enumerate().map(|(i, s)| (s.as_str(), i)).collect();
        let can_preview_sel = !self.selected.is_empty() && self.active.is_none();
        let preview_lines: Vec<String> = if can_preview_sel { self.selected_values() } else { Vec::new() };
        let hovered_pick = if can_preview_sel { self.hovered_word_pick.clone() } else { None };
        let effective_replaces_storage: Option<Vec<(usize, String, String)>> = if let Some(Pick::Placeholder(pi)) = hovered_pick
            && let Some(ph_name) = doc.placeholders.get(pi)
        {
            let val = if preview_lines.len() == 1 {
                preview_lines[0].clone()
            } else {
                preview_lines.join(" ")
            };
            let mut list: Vec<(usize, String, String)> = replaces.iter().filter(|(_, f, _)| f != ph_name).cloned().collect();
            list.push((usize::MAX, ph_name.clone(), val));
            Some(list)
        } else {
            None
        };
        let active_replaces: &[(usize, String, String)] = effective_replaces_storage.as_deref().unwrap_or(replaces);
        card_frame(&p, ppp, egui::Margin::ZERO).inner_margin(egui::Margin::same(1)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            if show_header {
                pane_header(ui, &p, Icon::Eye, tr("实时预览"), None);
            }
            let h_pad = if ui.available_width() < 520.0 { 16 } else { 28 };
            egui::ScrollArea::vertical().auto_shrink([false, false]).id_salt("wordprev").show(ui, |ui| {
                egui::Frame::new().inner_margin(egui::Margin::symmetric(h_pad, 18)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let vis_blocks = visible_word_blocks(doc);
                    let width = ui.available_width();
                    if self.word_heights.len() != vis_blocks.len() || (self.word_heights_width - width).abs() > 0.5 {
                        self.word_heights = vec![0.0; vis_blocks.len()];
                        self.word_heights_width = width;
                        self.word_prev_table_heights.clear();
                    }
                    let clip = ui.clip_rect();
                    let mut tcount = 0usize;
                    for (vi, &bi) in vis_blocks.iter().enumerate() {
                        if matches!(doc.blocks[bi], Block::Table(_)) {
                            tcount += 1;
                        }
                        let top = ui.cursor().top();
                        let known = self.word_heights[vi];
                        if known > 0.0 && (top > clip.bottom() || top + known < clip.top()) {
                            ui.add_space(known);
                            continue;
                        }
                        match &doc.blocks[bi] {
                            Block::Para { text, style } => {
                                let mapped_para = para_map.get(&bi);
                                let sel_para = match &hovered_pick {
                                    Some(Pick::Para { block, append }) if *block == bi => Some(*append),
                                    _ => None,
                                };
                                let is_pending = matches!(self.pending_target, Some(Pick::Para { block, .. }) if block == bi);
                                let font_size = style.font_size.unwrap_or(if style.bold { 14.5 } else { 13.5 });
                                let font = FontId::proportional(font_size);
                                let wrap_w = if mapped_para.is_some() { (width - 34.0).max(20.0) } else { width };
                                // Whole paragraph replaced by a value: one accent-highlighted run
                                let highlighted = |val: &str| {
                                    let mut j = LayoutJob::default();
                                    j.halign = match style.align {
                                        ParaAlign::Left => Align::LEFT,
                                        ParaAlign::Center => Align::Center,
                                        ParaAlign::Right => Align::RIGHT,
                                    };
                                    j.wrap.max_width = wrap_w.max(20.0);
                                    if !val.is_empty() {
                                        let mut fmt = egui::TextFormat::simple(font.clone(), p.accent);
                                        fmt.background = p.accent_soft;
                                        j.append(val, 0.0, fmt);
                                    }
                                    j
                                };
                                let (mut job, ph_spans, mut empty) = if let Some(false) = sel_para
                                    && !self.selection_text.is_empty()
                                {
                                    (highlighted(&self.selection_text), Vec::new(), false)
                                } else if let Some((_, false, val)) = mapped_para {
                                    (highlighted(val), Vec::new(), val.is_empty())
                                } else {
                                    build_preview_job(
                                        text,
                                        style,
                                        wrap_w,
                                        &p,
                                        text_col,
                                        strong_col,
                                        active_replaces,
                                        &ph_index,
                                    )
                                };
                                if let Some((_, true, val)) = mapped_para
                                    && !val.is_empty()
                                {
                                    let mut fmt = egui::TextFormat::simple(font.clone(), p.accent);
                                    fmt.background = p.accent_soft;
                                    job.append(val, 0.0, fmt);
                                    empty = false;
                                }
                                if let Some(true) = sel_para
                                    && !self.selection_text.is_empty()
                                {
                                    let mut fmt = egui::TextFormat::simple(font.clone(), p.accent);
                                    fmt.background = p.accent_soft;
                                    job.append(&self.selection_text, 0.0, fmt);
                                    empty = false;
                                }

                                if empty {
                                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, 16.0), Sense::click());
                                    if is_pending {
                                        ui.painter().rect_filled(rect, CornerRadius::same(4), p.warn.gamma_multiply(0.18));
                                        ui.painter().rect_stroke(rect, CornerRadius::same(4), Stroke::new(1.5, p.warn), StrokeKind::Inside);
                                        ui.painter().text(
                                            rect.left_center() + egui::vec2(6.0, 0.0),
                                            Align2::LEFT_CENTER,
                                            tr("（已选目标）"),
                                            FontId::proportional(11.0),
                                            p.warn,
                                        );
                                    } else if let Some((mi, _, _)) = mapped_para {
                                        let hot = self.hovered_mapping == Some(*mi) || self.active == Some(*mi);
                                        ui.painter().rect_filled(rect, CornerRadius::same(4), if hot { p.accent.gamma_multiply(0.28) } else { p.accent_soft });
                                        paint_tag_pill(ui.painter(), egui::pos2(rect.right() - 28.0, rect.top() + 0.5), &format!("#{}", mi + 1), p.accent, Color32::WHITE);
                                    } else if resp.hovered() {
                                        ui.painter().rect_filled(rect, CornerRadius::same(4), p.hover);
                                        ui.painter().rect_stroke(rect, CornerRadius::same(4), Stroke::new(1.0, p.border), StrokeKind::Inside);
                                    }
                                    if resp.hovered() {
                                        self.next_hovered_word_pick = Some(Pick::Para { block: bi, append: false });
                                        if let Some((mi, _, _)) = mapped_para {
                                            self.next_hovered_mapping = Some(*mi);
                                        }
                                        resp.clone()
                                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                                            .on_hover_text(format!("{}\n{}", trf("段落 {}", &[&(bi + 1)]), tr("点击选择此空段落作为填入位置；双击编辑")));
                                    }
                                    if resp.double_clicked() {
                                        self.pending_target = None;
                                        self.word_mode = WordMode::Edit;
                                        self.word_focus_req = Some((WordFocus::Para(bi), Some(0)));
                                    } else if resp.clicked() {
                                        *pick = Some(Pick::Para { block: bi, append: false });
                                    }
                                } else {
                                    let galley = ui.painter().layout_job(job);
                                    let h = galley.size().y.max(18.0);
                                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, h), Sense::click());
                                    let bg_rect = rect.expand2(egui::vec2(4.0, 2.0));
                                    if is_pending {
                                        ui.painter().rect_filled(bg_rect, CornerRadius::same(4), p.warn.gamma_multiply(0.16));
                                        ui.painter().rect_stroke(bg_rect, CornerRadius::same(4), Stroke::new(1.5, p.warn), StrokeKind::Inside);
                                    } else if sel_para.is_some() {
                                        ui.painter().rect_filled(bg_rect, CornerRadius::same(4), p.accent_soft.gamma_multiply(0.45));
                                        ui.painter().rect_stroke(bg_rect, CornerRadius::same(4), Stroke::new(1.2, p.accent), StrokeKind::Inside);
                                    } else if let Some((mi, _, _)) = mapped_para {
                                        let hot = self.hovered_mapping == Some(*mi) || self.active == Some(*mi);
                                        ui.painter().rect_filled(bg_rect, CornerRadius::same(4), if hot { p.accent.gamma_multiply(0.24) } else { p.accent_soft.gamma_multiply(0.45) });
                                        if hot {
                                            ui.painter().rect_stroke(bg_rect, CornerRadius::same(4), Stroke::new(1.2, p.accent), StrokeKind::Inside);
                                        }
                                    } else if resp.hovered() {
                                        ui.painter().rect_filled(bg_rect, CornerRadius::same(4), p.hover.gamma_multiply(0.75));
                                    }
                                    let origin = match style.align {
                                        ParaAlign::Left => rect.left_top(),
                                        ParaAlign::Center => egui::pos2(rect.center().x, rect.top()),
                                        ParaAlign::Right => egui::pos2(rect.right(), rect.top()),
                                    };
                                    ui.painter().galley(origin, galley.clone(), text_col);
                                    if let Some((mi, _, _)) = mapped_para {
                                        let lbl = format!("#{}", mi + 1);
                                        let g = ui.painter().layout_no_wrap(lbl.clone(), FontId::proportional(10.0), Color32::WHITE);
                                        let bw = (g.size().x + 8.0).max(18.0);
                                        paint_tag_pill(ui.painter(), egui::pos2(bg_rect.right() - bw - 2.0, bg_rect.top() + 2.0), &lbl, p.accent, Color32::WHITE);
                                    }
                                    let mut hovered_ph: Option<(usize, &str)> = None;
                                    if let Some(pos) = resp.hover_pos() {
                                        let c = galley.cursor_from_pos(pos - origin);
                                        let b_off = galley.text().char_indices().nth(c.index.into()).map(|(b, _)| b).unwrap_or(galley.text().len());
                                        for (bs, be, pi, ph_str) in &ph_spans {
                                            if b_off >= *bs && b_off < *be {
                                                hovered_ph = Some((*pi, ph_str.as_str()));
                                                break;
                                            }
                                        }
                                    }
                                    if let Some((pi, ph_str)) = hovered_ph {
                                        self.next_hovered_word_pick = Some(Pick::Placeholder(pi));
                                        let clicked = resp
                                            .clone()
                                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                                            .on_hover_text(trf("点击配对占位符 {}", &[&ph_str]))
                                            .clicked();
                                        if clicked {
                                            *pick = Some(Pick::Placeholder(pi));
                                        }
                                    } else {
                                        if resp.hovered() {
                                            self.next_hovered_word_pick = Some(Pick::Para { block: bi, append: !text.trim().is_empty() });
                                            if let Some((mi, _, _)) = mapped_para {
                                                self.next_hovered_mapping = Some(*mi);
                                            }
                                            resp.clone()
                                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                                .on_hover_text(format!("{}\n{}", trf("段落 {}", &[&(bi + 1)]), tr("点击选择此段落作为填入位置；双击编辑")));
                                        }
                                        if resp.double_clicked() {
                                            self.pending_target = None;
                                            let cpos: usize = resp
                                                .interact_pointer_pos()
                                                .map(|pos| galley.cursor_from_pos(pos - origin).index.into())
                                                .unwrap_or(0);
                                            self.word_mode = WordMode::Edit;
                                            self.word_focus_req = Some((WordFocus::Para(bi), Some(cpos)));
                                        } else if resp.clicked() {
                                            *pick = Some(Pick::Para { block: bi, append: !text.trim().is_empty() });
                                        }
                                    }
                                }
                            }
                            Block::Table(rows) => {
                                ui.add_space(4.0);
                                ui.label(RichText::new(trf("表格 {}", &[&tcount])).small().color(p.muted));
                                let ncols = rows.iter().map(|r| r.len()).max().unwrap_or(0).max(1);
                                let cw = ((ui.available_width() - 4.0) / ncols as f32).clamp(70.0, 220.0);
                                let row_heights = self.word_prev_table_heights.entry(bi).or_default();
                                if row_heights.len() != rows.len() {
                                    *row_heights = vec![0.0; rows.len()];
                                }
                                egui::ScrollArea::horizontal().id_salt(("wt_prev_scroll", bi)).show(ui, |ui| {
                                    for (ri, row) in rows.iter().enumerate() {
                                        let row_top_cur = ui.cursor().top();
                                        let known_rh = row_heights[ri];
                                        if (known_rh > 0.0 && (row_top_cur > clip.bottom() || row_top_cur + known_rh < clip.top()))
                                            || (known_rh == 0.0 && row_top_cur > clip.bottom() + 40.0)
                                        {
                                            ui.allocate_exact_size(egui::vec2(cw * ncols as f32, if known_rh > 0.0 { known_rh } else { 28.0 }), Sense::hover());
                                            continue;
                                        }
                                        let mut row_galleys = Vec::with_capacity(row.len());
                                        let mut row_h = 28.0_f32;
                                        for (ci, cell) in row.iter().enumerate() {
                                            let key = (tcount, ri + 1, ci + 1);
                                            let mapped = table_map.get(&key).filter(|(_, en)| *en).map(|(i, _)| *i);
                                            let preview_val = if let Some(Pick::Table { t: ht, r: hr, c: hc }) = hovered_pick
                                                && !preview_lines.is_empty()
                                                && key.0 == ht
                                            {
                                                preview_grid_offset(self.prefs.fill_down, key.2, key.1, hc, hr)
                                                    .and_then(|k| preview_lines.get(k))
                                            } else {
                                                None
                                            };
                                            let g = if let Some(pv) = preview_val {
                                                let mut job = LayoutJob::simple(pv.replace('\n', " "), FontId::proportional(12.5), p.accent, (cw - 10.0).max(20.0));
                                                job.wrap.max_rows = 3;
                                                job.wrap.break_anywhere = true;
                                                job.wrap.overflow_character = Some('…');
                                                ui.painter().layout_job(job)
                                            } else if let Some(mi) = mapped {
                                                let mut job = LayoutJob::simple(mapping_values[mi].replace('\n', " "), FontId::proportional(12.5), p.accent, (cw - 10.0).max(20.0));
                                                job.wrap.max_rows = 3;
                                                job.wrap.break_anywhere = true;
                                                job.wrap.overflow_character = Some('…');
                                                ui.painter().layout_job(job)
                                            } else {
                                                let cell_clean = cell.replace('\n', " ");
                                                let (mut job, _, _) = build_preview_job(
                                                    &cell_clean,
                                                    &crate::docx::ParaStyle { align: ParaAlign::Left, bold: false, font_size: Some(12.5) },
                                                    (cw - 10.0).max(20.0),
                                                    &p,
                                                    text_col,
                                                    strong_col,
                                                    active_replaces,
                                                    &ph_index,
                                                );
                                                job.wrap.max_rows = 3;
                                                job.wrap.break_anywhere = true;
                                                job.wrap.overflow_character = Some('…');
                                                ui.painter().layout_job(job)
                                            };
                                            row_h = row_h.max(g.size().y + 10.0);
                                            row_galleys.push((key, mapped, preview_val, cell, g));
                                        }
                                        row_heights[ri] = row_h;
                                        let (row_rect, _) = ui.allocate_exact_size(egui::vec2(cw * ncols as f32, row_h), Sense::hover());
                                        if !ui.is_rect_visible(row_rect) {
                                            continue;
                                        }
                                        for (ci, (key, mapped, preview_val, cell, g)) in row_galleys.into_iter().enumerate() {
                                            let r = Rect::from_min_size(row_rect.min + egui::vec2(cw * ci as f32, 0.0), egui::vec2(cw, row_h));
                                            let resp = ui.interact(r, ui.scope_id().with(("wt", key)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                                            let is_pending = matches!(
                                                self.pending_target,
                                                Some(Pick::Table { t, r: pr, c: pc }) if (t, pr, pc) == key
                                            );
                                            if is_pending {
                                                ui.painter().rect_filled(r, CornerRadius::ZERO, p.warn.gamma_multiply(0.22));
                                            } else if preview_val.is_some() {
                                                ui.painter().rect_filled(r, CornerRadius::ZERO, p.accent_soft.gamma_multiply(0.75));
                                            } else if let Some(mi) = mapped {
                                                let hot = self.hovered_mapping == Some(mi) || self.active == Some(mi);
                                                ui.painter().rect_filled(r, CornerRadius::ZERO, if hot { p.accent.gamma_multiply(0.38) } else { p.accent_soft });
                                            } else if resp.hovered() {
                                                ui.painter().rect_filled(r, CornerRadius::ZERO, ui.visuals().widgets.hovered.weak_bg_fill);
                                            }
                                            ui.painter().rect_stroke(r, CornerRadius::ZERO, Stroke::new(grid_w, p.border), StrokeKind::Inside);
                                            if is_pending {
                                                ui.painter().rect_stroke(r, CornerRadius::ZERO, Stroke::new(theme::px_stroke(1.8, ppp), p.warn), StrokeKind::Inside);
                                            } else if preview_val.is_some() {
                                                ui.painter().rect_stroke(r, CornerRadius::ZERO, Stroke::new(theme::px_stroke(1.4, ppp), p.accent), StrokeKind::Inside);
                                            } else if let Some(mi) = mapped
                                                && (self.hovered_mapping == Some(mi) || self.active == Some(mi))
                                            {
                                                ui.painter().rect_stroke(r, CornerRadius::ZERO, Stroke::new(theme::px_stroke(1.5, ppp), p.accent), StrokeKind::Inside);
                                            }
                                            let c = if preview_val.is_some() || mapped.is_some() { p.accent } else { text_col };
                                            ui.painter().galley(egui::pos2(r.left() + 5.0, r.center().y - g.size().y / 2.0), g, c);
                                            if let Some(mi) = mapped {
                                                let lbl = format!("#{}", mi + 1);
                                                let tg = ui.painter().layout_no_wrap(lbl.clone(), FontId::proportional(9.5), Color32::WHITE);
                                                let bw = (tg.size().x + 6.0).max(16.0);
                                                paint_tag_pill(ui.painter(), egui::pos2(r.right() - bw - 2.0, r.top() + 2.0), &lbl, p.accent, Color32::WHITE);
                                            }
                                            let resp = if resp.hovered() {
                                                self.next_hovered_word_pick = Some(Pick::Table { t: key.0, r: key.1, c: key.2 });
                                                if let Some(mi) = mapped {
                                                    self.next_hovered_mapping = Some(mi);
                                                }
                                                let mut tip = trf("表格{} 第{}行 第{}列\n{}", &[&key.0, &key.1, &key.2, &(if cell.is_empty() { tr("（空）") } else { cell })]);
                                                if let Some(pv) = preview_val {
                                                    tip.push('\n');
                                                    tip.push_str(&trf("将填入：{}", &[&(if pv.is_empty() { tr("（空）") } else { pv })]));
                                                }
                                                resp.on_hover_text(tip)
                                            } else {
                                                resp
                                            };
                                            if resp.double_clicked() {
                                                self.pending_target = None;
                                                self.word_mode = WordMode::Edit;
                                                self.word_focus_req = Some((WordFocus::Cell { block: bi, t: key.0, r: key.1, c: key.2 }, Some(0)));
                                            } else if resp.clicked() {
                                                *pick = Some(Pick::Table { t: key.0, r: key.1, c: key.2 });
                                            }
                                        }
                                    }
                                });
                                ui.add_space(6.0);
                            }
                        }
                        self.word_heights[vi] = ui.cursor().top() - top;
                    }
                    if doc.orig_block_count() > 800 {
                        ui.label(RichText::new(tr("……（仅预览前 800 段）")).color(p.muted));
                    }
                    let hover_append = hovered_pick == Some(Pick::Append) && !self.selection_text.is_empty();
                    if !appends.is_empty() || hover_append {
                        ui.add_space(8.0);
                        ui.separator();
                        ui.add_space(4.0);
                        ui.label(RichText::new(tr("文末追加")).small().color(p.accent));
                        for (_, val) in appends {
                            if val.is_empty() {
                                continue;
                            }
                            egui::Frame::new()
                                .fill(p.accent_soft.gamma_multiply(0.5))
                                .corner_radius(CornerRadius::same(6))
                                .inner_margin(egui::Margin::symmetric(10, 6))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.label(RichText::new(val).color(p.accent));
                                });
                            ui.add_space(4.0);
                        }
                        if hover_append {
                            egui::Frame::new()
                                .fill(p.accent_soft.gamma_multiply(0.75))
                                .stroke(Stroke::new(theme::hairline(ppp), p.accent))
                                .corner_radius(CornerRadius::same(6))
                                .inner_margin(egui::Margin::symmetric(10, 6))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.label(RichText::new(&self.selection_text).color(p.accent));
                                });
                            ui.add_space(4.0);
                        }
                    }
                });
            });
        });
    }
}
