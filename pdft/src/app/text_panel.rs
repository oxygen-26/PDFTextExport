use super::*;

impl App {
    pub(super) fn pages_panel(&mut self, ui: &mut egui::Ui) {
        let p = palette(self.prefs.dark);
        let filtering = !self.filter.trim().is_empty();
        let mut goto = None;
        ui.horizontal(|ui| {
            ui.add_space(4.0);
            ui.label(RichText::new(tr("页面")).small().strong().color(p.muted));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(4.0);
                ui.label(RichText::new(self.pages.len().to_string()).small().color(p.muted));
            });
        });
        ui.add_space(4.0);
        egui::ScrollArea::vertical().auto_shrink([false, false]).show_rows(ui, 44.0, self.pages.len(), |ui, range| {
            ui.spacing_mut().item_spacing.y = 4.0;
            for i in range {
                let ps = &self.pages[i];
                let selected = i == self.current;
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 40.0), Sense::click());
                let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                let bg = if selected {
                    p.accent_soft
                } else if resp.hovered() {
                    p.hover
                } else {
                    Color32::TRANSPARENT
                };
                ui.painter().rect_filled(rect, CornerRadius::same(8), bg);
                if selected {
                    let bar = Rect::from_center_size(egui::pos2(rect.left() + 3.0, rect.center().y), egui::vec2(3.0, 20.0));
                    ui.painter().rect_filled(bar, CornerRadius::same(2), p.accent);
                }
                let ppp = ui.ctx().pixels_per_point();
                let title_color = if selected { p.accent } else { ui.visuals().strong_text_color() };
                ui.painter().text(
                    rect.left_center() + egui::vec2(12.0, -7.5),
                    Align2::LEFT_CENTER,
                    trf("第 {} 页", &[&(i + 1)]),
                    theme::font(13.0, ppp),
                    title_color,
                );
                let (sub, sub_col) = if !ps.done {
                    ("…".to_string(), p.accent)
                } else if ps.ocr_lang.is_some() {
                    (trf("OCR · {} 行", &[&ps.lines.len()]), p.muted)
                } else if ps.lines.is_empty() {
                    (tr("无文字").to_string(), p.muted)
                } else {
                    (trf("{} 行", &[&ps.lines.len()]), p.muted)
                };
                ui.painter().text(rect.left_center() + egui::vec2(12.0, 8.5), Align2::LEFT_CENTER, sub, theme::font(11.0, ppp), sub_col);
                let n = if filtering { self.page_hits(i).len() } else { 0 };
                if n > 0 {
                    let g = ui.painter().layout_no_wrap(n.to_string(), theme::font(10.5, ppp), Color32::WHITE);
                    let w = (g.size().x + 10.0).max(18.0);
                    let pill = Rect::from_center_size(rect.right_center() - egui::vec2(8.0 + w / 2.0, 0.0), egui::vec2(w, 16.0));
                    ui.painter().rect_filled(pill, CornerRadius::same(8), p.accent);
                    ui.painter().galley(pill.center() - g.size() / 2.0, g, Color32::WHITE);
                } else if let Some(note) = &ps.note {
                    let dot = Rect::from_center_size(rect.right_center() - egui::vec2(12.0, 0.0), Vec2::splat(13.0));
                    icons::paint(ui.painter(), dot, Icon::Alert, p.warn);
                    if resp.hovered() {
                        resp.clone().on_hover_text(note);
                    }
                }
                if resp.clicked() {
                    goto = Some(i);
                }
            }
        });
        if let Some(i) = goto {
            self.current = i;
            self.compute_hits();
            if self.tab == CenterTab::Target {
                self.tab = CenterTab::Pdf;
            }
        }
    }

    pub(super) fn text_panel(&mut self, ui: &mut egui::Ui) {
        let p = palette(self.prefs.dark);
        let dark = self.prefs.dark;
        let ctx = ui.ctx().clone();
        let now = Self::now(&ctx);
        // Search field with inline toggles
        let search_id = ui.scope_id().with("filter_input");
        let focused = ctx.memory(|m| m.has_focus(search_id));
        let border_col = if self.filter_error.is_some() { p.err } else if focused { p.accent } else { p.border };
        egui::Frame::new()
            .fill(ui.visuals().extreme_bg_color)
            .stroke(Stroke::new(1.0, border_col))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(egui::Margin { left: 10, right: 5, top: 3, bottom: 3 })
            .show(ui, |ui| {
                let row_w = ui.available_width();
                ui.allocate_ui_with_layout(egui::vec2(row_w, 24.0), Layout::left_to_right(Align::Center), |ui| {
                    ui.spacing_mut().interact_size.y = 24.0;
                    ui.spacing_mut().item_spacing.x = 4.0;
                    icons::show(ui, Icon::Search, 14.0, if focused { p.accent } else { p.muted });
                    ui.add_space(2.0);
                    let mut error_resp: Option<egui::Response> = None;
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 3.0;
                        chip_toggle(ui, &mut self.filter_extract, "$1", tr("仅取匹配"));
                        chip_toggle(ui, &mut self.filter_case, "Aa", tr("区分大小写"));
                        chip_toggle(ui, &mut self.filter_regex, ".*", tr("正则"));
                        if !self.filter.is_empty() && icons::small_button(ui, Icon::Close, tr("清空")).clicked() {
                            self.filter.clear();
                        }
                        let edit_w = (ui.available_width() - 2.0).max(40.0);
                        ui.allocate_ui_with_layout(egui::vec2(edit_w, 24.0), Layout::left_to_right(Align::Center), |ui| {
                            let r = ui.add(
                                egui::TextEdit::singleline(&mut self.filter)
                                    .id(search_id)
                                    .hint_text(format!("{} (Ctrl+F)", tr("搜索")))
                                    .frame(egui::Frame::NONE)
                                    .margin(egui::Margin::ZERO)
                                    .align(Align2::LEFT_CENTER)
                                    .min_size(egui::vec2(edit_w, 24.0))
                                    .desired_width(edit_w),
                            );
                            if self.focus_search {
                                r.request_focus();
                                self.focus_search = false;
                            }
                            error_resp = Some(r);
                        });
                    });
                    if let (Some(e), Some(r)) = (&self.filter_error, error_resp) {
                        r.on_hover_text(e);
                    }
                });
            });
        if let Some(err) = &self.filter_error {
            ui.add_space(3.0);
            ui.horizontal(|ui| {
                ui.add_space(2.0);
                icons::show(ui, Icon::Alert, 12.0, p.err);
                ui.add(egui::Label::new(RichText::new(err).small().color(p.err)).truncate());
            });
        }
        ui.add_space(3.0);
        let hits_len = self.hits().len();
        ui.horizontal(|ui| {
            segmented(ui, "scope", &mut self.filter_all, &[(false, None, tr("本页")), (true, None, tr("全部页"))], false, dark);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                if icons::button(ui, Icon::Check, &format!("{}  Ctrl+A", tr("全选"))).clicked() {
                    let prev_selected = self.selected.clone();
                    let keys: Vec<_> = self.hits().iter().map(|h| (h.page, h.idx)).collect();
                    self.selected.extend(keys);
                    self.sync_selection_after_change(&prev_selected, false);
                }
                if !self.selected.is_empty() {
                    badge_tinted(ui, &self.selected.len().to_string(), p.accent, p.accent_soft);
                } else if !self.pages.is_empty() {
                    let total: usize = if self.filter_all { self.pages.iter().map(|p| p.lines.len()).sum() } else { self.pages.get(self.current).map(|p| p.lines.len()).unwrap_or(0) };
                    let t = if self.filter.trim().is_empty() { total.to_string() } else { format!("{hits_len} / {total}") };
                    ui.label(RichText::new(t).small().color(p.muted));
                }
            });
        });
        ui.add_space(2.0);

        // Bottom actions (laid out first; selected editor and list take the rest)
        egui::Panel::bottom("text_actions").show_separator_line(false).frame(egui::Frame::new().inner_margin(egui::Margin { left: 0, right: 0, top: 8, bottom: 0 })).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                let label = if self.selected.is_empty() { tr("复制全部") } else { tr("复制选中") };
                if button(ui, Some(Icon::Copy), label, Btn::Primary, dark).on_hover_text("Ctrl+C").clicked() {
                    self.copy_selection(&ctx);
                }
                ui.add_enabled_ui(!self.selected.is_empty(), |ui| {
                    if button(ui, Some(Icon::Plus), tr("加入映射"), Btn::Secondary, dark).clicked() {
                        self.add_selection_as_mappings();
                    }
                });
                let export = button(ui, Some(Icon::Download), tr("导出"), Btn::Secondary, dark);
                egui::Popup::menu(&export).show(|ui| {
                    ui.set_min_width(180.0);
                    if ui.button(tr("文本文件 (.txt)")).clicked() {
                        ui.close();
                        self.export("txt", now);
                    }
                    if ui.button(tr("新 Word 文档 (.docx)")).clicked() {
                        ui.close();
                        self.export("docx", now);
                    }
                    if ui.button(tr("新 Excel 表格 (.xlsx)")).clicked() {
                        ui.close();
                        self.export("xlsx", now);
                    }
                });
            });
        });

        if !self.selected.is_empty() {
            let avail_h = ui.available_height();
            let card_h = (avail_h * 0.36).clamp(120.0, 240.0).min((avail_h - 90.0).max(90.0));
            egui::Panel::bottom("selected_text_box")
                .exact_size(card_h)
                .show_separator_line(false)
                .frame(egui::Frame::new().inner_margin(egui::Margin { left: 0, right: 0, top: 6, bottom: 0 }))
                .show(ui, |ui| self.selected_text_card(ui));
        }

        // Empty states when no PDF or zero hits
        if self.pages.is_empty() {
            let r = ui.available_rect_before_wrap();
            ui.scope_builder(egui::UiBuilder::new().max_rect(r), |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space((r.height() * 0.5 - 52.0).max(12.0));
                    let (ic, _) = ui.allocate_exact_size(Vec2::splat(44.0), Sense::hover());
                    ui.painter().rect_filled(ic, CornerRadius::same(12), ui.visuals().faint_bg_color);
                    icons::paint(ui.painter(), ic.shrink(11.0), Icon::TextBox, p.muted);
                    ui.add_space(10.0);
                    ui.label(RichText::new(tr("打开 PDF 后在此查看与筛选提取的文字")).color(p.muted));
                    ui.add_space(2.0);
                    ui.label(RichText::new(tr("支持关键词、正则过滤与一键加入映射")).small().color(p.muted.gamma_multiply(0.8)));
                });
            });
            return;
        }

        let n = self.hits().len();
        if n == 0 {
            let r = ui.available_rect_before_wrap();
            ui.scope_builder(egui::UiBuilder::new().max_rect(r), |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space((r.height() * 0.5 - 52.0).max(12.0));
                    if !self.filter.trim().is_empty() {
                        icons::show(ui, Icon::Search, 26.0, p.muted);
                        ui.add_space(8.0);
                        ui.label(RichText::new(tr("没有匹配的内容")).color(p.muted));
                        ui.add_space(10.0);
                        if button(ui, Some(Icon::Close), tr("清空搜索"), Btn::Secondary, dark).clicked() {
                            self.filter.clear();
                        }
                    } else if let Some(ps) = self.pages.get(self.current)
                        && ps.done
                        && ps.lines.is_empty()
                    {
                        icons::show(ui, Icon::Scan, 26.0, p.muted);
                        ui.add_space(8.0);
                        ui.label(RichText::new(tr("本页未识别到文字")).color(p.muted));
                        ui.add_space(2.0);
                        ui.label(RichText::new(tr("可尝试对当前页执行强制 OCR 识别")).small().color(p.muted.gamma_multiply(0.8)));
                        ui.add_space(10.0);
                        if button(ui, Some(Icon::Scan), tr("本页强制 OCR"), Btn::Secondary, dark).clicked() {
                            self.reprocess(vec![self.current], true);
                        }
                    } else {
                        spinner(ui, p.muted);
                    }
                });
            });
            return;
        }

        // Map (page, line_idx) -> first active mapping index for hover synchronization
        let mut line_to_mapping: HashMap<(usize, usize), usize> = HashMap::new();
        for (mi, m) in self.mappings.iter().enumerate() {
            if !m.enabled {
                continue;
            }
            for &src in &m.source_lines {
                line_to_mapping.entry(src).or_insert(mi);
            }
        }

        // List
        let row_h = 30.0;
        let mut clicked: Option<(usize, bool, bool)> = None;
        let mut double: Option<usize> = None;
        let mut hov_pdf_line: Option<(usize, usize)> = None;
        let mut hov_mapping: Option<usize> = None;
        let scroll_to = if self.scroll_to_hit { self.flash.and_then(|(pg, li, _)| self.hit_index(pg, li)) } else { None };
        let mut sa = egui::ScrollArea::vertical().auto_shrink([false, false]);
        if let Some(i) = scroll_to {
            sa = sa.vertical_scroll_offset((i as f32 * (row_h + ui.spacing().item_spacing.y) - 120.0).max(0.0));
            self.scroll_to_hit = false;
        }
        sa.show_rows(ui, row_h, n, |ui, range| {
            let width = ui.available_width();
            for i in range {
                let h = &self.hits()[i];
                let key = (h.page, h.idx);
                let line = &self.pages[h.page].lines[h.idx];
                let is_sel = self.selected.contains(&key);
                let mapped_mi = line_to_mapping.get(&key).copied();
                let is_pdf_hov = self.hovered_pdf_line == Some(key)
                    || mapped_mi.is_some_and(|mi| self.hovered_mapping == Some(mi) || self.active == Some(mi));
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, row_h), Sense::click());
                let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                let hovered = resp.hovered();
                if hovered {
                    hov_pdf_line = Some(key);
                    if let Some(mi) = mapped_mi {
                        hov_mapping = Some(mi);
                    }
                }
                let bg = if is_sel {
                    p.accent_soft
                } else if hovered || is_pdf_hov {
                    p.hover
                } else {
                    Color32::TRANSPARENT
                };
                let ppp = ui.ctx().pixels_per_point();
                let hl = theme::hairline(ppp);
                ui.painter().rect_filled(rect, CornerRadius::same(8), bg);
                if is_pdf_hov && !hovered {
                    ui.painter().rect_stroke(rect, CornerRadius::same(8), Stroke::new(hl, p.accent.gamma_multiply(0.55)), StrokeKind::Inside);
                }
                // Checkbox
                let cb = Rect::from_center_size(rect.left_center() + egui::vec2(14.0, 0.0), egui::vec2(15.0, 15.0));
                if is_sel {
                    ui.painter().rect_filled(cb, CornerRadius::same(4), p.accent);
                    icons::paint(ui.painter(), cb.shrink(1.0), Icon::Check, Color32::WHITE);
                } else {
                    ui.painter().rect_stroke(cb, CornerRadius::same(4), Stroke::new(hl, p.muted.gamma_multiply(if hovered { 0.9 } else { 0.5 })), StrokeKind::Inside);
                }
                // Page / source
                let mut x = rect.left() + 30.0;
                let tag = if line.source == TextSource::Ocr { format!("P{} OCR", h.page + 1) } else { format!("P{}", h.page + 1) };
                let g = ui.painter().layout_no_wrap(tag, theme::font(10.5, ppp), p.muted);
                ui.painter().galley(egui::pos2(x, rect.center().y - g.size().y / 2.0), g.clone(), p.muted);
                x += g.size().x + 8.0;
                // Text (with match highlight)
                let text_color = ui.visuals().text_color();
                let mut job = LayoutJob::default();
                let font = theme::font(13.5, ppp);
                let mut pos = 0;
                for &(s, e) in &h.spans {
                    if s > pos {
                        job.append(&line.text[pos..s], 0.0, egui::TextFormat::simple(font.clone(), text_color));
                    }
                    let mut f = egui::TextFormat::simple(font.clone(), text_color);
                    f.background = p.hit;
                    job.append(&line.text[s..e], 0.0, f);
                    pos = e;
                }
                if pos < line.text.len() {
                    job.append(&line.text[pos..], 0.0, egui::TextFormat::simple(font.clone(), text_color));
                }
                job.wrap.max_width = (rect.right() - x - 8.0).max(10.0);
                job.wrap.max_rows = 1;
                job.wrap.break_anywhere = true;
                job.wrap.overflow_character = Some('…');
                let galley = ui.painter().layout_job(job);
                ui.painter().galley(egui::pos2(x, rect.center().y - galley.size().y / 2.0), galley, text_color);
                if let Some((fp, fl, t)) = self.flash {
                    if fp == h.page && fl == h.idx && now - t < 1.2 {
                        ui.painter().rect_stroke(rect, CornerRadius::same(8), Stroke::new(theme::px_stroke(1.5, ppp), p.accent), StrokeKind::Inside);
                    }
                }
                // Build the tooltip only for the hovered row, not for every visible row each frame
                let resp = if hovered {
                    resp.on_hover_text(match &h.value {
                        Some(v) if self.filter_extract => format!("{}\n→ {}", line.text, v),
                        _ => line.text.clone(),
                    })
                } else {
                    resp
                };
                if resp.double_clicked() {
                    double = Some(i);
                } else if resp.clicked() {
                    let m = ui.input(|i| i.modifiers);
                    clicked = Some((i, m.shift, m.command));
                }
            }
        });
        if let Some(k) = hov_pdf_line {
            self.next_hovered_pdf_line = Some(k);
        }
        if let Some(mi) = hov_mapping {
            self.next_hovered_mapping = Some(mi);
        }
        if let Some((i, shift, _cmd)) = clicked {
            let prev_selected = self.selected.clone();
            if shift {
                if let Some(a) = self.anchor {
                    let (lo, hi) = (a.min(i), a.max(i));
                    let keys: Vec<_> = self.hits()[lo..=hi.min(n - 1)].iter().map(|h| (h.page, h.idx)).collect();
                    if self.pending_target.is_some() {
                        self.commit_pdf_selection_if_pending(keys, now);
                    } else {
                        self.selected.extend(keys);
                        self.sync_selection_after_change(&prev_selected, false);
                    }
                }
            } else {
                let h = &self.hits()[i];
                let key = (h.page, h.idx);
                if self.pending_target.is_some() {
                    self.commit_pdf_selection_if_pending(vec![key], now);
                } else {
                    if !self.selected.remove(&key) {
                        self.selected.insert(key);
                    }
                    self.anchor = Some(i);
                    self.sync_selection_after_change(&prev_selected, false);
                }
            }
        }
        if let Some(i) = double {
            let (hp, hi) = { let h = &self.hits()[i]; (h.page, h.idx) };
            self.current = hp;
            self.flash = Some((hp, hi, now));
            if self.tab == CenterTab::Target {
                self.tab = CenterTab::Pdf;
            }
        }
    }

    pub(super) fn selected_text_card(&mut self, ui: &mut egui::Ui) {
        let dark = self.prefs.dark;
        let p = palette(dark);
        let ppp = ui.ctx().pixels_per_point();
        let hl = theme::hairline(ppp);
        let line_cnt = self.selection_text.split('\n').count();
        let char_cnt = self.selection_text.chars().count();

        egui::Frame::new()
            .fill(ui.visuals().faint_bg_color)
            .stroke(Stroke::new(hl, if self.selection_dirty { p.accent.gamma_multiply(0.55) } else { p.border }))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(egui::Margin::same(8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    icons::show(ui, Icon::Edit, 13.5, p.accent);
                    ui.label(RichText::new(tr("已选文字")).small().strong().color(ui.visuals().strong_text_color()));
                    badge(ui, &trf("{} 行 · {} 字", &[&line_cnt, &char_cnt]), p.muted);
                    if self.selection_dirty {
                        badge_tinted(ui, tr("已修改"), p.warn, p.warn.gamma_multiply(if dark { 0.18 } else { 0.12 }));
                        if icons::small_button(ui, Icon::Refresh, tr("还原为提取原文")).clicked() {
                            self.reset_selection_text();
                        }
                    }
                });
                ui.add_space(6.0);
                let avail = ui.available_size();
                self.selected_text_editor_box(ui, avail.x.max(80.0), avail.y.max(48.0));
            });
    }

    pub(super) fn selected_text_editor_box(&mut self, ui: &mut egui::Ui, w: f32, h: f32) {
        let p = palette(self.prefs.dark);
        let ctx = ui.ctx().clone();
        let ppp = ctx.pixels_per_point();
        let edit_id = ui.make_persistent_id("selected_text_edit");
        let focused = ctx.memory(|m| m.has_focus(edit_id));
        ui.allocate_ui_with_layout(egui::vec2(w, h), Layout::top_down(Align::Min), |ui| {
            egui::Frame::new()
                .fill(ui.visuals().extreme_bg_color)
                .stroke(Stroke::new(if focused { 1.2 } else { theme::hairline(ppp) }, if focused { p.accent } else { p.border }))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(egui::Margin::symmetric(8, 6))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let inner_h = (h - 14.0).max(28.0);
                    egui::ScrollArea::vertical()
                        .id_salt("sel_edit_scroll")
                        .min_scrolled_height(inner_h)
                        .max_height(inner_h)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            let edit_w = ui.available_width().max(24.0);
                            let r = ui.add(
                                egui::TextEdit::multiline(&mut self.selection_text)
                                    .id(edit_id)
                                    .frame(egui::Frame::NONE)
                                    .margin(egui::Margin::ZERO)
                                    .min_size(egui::vec2(edit_w, inner_h))
                                    .desired_width(edit_w)
                                    .desired_rows(2)
                                    .font(theme::font(13.0, ppp))
                                    .hint_text(tr("输入或编辑选中的文字…")),
                            );
                            if self.focus_selection_edit {
                                r.request_focus();
                                self.focus_selection_edit = false;
                            }
                            if r.changed() {
                                self.selection_dirty = self.selection_text != self.raw_selection_joined();
                            }
                        });
                });
        });
    }
}
