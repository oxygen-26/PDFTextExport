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
            self.fill_font_button(ui);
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
        let show_rule = self.prefs.show_rules || self.rule_editing || self.mappings.iter().any(|m| !m.rule.trim().is_empty());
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
        self.rule_editing = rule_focused;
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

    fn fill_font_button(&mut self, ui: &mut egui::Ui) {
        let dark = self.prefs.dark;
        let p = palette(dark);
        let ctx = ui.ctx().clone();
        let ppp = ctx.pixels_per_point();
        let btn_id = ui.scope_id().with("fill_font_btn");
        let popup_open = egui::Popup::is_id_open(&ctx, btn_id.with("popup"));
        let summary = self.prefs.fill_font.summary();
        let custom_active = summary.is_some();
        let tip = match &summary {
            Some(s) => trf("填入字体：{}", &[s]),
            None => tr("填入字体：跟随目标文档格式").to_string(),
        };
        let show_text = ui.available_width() >= 420.0;
        let resp = if !show_text {
            icons::button_active(ui, btn_id, Icon::Font, custom_active || popup_open, &tip)
        } else {
            let label = summary.as_deref().unwrap_or(tr("跟随格式"));
            let active = custom_active || popup_open;
            let fg = if active { p.accent } else { ui.visuals().text_color() };
            let hl = theme::hairline(ppp);
            let font = theme::font(12.5, ppp);
            let mut job = LayoutJob::simple_singleline(label.to_string(), font, fg);
            job.wrap = egui::text::TextWrapping {
                max_width: 112.0,
                max_rows: 1,
                break_anywhere: true,
                overflow_character: Some('…'),
            };
            let galley = ui.painter().layout_job(job);
            let w = (26.0 + galley.size().x + 8.0).min(148.0);
            let h = ui.spacing().interact_size.y;
            let (_, rect) = ui.allocate_space(egui::vec2(w, h));
            let resp = ui.interact(rect, btn_id, Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            let bg = if active {
                if resp.hovered() { p.accent_soft.lerp_to_gamma(p.accent, 0.14) } else { p.accent_soft }
            } else if resp.is_pointer_button_down_on() {
                ui.visuals().widgets.active.weak_bg_fill
            } else if resp.hovered() {
                ui.visuals().widgets.hovered.weak_bg_fill
            } else {
                ui.visuals().widgets.inactive.weak_bg_fill
            };
            let stroke_col = if active { p.accent.gamma_multiply(0.38) } else { p.border };
            ui.painter().rect_filled(rect, CornerRadius::same(8), bg);
            ui.painter().rect_stroke(rect, CornerRadius::same(8), Stroke::new(hl, stroke_col), StrokeKind::Inside);
            let ic_r = Rect::from_center_size(egui::pos2(rect.left() + 14.0, rect.center().y), Vec2::splat(14.0));
            icons::paint(ui.painter(), ic_r, Icon::Font, fg);
            ui.painter().galley(egui::pos2(rect.left() + 24.0, rect.center().y - galley.size().y / 2.0), galley, fg);
            resp.on_hover_text(&tip)
        };

        let popup_frame = egui::Frame::new()
            .fill(p.canvas)
            .stroke(Stroke::new(theme::hairline(ppp), if dark { Color32::from_rgb(54, 54, 62) } else { p.border }))
            .corner_radius(CornerRadius::same(12))
            .shadow(ctx.global_style().visuals.window_shadow)
            .inner_margin(egui::Margin::same(12));
        egui::Popup::from_toggle_button_response(&resp)
            .layout(Layout::top_down_justified(Align::Min))
            .align(egui::RectAlign::TOP_START)
            .gap(6.0)
            .frame(popup_frame)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_width(316.0);
                ui.spacing_mut().item_spacing.y = 8.0;
                ui.horizontal(|ui| {
                    icons::show(ui, Icon::Font, 15.0, p.accent);
                    ui.add_space(2.0);
                    ui.label(RichText::new(tr("填入字体")).size(14.5).strong().color(ui.visuals().strong_text_color()));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if icons::small_button(ui, Icon::Close, tr("关闭")).clicked() {
                            ui.close();
                        }
                    });
                });
                segmented_fill(
                    ui,
                    "map_fill_font_mode",
                    &mut self.prefs.fill_font.custom,
                    &[(false, None, tr("跟随目标格式")), (true, None, tr("自定义字体"))],
                    dark,
                );
                if !self.prefs.fill_font.custom {
                    ui.add(
                        egui::Label::new(
                            RichText::new(tr("保留目标文档原有字体与字号；空白位置自动继承周边格式。"))
                                .small()
                                .color(p.muted),
                        )
                        .wrap(),
                    );
                } else {
                    self.fill_font_custom_inputs(ui, "map_font");
                }
            });
    }

    pub(super) fn fill_font_custom_inputs(&mut self, ui: &mut egui::Ui, id_prefix: &str) {
        let dark = self.prefs.dark;
        let p = palette(dark);
        let ppp = ui.ctx().pixels_per_point();

        // 1. Font family
        ui.horizontal(|ui| {
            setting_label(ui, tr("字体"));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if !self.prefs.fill_font.name.trim().is_empty() {
                    if ui.add(egui::Button::new(RichText::new(tr("跟随目标")).small().color(p.muted)).frame(false)).clicked() {
                        self.prefs.fill_font.name.clear();
                    }
                } else {
                    ui.label(RichText::new(tr("沿用目标字体")).small().color(p.muted));
                }
            });
        });
        ui.add(
            singleline_edit(&mut self.prefs.fill_font.name)
                .hint_text(tr("输入或选择字体（留空跟随目标）"))
                .desired_width(f32::INFINITY),
        );

        let all_fonts = installed_font_families();
        if !all_fonts.is_empty() {
            let cur_trimmed = self.prefs.fill_font.name.trim().to_string();
            let exact = !cur_trimmed.is_empty() && all_fonts.iter().any(|f| f.eq_ignore_ascii_case(&cur_trimmed));
            let q_lower = cur_trimmed.to_lowercase();
            let filtered: Vec<&String> = if cur_trimmed.is_empty() || exact {
                all_fonts.iter().collect()
            } else {
                all_fonts.iter().filter(|f| f.to_lowercase().contains(&q_lower)).collect()
            };
            inset_frame(ui, &p).inner_margin(egui::Margin::same(4)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                if filtered.is_empty() {
                    ui.label(RichText::new(tr("未匹配到系统字体，将直接使用输入的名称")).small().color(p.muted));
                } else {
                    let row_h = 24.0;
                    egui::ScrollArea::vertical()
                        .id_salt((id_prefix, "font_list"))
                        .max_height(128.0)
                        .auto_shrink([false, true])
                        .show_rows(ui, row_h, filtered.len(), |ui, range| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            let w = ui.available_width();
                            for idx in range {
                                let name = filtered[idx];
                                let sel = !cur_trimmed.is_empty() && name.eq_ignore_ascii_case(&cur_trimmed);
                                let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, row_h), Sense::click());
                                let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                                if sel {
                                    ui.painter().rect_filled(rect, CornerRadius::same(6), p.accent_soft);
                                } else if resp.hovered() {
                                    ui.painter().rect_filled(rect, CornerRadius::same(6), p.hover);
                                }
                                let col = if sel { p.accent } else { ui.visuals().text_color() };
                                let mut job = LayoutJob::simple_singleline(name.clone(), theme::font(12.5, ppp), col);
                                job.wrap = egui::text::TextWrapping {
                                    max_width: (w - 30.0).max(20.0),
                                    max_rows: 1,
                                    break_anywhere: true,
                                    overflow_character: Some('…'),
                                };
                                let g = ui.painter().layout_job(job);
                                ui.painter().galley(egui::pos2(rect.left() + 8.0, rect.center().y - g.size().y / 2.0), g, col);
                                if sel {
                                    let ic = Rect::from_center_size(egui::pos2(rect.right() - 12.0, rect.center().y), Vec2::splat(13.0));
                                    icons::paint(ui.painter(), ic, Icon::Check, p.accent);
                                }
                                if resp.clicked() {
                                    self.prefs.fill_font.name = name.clone();
                                }
                            }
                        });
                }
            });
        }

        // 2. Font size
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            setting_label(ui, tr("字号"));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                match self.prefs.fill_font.effective_size() {
                    Some(pt) => {
                        badge(ui, &format!("{} pt", format_pt(pt)), p.accent);
                    }
                    None => {
                        ui.label(RichText::new(tr("沿用目标字号")).small().color(p.muted));
                    }
                }
            });
        });
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(5.0, 5.0);
            if choice_chip(ui, self.prefs.fill_font.size.is_none(), tr("跟随目标"), false, dark).clicked() {
                self.prefs.fill_font.size = None;
            }
            for &sz in &[9.0_f32, 10.0, 10.5, 11.0, 12.0, 14.0, 16.0, 18.0, 22.0] {
                let sel = self.prefs.fill_font.size.is_some_and(|s| (s - sz).abs() < 0.05);
                if choice_chip(ui, sel, &format_pt(sz), false, dark).clicked() {
                    self.prefs.fill_font.size = Some(sz);
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr("自定义字号")).small().color(p.muted));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let mut pt = self.prefs.fill_font.size.unwrap_or(10.5);
                let resp = ui.add(
                    egui::DragValue::new(&mut pt)
                        .range(6.0..=72.0)
                        .speed(0.5)
                        .max_decimals(1)
                        .suffix(" pt"),
                );
                if resp.changed() {
                    self.prefs.fill_font.size = Some((pt * 2.0).round() / 2.0);
                }
            });
        });
    }
}
