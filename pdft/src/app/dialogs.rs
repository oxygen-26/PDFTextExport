use super::*;

impl App {
    pub(super) fn overlays(&mut self, ctx: &egui::Context) {
        let p = palette(self.prefs.dark);
        let dark = self.prefs.dark;
        let now = Self::now(ctx);
        let mframe = modal_frame(ctx, &p);

        // Drop-file hint
        if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            let screen = ctx.content_rect();
            let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("drop")));
            painter.rect_filled(screen, CornerRadius::ZERO, Color32::from_black_alpha(130));
            let box_rect = Rect::from_center_size(screen.center(), egui::vec2(340.0, 156.0));
            painter.rect_filled(box_rect, CornerRadius::same(16), p.card);
            painter.rect_stroke(box_rect, CornerRadius::same(16), Stroke::new(2.0, p.accent), StrokeKind::Inside);
            let icon_r = Rect::from_center_size(egui::pos2(box_rect.center().x, box_rect.top() + 48.0), Vec2::splat(44.0));
            painter.rect_filled(icon_r, CornerRadius::same(12), p.accent_soft);
            icons::paint(&painter, icon_r.shrink(10.0), Icon::Folder, p.accent);
            painter.text(
                egui::pos2(box_rect.center().x, box_rect.top() + 94.0),
                Align2::CENTER_CENTER,
                tr("松开以打开"),
                FontId::proportional(17.0),
                if dark { Color32::WHITE } else { Color32::from_rgb(20, 20, 26) },
            );
            painter.text(
                egui::pos2(box_rect.center().x, box_rect.top() + 122.0),
                Align2::CENTER_CENTER,
                tr("支持 .pdf / .docx / .xlsx / .xlsm / 模板 .json"),
                FontId::proportional(12.0),
                p.muted,
            );
        }
        // Toast
        self.toasts.retain(|t| t.until > now);
        if !self.toasts.is_empty() {
            let mut dismiss = None;
            let mut hold = None;
            let mut fading = false;
            egui::Area::new(egui::Id::unique("toasts"))
                .anchor(Align2::RIGHT_BOTTOM, egui::vec2(-16.0, -16.0))
                .order(egui::Order::Foreground)
                .show(ctx, |ui| {
                    for (idx, t) in self.toasts.iter().enumerate() {
                        let rem = (t.until - now).max(0.0);
                        let alpha = if rem < 0.35 {
                            fading = true;
                            (rem / 0.35) as f32
                        } else {
                            1.0
                        };
                        let accent_col = if t.err { p.err } else { p.ok };
                        let r = egui::Frame::new()
                            .fill(ui.visuals().window_fill.gamma_multiply(alpha))
                            .stroke(Stroke::new(1.0, p.border.gamma_multiply(alpha)))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(egui::Margin::symmetric(12, 9))
                            .shadow(ui.visuals().popup_shadow)
                            .show(ui, |ui| {
                                ui.set_max_width(420.0);
                                ui.horizontal(|ui| {
                                    let (pill, _) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
                                    ui.painter().rect_filled(pill, CornerRadius::same(6), accent_col.gamma_multiply(0.16 * alpha));
                                    let icon = if t.err { Icon::Alert } else { Icon::Check };
                                    icons::paint(ui.painter(), pill.shrink(4.0), icon, accent_col.gamma_multiply(alpha));
                                    ui.label(RichText::new(&t.text).color(ui.visuals().text_color().gamma_multiply(alpha)));
                                    if t.out.is_some() && icons::small_button(ui, Icon::Close, tr("关闭")).clicked() {
                                        dismiss = Some(idx);
                                    }
                                });
                                // Action toast: buttons instead of click-to-dismiss; hovering keeps it open
                                if let Some(out) = &t.out {
                                    ui.add_space(6.0);
                                    ui.horizontal(|ui| {
                                        ui.add_space(28.0);
                                        if button(ui, Some(Icon::External), tr("打开文件"), Btn::Primary, dark).clicked() {
                                            open_external(out);
                                            dismiss = Some(idx);
                                        }
                                        if button(ui, Some(Icon::Folder), tr("打开所在文件夹"), Btn::Secondary, dark).clicked() {
                                            reveal(out);
                                            dismiss = Some(idx);
                                        }
                                    });
                                }
                            })
                            .response;
                        if t.out.is_some() {
                            if ui.rect_contains_pointer(r.rect) {
                                hold = Some(idx);
                            }
                        } else if r.interact(Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            dismiss = Some(idx);
                        }
                        ui.add_space(6.0);
                    }
                });
            if let Some(i) = hold
                && let Some(t) = self.toasts.get_mut(i)
            {
                t.until = t.until.max(now + 1.5);
            }
            if let Some(i) = dismiss {
                self.toasts.remove(i);
            }
            if fading {
                ctx.request_repaint_after(std::time::Duration::from_millis(16));
            } else if let Some(next_fade) = self.toasts.iter().map(|t| (t.until - 0.35).max(now + 0.01)).reduce(f64::min) {
                ctx.request_repaint_after(std::time::Duration::from_secs_f64((next_fade - now).max(0.01)));
            }
        }
        // Clear the flash highlight when it ends even if nothing else repaints
        if let Some((_, _, t)) = self.flash {
            let left = t + 1.5 - now;
            if left > 0.0 {
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(left));
            }
        }
        // Password
        if let Some((path, mut pw, wrong, mut focus_once)) = self.password.take() {
            let mut submit = false;
            let mut cancel = false;
            let modal = egui::Modal::new(egui::Id::unique("pw")).frame(mframe).show(ctx, |ui| {
                ui.set_width(360.0);
                ui.horizontal(|ui| {
                    let (ic_r, _) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover());
                    ui.painter().rect_filled(ic_r, CornerRadius::same(8), p.accent_soft);
                    icons::paint(ui.painter(), ic_r.shrink(6.0), Icon::Alert, p.accent);
                    ui.add_space(2.0);
                    ui.heading(tr("需要密码"));
                });
                ui.add_space(4.0);
                ui.label(RichText::new(file_name(&path)).color(p.muted));
                if wrong {
                    ui.add_space(2.0);
                    ui.label(RichText::new(tr("密码错误，请重试")).color(p.err));
                }
                ui.add_space(8.0);
                let r = ui.add(singleline_edit(&mut pw).password(true).hint_text(tr("输入 PDF 打开密码")).desired_width(f32::INFINITY));
                if focus_once {
                    r.request_focus();
                    focus_once = false;
                }
                if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    submit = true;
                }
                ui.add_space(14.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if primary_button(ui, tr("打开"), dark).clicked() {
                        submit = true;
                    }
                    if button(ui, None, tr("取消"), Btn::Secondary, dark).clicked() {
                        cancel = true;
                    }
                });
            });
            if submit {
                self.open_pdf(path, Some(pw));
            } else if !cancel && !modal.should_close() {
                self.password = Some((path, pw, wrong, focus_once));
            }
        }
        // Result report
        if let Some(rep) = &self.report {
            let mut close = false;
            let out = rep.out.clone();
            let is_err = out.is_none();
            let modal = egui::Modal::new(egui::Id::unique("report")).frame(mframe).show(ctx, |ui| {
                ui.set_width(480.0);
                ui.horizontal(|ui| {
                    let (ic_r, _) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover());
                    let col = if is_err { p.err } else { p.ok };
                    ui.painter().rect_filled(ic_r, CornerRadius::same(8), col.gamma_multiply(0.15));
                    icons::paint(ui.painter(), ic_r.shrink(6.0), if is_err { Icon::Alert } else { Icon::Check }, col);
                    ui.add_space(2.0);
                    ui.heading(&rep.title);
                });
                ui.add_space(10.0);
                inset_frame(ui, &p).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        egui::ScrollArea::vertical().max_height(280.0).show(ui, |ui| {
                            for l in &rep.lines {
                                ui.horizontal(|ui| {
                                    if let Some(rest) = l.strip_prefix('✔') {
                                        icons::show(ui, Icon::Check, 14.0, p.ok);
                                        ui.label(rest.trim_start());
                                    } else if let Some(rest) = l.strip_prefix('✘') {
                                        icons::show(ui, Icon::Close, 14.0, p.err);
                                        ui.label(RichText::new(rest.trim_start()).color(p.err));
                                    } else {
                                        ui.label(RichText::new(l).color(p.muted));
                                    }
                                });
                            }
                        });
                    });
                ui.add_space(14.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if let Some(o) = &out {
                        if primary_button(ui, tr("打开文件"), dark).clicked() {
                            open_external(o);
                            close = true;
                        }
                        if button(ui, Some(Icon::Folder), tr("打开所在文件夹"), Btn::Secondary, dark).clicked() {
                            reveal(o);
                            close = true;
                        }
                    }
                    if button(ui, None, tr("关闭"), Btn::Secondary, dark).clicked() {
                        close = true;
                    }
                });
            });
            if close || modal.should_close() {
                self.report = None;
            }
        }
        self.update_dialog(ctx);
        self.licenses_dialog(ctx);
    }

    pub(super) fn licenses_dialog(&mut self, ctx: &egui::Context) {
        if !self.licenses_dialog {
            return;
        }
        let p = palette(self.prefs.dark);
        let dark = self.prefs.dark;
        let now = Self::now(ctx);
        let entries = &*LICENSE_ENTRIES;
        let modal_w = (ctx.content_rect().width() - 96.0).clamp(560.0, 860.0);
        let body_h = (ctx.content_rect().height() - 220.0).clamp(260.0, 480.0);
        let left_w = (modal_w * 0.32).clamp(210.0, 270.0);
        let right_w = (modal_w - left_w - 14.0).max(260.0);
        let mut close = false;
        let mut copy_toast = false;

        let mframe = modal_frame(ctx, &p);
        let modal = egui::Modal::new(egui::Id::unique("licenses")).frame(mframe).show(ctx, |ui| {
            ui.set_width(modal_w);
            // Header
            ui.horizontal(|ui| {
                let (ic_r, _) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover());
                ui.painter().rect_filled(ic_r, CornerRadius::same(8), p.accent_soft);
                icons::paint(ui.painter(), ic_r.shrink(6.0), Icon::License, p.accent);
                ui.add_space(2.0);
                ui.heading(tr("开源许可"));
                badge(ui, &entries.len().to_string(), p.muted);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icons::small_button(ui, Icon::Close, tr("关闭")).clicked() {
                        close = true;
                    }
                });
            });
            ui.add_space(10.0);

            let q = self.licenses_query.trim().to_ascii_lowercase();
            let filtered: Vec<usize> = entries
                .iter()
                .enumerate()
                .filter(|(_, e)| {
                    q.is_empty()
                        || e.title.to_ascii_lowercase().contains(&q)
                        || e.subtitle.to_ascii_lowercase().contains(&q)
                        || e.group.to_ascii_lowercase().contains(&q)
                })
                .map(|(i, _)| i)
                .collect();
            if !filtered.contains(&self.licenses_selected)
                && let Some(&first) = filtered.first()
            {
                self.licenses_selected = first;
            }
            let active_idx = filtered.contains(&self.licenses_selected).then_some(self.licenses_selected);

            // Split body: filterable list on the left, selected license text on the right
            ui.allocate_ui_with_layout(egui::vec2(modal_w, body_h), Layout::left_to_right(Align::Min), |ui| {
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                ui.allocate_ui_with_layout(egui::vec2(left_w, body_h), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(left_w);
                    let search_id = ui.scope_id().with("lic_search");
                    let focused = ctx.memory(|m| m.has_focus(search_id));
                    egui::Frame::new()
                        .fill(ui.visuals().extreme_bg_color)
                        .stroke(Stroke::new(1.0, if focused { p.accent } else { p.border }))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(egui::Margin { left: 8, right: 4, top: 3, bottom: 3 })
                        .show(ui, |ui| {
                            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 24.0), Layout::left_to_right(Align::Center), |ui| {
                                ui.spacing_mut().interact_size.y = 24.0;
                                ui.spacing_mut().item_spacing.x = 4.0;
                                icons::show(ui, Icon::Search, 13.5, if focused { p.accent } else { p.muted });
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if !self.licenses_query.is_empty() && icons::small_button(ui, Icon::Close, tr("清空")).clicked() {
                                        self.licenses_query.clear();
                                    }
                                    let ew = (ui.available_width() - 2.0).max(40.0);
                                    ui.add(
                                        egui::TextEdit::singleline(&mut self.licenses_query)
                                            .id(search_id)
                                            .hint_text(tr("筛选组件或协议…"))
                                            .frame(egui::Frame::NONE)
                                            .margin(egui::Margin::ZERO)
                                            .align(Align2::LEFT_CENTER)
                                            .min_size(egui::vec2(ew, 24.0))
                                            .desired_width(ew),
                                    );
                                });
                            });
                        });
                    ui.add_space(6.0);

                    if filtered.is_empty() {
                        let rem = ui.available_rect_before_wrap();
                        ui.scope_builder(egui::UiBuilder::new().max_rect(rem), |ui| {
                            ui.centered_and_justified(|ui| {
                                ui.label(RichText::new(tr("没有匹配的许可条目")).color(p.muted));
                            });
                        });
                    } else {
                        let row_h = 42.0;
                        egui::ScrollArea::vertical()
                            .id_salt("lic_list")
                            .auto_shrink([false, false])
                            .show_rows(ui, row_h + 3.0, filtered.len(), |ui, range| {
                                ui.spacing_mut().item_spacing.y = 3.0;
                                let row_w = ui.available_width();
                                for pos in range {
                                    let idx = filtered[pos];
                                    let entry = &entries[idx];
                                    let sel = active_idx == Some(idx);
                                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(row_w, row_h), Sense::click());
                                    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                                    let bg = if sel {
                                        p.accent_soft
                                    } else if resp.hovered() {
                                        p.hover
                                    } else {
                                        Color32::TRANSPARENT
                                    };
                                    ui.painter().rect_filled(rect, CornerRadius::same(8), bg);
                                    if sel {
                                        let bar = Rect::from_center_size(egui::pos2(rect.left() + 3.0, rect.center().y), egui::vec2(3.0, 20.0));
                                        ui.painter().rect_filled(bar, CornerRadius::same(2), p.accent);
                                    }
                                    let title_col = if sel { p.accent } else { ui.visuals().strong_text_color() };
                                    let mut tjob = LayoutJob::simple_singleline(entry.title.clone(), FontId::proportional(12.5), title_col);
                                    tjob.wrap = egui::text::TextWrapping {
                                        max_width: (rect.width() - 20.0).max(20.0),
                                        max_rows: 1,
                                        break_anywhere: true,
                                        overflow_character: Some('…'),
                                    };
                                    let tg = ui.painter().layout_job(tjob);
                                    ui.painter().galley(egui::pos2(rect.left() + 11.0, rect.top() + 6.0), tg, title_col);

                                    let mut sjob = LayoutJob::simple_singleline(entry.subtitle.clone(), FontId::proportional(11.0), p.muted);
                                    sjob.wrap = egui::text::TextWrapping {
                                        max_width: (rect.width() - 20.0).max(20.0),
                                        max_rows: 1,
                                        break_anywhere: true,
                                        overflow_character: Some('…'),
                                    };
                                    let sg = ui.painter().layout_job(sjob);
                                    ui.painter().galley(egui::pos2(rect.left() + 11.0, rect.top() + 23.0), sg, p.muted);

                                    if resp.clicked() {
                                        self.licenses_selected = idx;
                                    }
                                }
                            });
                    }
                });

                // Vertical separator
                let (sep, _) = ui.allocate_exact_size(egui::vec2(14.0, body_h), Sense::hover());
                ui.painter().line_segment([sep.center_top(), sep.center_bottom()], Stroke::new(1.0, p.border));

                // Right license detail pane
                ui.allocate_ui_with_layout(egui::vec2(right_w, body_h), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(right_w);
                    egui::Frame::new()
                        .fill(ui.visuals().faint_bg_color)
                        .stroke(Stroke::new(1.0, p.border))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(egui::Margin::same(12))
                        .show(ui, |ui| {
                            ui.set_min_size(egui::vec2((right_w - 24.0).max(40.0), (body_h - 24.0).max(40.0)));
                            ui.set_max_size(egui::vec2((right_w - 24.0).max(40.0), (body_h - 24.0).max(40.0)));
                            if let Some(idx) = active_idx {
                                let entry = &entries[idx];
                                let hdr_h = ui.spacing().interact_size.y;
                                ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), hdr_h), Layout::right_to_left(Align::Center), |ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    if button(ui, Some(Icon::Copy), tr("复制"), Btn::Secondary, dark).clicked() {
                                        let full = if entry.group == "Rust crates" && !entry.subtitle.is_empty() {
                                            format!("{}\nUsed by: {}\n\n{}", entry.title, entry.subtitle, entry.body)
                                        } else {
                                            format!("{}\n\n{}", entry.title, entry.body)
                                        };
                                        ctx.copy_text(full);
                                        copy_toast = true;
                                    }
                                    badge(ui, entry.group, p.muted);
                                    let title_w = (ui.available_width() - 4.0).max(40.0);
                                    ui.allocate_ui_with_layout(egui::vec2(title_w, hdr_h), Layout::left_to_right(Align::Center), |ui| {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(&entry.title).size(14.0).strong().color(ui.visuals().strong_text_color()),
                                            )
                                            .truncate(),
                                        );
                                    });
                                });
                                if entry.group == "Rust crates" && !entry.subtitle.is_empty() {
                                    ui.add_space(4.0);
                                    ui.add(egui::Label::new(RichText::new(trf("适用组件：{}", &[&entry.subtitle])).small().color(p.muted)).wrap());
                                }
                                ui.add_space(6.0);
                                ui.separator();
                                ui.add_space(6.0);
                                egui::ScrollArea::vertical()
                                    .id_salt(("lic_body", idx))
                                    .auto_shrink([false, false])
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.add(egui::Label::new(RichText::new(&entry.body).monospace().size(11.8)).wrap().selectable(true));
                                    });
                            } else {
                                ui.centered_and_justified(|ui| {
                                    ui.label(RichText::new(tr("没有匹配的许可条目")).color(p.muted));
                                });
                            }
                        });
                });
            });

            ui.add_space(12.0);
            let foot_h = ui.spacing().interact_size.y;
            ui.allocate_ui_with_layout(egui::vec2(modal_w, foot_h), Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if primary_button(ui, tr("关闭"), dark).clicked() {
                    close = true;
                }
                if button(ui, Some(Icon::Copy), tr("复制全部许可"), Btn::Secondary, dark).clicked() {
                    let all = format!("PDF Text Export v{}\n\n{OWN_LICENSE}\n\n{THIRD_PARTY_LICENSES}", crate::update::CURRENT);
                    ctx.copy_text(all);
                    copy_toast = true;
                }
                let note_w = (ui.available_width() - 4.0).max(40.0);
                ui.allocate_ui_with_layout(egui::vec2(note_w, foot_h), Layout::left_to_right(Align::Center), |ui| {
                    ui.add(
                        egui::Label::new(RichText::new(tr("包含主程序、PDFium 及全部 Rust 依赖库的开源许可")).small().color(p.muted))
                            .truncate(),
                    );
                });
            });
        });
        if copy_toast {
            self.toast(tr("已复制许可文本"), false, now);
        }
        if close || modal.should_close() {
            self.licenses_dialog = false;
        }
    }

    pub(super) fn update_dialog(&mut self, ctx: &egui::Context) {
        use crate::update::{self, State};
        if !self.updater.dialog {
            return;
        }
        let p = palette(self.prefs.dark);
        let dark = self.prefs.dark;
        let mut close = false;
        let mut install = false;
        let mut restart = None;
        let mframe = modal_frame(ctx, &p);
        let modal = egui::Modal::new(egui::Id::unique("update")).frame(mframe).show(ctx, |ui| {
            ui.set_width(440.0);
            match &self.updater.state {
                State::Available(r) | State::Downloading(r) => {
                    ui.horizontal(|ui| {
                        let (ic_r, _) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover());
                        ui.painter().rect_filled(ic_r, CornerRadius::same(8), p.accent_soft);
                        icons::paint(ui.painter(), ic_r.shrink(6.0), Icon::Bell, p.accent);
                        ui.add_space(2.0);
                        ui.heading(trf("发现新版本 v{}", &[&r.version]));
                    });
                    ui.add_space(4.0);
                    ui.label(RichText::new(trf("当前版本 v{}", &[&update::CURRENT])).color(p.muted));
                    if !r.notes.is_empty() {
                        ui.add_space(8.0);
                        inset_frame(ui, &p).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                egui::ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
                                    ui.label(&r.notes);
                                });
                            });
                    }
                    ui.add_space(14.0);
                    if matches!(self.updater.state, State::Downloading(_)) {
                        ui.horizontal(|ui| {
                            spinner(ui, p.accent);
                            ui.label(tr("正在下载更新…"));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if button(ui, None, tr("后台下载"), Btn::Secondary, dark).clicked() {
                                    close = true;
                                }
                            });
                        });
                    } else {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if primary_button(ui, tr("立即更新"), dark).clicked() {
                                install = true;
                            }
                            if button(ui, Some(Icon::External), tr("查看发布页"), Btn::Secondary, dark).clicked() {
                                update::open_page(&r.page);
                            }
                            if button(ui, None, tr("稍后"), Btn::Secondary, dark).clicked() {
                                close = true;
                            }
                        });
                    }
                }
                State::Ready { version, exe } => {
                    ui.horizontal(|ui| {
                        let (ic_r, _) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover());
                        ui.painter().rect_filled(ic_r, CornerRadius::same(8), p.ok.gamma_multiply(0.15));
                        icons::paint(ui.painter(), ic_r.shrink(6.0), Icon::Check, p.ok);
                        ui.add_space(2.0);
                        ui.heading(trf("v{} 已下载完成", &[version]));
                    });
                    ui.add_space(4.0);
                    ui.label(tr("重启程序后即可使用新版本。"));
                    ui.add_space(14.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if primary_button(ui, tr("立即重启"), dark).clicked() {
                            restart = Some(exe.clone());
                        }
                        if button(ui, None, tr("稍后"), Btn::Secondary, dark).clicked() {
                            close = true;
                        }
                    });
                }
                State::Idle | State::Checking => close = true,
            }
        });
        if install {
            self.updater.install(ctx);
        }
        if let Some(exe) = restart {
            update::restart(ctx, &exe);
        }
        if close || modal.should_close() {
            self.updater.dialog = false;
        }
    }
}
