use super::*;

impl App {
    pub(super) fn top_bar(&mut self, ui: &mut egui::Ui) {
        let p = palette(self.prefs.dark);
        let dark = self.prefs.dark;
        let now = Self::now(ui.ctx());
        // Immersive title bar: the whole bar is the native caption (see chrome.rs), except the
        // controls in `holes`. Windows handles drag, snap and double-click maximize itself.
        let maximized = ui.ctx().input(|i| i.viewport().maximized.unwrap_or(false));
        let bar = ui.max_rect().with_min_x(ui.ctx().content_rect().left());
        if !crate::chrome::active() {
            // Fallback without the native subclass: whole bar is an egui drag area, registered
            // first so later widgets take priority
            let drag = ui.interact(bar, ui.scope_id().with("title_drag"), Sense::click_and_drag());
            if drag.double_clicked() {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
            } else if drag.drag_started_by(egui::PointerButton::Primary) {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }
        }
        let mut holes: Vec<Rect> = Vec::with_capacity(2);
        let before = self.prefs.ocr.clone();
        let full = ui.max_rect();
        let has_pdf = !self.pages.is_empty();
        // The welcome screen has its own open cards, view tabs and file name only matter after
        let welcome = !has_pdf && self.target.is_none();
        let ppp = ui.ctx().pixels_per_point();

        // 1. Right: actions, toolbar icons and window controls (laid out first so the
        //    centered tabs and the file name know how much room is left)
        let right = ui
            .scope_builder(egui::UiBuilder::new().max_rect(full).layout(Layout::right_to_left(Align::Center)), |ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                if icons::window_button(ui, WinCtl::Close, tr("关闭")).clicked() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
                let (kind, tip) = if maximized { (WinCtl::Restore, tr("向下还原")) } else { (WinCtl::Maximize, tr("最大化")) };
                if icons::window_button(ui, kind, tip).clicked() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
                }
                if icons::window_button(ui, WinCtl::Minimize, tr("最小化")).clicked() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                }
                ui.add_space(10.0);
                ui.spacing_mut().item_spacing.x = 4.0;
                let settings_id = ui.scope_id().with("settings_btn");
                let settings_open = egui::Popup::is_id_open(ui.ctx(), settings_id.with("popup"));
                let settings = icons::button_active(ui, settings_id, Icon::Settings, settings_open, tr("设置"));
                self.settings_menu(&settings);
                if has_pdf {
                    icons::toggle(ui, Icon::PanelRight, &mut self.prefs.show_text_panel, tr("显示/隐藏右侧文字列表"));
                }
                // Top bar icon notification when an update is available, downloading, or ready to restart
                match &self.updater.state {
                    crate::update::State::Available(r) => {
                        let tip = trf("新版本 v{}", &[&r.version]);
                        if icons::notify_button(ui, Icon::Bell, p.accent, p.accent_soft, Some(p.accent), p.canvas, &tip).clicked() {
                            self.updater.dialog = true;
                        }
                    }
                    crate::update::State::Downloading(_) => {
                        let box_size = ui.spacing().interact_size.y;
                        let (rect, resp) = ui.allocate_exact_size(Vec2::splat(box_size), Sense::click());
                        let bg = if resp.hovered() { p.accent_soft.lerp_to_gamma(p.accent, 0.12) } else { p.accent_soft };
                        ui.painter().rect_filled(rect, CornerRadius::same(8), bg);
                        paint_spinner(ui, rect.center(), 7.0, p.accent);
                        if resp.on_hover_text(tr("正在下载更新…")).clicked() {
                            self.updater.dialog = true;
                        }
                    }
                    crate::update::State::Ready { .. } => {
                        let soft = p.ok.gamma_multiply(if dark { 0.18 } else { 0.14 });
                        if icons::notify_button(ui, Icon::Bell, p.ok, soft, Some(p.ok), p.canvas, tr("重启以完成更新")).clicked() {
                            self.updater.dialog = true;
                        }
                    }
                    _ => {}
                }
                if !welcome {
                    ui.add_space(6.0);
                    vdivider(ui);
                    ui.add_space(6.0);
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if button(ui, Some(Icon::Table), "Word / Excel", Btn::Secondary, dark).on_hover_text(tr("打开 Word / Excel")).clicked() {
                        if let Some(f) = self.dialog().add_filter("Word / Excel", &["docx", "xlsx", "xlsm"]).pick_file() {
                            if let Err(e) = self.open_target(f) {
                                self.toast(e, true, now);
                            }
                        }
                    }
                    // Primary only while no PDF is loaded; afterwards it is just "open another"
                    let kind = if has_pdf { Btn::Secondary } else { Btn::Primary };
                    if button(ui, Some(Icon::Folder), tr("打开 PDF"), kind, dark).on_hover_text("Ctrl+O").clicked() {
                        if let Some(f) = self.dialog().add_filter("PDF", &["pdf"]).pick_file() {
                            self.open_pdf(f, None);
                        }
                    }
                }
                ui.min_rect()
            })
            .inner;
        holes.push(right);

        // 2. Left: logo
        let logo_size = 26.0;
        let logo = Rect::from_center_size(egui::pos2(full.left() + logo_size / 2.0, full.center().y), Vec2::splat(logo_size));
        ui.painter().rect_filled(logo, CornerRadius::same(7), p.accent);
        icons::paint(ui.painter(), logo.shrink(5.0), Icon::File, Color32::WHITE);
        let left_x = logo.right() + 10.0;
        let right_x = right.left() - 12.0;

        // 3. View tabs, centered on the window when there is room, else right after the file name area
        let mut name_right = right_x;
        if !welcome {
            let width_id = ui.scope_id().with("tabs_width");
            let tabs_w: f32 = ui.ctx().data(|d| d.get_temp(width_id)).unwrap_or(260.0);
            let win_center = ui.ctx().content_rect().center().x;
            // Keep at least some room for the file name on the left before centering wins
            let min_left = left_x + if self.pdf_path.is_some() || self.target.is_some() { 160.0 } else { 0.0 };
            let tabs_left = (win_center - tabs_w / 2.0).max(min_left).min(right_x - tabs_w).max(left_x);
            let tabs_rect = Rect::from_x_y_ranges(tabs_left..=tabs_left + tabs_w, full.y_range());
            let drawn = ui
                .scope_builder(egui::UiBuilder::new().max_rect(tabs_rect).layout(Layout::left_to_right(Align::Center)), |ui| {
                    let target_label = tr("目标文档");
                    let split_label = tr("双栏");
                    segmented(
                        ui,
                        "center_tab",
                        &mut self.tab,
                        &[
                            (CenterTab::Pdf, Some(Icon::File), "PDF"),
                            (CenterTab::Split, Some(Icon::Columns), split_label),
                            (CenterTab::Target, Some(Icon::Table), target_label),
                        ],
                        false,
                        dark,
                    );
                    ui.min_rect()
                })
                .inner;
            if (drawn.width() - tabs_w).abs() > 0.5 {
                // Labels changed width (first frame, language switch): re-center next frame
                ui.ctx().data_mut(|d| d.insert_temp(width_id, drawn.width()));
                ui.ctx().request_repaint();
            }
            holes.push(Rect::from_x_y_ranges(drawn.x_range(), full.y_range()));
            name_right = tabs_left - 16.0;
        }

        // 4. File name (document title) and OCR progress between the logo and the tabs
        let name_rect = Rect::from_x_y_ranges(left_x..=name_right.max(left_x), full.y_range());
        ui.scope_builder(egui::UiBuilder::new().max_rect(name_rect).layout(Layout::left_to_right(Align::Center)), |ui| {
            let progress_w = if self.processing { 108.0 } else { 0.0 };
            // The PDF names the session; with only a Word/Excel document open, show that instead
            if let Some(path) = self.pdf_path.as_deref().or_else(|| self.target.as_ref().map(|t| t.path())) {
                // Not a hole: the name stays part of the draggable caption
                ui.scope(|ui| {
                    ui.set_max_width((ui.available_width() - progress_w).max(0.0));
                    let name = RichText::new(file_name(path)).size(theme::snap_font(13.5, ppp)).color(ui.visuals().strong_text_color());
                    ui.add(egui::Label::new(name).truncate().selectable(false));
                });
            }
            if self.processing {
                ui.add_space(10.0);
                let done = self.pages.iter().filter(|p| p.done).count();
                let total = self.pages.len().max(1);
                let frac = (done as f32 / total as f32).clamp(0.0, 1.0);
                let (track, _) = ui.allocate_exact_size(egui::vec2(56.0, 6.0), Sense::hover());
                ui.painter().rect_filled(track, CornerRadius::same(3), p.track);
                if frac > 0.0 {
                    let fill_rect = Rect::from_min_size(track.min, egui::vec2((track.width() * frac).max(6.0), track.height()));
                    ui.painter().rect_filled(fill_rect, CornerRadius::same(3), p.accent);
                }
                ui.add_space(2.0);
                ui.label(RichText::new(format!("{done}/{total}")).small().color(p.muted));
            }
        });
        self.caption = (bar, holes);
        if self.prefs.ocr != before && !self.pages.is_empty() {
            let only_dpi = self.prefs.ocr.mode == before.mode && self.prefs.ocr.lang == before.lang;
            if only_dpi {
                let _ = self.worker.tx.send(Cmd::SetOcr(self.prefs.ocr.clone()));
            } else {
                self.reprocess((0..self.pages.len()).collect(), false);
            }
        }
    }

    pub(super) fn settings_menu(&mut self, settings: &egui::Response) {
        let ctx = settings.ctx.clone();
        let dark = self.prefs.dark;
        let p = palette(dark);
        let popup_frame = egui::Frame::new()
            .fill(p.canvas)
            .stroke(Stroke::new(theme::hairline(ctx.pixels_per_point()), if dark { Color32::from_rgb(54, 54, 62) } else { p.border }))
            .corner_radius(CornerRadius::same(12))
            .shadow(ctx.global_style().visuals.window_shadow)
            .inner_margin(egui::Margin::same(12));
        let max_h = (ctx.content_rect().height() - 116.0).max(240.0);
        egui::Popup::from_toggle_button_response(settings)
            .layout(Layout::top_down_justified(Align::Min))
            .align(egui::RectAlign::BOTTOM_END)
            .gap(6.0)
            .frame(popup_frame)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_width(368.0);
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.horizontal(|ui| {
                    icons::show(ui, Icon::Settings, 15.0, p.accent);
                    ui.add_space(2.0);
                    ui.label(RichText::new(tr("设置")).size(15.0).strong().color(ui.visuals().strong_text_color()));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if icons::small_button(ui, Icon::Close, tr("关闭")).clicked() {
                            ui.close();
                        }
                    });
                });
                ui.add_space(10.0);

                egui::ScrollArea::vertical().id_salt("settings_scroll").max_height(max_h).auto_shrink([false, true]).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 0.0;

                    settings_section(ui, tr("常规"), dark, |ui| {
                        setting_label(ui, tr("界面语言"));
                        let mut lang_opts = Vec::with_capacity(1 + Lang::ALL.len());
                        lang_opts.push((None, None, tr("跟随系统")));
                        for l in Lang::ALL {
                            lang_opts.push((Some(l), None, l.native_name()));
                        }
                        if segmented_fill(ui, "ui_lang", &mut self.prefs.lang, &lang_opts, dark) {
                            i18n::set(self.prefs.lang.unwrap_or_else(i18n::system_lang));
                            ui.ctx().request_repaint();
                        }
                        ui.separator();
                        ui.horizontal(|ui| {
                            setting_label(ui, tr("外观"));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if segmented(
                                    ui,
                                    "theme",
                                    &mut self.prefs.dark,
                                    &[(false, Some(Icon::Sun), tr("浅色")), (true, Some(Icon::Moon), tr("深色"))],
                                    false,
                                    dark,
                                ) {
                                    theme::apply(ui.ctx(), self.prefs.dark);
                                }
                            });
                        });
                        ui.separator();
                        ui.checkbox(&mut self.prefs.numeric, tr("Excel：数字按数值写入"));
                        ui.separator();
                        ui.horizontal(|ui| {
                            setting_label(ui, tr("填入字体"));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                segmented(
                                    ui,
                                    "settings_fill_font_mode",
                                    &mut self.prefs.fill_font.custom,
                                    &[(false, None, tr("跟随目标")), (true, None, tr("自定义"))],
                                    false,
                                    dark,
                                );
                            });
                        });
                        if self.prefs.fill_font.custom {
                            self.fill_font_custom_inputs(ui, "settings_font");
                        }
                    });

                    ui.add_space(10.0);

                    settings_section(ui, "OCR", dark, |ui| {
                        ui.horizontal(|ui| {
                            setting_label(ui, tr("模式"));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                segmented(
                                    ui,
                                    "ocr_mode",
                                    &mut self.prefs.ocr.mode,
                                    &[(OcrMode::Auto, None, tr("自动")), (OcrMode::Always, None, tr("总是")), (OcrMode::Never, None, tr("不使用"))],
                                    false,
                                    dark,
                                );
                            });
                        });
                        ui.separator();
                        setting_label(ui, tr("识别语言"));
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                            let cur = self.prefs.ocr.lang.clone();
                            let mut pick_lang = |ui: &mut egui::Ui, tag: &str, label: &str, tip: Option<&str>, err: bool| {
                                let sel = self.prefs.ocr.lang == tag;
                                let mut resp = choice_chip(ui, sel, label, err, dark);
                                if let Some(t) = tip {
                                    resp = resp.on_hover_text(t);
                                }
                                if resp.clicked() && !sel {
                                    self.prefs.ocr.lang = tag.to_string();
                                }
                            };
                            pick_lang(ui, "auto", tr("自动"), None, false);
                            for (tag, name) in self.ocr_langs.clone() {
                                pick_lang(ui, &tag, &name, Some(&tag), false);
                            }
                            if cur != "auto" && !self.ocr_langs.iter().any(|(t, _)| *t == cur) {
                                let missing = trf("{}（未安装）", &[&cur]);
                                pick_lang(ui, &cur, &missing, Some(&cur), true);
                            }
                        });
                        if self.ocr_langs.is_empty() {
                            ui.horizontal(|ui| {
                                icons::show(ui, Icon::Alert, 13.0, p.err);
                                ui.label(RichText::new(tr("系统未安装 OCR 语言包")).small().color(p.err));
                            });
                        }
                        ui.separator();
                        ui.horizontal(|ui| {
                            setting_label(ui, tr("清晰度"));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                badge(ui, &format!("{} DPI", self.prefs.ocr.dpi), p.accent);
                            });
                        });
                        ui.spacing_mut().slider_width = ui.available_width();
                        ui.add(egui::Slider::new(&mut self.prefs.ocr.dpi, 150..=400).step_by(50.0).show_value(false));
                    });

                    ui.add_space(10.0);

                    settings_section(ui, tr("关于"), dark, |ui| {
                        ui.horizontal(|ui| {
                            let (logo, _) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::hover());
                            ui.painter().rect_filled(logo, CornerRadius::same(6), p.accent);
                            icons::paint(ui.painter(), logo.shrink(4.5), Icon::File, Color32::WHITE);
                            ui.add_space(2.0);
                            ui.label(RichText::new("PDF Text Export").size(13.5).strong().color(ui.visuals().strong_text_color()));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                badge(ui, &format!("v{}", crate::update::CURRENT), p.muted);
                            });
                        });
                        ui.separator();
                        ui.checkbox(&mut self.prefs.auto_update, tr("启动时自动检查更新"));
                        ui.separator();
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
                            match &self.updater.state {
                                crate::update::State::Available(r) => {
                                    let label = trf("新版本 v{}", &[&r.version]);
                                    if button(ui, Some(Icon::Bell), &label, Btn::Primary, dark).clicked() {
                                        self.updater.dialog = true;
                                        ui.close();
                                    }
                                }
                                crate::update::State::Downloading(_) => {
                                    ui.add_enabled_ui(false, |ui| {
                                        button(ui, Some(Icon::Download), tr("正在下载更新…"), Btn::Secondary, dark);
                                    });
                                }
                                crate::update::State::Ready { .. } => {
                                    if button(ui, Some(Icon::Refresh), tr("重启以完成更新"), Btn::Primary, dark).clicked() {
                                        self.updater.dialog = true;
                                        ui.close();
                                    }
                                }
                                crate::update::State::Idle | crate::update::State::Checking => {
                                    let checking = matches!(self.updater.state, crate::update::State::Checking);
                                    let label = if checking { tr("正在检查…") } else { tr("检查更新") };
                                    let check_btn = ui.add_enabled_ui(!checking, |ui| button(ui, Some(Icon::Refresh), label, Btn::Secondary, dark)).inner;
                                    if check_btn.clicked() {
                                        self.updater.check(&ctx, true);
                                    }
                                }
                            }
                            if button(ui, Some(Icon::License), tr("开源许可"), Btn::Secondary, dark).clicked() {
                                self.licenses_dialog = true;
                                ui.close();
                            }
                            let issues_url = format!("https://github.com/{}/issues", crate::update::REPO);
                            if button(ui, Some(Icon::Bug), tr("BUG 报告"), Btn::Secondary, dark)
                                .on_hover_text(&issues_url)
                                .clicked()
                            {
                                crate::update::open_page(&issues_url);
                            }
                        });
                    });
                });
            });
    }
}
