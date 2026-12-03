use super::*;

impl App {
    pub(super) fn mapping_panel(&mut self, ui: &mut egui::Ui) {
        let p = palette(self.prefs.dark);
        let dark = self.prefs.dark;
        let now = Self::now(ui.ctx());
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.label(RichText::new(tr("填充映射")).strong().color(ui.visuals().strong_text_color()));
            if !self.mappings.is_empty() {
                ui.add_space(2.0);
                badge(ui, &self.mappings.len().to_string(), p.muted);
            }
            ui.add_space(6.0);
            vdivider(ui);
            if icons::button(ui, Icon::Plus, tr("新增空行")).clicked() {
                let kind = self.default_kind();
                self.mappings.push(Mapping { enabled: true, kind, target: String::new(), value: String::new(), rule: String::new(), source_lines: vec![] });
            }
            let tpl = icons::button(ui, Icon::Bookmark, tr("模板"));
            egui::Popup::menu(&tpl).show(|ui| {
                ui.set_min_width(200.0);
                let mut load: Option<PathBuf> = None;
                if ui.button(tr("保存为模板…")).clicked() {
                    ui.close();
                    self.save_template(now);
                }
                if ui.button(tr("载入模板…")).clicked() {
                    ui.close();
                    load = self.dialog().add_filter(tr("PDF Text Export 模板"), &["json"]).pick_file();
                }
                if !self.prefs.recent_templates.is_empty() {
                    ui.separator();
                    ui.label(RichText::new(tr("最近使用")).small().color(p.muted));
                    for r in self.prefs.recent_templates.clone() {
                        let name = r.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                        if ui.button(name).on_hover_text(r.display().to_string()).clicked() {
                            ui.close();
                            load = Some(r);
                        }
                    }
                }
                if let Some(f) = load {
                    match self.load_template(&f) {
                        Ok(_) => self.toast(trf("模板已载入：{}", &[&file_name(&f)]), false, now),
                        Err(e) => {
                            if !f.is_file() {
                                let key = template_key(&f);
                                self.prefs.recent_templates.retain(|r| template_key(r) != key);
                            }
                            self.toast(e, true, now)
                        }
                    }
                }
            });
            // Regex rules are an advanced feature: the column shows on demand or once any rule exists
            let has_rules = self.mappings.iter().any(|m| !m.rule.trim().is_empty());
            if has_rules {
                if icons::button(ui, Icon::Wand, tr("按规则提取")).clicked() {
                    let n = self.apply_rules();
                    self.toast(trf("规则提取完成：{} 项", &[&n]), false, now);
                }
            } else {
                chip_toggle(ui, &mut self.prefs.show_rules, ".*", tr("显示提取规则（正则）列"));
            }
            let clear_btn = ui
                .add_enabled_ui(!self.mappings.is_empty(), |ui| icons::button(ui, Icon::Trash, tr("清空")))
                .inner;
            if !self.mappings.is_empty() {
                egui::Popup::from_toggle_button_response(&clear_btn)
                    .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                    .show(|ui| {
                        ui.set_min_width(190.0);
                        ui.label(RichText::new(trf("确认清空全部 {} 条映射？", &[&self.mappings.len()])).small());
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            if primary_button(ui, tr("确认清空"), dark).clicked() {
                                self.mappings.clear();
                                self.active = None;
                                ui.close();
                            }
                            if button(ui, None, tr("取消"), Btn::Secondary, dark).clicked() {
                                ui.close();
                            }
                        });
                    });
            }
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let enabled = self.can_fill();
                let ready = self.ready_mapping_count();
                ui.add_enabled_ui(enabled, |ui| {
                    let fill_label = if ready > 0 {
                        trf("一键填入 ({})", &[&ready])
                    } else {
                        tr("一键填入").to_string()
                    };
                    if button(ui, Some(Icon::Zap), &fill_label, Btn::Primary, dark)
                        .on_hover_text(tr("一键写入到默认输出文件（不覆盖原文件）"))
                        .clicked()
                    {
                        self.do_quick_fill(now);
                    }
                    if button(ui, Some(Icon::Download), tr("另存为…"), Btn::Secondary, dark)
                        .on_hover_text(tr("写入并另存为…"))
                        .clicked()
                    {
                        self.do_fill(now);
                    }
                });
                // Target file name takes only the leftover width, so it can never push out the actions
                if let Some(t) = &self.target {
                    let max_w = ui.available_width() - 8.0;
                    if max_w >= 48.0 {
                        ui.add_space(4.0);
                        let text = format!("{} · {}", if t.is_excel() { "Excel" } else { "Word" }, file_name(t.path()));
                        badge_max(ui, &text, p.muted, max_w).on_hover_text(t.path().display().to_string());
                    }
                }
            });
        });
        ui.add_space(4.0);

        if self.mappings.is_empty() {
            let r = ui.available_rect_before_wrap();
            ui.scope_builder(egui::UiBuilder::new().max_rect(r), |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space((r.height() * 0.5 - 32.0).max(8.0));
                    ui.label(RichText::new(tr("在右侧选中文字后点击「加入映射」，或在目标文档中点击位置添加")).color(p.muted));
                    ui.add_space(4.0);
                    ui.label(RichText::new(tr("1. 选 PDF 文字  →  2. 点目标位置  →  3. 一键填入")).small().color(p.muted.gamma_multiply(0.8)));
                });
            });
            return;
        }

        let excel = self.target.as_ref().map(|t| t.is_excel());
        let mut remove = None;
        let mut take_value = None;
        let (edit_rev, excel_sheet) = match &self.target {
            Some(Target::Word { doc, .. }) => (doc.edit_rev(), 0),
            Some(Target::Excel { sheet, .. }) => (0, *sheet),
            None => (0, 0),
        };
        let key_targets: Vec<(FillKind, String)> = self.mappings.iter().map(|m| (m.kind, m.target.clone())).collect();
        let cache_hit = self.old_cache_vals.len() == self.mappings.len()
            && self.old_cache_key.0 == self.word_doc_gen
            && self.old_cache_key.1 == edit_rev
            && self.old_cache_key.2 == excel_sheet
            && self.old_cache_key.3 == key_targets;
        if !cache_hit {
            self.old_cache_vals = self.mappings.iter().map(|m| self.old_value(m)).collect();
            self.old_cache_key = (self.word_doc_gen, edit_rev, excel_sheet, key_targets);
        }
        let olds = &self.old_cache_vals;
        // The joined selection is only built when a tooltip or click needs it (not every frame)
        let has_sel = !self.selected.is_empty();
        let mut tip_resp: Option<egui::Response> = None;
        let mut jump_to_target: Option<String> = None;
        // Excel has a single mapping kind, so its type column carries no information
        let show_kind = excel != Some(true);
        let show_rule = self.prefs.show_rules || self.mappings.iter().any(|m| !m.rule.trim().is_empty());
        let mut rule_focused = false;
        egui::ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| {
            let avail = ui.available_width();
            let fixed = 82.0 + if show_kind { 116.0 } else { 0.0 };
            let flex = (avail - fixed).max(560.0);
            let target_w = (flex * 0.21).clamp(140.0, 240.0);
            let old_w = (flex * 0.17).clamp(110.0, 240.0);
            let val_w = (flex * if show_rule { 0.38 } else { 0.58 }).clamp(220.0, 720.0);
            let rule_w = (flex * 0.24).clamp(130.0, 280.0);
            let mut headers = vec![""];
            if show_kind {
                headers.push(tr("类型"));
            }
            headers.extend([tr("目标位置"), tr("原值"), tr("写入值")]);
            if show_rule {
                headers.push(tr("提取规则"));
            }
            headers.push("");
            egui::Grid::new("mapgrid").num_columns(headers.len()).striped(true).spacing([8.0, 4.0]).min_row_height(24.0).show(ui, |ui| {
                for h in headers {
                    ui.label(RichText::new(h).small().strong().color(p.muted));
                }
                ui.end_row();
                let mut jump_to_source: Option<(usize, usize)> = None;
                for (i, m) in self.mappings.iter_mut().enumerate() {
                    let is_active = self.active == Some(i);
                    let is_hov = self.hovered_mapping == Some(i);
                    let row_bg_idx = ui.painter().add(egui::Shape::Noop);
                    let (dr, dresp) = ui.allocate_exact_size(egui::vec2(34.0, 30.0), Sense::click());
                    let dresp = dresp.on_hover_cursor(egui::CursorIcon::PointingHand);
                    let pill_r = Rect::from_center_size(dr.center(), egui::vec2(30.0, 20.0));
                    let (pill_bg, pill_fg, pill_stroke) = if is_active {
                        (p.accent, Color32::WHITE, Stroke::NONE)
                    } else if is_hov || dresp.hovered() {
                        (p.accent_soft, p.accent, Stroke::new(1.0, p.accent.gamma_multiply(0.6)))
                    } else if !m.enabled {
                        (Color32::TRANSPARENT, p.muted.gamma_multiply(0.55), Stroke::new(1.0, p.border.gamma_multiply(0.6)))
                    } else {
                        (ui.visuals().faint_bg_color, p.muted, Stroke::new(1.0, p.border))
                    };
                    ui.painter().rect_filled(pill_r, CornerRadius::same(6), pill_bg);
                    if pill_stroke != Stroke::NONE {
                        ui.painter().rect_stroke(pill_r, CornerRadius::same(6), pill_stroke, StrokeKind::Inside);
                    }
                    ui.painter().text(pill_r.center(), Align2::CENTER_CENTER, format!("#{}", i + 1), FontId::proportional(11.0), pill_fg);
                    if !m.enabled {
                        // Disabled: struck through
                        let y = pill_r.center().y;
                        ui.painter().line_segment([egui::pos2(pill_r.left() + 4.0, y), egui::pos2(pill_r.right() - 4.0, y)], Stroke::new(1.2, pill_fg));
                    }
                    if dresp.hovered() {
                        self.next_hovered_mapping = Some(i);
                    }
                    let state = if m.enabled { tr("已启用") } else { tr("已停用") };
                    let dresp = dresp.on_hover_text(format!("#{} · {}\n{}", i + 1, state, tr("点击激活并定位 · 右键或 Ctrl+点击启用/停用")));
                    let toggle_enabled = dresp.secondary_clicked() || (dresp.clicked() && ui.input(|inp| inp.modifiers.command));
                    if toggle_enabled {
                        m.enabled = !m.enabled;
                    } else if dresp.clicked() {
                        self.active = if is_active { None } else { Some(i) };
                        if self.active.is_some() {
                            self.pending_target = None;
                            if let Some(&src) = m.source_lines.first() {
                                jump_to_source = Some(src);
                            }
                            if !m.target.trim().is_empty() {
                                jump_to_target = Some(m.target.clone());
                            }
                        }
                    }
                    if show_kind {
                        let kinds: &[FillKind] = match excel {
                            Some(false) => &[FillKind::WordReplace, FillKind::WordPara, FillKind::WordTable, FillKind::WordAppend],
                            _ => &[FillKind::ExcelCell, FillKind::WordReplace, FillKind::WordPara, FillKind::WordTable, FillKind::WordAppend],
                        };
                        egui::ComboBox::from_id_salt(("kind", i)).width(108.0).selected_text(m.kind.label()).show_ui(ui, |ui| {
                            for k in kinds {
                                ui.selectable_value(&mut m.kind, *k, k.label());
                            }
                        });
                    }
                    let mut te = grid_singleline_edit(&mut m.target, target_w).hint_text(m.kind.hint());
                    if !m.enabled {
                        te = te.text_color(p.muted);
                    }
                    let r = ui.add_enabled(m.kind != FillKind::WordAppend, te);
                    if is_active {
                        ui.painter().rect_stroke(r.rect, CornerRadius::same(8), Stroke::new(1.5, p.accent), StrokeKind::Inside);
                    } else if m.enabled && m.target.trim().is_empty() && m.kind != FillKind::WordAppend {
                        ui.painter().rect_stroke(r.rect, CornerRadius::same(8), Stroke::new(1.0, p.warn.gamma_multiply(0.55)), StrokeKind::Inside);
                    }
                    if r.hovered() {
                        self.next_hovered_mapping = Some(i);
                    }
                    if r.gained_focus() {
                        self.active = Some(i);
                        self.pending_target = None;
                    }
                    ui.allocate_ui_with_layout(egui::vec2(old_w, 30.0), Layout::left_to_right(Align::Center), |ui| {
                        match &olds[i] {
                            Some(o) => {
                                ui.add(egui::Label::new(RichText::new(o).color(p.muted)).truncate()).on_hover_text(o);
                            }
                            None if m.target.is_empty() && m.kind != FillKind::WordAppend => {
                                let pick_r = ui
                                    .add(egui::Label::new(RichText::new(tr("待指定")).color(p.warn).small()).sense(Sense::click()))
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .on_hover_text(tr("点击在目标文档中指定位置"));
                                if pick_r.clicked() {
                                    self.active = Some(i);
                                    self.pending_target = None;
                                }
                            }
                            None if excel.is_none() => {
                                ui.label("");
                            }
                            None => {
                                ui.label(RichText::new(tr("位置无效")).color(p.err).small());
                            }
                        }
                    });
                    let mut ve = grid_singleline_edit(&mut m.value, val_w);
                    if !m.enabled {
                        ve = ve.text_color(p.muted);
                    }
                    let vr = ui.add(ve);
                    if vr.hovered() {
                        self.next_hovered_mapping = Some(i);
                    }
                    if show_rule {
                        let rule_err = !m.rule.trim().is_empty() && Regex::new(m.rule.trim()).is_err();
                        let mut re_edit = grid_singleline_edit(&mut m.rule, rule_w).hint_text("regex").font(egui::TextStyle::Monospace);
                        if !m.enabled {
                            re_edit = re_edit.text_color(p.muted);
                        }
                        let rr = ui.add(re_edit);
                        rule_focused |= rr.has_focus();
                        if rule_err {
                            ui.painter().rect_stroke(rr.rect, CornerRadius::same(8), Stroke::new(1.2, p.err), StrokeKind::Inside);
                            rr.on_hover_text(tr("正则格式有误"));
                        }
                    }
                    let act_resp = ui.allocate_ui_with_layout(egui::vec2(48.0, 30.0), Layout::left_to_right(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        ui.add_enabled_ui(has_sel, |ui| {
                            let r = icons::small_button(ui, Icon::ArrowDown, tr("取值"));
                            if r.clicked() {
                                take_value = Some(i);
                            }
                            if has_sel && r.hovered() {
                                tip_resp = Some(r);
                            }
                        });
                        if icons::small_button(ui, Icon::Trash, tr("删除")).clicked() {
                            remove = Some(i);
                        }
                    });
                    if is_active || is_hov {
                        let row_rect = Rect::from_min_max(
                            egui::pos2(dr.left() - 2.0, dr.top()),
                            egui::pos2(act_resp.response.rect.right() + 2.0, dr.bottom()),
                        );
                        let bg = if is_active { p.accent_soft.gamma_multiply(0.55) } else { p.accent_soft.gamma_multiply(0.30) };
                        ui.painter().set(row_bg_idx, egui::Shape::rect_filled(row_rect, CornerRadius::same(6), bg));
                    }
                    ui.end_row();
                }
                if let Some((pg, li)) = jump_to_source {
                    if pg < self.pages.len() {
                        self.current = pg;
                        self.flash = Some((pg, li, now));
                        self.scroll_to_hit = true;
                    }
                }
            });
        });
        // Keep the rule column while a rule is being edited, even after its last rule is emptied
        if rule_focused {
            self.prefs.show_rules = true;
        }
        if let Some(tgt) = jump_to_target
            && let Some(Target::Excel { doc, sheet, .. }) = &mut self.target
            && let Some((s, _, _)) = doc.resolve(&tgt, *sheet)
        {
            *sheet = s;
        }
        if let Some(r) = tip_resp {
            const MAX_TIP: usize = 20;
            let vals = self.selected_values();
            let mut tip: Vec<String> = vals.iter().take(MAX_TIP).cloned().collect();
            if vals.len() > MAX_TIP {
                tip.push(format!("… (+{})", vals.len() - MAX_TIP));
            }
            r.on_hover_text(tip.join("\n"));
        }
        if let Some(i) = take_value {
            self.mappings[i].value = self.selected_joined_text();
            self.mappings[i].source_lines = self.selected.iter().copied().collect();
        }
        if let Some(i) = remove {
            self.mappings.remove(i);
            self.active = match self.active {
                Some(a) if a == i => None,
                Some(a) if a > i => Some(a - 1),
                a => a,
            };
        }
    }
}
