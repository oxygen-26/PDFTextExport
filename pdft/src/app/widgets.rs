use super::*;
use egui::Atom;

/// Compact numbered pill painted directly on preview items (e.g., "#1")
pub(super) fn paint_tag_pill(painter: &egui::Painter, pos: Pos2, text: &str, bg: Color32, fg: Color32) -> Rect {
    let ppp = painter.pixels_per_point();
    let g = painter.layout_no_wrap(text.to_string(), theme::font(10.0, ppp), fg);
    let size = egui::vec2((g.size().x + 8.0).max(16.0), 15.0);
    let r = Rect::from_min_size(pos, size);
    painter.rect_filled(r, CornerRadius::same(4), bg);
    painter.galley(r.center() - g.size() / 2.0, g, fg);
    r
}

/// Small tag: neutral gray background, tintable text
pub(super) fn badge(ui: &mut egui::Ui, text: &str, color: Color32) -> egui::Response {
    badge_max(ui, text, color, f32::INFINITY)
}

/// Badge limited to `max_w` (including padding); overflowing text is elided with "…"
pub(super) fn badge_max(ui: &mut egui::Ui, text: &str, color: Color32, max_w: f32) -> egui::Response {
    badge_styled(ui, text, color, ui.visuals().faint_bg_color, ui.visuals().widgets.noninteractive.bg_stroke, max_w)
}

/// Tinted pill badge for status counts and active states
pub(super) fn badge_tinted(ui: &mut egui::Ui, text: &str, fg: Color32, bg: Color32) -> egui::Response {
    let hl = theme::hairline(ui.ctx().pixels_per_point());
    badge_styled(ui, text, fg, bg, Stroke::new(hl, fg.gamma_multiply(0.28)), f32::INFINITY)
}

pub(super) fn badge_styled(ui: &mut egui::Ui, text: &str, color: Color32, bg: Color32, stroke: Stroke, max_w: f32) -> egui::Response {
    let font = theme::font(11.0, ui.ctx().pixels_per_point());
    egui::Frame::new()
        .fill(bg)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(6))
        .inner_margin(egui::Margin::symmetric(7, 3))
        .show(ui, |ui| {
            ui.set_max_width((max_w - 14.0).max(0.0));
            ui.add(egui::Label::new(RichText::new(text).font(font).color(color)).truncate().selectable(false));
        })
        .response
}

/// Vector icon as a button atom
fn icon_atom<'a>(icon: Icon, size: f32, color: Color32) -> Atom<'a> {
    Atom::paint(Vec2::splat(size), move |ui, a| icons::paint(ui.painter(), a.rect, icon, color))
}

#[derive(PartialEq, Clone, Copy)]
pub(super) enum Btn {
    Primary,
    Secondary,
}

/// Button with optional leading icon
pub(super) fn button(ui: &mut egui::Ui, icon: Option<Icon>, text: &str, kind: Btn, dark: bool) -> egui::Response {
    let primary = kind == Btn::Primary;
    let text_col = if primary { Color32::WHITE } else { ui.visuals().strong_text_color() };
    let label = RichText::new(text).font(theme::font(13.0, ui.ctx().pixels_per_point())).color(text_col);
    let mut b = match icon {
        Some(ic) => egui::Button::new((icon_atom(ic, 16.0, text_col), label)),
        None => egui::Button::new(label),
    };
    if primary {
        // Same trick egui's own styling uses: last frame's response of the id about to be allocated
        let accent = palette(dark).accent;
        let prev = ui.ctx().read_response(ui.next_auto_id());
        let fill = match prev {
            Some(r) if r.is_pointer_button_down_on() => accent.lerp_to_gamma(Color32::BLACK, 0.14),
            Some(r) if r.hovered() => accent.lerp_to_gamma(Color32::WHITE, 0.12),
            _ => accent,
        };
        b = b.fill(fill).stroke(Stroke::NONE);
    }
    ui.add(b)
}

pub(super) fn primary_button(ui: &mut egui::Ui, text: &str, dark: bool) -> egui::Response {
    button(ui, None, text, Btn::Primary, dark)
}

/// Card surface for panels
pub(super) fn card_frame(p: &Palette, ppp: f32, outer: egui::Margin) -> egui::Frame {
    let dark = p.card.r() < 128;
    egui::Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(theme::hairline(ppp), p.border))
        .corner_radius(CornerRadius::same(12))
        .shadow(theme::card_shadow(dark))
        .inner_margin(egui::Margin::same(10))
        .outer_margin(outer)
}

/// Shared modal dialog frame
pub(super) fn modal_frame(ctx: &egui::Context, p: &Palette) -> egui::Frame {
    egui::Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(theme::hairline(ctx.pixels_per_point()), p.border))
        .corner_radius(CornerRadius::same(14))
        .shadow(ctx.global_style().visuals.window_shadow)
        .inner_margin(egui::Margin::same(20))
}

/// Segmented control (pill track, raised selected segment).
/// `icon_only`: show only the icon, label becomes the tooltip.
pub(super) fn segmented<T: PartialEq + Copy>(ui: &mut egui::Ui, id: &str, value: &mut T, opts: &[(T, Option<Icon>, &str)], icon_only: bool, dark: bool) -> bool {
    segmented_inner(ui, id, value, opts, icon_only, false, dark)
}

/// Full-width segmented control whose segments divide available width evenly.
pub(super) fn segmented_fill<T: PartialEq + Copy>(ui: &mut egui::Ui, id: &str, value: &mut T, opts: &[(T, Option<Icon>, &str)], dark: bool) -> bool {
    segmented_inner(ui, id, value, opts, false, true, dark)
}

fn segmented_inner<T: PartialEq + Copy>(
    ui: &mut egui::Ui,
    id: &str,
    value: &mut T,
    opts: &[(T, Option<Icon>, &str)],
    icon_only: bool,
    fill: bool,
    dark: bool,
) -> bool {
    let p = palette(dark);
    let hl = theme::hairline(ui.ctx().pixels_per_point());
    let font = theme::font(13.0, ui.ctx().pixels_per_point());
    let mut changed = false;
    let track = egui::Frame::new().fill(p.track).corner_radius(CornerRadius::same(9)).inner_margin(egui::Margin::same(3));
    track.show(ui, |ui| {
        ui.push_id(id, |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.spacing_mut().interact_size.y -= 6.0;
            let seg_w = if fill { ui.available_width() / opts.len().max(1) as f32 } else { 0.0 };
            // `horizontal` lays out right-to-left inside RTL parents: feed segments reversed there
            let rtl = ui.layout().prefer_right_to_left();
            ui.horizontal(|ui| {
                let order: Vec<_> = if rtl { opts.iter().rev().collect() } else { opts.iter().collect() };
                for (v, ic, label) in order {
                    let sel = *value == *v;
                    let col = if sel { ui.visuals().strong_text_color() } else { p.muted };
                    let text = RichText::new(*label).font(font.clone()).color(col);
                    let mut b = match (ic, icon_only) {
                        (Some(ic), true) => egui::Button::new(icon_atom(*ic, 15.0, col)),
                        (Some(ic), false) => egui::Button::new((icon_atom(*ic, 14.0, col), text)),
                        (None, _) => egui::Button::new(text),
                    };
                    b = b.min_size(egui::vec2(seg_w, 0.0)).corner_radius(CornerRadius::same(7)).frame_when_inactive(sel);
                    if sel {
                        b = b.fill(p.seg_on).stroke(Stroke::new(hl, p.border.gamma_multiply(if dark { 0.9 } else { 0.6 })));
                    }
                    let mut resp = ui.add(b);
                    if icon_only {
                        resp = resp.on_hover_text(*label);
                    }
                    if resp.clicked() && !sel {
                        *value = *v;
                        changed = true;
                    }
                }
            });
        });
    });
    changed
}

/// Selectable pill chip for wrapped option groups (e.g., OCR languages).
pub(super) fn choice_chip(ui: &mut egui::Ui, selected: bool, label: &str, err: bool, dark: bool) -> egui::Response {
    let mut text = RichText::new(label).font(theme::font(12.5, ui.ctx().pixels_per_point()));
    if err {
        text = text.color(palette(dark).err);
    }
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = 26.0;
        ui.spacing_mut().button_padding.x = 10.0;
        ui.add(egui::Button::selectable(selected, text).frame_when_inactive(true).truncate())
    })
    .inner
}

/// Compact text toggle inside the search field (.* / Aa / $1)
pub(super) fn chip_toggle(ui: &mut egui::Ui, on: &mut bool, label: &str, tip: &str) {
    let text = RichText::new(label).font(theme::mono(12.0, ui.ctx().pixels_per_point()));
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = 22.0;
        ui.spacing_mut().button_padding = egui::vec2(5.0, 0.0);
        ui.visuals_mut().widgets.hovered.corner_radius = CornerRadius::same(5);
        ui.toggle_value(on, text).on_hover_text(tip);
    });
}

/// Labeled card group for the settings popover.
pub(super) fn settings_section(ui: &mut egui::Ui, title: &str, dark: bool, body: impl FnOnce(&mut egui::Ui)) {
    let p = palette(dark);
    let hl = theme::hairline(ui.ctx().pixels_per_point());
    ui.horizontal(|ui| {
        ui.add_space(4.0);
        ui.label(RichText::new(title).small().strong().color(p.muted));
    });
    ui.add_space(4.0);
    egui::Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(hl, p.border))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(egui::Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            body(ui);
        });
}

/// Short vertical divider between toolbar groups
pub(super) fn vdivider(ui: &mut egui::Ui) {
    ui.add(egui::Separator::default().shrink(6.0));
}

/// Lightweight spinner: asks for ~30 fps instead of a repaint every frame like `ui.spinner()`,
/// which kept the whole UI redrawing at full refresh rate during long OCR runs.
pub(super) fn paint_spinner(ui: &egui::Ui, center: Pos2, r: f32, color: Color32) {
    let t = ui.input(|i| i.time) as f32;
    let start = t * 5.0;
    let points: Vec<Pos2> = (0..=20)
        .map(|i| center + Vec2::angled(start + i as f32 / 20.0 * std::f32::consts::PI * 1.5) * r)
        .collect();
    ui.painter().add(egui::Shape::line(points, Stroke::new(2.0, color)));
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
}

pub(super) fn spinner(ui: &mut egui::Ui, color: Color32) {
    let size = ui.spacing().interact_size.y;
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    paint_spinner(ui, rect.center(), rect.height() / 2.5, color);
}

/// Right side of the target toolbar: returns (open original, reload, close)
pub(super) fn target_actions(ui: &mut egui::Ui, active: Option<usize>, dark: bool) -> (bool, bool, bool) {
    let p = palette(dark);
    let mut out = (false, false, false);
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        out.2 = icons::button(ui, Icon::Close, tr("关闭目标文档")).clicked();
        out.1 = icons::button(ui, Icon::Refresh, tr("重新载入")).clicked();
        out.0 = icons::button(ui, Icon::External, tr("打开原文件")).clicked();
        if let Some(i) = active {
            ui.add_space(6.0);
            badge_tinted(ui, &format!("#{}", i + 1), p.accent, p.accent_soft);
        }
    });
    out
}

/// Resize edges driven by egui, only used when the native subclass could not be installed
/// (not needed when maximized)
pub(super) fn resize_edges(ctx: &egui::Context) {
    use egui::{CursorIcon, ResizeDirection as D};
    if ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
        return;
    }
    let r = ctx.content_rect();
    let (e, c) = (5.0, 10.0); // Edge and corner widths
    let zones = [
        (Rect::from_min_max(r.min, r.min + Vec2::splat(c)), D::NorthWest, CursorIcon::ResizeNorthWest),
        (Rect::from_min_max(Pos2::new(r.right() - c, r.top()), Pos2::new(r.right(), r.top() + c)), D::NorthEast, CursorIcon::ResizeNorthEast),
        (Rect::from_min_max(Pos2::new(r.left(), r.bottom() - c), Pos2::new(r.left() + c, r.bottom())), D::SouthWest, CursorIcon::ResizeSouthWest),
        (Rect::from_min_max(r.max - Vec2::splat(c), r.max), D::SouthEast, CursorIcon::ResizeSouthEast),
        (Rect::from_min_max(r.min, Pos2::new(r.right(), r.top() + e)), D::North, CursorIcon::ResizeNorth),
        (Rect::from_min_max(Pos2::new(r.left(), r.bottom() - e), r.max), D::South, CursorIcon::ResizeSouth),
        (Rect::from_min_max(r.min, Pos2::new(r.left() + e, r.bottom())), D::West, CursorIcon::ResizeWest),
        (Rect::from_min_max(Pos2::new(r.right() - e, r.top()), r.max), D::East, CursorIcon::ResizeEast),
    ];
    egui::Area::new(egui::Id::unique("window_resize_edges"))
        .order(egui::Order::Foreground)
        .fixed_pos(r.min)
        .show(ctx, |ui| {
            for (i, (rect, dir, cursor)) in zones.into_iter().enumerate() {
                let resp = ui.interact(rect, ui.scope_id().with(i), Sense::drag()).on_hover_cursor(cursor);
                if resp.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_pressed()) {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::BeginResize(dir));
                }
            }
        });
}

/// Header strip of a card pane: accent icon + title, optional muted note on the right, hairline below
pub(super) fn pane_header(ui: &mut egui::Ui, p: &Palette, icon: Icon, title: &str, note: Option<&str>) {
    egui::Frame::new().inner_margin(egui::Margin::symmetric(12, 6)).show(ui, |ui| {
        ui.horizontal(|ui| {
            icons::show(ui, icon, 13.0, p.accent);
            ui.label(RichText::new(title).small().strong().color(ui.visuals().strong_text_color()));
            if let Some(note) = note {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(note).small().color(p.muted));
                });
            }
        });
    });
    let (left, right, y) = (ui.min_rect().left(), ui.min_rect().right(), ui.cursor().top());
    ui.painter().line_segment([egui::pos2(left, y), egui::pos2(right, y)], Stroke::new(theme::hairline(ui.ctx().pixels_per_point()), p.border));
}

/// Row label inside a settings section
pub(super) fn setting_label(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).size(13.0).color(ui.visuals().text_color()));
}

/// Sunken box for scrollable details inside a dialog
pub(super) fn inset_frame(ui: &egui::Ui, p: &Palette) -> egui::Frame {
    egui::Frame::new()
        .fill(ui.visuals().faint_bg_color)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(egui::Margin::symmetric(10, 8))
}
