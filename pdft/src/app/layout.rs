use super::*;

impl App {
    pub(super) fn shortcuts(&mut self, ctx: &egui::Context) {
        let modal_open = ctx.any_popup_open()
            || ctx.memory(|m| m.top_modal_layer().is_some())
            || self.password.is_some()
            || self.report.is_some()
            || self.updater.dialog
            || self.licenses_dialog;
        if modal_open {
            return;
        }
        if !self.pages.is_empty() && ctx.input(|i| i.modifiers.command && i.key_pressed(Key::F)) {
            self.prefs.show_text_panel = true;
            self.focus_search = true;
            return;
        }
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        let (copy, select_all, open, next, prev, zoom_reset, zoom_in, zoom_out, esc) = ctx.input(|i| {
            (
                i.events.iter().any(|e| matches!(e, egui::Event::Copy)),
                i.modifiers.command && i.key_pressed(Key::A),
                i.modifiers.command && i.key_pressed(Key::O),
                i.key_pressed(Key::PageDown) || (!i.modifiers.any() && i.key_pressed(Key::ArrowRight)),
                i.key_pressed(Key::PageUp) || (!i.modifiers.any() && i.key_pressed(Key::ArrowLeft)),
                i.modifiers.command && i.key_pressed(Key::Num0),
                i.modifiers.command && (i.key_pressed(Key::Equals) || i.key_pressed(Key::Plus)),
                i.modifiers.command && i.key_pressed(Key::Minus),
                i.key_pressed(Key::Escape),
            )
        });
        if copy {
            self.copy_selection(ctx);
        }
        if select_all {
            let prev_selected = self.selected.clone();
            let keys: Vec<_> = self.hits().iter().map(|h| (h.page, h.idx)).collect();
            self.selected.extend(keys);
            self.sync_selection_after_change(&prev_selected, false);
        }
        if open {
            if let Some(f) = self.dialog().add_filter("PDF", &["pdf"]).pick_file() {
                self.open_pdf(f, None);
            }
        }
        if next && self.current + 1 < self.pages.len() {
            self.current += 1;
        }
        if prev && self.current > 0 {
            self.current -= 1;
        }
        if !self.pages.is_empty() {
            if zoom_reset {
                self.zoom = 1.0;
            } else if zoom_in {
                self.zoom = (self.zoom * 1.2).min(5.0);
            } else if zoom_out {
                self.zoom = (self.zoom / 1.2).max(0.3);
            }
        }
        if esc {
            self.clear_selection();
            self.active = None;
            self.pending_target = None;
        }
    }

    pub(super) fn pairing_bar(&mut self, ui: &mut egui::Ui) {
        let p = palette(self.prefs.dark);
        let dark = self.prefs.dark;
        let now = Self::now(ui.ctx());
        let ready = self.ready_mapping_count();
        let show = self.tab == CenterTab::Split
            || self.pending_target.is_some()
            || !self.selected.is_empty()
            || self.active.is_some()
            || !self.mappings.is_empty();
        if !show {
            return;
        }
        let (bar_fill, bar_border) = if self.pending_target.is_some() {
            (p.card.lerp_to_gamma(p.warn, if dark { 0.09 } else { 0.05 }), p.warn.gamma_multiply(0.60))
        } else if self.active.is_some() || !self.selected.is_empty() {
            (p.card.lerp_to_gamma(p.accent, if dark { 0.09 } else { 0.05 }), p.accent.gamma_multiply(0.55))
        } else {
            (p.card, p.border)
        };
        let ppp = ui.ctx().pixels_per_point();
        card_frame(&p, ppp, egui::Margin::ZERO)
            .fill(bar_fill)
            .stroke(Stroke::new(theme::hairline(ppp), bar_border))
            .inner_margin(egui::Margin::symmetric(10, 6))
            .show(ui, |ui| {
                let row_h = ui.spacing().interact_size.y;
                ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), row_h), Layout::right_to_left(Align::Center), |ui| {
                    // Fill direction only matters when several lines are paired with one start position
                    // An edited single-line selection can become several lines too
                    let multi_line = self.selected.len() > 1 || (self.selection_dirty && self.selection_text.contains('\n'));
                    if self.target.is_some() && (multi_line || (self.pending_target.is_some() && self.active.is_none())) {
                        segmented(
                            ui,
                            "fill_dir",
                            &mut self.prefs.fill_down,
                            &[(true, Some(Icon::ArrowDown), tr("向下")), (false, Some(Icon::ArrowRight), tr("向右"))],
                            false,
                            dark,
                        );
                        ui.label(RichText::new(tr("多行填充方向")).small().color(p.muted));
                    }
                    let left_w = (ui.available_width() - 4.0).max(40.0);
                    ui.allocate_ui_with_layout(egui::vec2(left_w, row_h), Layout::left_to_right(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        if let Some(ai) = self.active {
                            badge_tinted(ui, &format!("#{}", ai + 1), p.accent, p.accent_soft);
                            if icons::small_button(ui, Icon::Close, tr("取消")).clicked() {
                                self.active = None;
                            }
                            ui.add(
                                egui::Label::new(
                                    RichText::new(trf("正在为映射 #{} 指定位置 → 点击目标位置", &[&(ai + 1)])).color(ui.visuals().text_color()),
                                )
                                .truncate(),
                            );
                        } else if let Some(pk) = self.pending_target.clone() {
                            let lbl = self.pick_label(&pk);
                            badge_tinted(ui, &trf("已选位置：{}", &[&lbl]), p.warn, p.warn.gamma_multiply(if dark { 0.18 } else { 0.12 }));
                            if icons::small_button(ui, Icon::Plus, tr("新增空行（仅此位置）")).clicked() {
                                self.add_empty_for_pending_target(now);
                            }
                            if icons::small_button(ui, Icon::Close, tr("取消")).clicked() {
                                self.pending_target = None;
                            }
                            ui.add(
                                egui::Label::new(RichText::new(tr("→ 点击左侧 PDF 文字以配对")).color(ui.visuals().text_color()))
                                    .truncate(),
                            );
                        } else if !self.selected.is_empty() {
                            let cnt = self.selected.len();
                            badge_tinted(ui, &trf("已选 {} 项内容", &[&cnt]), p.accent, p.accent_soft);
                            if self.selection_dirty {
                                badge_tinted(ui, tr("已修改"), p.warn, p.warn.gamma_multiply(if dark { 0.18 } else { 0.12 }));
                            }
                            if icons::small_button(ui, Icon::Edit, tr("编辑选中文字")).clicked() {
                                self.prefs.show_text_panel = true;
                                self.focus_selection_edit = true;
                            }
                            if icons::small_button(ui, Icon::Close, tr("取消选择")).clicked() {
                                self.clear_selection();
                            }
                            let sample = self.selection_text.replace('\n', " ");
                            let hint = if sample.is_empty() {
                                tr("→ 点击目标文档中的位置以配对").to_string()
                            } else {
                                format!("“{}” {}", sample, tr("→ 点击目标文档中的位置以配对"))
                            };
                            ui.add(egui::Label::new(RichText::new(hint).color(ui.visuals().text_color())).truncate());
                        } else if ready > 0 {
                            badge_tinted(ui, &format!("{ready}"), p.ok, p.ok.gamma_multiply(if dark { 0.18 } else { 0.13 }));
                            ui.add(
                                egui::Label::new(
                                    RichText::new(trf("已待填 {} 项 · 可继续配对，或点击「一键填入」", &[&ready])).color(p.muted),
                                )
                                .truncate(),
                            );
                        } else {
                            icons::show(ui, Icon::Columns, 14.0, p.accent);
                            ui.add(
                                egui::Label::new(
                                    RichText::new(tr("先点击 PDF 内容和目标位置以配对待填项，最后点击「一键填入」")).color(p.muted),
                                )
                                .truncate(),
                            );
                        }
                    });
                });
            });
        ui.add_space(6.0);
    }

    pub(super) fn split_view(&mut self, ui: &mut egui::Ui) {
        let p = palette(self.prefs.dark);
        let avail = ui.available_size();
        let splitter_w = 10.0;
        let usable_w = (avail.x - splitter_w).max(200.0);
        let ratio = self.prefs.split_ratio.clamp(0.25, 0.75);
        let min_pane = (usable_w * 0.25).min(240.0);
        let left_w = (usable_w * ratio).clamp(min_pane, (usable_w - min_pane).max(min_pane));
        let right_w = (usable_w - left_w).max(100.0);
        let origin_x = ui.cursor().left();

        ui.allocate_ui_with_layout(avail, Layout::left_to_right(Align::Min), |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            ui.allocate_ui_with_layout(egui::vec2(left_w, avail.y), Layout::top_down(Align::Min), |ui| {
                ui.set_min_width(left_w);
                ui.set_max_width(left_w);
                ui.push_id("split_pdf", |ui| self.pdf_view(ui));
            });

            let (split_rect, split_resp) = ui.allocate_exact_size(egui::vec2(splitter_w, avail.y), Sense::click_and_drag());
            let hot = split_resp.hovered() || split_resp.dragged();
            let line_col = if hot { p.accent.gamma_multiply(0.45) } else { p.border.gamma_multiply(0.45) };
            let hl = theme::hairline(ui.ctx().pixels_per_point());
            ui.painter().line_segment([split_rect.center_top(), split_rect.center_bottom()], Stroke::new(hl, line_col));
            let grip_col = if hot { p.accent } else { p.muted.gamma_multiply(0.5) };
            let grip = Rect::from_center_size(split_rect.center(), egui::vec2(if hot { 4.0 } else { 3.0 }, if hot { 52.0 } else { 36.0 }));
            ui.painter().rect_filled(grip, CornerRadius::same(2), grip_col);
            let split_resp = split_resp.on_hover_cursor(egui::CursorIcon::ResizeHorizontal).on_hover_text(tr("双击恢复等宽"));
            if split_resp.double_clicked() {
                self.prefs.split_ratio = 0.5;
            } else if split_resp.dragged()
                && let Some(pos) = split_resp.interact_pointer_pos()
            {
                self.prefs.split_ratio = ((pos.x - origin_x - splitter_w * 0.5) / usable_w).clamp(0.25, 0.75);
            }

            ui.allocate_ui_with_layout(egui::vec2(right_w, avail.y), Layout::top_down(Align::Min), |ui| {
                ui.set_min_width(right_w);
                ui.set_max_width(right_w);
                ui.push_id("split_target", |ui| self.target_view(ui));
            });
        });
    }

    pub(super) fn draw_ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        theme::sync_dpi(&ctx, self.prefs.dark, &mut self.last_ppp);
        let ppp = ctx.pixels_per_point();
        self.next_hovered_mapping = None;
        self.next_hovered_pdf_line = None;
        self.next_hovered_excel_cell = None;
        self.next_hovered_word_pick = None;
        self.frame_now = Self::now(&ctx);
        self.poll_worker(&ctx);
        if let Some((msg, err)) = self.updater.poll() {
            self.toast(msg, err, Self::now(&ctx));
        }
        self.handle_drops(&ctx);
        self.compute_hits();
        self.shortcuts(&ctx);
        self.compute_hits();
        let p = palette(self.prefs.dark);
        let m = |l: i8, r: i8, t: i8, b: i8| egui::Margin { left: l, right: r, top: t, bottom: b };
        const G: i8 = 10; // outer gap
        const H: i8 = 4; // half gap between cards
        // Canvas behind the cards (panel outer margins are not painted)
        ui.painter().rect_filled(ctx.content_rect(), CornerRadius::ZERO, p.canvas);

        egui::Panel::top("top")
            .exact_size(48.0)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(p.canvas).inner_margin(m(16, 0, 0, 0)))
            .show(ui, |ui| self.top_bar(ui));
        let has_pdf = !self.pages.is_empty();
        // Before anything is opened only the welcome screen is shown
        let welcome = !has_pdf && self.target.is_none();
        let show_mapping = !welcome || !self.mappings.is_empty();
        if show_mapping {
            egui::Panel::bottom("mapping")
                .resizable(true)
                .default_size(240.0)
                .min_size(120.0)
                .max_size(420.0)
                .show_separator_line(false)
                .frame(card_frame(&p, ppp, m(G, G, H, G)).inner_margin(egui::Margin::symmetric(12, 10)))
                .show(ui, |ui| self.mapping_panel(ui));
        }
        // A single page needs no page list (toolbar and keyboard cover navigation)
        let show_pages = self.pages.len() > 1;
        if show_pages {
            egui::Panel::left("pages")
                .resizable(true)
                .default_size(160.0)
                .min_size(120.0)
                .max_size(280.0)
                .show_separator_line(false)
                .frame(card_frame(&p, ppp, m(G, H, 0, H)).inner_margin(egui::Margin::same(6)))
                .show(ui, |ui| self.pages_panel(ui));
        }
        let show_text = self.prefs.show_text_panel && has_pdf;
        if show_text {
            egui::Panel::right("text")
                .resizable(true)
                .default_size(400.0)
                .min_size(290.0)
                .max_size(560.0)
                .show_separator_line(false)
                .frame(card_frame(&p, ppp, m(H, G, 0, H)))
                .show(ui, |ui| self.text_panel(ui));
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(p.canvas).inner_margin(m(
                if show_pages { H } else { G },
                if show_text { H } else { G },
                0,
                if show_mapping { H } else { G },
            )))
            .show(ui, |ui| {
                if welcome {
                    self.welcome_view(ui);
                    return;
                }
                self.pairing_bar(ui);
                match self.tab {
                    CenterTab::Pdf => self.pdf_view(ui),
                    CenterTab::Split => self.split_view(ui),
                    CenterTab::Target => self.target_view(ui),
                }
            });
        self.hovered_mapping = self.next_hovered_mapping.take();
        self.hovered_pdf_line = self.next_hovered_pdf_line.take();
        self.hovered_excel_cell = self.next_hovered_excel_cell.take();
        self.hovered_word_pick = self.next_hovered_word_pick.take();
        self.overlays(&ctx);
        if crate::chrome::active() {
            // After every panel and overlay, so all popups shown this pass are registered.
            // While a menu or modal is open every click must reach egui (e.g. to close it).
            let blocked = ctx.any_popup_open() || ctx.memory(|m| m.top_modal_layer().is_some());
            let (bar, holes) = &self.caption;
            crate::chrome::set_caption(&ctx, (!blocked).then_some(*bar), holes);
        } else {
            resize_edges(&ctx);
        }
    }
}
