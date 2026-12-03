//! Colors and widget styles: gray canvas, floating white cards, one accent
use eframe::egui::{self, Color32, CornerRadius, FontId, Stroke, Theme, Visuals};

/// Snap a logical 1pt border/hairline to an exact integer number of physical pixels.
/// Uses 1px at 100%-150% (matching Windows 11 Fluent UI) and rounds to whole pixels at >=175%
/// so borders never straddle half-pixels with feathered blur.
#[inline]
pub fn hairline(ppp: f32) -> f32 {
    let ppp = ppp.max(0.5);
    if ppp < 1.75 {
        1.0 / ppp
    } else {
        ppp.round().max(1.0) / ppp
    }
}

/// Crisp single physical pixel line for dense table/spreadsheet gridlines at any DPI.
#[inline]
pub fn grid_stroke(ppp: f32) -> f32 {
    1.0 / ppp.max(0.5)
}

/// Snap any stroke width (in logical points) to an exact integer number of physical pixels.
#[inline]
pub fn px_stroke(pt: f32, ppp: f32) -> f32 {
    if pt <= 1.05 {
        hairline(ppp)
    } else {
        let ppp = ppp.max(0.5);
        (pt * ppp).round().max(1.0) / ppp
    }
}

/// Snap a logical font size to an exact integer physical ppem for crisp TrueType hinting
/// across 100%, 125%, 150%, 175%, 200%, 250% Windows scaling.
#[inline]
pub fn snap_font(pt: f32, ppp: f32) -> f32 {
    let ppp = ppp.max(0.5);
    (pt * ppp).round().max(1.0) / ppp
}

#[inline]
pub fn font(pt: f32, ppp: f32) -> FontId {
    FontId::proportional(snap_font(pt, ppp))
}

#[inline]
pub fn mono(pt: f32, ppp: f32) -> FontId {
    FontId::monospace(snap_font(pt, ppp))
}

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
            accent_soft: Color32::from_rgba_unmultiplied(59, 130, 246, 42),
            hit: Color32::from_rgba_unmultiplied(250, 204, 21, 64),
            ok: Color32::from_rgb(74, 222, 128),
            warn: Color32::from_rgb(245, 158, 11),
            err: Color32::from_rgb(248, 113, 113),
            muted: Color32::from_rgb(138, 138, 150),
            card: Color32::from_rgb(26, 26, 30),
            border: Color32::from_rgb(44, 44, 51),
            canvas: Color32::from_rgb(16, 16, 19),
            track: Color32::from_rgb(33, 33, 38),
            seg_on: Color32::from_rgb(56, 56, 64),
            hover: Color32::from_rgb(37, 37, 43),
        }
    } else {
        Palette {
            accent: Color32::from_rgb(37, 99, 235),
            accent_soft: Color32::from_rgba_unmultiplied(37, 99, 235, 24),
            hit: Color32::from_rgba_unmultiplied(250, 204, 21, 95),
            ok: Color32::from_rgb(22, 163, 74),
            warn: Color32::from_rgb(217, 119, 6),
            err: Color32::from_rgb(220, 38, 38),
            muted: Color32::from_rgb(108, 110, 122),
            card: Color32::WHITE,
            border: Color32::from_rgb(224, 226, 232),
            canvas: Color32::from_rgb(241, 242, 246),
            track: Color32::from_rgb(228, 230, 236),
            seg_on: Color32::WHITE,
            hover: Color32::from_rgb(244, 245, 249),
        }
    }
}

pub fn card_shadow(dark: bool) -> egui::epaint::Shadow {
    if dark {
        egui::epaint::Shadow { offset: [0, 2], blur: 8, spread: 0, color: Color32::from_black_alpha(36) }
    } else {
        egui::epaint::Shadow { offset: [0, 1], blur: 6, spread: 0, color: Color32::from_black_alpha(10) }
    }
}

fn visuals(dark: bool, ppp: f32) -> Visuals {
    let p = palette(dark);
    let hl = hairline(ppp);
    let mut v = if dark { Visuals::dark() } else { Visuals::light() };
    // DPI-adaptive text rasterization:
    // - Keep sub-pixel binning enabled for smooth kerning on unhinted Latin (epaint skips it for CJK).
    // - Dark mode Gamma(0.65) preserves white-on-dark stroke weight without bloating CJK counters.
    // - Light mode Gamma(0.90) below 150% gives small unhinted CJK balanced contrast; Off at >=150%.
    v.text_options.font_hinting = true;
    v.text_options.subpixel_binning = true;
    v.text_options.color_transfer_function = if dark {
        egui::epaint::FontColorTransferFunction::Gamma(0.65)
    } else if ppp < 1.5 {
        egui::epaint::FontColorTransferFunction::Gamma(0.90)
    } else {
        egui::epaint::FontColorTransferFunction::Off
    };

    // Buttons: outlined surface; hover / press darken
    let (inactive, hovered, active) = if dark {
        (Color32::from_rgb(35, 35, 40), Color32::from_rgb(46, 46, 53), Color32::from_rgb(58, 58, 66))
    } else {
        (Color32::WHITE, Color32::from_rgb(244, 245, 248), Color32::from_rgb(234, 236, 242))
    };
    v.panel_fill = p.canvas;
    v.window_fill = p.card;
    v.extreme_bg_color = if dark { Color32::from_rgb(20, 20, 24) } else { Color32::WHITE };
    v.faint_bg_color = if dark { Color32::from_rgb(32, 32, 37) } else { Color32::from_rgb(248, 249, 251) };
    v.code_bg_color = inactive;
    v.widgets.noninteractive.bg_fill = p.card;
    v.widgets.noninteractive.weak_bg_fill = p.card;
    v.widgets.noninteractive.bg_stroke = Stroke::new(hl, p.border);
    v.widgets.inactive.weak_bg_fill = inactive;
    // bg_fill also paints slider rails / checkbox boxes; keep it off-white so it shows on white cards
    v.widgets.inactive.bg_fill = if dark { inactive } else { Color32::from_rgb(228, 230, 236) };
    v.widgets.hovered.weak_bg_fill = hovered;
    v.widgets.hovered.bg_fill = hovered;
    v.widgets.active.weak_bg_fill = active;
    v.widgets.active.bg_fill = active;
    v.widgets.open.weak_bg_fill = hovered;
    v.widgets.open.bg_fill = hovered;

    // Crisp body & strong text contrast in both modes
    let (body_fg, hover_fg, active_fg) = if dark {
        (Color32::from_rgb(218, 219, 226), Color32::from_rgb(248, 248, 252), Color32::WHITE)
    } else {
        (Color32::from_rgb(39, 40, 46), Color32::from_rgb(16, 17, 22), Color32::BLACK)
    };
    v.widgets.noninteractive.fg_stroke = Stroke::new(hl, body_fg);
    v.widgets.inactive.fg_stroke = Stroke::new(hl, if dark { Color32::from_rgb(226, 227, 234) } else { Color32::from_rgb(44, 45, 52) });
    v.widgets.hovered.fg_stroke = Stroke::new(hl, hover_fg);
    v.widgets.active.fg_stroke = Stroke::new(hl, active_fg);
    v.widgets.open.fg_stroke = Stroke::new(hl, active_fg);

    let r = CornerRadius::same(8);
    for w in [&mut v.widgets.noninteractive, &mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.corner_radius = r;
        w.expansion = 0.0;
    }
    let edge = Stroke::new(hl, p.border);
    v.widgets.inactive.bg_stroke = edge;
    v.widgets.hovered.bg_stroke = Stroke::new(hl, if dark { Color32::from_rgb(68, 68, 76) } else { Color32::from_rgb(198, 201, 210) });
    v.widgets.active.bg_stroke = v.widgets.hovered.bg_stroke;
    v.widgets.open.bg_stroke = v.widgets.hovered.bg_stroke;
    // Selected: light accent background + accent text
    v.selection.bg_fill = p.accent.gamma_multiply(if dark { 0.26 } else { 0.14 });
    v.selection.stroke = Stroke::new(px_stroke(1.2, ppp), p.accent);
    // Text input cursor: crisp, high-contrast blinking caret
    v.text_cursor.stroke = Stroke::new(px_stroke(2.0, ppp), if dark { Color32::from_rgb(96, 165, 250) } else { p.accent });
    v.text_cursor.blink = true;
    v.text_cursor.preview = true;
    v.hyperlink_color = p.accent;
    v.interact_cursor = Some(egui::CursorIcon::PointingHand);
    v.slider_trailing_fill = true;
    v.window_corner_radius = CornerRadius::same(12);
    v.menu_corner_radius = CornerRadius::same(10);
    v.window_stroke = Stroke::new(hl, p.border);
    v.window_shadow = egui::epaint::Shadow { offset: [0, 8], blur: 24, spread: 0, color: Color32::from_black_alpha(if dark { 115 } else { 28 }) };
    v.popup_shadow = egui::epaint::Shadow { offset: [0, 6], blur: 18, spread: 0, color: Color32::from_black_alpha(if dark { 95 } else { 24 }) };
    v
}

pub fn apply(ctx: &egui::Context, dark: bool) {
    let ppp = ctx.pixels_per_point();
    ctx.set_visuals_of(Theme::Dark, visuals(true, ppp));
    ctx.set_visuals_of(Theme::Light, visuals(false, ppp));
    ctx.set_theme(if dark { egui::ThemePreference::Dark } else { egui::ThemePreference::Light });
    ctx.tessellation_options_mut(|opts| {
        opts.round_text_to_pixels = true;
        opts.round_rects_to_pixels = true;
        opts.round_line_segments_to_pixels = true;
    });
    ctx.all_styles_mut(|s| {
        use egui::{FontFamily, TextStyle};
        s.text_styles = [
            (TextStyle::Small, FontId::new(snap_font(11.5, ppp), FontFamily::Proportional)),
            (TextStyle::Body, FontId::new(snap_font(13.5, ppp), FontFamily::Proportional)),
            (TextStyle::Button, FontId::new(snap_font(13.0, ppp), FontFamily::Proportional)),
            (TextStyle::Heading, FontId::new(snap_font(17.0, ppp), FontFamily::Proportional)),
            (TextStyle::Monospace, FontId::new(snap_font(13.0, ppp), FontFamily::Monospace)),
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

/// Keep font hinting, text options, pixel-snapped borders, and font sizes aligned with the
/// active monitor's DPI scale (including first-frame startup and cross-monitor drags).
pub fn sync_dpi(ctx: &egui::Context, dark: bool, last_ppp: &mut f32) {
    let ppp = ctx.pixels_per_point();
    if !ppp.is_finite() || ppp <= 0.0 {
        return;
    }
    if (*last_ppp - ppp).abs() > 1e-4 {
        let tier_changed = *last_ppp <= 0.0 || crate::font_hinting_tier(*last_ppp) != crate::font_hinting_tier(ppp);
        *last_ppp = ppp;
        if tier_changed {
            crate::setup_fonts(ctx, ppp);
        }
        apply(ctx, dark);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pixel_snapping_is_integer_across_windows_scales() {
        for ppp in [1.0_f32, 1.25, 1.5, 1.75, 2.0, 2.25, 2.5, 3.0] {
            for w in [hairline(ppp), grid_stroke(ppp), px_stroke(1.5, ppp), px_stroke(2.0, ppp)] {
                let px = w * ppp;
                assert!((px - px.round()).abs() < 1e-4 && px >= 1.0 - 1e-4, "ppp={ppp} w={w} px={px}");
            }
            for pt in [9.5_f32, 11.5, 12.5, 13.0, 13.5, 14.5, 17.0] {
                let px = snap_font(pt, ppp) * ppp;
                assert!((px - px.round()).abs() < 1e-4 && px >= 1.0, "ppp={ppp} pt={pt} px={px}");
            }
        }
    }
}
