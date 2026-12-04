use super::*;

impl App {
    pub(super) fn pdf_nav_and_zoom(&mut self, ui: &mut egui::Ui, n: usize) {
        let p = palette(self.prefs.dark);
        ui.spacing_mut().item_spacing.x = 2.0;
        ui.add_enabled_ui(self.current > 0, |ui| {
            if icons::button(ui, Icon::ChevronLeft, tr("上一页")).clicked() {
                self.current -= 1;
            }
        });
        ui.add_space(3.0);
        let mut page_no = self.current + 1;
        ui.add(egui::DragValue::new(&mut page_no).range(1..=n).speed(0.1));
        self.current = page_no - 1;
        ui.add_space(3.0);
        ui.label(RichText::new(format!("/ {n} ")).color(p.muted));
        ui.add_enabled_ui(self.current + 1 < n, |ui| {
            if icons::button(ui, Icon::ChevronRight, tr("下一页")).clicked() {
                self.current += 1;
            }
        });
        vdivider(ui);
        if icons::button(ui, Icon::Minus, tr("缩小")).clicked() {
            self.zoom = (self.zoom / 1.2).max(0.3);
        }
        let zoom_col = if (self.zoom - 1.0).abs() > 0.01 { p.accent } else { ui.visuals().text_color() };
        let zoom_tip = format!("{}\n{}", tr("恢复适应宽度"), tr("拖动框选文字 · 中键或空格拖动平移 · Ctrl+滚轮缩放"));
        if ui
            .add(
                egui::Button::new(RichText::new(format!("{:.0}%", self.zoom * 100.0)).color(zoom_col))
                    .frame(false)
                    .min_size(egui::vec2(50.0, ui.spacing().interact_size.y)),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(zoom_tip)
            .clicked()
        {
            self.zoom = 1.0;
        }
        if icons::button(ui, Icon::Plus, tr("放大")).clicked() {
            self.zoom = (self.zoom * 1.2).min(5.0);
        }
    }

    pub(super) fn pdf_status_and_ocr(&mut self, ui: &mut egui::Ui) {
        let p = palette(self.prefs.dark);
        icons::toggle(ui, Icon::TextBox, &mut self.prefs.show_boxes, tr("文字框"));
        ui.add_space(6.0);
        let ps = &self.pages[self.current];
        let note = ps.note.clone();
        let mut right_w = 38.0;
        if note.is_some() {
            right_w += 22.0;
        }
        let badge_space = ui.available_width() - right_w;
        if ps.done {
            if badge_space >= 44.0 {
                match &ps.ocr_lang {
                    Some(l) => badge_max(ui, &format!("OCR · {l}"), p.muted, badge_space),
                    None if ps.lines.is_empty() => badge_max(ui, tr("无文字"), p.muted, badge_space),
                    None => badge_max(ui, tr("原生文字"), p.muted, badge_space),
                };
            }
        } else {
            spinner(ui, p.muted);
        }
        if let Some(note) = &note {
            ui.add_space(4.0);
            icons::show(ui, Icon::Alert, 16.0, p.warn).on_hover_text(note);
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let ocr = icons::button(ui, Icon::Scan, tr("本页强制 OCR（右键：重新提取原生文字）"));
            if ocr.clicked() {
                self.reprocess(vec![self.current], true);
            }
            ocr.context_menu(|ui| {
                if ui.button(tr("本页强制 OCR")).clicked() {
                    self.reprocess(vec![self.current], true);
                    ui.close();
                }
                if ui.button(tr("本页重新提取（优先原生文字）")).clicked() {
                    self.reprocess(vec![self.current], false);
                    ui.close();
                }
            });
        });
    }

    pub(super) fn pdf_view(&mut self, ui: &mut egui::Ui) {
        let p = palette(self.prefs.dark);
        let dark = self.prefs.dark;
        let ctx = ui.ctx().clone();
        let now = Self::now(&ctx);
        if self.pages.is_empty() {
            self.empty_state(
                ui,
                Icon::File,
                tr("打开或拖拽 PDF 文件"),
                tr("支持拖拽 PDF 到此处，或点击下方按钮打开 · Ctrl+O"),
                tr("打开 PDF"),
                |app| {
                    if let Some(f) = app.dialog().add_filter("PDF", &["pdf"]).pick_file() {
                        app.open_pdf(f, None);
                    }
                },
            );
            return;
        }
        let n = self.pages.len();
        self.current = self.current.min(n - 1);
        let ppp = ctx.pixels_per_point().max(0.5);
        // Floating toolbar card (wraps gracefully in narrow split panes)
        card_frame(&p, ppp, egui::Margin::ZERO).inner_margin(egui::Margin::symmetric(6, 4)).show(ui, |ui| {
            let narrow = ui.available_width() < 430.0;
            if narrow {
                ui.horizontal(|ui| self.pdf_nav_and_zoom(ui, n));
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    self.pdf_status_and_ocr(ui);
                });
            } else {
                ui.horizontal(|ui| {
                    self.pdf_nav_and_zoom(ui, n);
                    vdivider(ui);
                    self.pdf_status_and_ocr(ui);
                });
            }
        });
        ui.add_space(4.0);

        // Render size: exact 1:1 physical pixel width so PDF text renders without bilinear blur
        let avail = ui.available_size();
        let avail_x = avail.x.max(44.0);
        let avail_y = avail.y.max(20.0);
        let (pw, ph) = self.pages[self.current].size;
        let aspect = if pw > 0.0 { ph / pw } else { 1.414 };
        let fit_w = (avail_x - 24.0).min((avail_y - 16.0) / aspect * 1.0_f32.max(avail_x / avail_y / 1.6)).max(200.0);
        let fit_w = fit_w.min(avail_x - 24.0).max(20.0);
        let disp_w = fit_w * self.zoom;
        let max_tex = ctx.input(|i| i.max_texture_side).min(6144) as f32;
        let want = (disp_w * ppp).round().clamp(320.0, max_tex) as u32;
        let disp = egui::vec2(want as f32 / ppp, (want as f32 * aspect).round() / ppp);
        let cur = self.current;
        // The worker drops queued renders for pages away from the view; forget them here too
        self.pending_render.retain(|p, _| p.abs_diff(cur) <= 1);
        self.textures.retain(|p, _| p.abs_diff(cur) <= 1);
        let have = self.textures.get(&cur).map(|(w, _)| *w);
        // Immediate re-render if missing or >15% off; otherwise briefly debounce to exact 1:1 px
        // once window resize / zoom settles so interactive dragging stays fluid.
        let need_immediate = have.is_none_or(|w| w < (want * 85 / 100) || w > (want * 125 / 100));
        if need_immediate {
            self.pdf_refine = None;
            if self.pending_render.get(&cur) != Some(&want) {
                let _ = self.worker.tx.send(Cmd::Render { page: cur, width: want, prefetch: false });
                self.pending_render.insert(cur, want);
            }
        } else if have != Some(want) && self.pending_render.get(&cur) != Some(&want) {
            const REFINE_DELAY: f64 = 0.12;
            match self.pdf_refine {
                Some((pg, w, since)) if pg == cur && w == want => {
                    let rem = REFINE_DELAY - (now - since);
                    if rem <= 0.0 {
                        self.pdf_refine = None;
                        let _ = self.worker.tx.send(Cmd::Render { page: cur, width: want, prefetch: false });
                        self.pending_render.insert(cur, want);
                    } else {
                        ctx.request_repaint_after(std::time::Duration::from_millis((rem * 1000.0).ceil().max(1.0) as u64));
                    }
                }
                _ => {
                    self.pdf_refine = Some((cur, want, now));
                    ctx.request_repaint_after(std::time::Duration::from_millis((REFINE_DELAY * 1000.0) as u64));
                }
            }
        } else {
            self.pdf_refine = None;
        }
        // Prefetch adjacent pages, at no more than the fit-width size: zoomed in, a full-size
        // neighbour can be hundreds of MB, and turning to it re-renders it sharp right away anyway
        let fit_px = (fit_w * ppp).round().clamp(320.0, max_tex) as u32;
        let prefetch_w = want.min(fit_px);
        for adj in [cur + 1, cur.wrapping_sub(1)] {
            if adj < n && !self.textures.contains_key(&adj) && !self.pending_render.contains_key(&adj) {
                let _ = self.worker.tx.send(Cmd::Render { page: adj, width: prefetch_w, prefetch: true });
                self.pending_render.insert(adj, prefetch_w);
            }
        }

        // Zoom & pan gestures
        let zoom_delta = ui.input(|i| i.zoom_delta());
        let space_pan = ui.input(|i| i.key_down(Key::Space)) && !ctx.egui_wants_keyboard_input();

        let hit_set: HashSet<usize> = if self.filter.trim().is_empty() {
            HashSet::new()
        } else {
            self.page_hits(cur).iter().map(|h| h.idx).collect()
        };
        let mut mapped_lines: HashMap<usize, Vec<usize>> = HashMap::new();
        for (mi, m) in self.mappings.iter().enumerate() {
            if !m.enabled {
                continue;
            }
            for &(pg, li) in &m.source_lines {
                if pg == cur {
                    mapped_lines.entry(li).or_default().push(mi);
                }
            }
        }
        let armed_target = self.pending_target.is_some();

        let mut toggle: Option<usize> = None;
        let mut box_select: Option<(NormRect, bool)> = None;
        let scroll = egui::ScrollArea::both()
            .auto_shrink([false, false])
            .scroll_source(egui::scroll_area::ScrollSource::SCROLL_BAR | egui::scroll_area::ScrollSource::MOUSE_WHEEL)
            .id_salt("pdfscroll");
        let flash_target = self.flash.filter(|(pg, _, t)| *pg == cur && now - *t < 1.5);
        scroll.show(ui, |ui| {
            let total_w = ui.available_width().max(disp.x + 24.0);
            let total_h = ui.available_height().max(disp.y + 24.0);
            let (outer, _) = ui.allocate_exact_size(egui::vec2(total_w, total_h), Sense::hover());
            // Pixel-align both origin and 1:1 texture size so every PDFium texel maps onto an exact physical pixel
            let img_sz = match self.textures.get(&cur) {
                Some((w, tex)) if *w == want => egui::vec2(tex.size()[0] as f32 / ppp, tex.size()[1] as f32 / ppp),
                _ => disp,
            };
            let img_x = ((outer.center().x - img_sz.x / 2.0) * ppp).round() / ppp;
            let img_y = ((outer.top() + 8.0) * ppp).round() / ppp;
            let img_rect = Rect::from_min_size(egui::pos2(img_x, img_y), img_sz);
            let resp = ui.interact(outer, ui.scope_id().with("pdfimg"), Sense::click_and_drag());
            let painter = ui.painter_at(outer);
            // Shadow + paper
            painter.rect_filled(img_rect.translate(egui::vec2(0.0, 2.0)).expand(2.0), CornerRadius::same(3), Color32::from_black_alpha(if dark { 95 } else { 24 }));
            painter.rect_filled(img_rect, CornerRadius::ZERO, Color32::WHITE);
            painter.rect_stroke(img_rect, CornerRadius::ZERO, Stroke::new(theme::hairline(ppp), p.border), StrokeKind::Outside);
            if let Some((_, tex)) = self.textures.get(&cur) {
                painter.image(tex.id(), img_rect, Rect::from_min_max(Pos2::ZERO, egui::pos2(1.0, 1.0)), Color32::WHITE);
            } else {
                paint_spinner(ui, img_rect.center() - egui::vec2(0.0, 14.0), 11.0, p.accent);
                painter.text(img_rect.center() + egui::vec2(0.0, 12.0), Align2::CENTER_CENTER, tr("正在渲染…"), theme::font(14.5, ppp), p.muted);
            }
            let to_screen = |r: &NormRect| {
                Rect::from_min_max(
                    egui::pos2(img_rect.left() + r.x0 * img_sz.x, img_rect.top() + r.y0 * img_sz.y),
                    egui::pos2(img_rect.left() + r.x1 * img_sz.x, img_rect.top() + r.y1 * img_sz.y),
                )
                .expand(1.5)
            };
            let to_norm = |r: Rect| NormRect {
                x0: (r.left() - img_rect.left()) / img_sz.x,
                y0: (r.top() - img_rect.top()) / img_sz.y,
                x1: (r.right() - img_rect.left()) / img_sz.x,
                y1: (r.bottom() - img_rect.top()) / img_sz.y,
            };
            let panning = resp.dragged_by(egui::PointerButton::Middle)
                || resp.dragged_by(egui::PointerButton::Secondary)
                || (space_pan && resp.dragged_by(egui::PointerButton::Primary));
            if panning {
                self.drag_start = None;
                let delta = ui.input(|i| i.pointer.delta());
                ui.scroll_with_delta_animation(delta, egui::style::ScrollAnimation::none());
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            } else if space_pan && resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
            }

            let hover_pos = if panning { None } else { resp.hover_pos() };
            let mut hovered_line = None;
            let mut pill_draws: Vec<(Pos2, String, Color32)> = Vec::new();
            for (li, line) in self.pages[cur].lines.iter().enumerate() {
                let r = to_screen(&line.rect);
                let sel = self.selected.contains(&(cur, li));
                let hit = hit_set.contains(&li);
                let mapped = mapped_lines.get(&li);
                let map_hot = mapped.is_some_and(|ms| ms.iter().any(|&mi| self.hovered_mapping == Some(mi) || self.active == Some(mi)));
                let list_hot = self.hovered_pdf_line == Some((cur, li));
                let is_hover = hover_pos.is_some_and(|hp| r.contains(hp));
                if is_hover {
                    hovered_line = Some(li);
                    self.next_hovered_pdf_line = Some((cur, li));
                    if let Some(ms) = mapped
                        && let Some(&first_mi) = ms.first()
                    {
                        self.next_hovered_mapping = Some(first_mi);
                    }
                }
                if sel {
                    painter.rect_filled(r, CornerRadius::same(2), p.accent.gamma_multiply(0.28));
                    painter.rect_stroke(r, CornerRadius::same(2), Stroke::new(1.5, p.accent), StrokeKind::Outside);
                } else if map_hot {
                    painter.rect_filled(r, CornerRadius::same(2), p.accent.gamma_multiply(0.30));
                    painter.rect_stroke(r, CornerRadius::same(2), Stroke::new(2.0, p.accent), StrokeKind::Outside);
                } else if is_hover || list_hot {
                    let c = if armed_target { p.warn } else if mapped.is_some() { p.ok } else { p.accent };
                    painter.rect_filled(r, CornerRadius::same(2), c.gamma_multiply(0.20));
                    painter.rect_stroke(r, CornerRadius::same(2), Stroke::new(1.5, c), StrokeKind::Outside);
                } else if mapped.is_some() {
                    painter.rect_filled(r, CornerRadius::same(2), p.ok.gamma_multiply(0.18));
                    painter.rect_stroke(r, CornerRadius::same(2), Stroke::new(1.2, p.ok.gamma_multiply(0.85)), StrokeKind::Outside);
                } else if hit {
                    painter.rect_filled(r, CornerRadius::same(2), p.hit);
                } else if self.prefs.show_boxes {
                    painter.rect_stroke(r, CornerRadius::same(2), Stroke::new(1.0, Color32::from_rgba_unmultiplied(37, 99, 235, 55)), StrokeKind::Outside);
                }
                if let Some(ms) = mapped {
                    let lbl = if ms.len() == 1 {
                        format!("#{}", ms[0] + 1)
                    } else {
                        format!("#{}…", ms[0] + 1)
                    };
                    let px = r.left().max(img_rect.left());
                    let py = (r.top() - 14.0).max(img_rect.top());
                    pill_draws.push((egui::pos2(px, py), lbl, if map_hot { p.accent } else { p.ok }));
                }
                if let Some((_, fl, _)) = flash_target {
                    if fl == li {
                        painter.rect_stroke(r.expand(3.0), CornerRadius::same(3), Stroke::new(2.0, p.accent), StrokeKind::Outside);
                    }
                }
            }
            for (pos, lbl, bg) in pill_draws {
                paint_tag_pill(&painter, pos, &lbl, bg, Color32::WHITE);
            }
            if let Some(li) = hovered_line {
                if !space_pan {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if self.drag_start.is_none() {
                    let orig = &self.pages[cur].lines[li].text;
                    let mut tip = if self.selection_dirty && self.selected.len() == 1 && self.selected.contains(&(cur, li)) {
                        format!("{} {}\n{}", self.selection_text, tr("（已编辑）"), trf("原文：{}", &[orig]))
                    } else {
                        orig.clone()
                    };
                    if let Some(ms) = mapped_lines.get(&li) {
                        for &mi in ms {
                            if let Some(m) = self.mappings.get(mi) {
                                let tgt = if m.target.is_empty() { m.kind.label() } else { m.target.as_str() };
                                tip.push_str(&format!("\n→ #{} {}", mi + 1, tgt));
                            }
                        }
                    }
                    resp.clone().on_hover_text_at_pointer(tip);
                }
            }
            // Box selection (primary button drag when not holding Space)
            if !space_pan && resp.drag_started_by(egui::PointerButton::Primary) {
                self.drag_start = resp.interact_pointer_pos();
            }
            if !panning
                && let (Some(start), Some(now_pos)) = (self.drag_start, resp.interact_pointer_pos())
            {
                let r = Rect::from_two_pos(start, now_pos);
                let col = if armed_target { p.warn } else { p.accent };
                painter.rect_filled(r, CornerRadius::same(2), col.gamma_multiply(0.14));
                painter.rect_stroke(r, CornerRadius::same(2), Stroke::new(1.2, col), StrokeKind::Inside);
                if r.width() > 6.0 || r.height() > 6.0 {
                    let nr = to_norm(r);
                    let cnt = self.pages[cur].lines.iter().filter(|l| l.rect.intersects(&nr)).count();
                    if cnt > 0 {
                        paint_tag_pill(&painter, now_pos + egui::vec2(10.0, 10.0), &trf("正在框选 {} 行", &[&cnt]), col, Color32::WHITE);
                    }
                }
                if resp.drag_stopped() {
                    let add = ui.input(|i| i.modifiers.command || i.modifiers.shift);
                    box_select = Some((to_norm(r), add));
                }
            }
            if resp.drag_stopped() {
                if !panning
                    && box_select.is_none()
                    && let (Some(start), Some(end)) = (self.drag_start, resp.interact_pointer_pos())
                {
                    let add = ui.input(|i| i.modifiers.command || i.modifiers.shift);
                    box_select = Some((to_norm(Rect::from_two_pos(start, end)), add));
                }
                self.drag_start = None;
            }
            if !space_pan && resp.clicked_by(egui::PointerButton::Primary) {
                toggle = hovered_line;
            }
            if resp.hovered() && zoom_delta != 1.0 {
                self.zoom = (self.zoom * zoom_delta).clamp(0.3, 5.0);
            }
        });
        if let Some(li) = toggle {
            let key = (cur, li);
            if !self.commit_pdf_selection_if_pending(vec![key], now) {
                let prev_selected = self.selected.clone();
                if !self.selected.remove(&key) {
                    self.selected.insert(key);
                }
                self.sync_selection_after_change(&prev_selected, false);
            }
            self.flash = Some((cur, li, now));
            self.scroll_to_hit = true;
        }
        if let Some((nr, add)) = box_select {
            if (nr.x1 - nr.x0) > 0.003 || (nr.y1 - nr.y0) > 0.003 {
                let hit_keys: Vec<(usize, usize)> = self.pages[cur]
                    .lines
                    .iter()
                    .enumerate()
                    .filter(|(_, line)| line.rect.intersects(&nr))
                    .map(|(li, _)| (cur, li))
                    .collect();
                if self.pending_target.is_some() {
                    if !hit_keys.is_empty() {
                        self.commit_pdf_selection_if_pending(hit_keys, now);
                    }
                } else {
                    let prev_selected = self.selected.clone();
                    if !add {
                        self.selected.retain(|(pg, _)| *pg != cur);
                    }
                    self.selected.extend(hit_keys);
                    self.sync_selection_after_change(&prev_selected, !add);
                }
            }
        }
    }

    pub(super) fn empty_state(
        &mut self,
        ui: &mut egui::Ui,
        icon: Icon,
        title: &str,
        subtitle: &str,
        button_label: &str,
        on_click: impl FnOnce(&mut Self),
    ) {
        let p = palette(self.prefs.dark);
        let dark = self.prefs.dark;
        let rect = ui.available_rect_before_wrap();
        let hovering = ui.ctx().input(|i| !i.raw.hovered_files.is_empty());
        ui.painter().rect_filled(rect, CornerRadius::same(12), if hovering { p.accent_soft } else { p.card });
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(12),
            Stroke::new(if hovering { 1.5 } else { 1.0 }, if hovering { p.accent } else { p.border }),
            StrokeKind::Inside,
        );
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space((rect.height() * 0.5 - 104.0).max(16.0));
                let (r, _) = ui.allocate_exact_size(Vec2::splat(68.0), Sense::hover());
                let icon_bg = if hovering { p.accent.gamma_multiply(0.18) } else { p.accent_soft.gamma_multiply(0.65) };
                ui.painter().rect_filled(r, CornerRadius::same(18), icon_bg);
                ui.painter().rect_stroke(
                    r,
                    CornerRadius::same(18),
                    Stroke::new(1.0, if hovering { p.accent } else { p.accent.gamma_multiply(if dark { 0.35 } else { 0.22 }) }),
                    StrokeKind::Inside,
                );
                icons::paint(ui.painter(), r.shrink(18.0), icon, p.accent);
                ui.add_space(16.0);
                ui.label(RichText::new(title).size(16.0).strong().color(ui.visuals().strong_text_color()));
                if !subtitle.is_empty() {
                    ui.add_space(4.0);
                    ui.add(
                        egui::Label::new(RichText::new(subtitle).size(12.5).color(p.muted))
                            .wrap()
                            .selectable(false),
                    );
                }
                ui.add_space(18.0);
                if button(ui, Some(Icon::Folder), button_label, Btn::Primary, dark).clicked() {
                    on_click(self);
                }
            });
        });
    }

    /// First screen: one drop / open card per input (PDF and target document)
    pub(super) fn welcome_view(&mut self, ui: &mut egui::Ui) {
        let avail = ui.available_size();
        let gap = 10.0;
        let side_by_side = avail.x >= 560.0;
        let card = if side_by_side {
            egui::vec2(((avail.x - gap) * 0.5).max(100.0), avail.y)
        } else {
            egui::vec2(avail.x, ((avail.y - gap) * 0.5).max(100.0))
        };
        let layout = if side_by_side { Layout::left_to_right(Align::Min) } else { Layout::top_down(Align::Min) };
        ui.allocate_ui_with_layout(avail, layout, |ui| {
            ui.spacing_mut().item_spacing = Vec2::splat(gap);
            ui.allocate_ui_with_layout(card, Layout::top_down(Align::Min), |ui| {
                ui.set_min_size(card);
                self.empty_state(
                    ui,
                    Icon::File,
                    tr("1. 打开或拖拽 PDF 文件"),
                    "",
                    tr("打开 PDF"),
                    |app| {
                        if let Some(f) = app.dialog().add_filter("PDF", &["pdf"]).pick_file() {
                            app.open_pdf(f, None);
                        }
                    },
                );
            });
            ui.allocate_ui_with_layout(card, Layout::top_down(Align::Min), |ui| {
                ui.set_min_size(card);
                self.empty_state(
                    ui,
                    Icon::Table,
                    tr("2. 打开或拖拽要填写的 Word / Excel"),
                    "",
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
            });
        });
    }
}
