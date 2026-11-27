//! Colors and widget styles: gray canvas, floating white cards, one accent
use eframe::egui::{self, Color32, CornerRadius, Stroke, Theme, Visuals};

pub struct Palette {
    pub accent: Color32,
    pub accent_soft: Color32,
    pub hit: Color32,
    pub ok: Color32,
    pub warn: Color32,
    pub err: Color32,
    pub muted: Color32,
    /// Card surface
    pub card: Color32,
    pub border: Color32,
    /// Window background behind the cards
    pub canvas: Color32,
    /// Segmented control track
    pub track: Color32,
    /// Selected segment
    pub seg_on: Color32,
    /// Row hover
    pub hover: Color32,
}

pub fn palette(dark: bool) -> Palette {
    if dark {
        Palette {
            accent: Color32::from_rgb(59, 130, 246),
            accent_soft: Color32::from_rgba_unmultiplied(59, 130, 246, 40),
            hit: Color32::from_rgba_unmultiplied(250, 204, 21, 60),
            ok: Color32::from_rgb(74, 222, 128),
            warn: Color32::from_rgb(234, 179, 8),
            err: Color32::from_rgb(248, 113, 113),
            muted: Color32::from_rgb(142, 142, 152),
            card: Color32::from_rgb(28, 28, 31),
            border: Color32::from_rgb(42, 42, 47),
            canvas: Color32::from_rgb(17, 17, 19),
            track: Color32::from_rgb(32, 32, 36),
            seg_on: Color32::from_rgb(56, 56, 62),
            hover: Color32::from_rgb(38, 38, 43),
        }
    } else {
        Palette {
            accent: Color32::from_rgb(37, 99, 235),
            accent_soft: Color32::from_rgba_unmultiplied(37, 99, 235, 26),
            hit: Color32::from_rgba_unmultiplied(250, 204, 21, 90),
            ok: Color32::from_rgb(22, 163, 74),
            warn: Color32::from_rgb(202, 138, 4),
            err: Color32::from_rgb(220, 38, 38),
            muted: Color32::from_rgb(115, 115, 125),
            card: Color32::WHITE,
            border: Color32::from_rgb(228, 228, 232),
            canvas: Color32::from_rgb(242, 242, 245),
            track: Color32::from_rgb(228, 228, 233),
            seg_on: Color32::WHITE,
            hover: Color32::from_rgb(244, 244, 247),
        }
    }
}

fn visuals(dark: bool) -> Visuals {
    let p = palette(dark);
    let mut v = if dark { Visuals::dark() } else { Visuals::light() };
    // Buttons: outlined surface; hover / press darken
    let (inactive, hovered, active) = if dark {
        (Color32::from_rgb(36, 36, 40), Color32::from_rgb(46, 46, 51), Color32::from_rgb(56, 56, 62))
    } else {
        (Color32::WHITE, Color32::from_rgb(243, 243, 246), Color32::from_rgb(233, 233, 237))
    };
    v.panel_fill = p.canvas;
    v.window_fill = p.card;
    v.extreme_bg_color = if dark { Color32::from_rgb(22, 22, 25) } else { Color32::WHITE };
    v.faint_bg_color = if dark { Color32::from_rgb(33, 33, 37) } else { Color32::from_rgb(248, 248, 250) };
    v.code_bg_color = inactive;
    v.widgets.noninteractive.bg_fill = p.card;
    v.widgets.noninteractive.weak_bg_fill = p.card;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
    v.widgets.inactive.weak_bg_fill = inactive;
    // bg_fill also paints slider rails / checkbox boxes; keep it off-white so it shows on white cards
    v.widgets.inactive.bg_fill = if dark { inactive } else { Color32::from_rgb(228, 228, 233) };
    v.widgets.hovered.weak_bg_fill = hovered;
    v.widgets.hovered.bg_fill = hovered;
    v.widgets.active.weak_bg_fill = active;
    v.widgets.active.bg_fill = active;
    v.widgets.open.weak_bg_fill = hovered;
    v.widgets.open.bg_fill = hovered;

    let r = CornerRadius::same(8);
    for w in [&mut v.widgets.noninteractive, &mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.corner_radius = r;
        w.expansion = 0.0;
    }
    let edge = Stroke::new(1.0, p.border);
    v.widgets.inactive.bg_stroke = edge;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, if dark { Color32::from_rgb(64, 64, 70) } else { Color32::from_rgb(212, 212, 218) });
    v.widgets.active.bg_stroke = v.widgets.hovered.bg_stroke;
    v.widgets.open.bg_stroke = v.widgets.hovered.bg_stroke;
    // Selected: light accent background + accent text
    v.selection.bg_fill = p.accent.gamma_multiply(if dark { 0.26 } else { 0.14 });
    v.selection.stroke = Stroke::new(1.0, p.accent);
    // Text input cursor: crisp, high-contrast blinking caret
    v.text_cursor.stroke = Stroke::new(2.0, if dark { Color32::from_rgb(96, 165, 250) } else { p.accent });
    v.text_cursor.blink = true;
    v.text_cursor.preview = true;
    v.hyperlink_color = p.accent;
    v.slider_trailing_fill = true;
    v.window_corner_radius = CornerRadius::same(12);
    v.menu_corner_radius = CornerRadius::same(10);
    v.window_stroke = Stroke::new(1.0, p.border);
    v.window_shadow = egui::epaint::Shadow { offset: [0, 8], blur: 24, spread: 0, color: Color32::from_black_alpha(if dark { 110 } else { 30 }) };
    v.popup_shadow = egui::epaint::Shadow { offset: [0, 6], blur: 18, spread: 0, color: Color32::from_black_alpha(if dark { 90 } else { 26 }) };
    v
}

pub fn apply(ctx: &egui::Context, dark: bool) {
    ctx.set_visuals_of(Theme::Dark, visuals(true));
    ctx.set_visuals_of(Theme::Light, visuals(false));
    ctx.set_theme(if dark { egui::ThemePreference::Dark } else { egui::ThemePreference::Light });
    ctx.all_styles_mut(|s| {
        use egui::{FontFamily, FontId, TextStyle};
        s.text_styles = [
            (TextStyle::Small, FontId::new(11.5, FontFamily::Proportional)),
            (TextStyle::Body, FontId::new(13.5, FontFamily::Proportional)),
            (TextStyle::Button, FontId::new(13.0, FontFamily::Proportional)),
            (TextStyle::Heading, FontId::new(17.0, FontFamily::Proportional)),
            (TextStyle::Monospace, FontId::new(13.0, FontFamily::Monospace)),
        ]
        .into();
        s.spacing.item_spacing = egui::vec2(8.0, 6.0);
        s.spacing.button_padding = egui::vec2(12.0, 4.0);
        s.spacing.interact_size.y = 30.0;
        s.spacing.menu_margin = egui::Margin::same(8);
        s.spacing.scroll.bar_width = 6.0;
        s.spacing.scroll.floating = true;
    });
}
