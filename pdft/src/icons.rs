//! Line vector icons (24x24 grid, stroked) replacing emoji
use eframe::egui::{self, Color32, CornerRadius, Painter, Pos2, Rect, Response, Sense, Shape, Stroke, Vec2};
use std::f32::consts::TAU;

#[derive(Clone, Copy)]
pub enum Icon {
    Search,
    Close,
    ChevronLeft,
    ChevronRight,
    Plus,
    Minus,
    Trash,
    Settings,
    Sun,
    Moon,
    Check,
    Alert,
    File,
    Folder,
    Copy,
    Download,
    Refresh,
    Scan,
    TextBox,
    ArrowDown,
    ArrowRight,
    Bookmark,
    Wand,
    Table,
    External,
    Bell,
    Edit,
    Eye,
    Columns,
    Bug,
    Zap,
    PanelRight,
    License,
    Font,
}

#[inline]
fn snap_coord(v: f32, odd_px: bool, ppp: f32) -> f32 {
    if odd_px {
        ((v * ppp).floor() + 0.5) / ppp
    } else {
        (v * ppp).round() / ppp
    }
}

/// Paint an icon inside rect
pub fn paint(painter: &Painter, rect: Rect, icon: Icon, color: Color32) {
    let ppp = painter.pixels_per_point().max(0.5);
    let s = rect.width().min(rect.height()) / 24.0;
    let o = rect.center() - Vec2::splat(12.0 * s);
    let p = |x: f32, y: f32| Pos2::new(o.x + x * s, o.y + y * s);
    // Keep stroke proportional to icon size (never round 1.5px up to a chunky 2px)
    let w = (1.55 * s).max(1.0 / ppp);
    let st = Stroke::new(w, color);
    let line = |pts: Vec<Pos2>| {
        if pts.len() == 2 {
            painter.line_segment([pts[0], pts[1]], st);
        } else {
            painter.add(Shape::line(pts, st));
        }
    };
    let closed = |pts: Vec<Pos2>| painter.add(Shape::closed_line(pts, st));
    let circle = |c: Pos2, r: f32| painter.circle_stroke(c, r * s, st);
    let rect = |x0: f32, y0: f32, x1: f32, y1: f32, r: f32| {
        painter.rect_stroke(Rect::from_min_max(p(x0, y0), p(x1, y1)), CornerRadius::same((r * s).round() as u8), st, egui::StrokeKind::Middle)
    };
    match icon {
        Icon::Search => {
            circle(p(11.0, 11.0), 6.5);
            line(vec![p(16.0, 16.0), p(20.5, 20.5)]);
        }
        Icon::Close => {
            line(vec![p(6.5, 6.5), p(17.5, 17.5)]);
            line(vec![p(17.5, 6.5), p(6.5, 17.5)]);
        }
        Icon::ChevronLeft => {
            line(vec![p(14.5, 6.0), p(8.5, 12.0), p(14.5, 18.0)]);
        }
        Icon::ChevronRight => {
            line(vec![p(9.5, 6.0), p(15.5, 12.0), p(9.5, 18.0)]);
        }
        Icon::Plus => {
            line(vec![p(12.0, 5.5), p(12.0, 18.5)]);
            line(vec![p(5.5, 12.0), p(18.5, 12.0)]);
        }
        Icon::Minus => {
            line(vec![p(5.5, 12.0), p(18.5, 12.0)]);
        }
        Icon::Trash => {
            line(vec![p(4.5, 6.5), p(19.5, 6.5)]);
            line(vec![p(9.5, 6.5), p(9.5, 4.0), p(14.5, 4.0), p(14.5, 6.5)]);
            line(vec![p(6.5, 6.5), p(7.5, 20.0), p(16.5, 20.0), p(17.5, 6.5)]);
            line(vec![p(10.5, 10.5), p(10.5, 16.0)]);
            line(vec![p(13.5, 10.5), p(13.5, 16.0)]);
        }
        Icon::Settings => {
            circle(p(12.0, 12.0), 3.0);
            circle(p(12.0, 12.0), 7.0);
            let teeth = Stroke::new(w * 1.8, color);
            for i in 0..8 {
                let a = i as f32 * TAU / 8.0;
                let (c, sn) = (a.cos(), a.sin());
                painter.line_segment([p(12.0 + 7.0 * c, 12.0 + 7.0 * sn), p(12.0 + 9.5 * c, 12.0 + 9.5 * sn)], teeth);
            }
        }
        Icon::Sun => {
            circle(p(12.0, 12.0), 4.0);
            for i in 0..8 {
                let a = i as f32 * TAU / 8.0;
                let (c, sn) = (a.cos(), a.sin());
                line(vec![p(12.0 + 7.0 * c, 12.0 + 7.0 * sn), p(12.0 + 9.5 * c, 12.0 + 9.5 * sn)]);
            }
        }
        Icon::Moon => {
            // Outer circle minus an offset circle at top-right forms a smooth continuous crescent
            let (c1, r1) = ((12.0_f32, 12.0_f32), 8.5_f32);
            let (c2, r2) = ((17.0_f32, 7.0_f32), 7.0_f32);
            let n = 64;
            let dist = |a: (f32, f32), b: (f32, f32)| ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt();
            for (c, r, other, ro, outside) in [(c1, r1, c2, r2, true), (c2, r2, c1, r1, false)] {
                let sample = |i: usize| {
                    let a = (i % n) as f32 * TAU / n as f32;
                    (c.0 + r * a.cos(), c.1 + r * a.sin())
                };
                let keep = |q: (f32, f32)| if outside { dist(q, other) >= ro } else { dist(q, other) <= ro };
                // Start at a rejected point so the kept arc isn't split across index 0
                let start = (0..n).find(|&i| !keep(sample(i))).unwrap_or(0);
                let mut arc = Vec::new();
                for step in 0..=n {
                    let q = sample(start + step);
                    if keep(q) {
                        arc.push(p(q.0, q.1));
                    } else if arc.len() >= 2 {
                        painter.add(Shape::line(std::mem::take(&mut arc), st));
                    } else {
                        arc.clear();
                    }
                }
                if arc.len() >= 2 {
                    painter.add(Shape::line(arc, st));
                }
            }
        }
        Icon::Check => {
            line(vec![p(5.5, 12.5), p(10.0, 17.0), p(18.5, 7.5)]);
        }
        Icon::Alert => {
            circle(p(12.0, 12.0), 9.0);
            line(vec![p(12.0, 7.5), p(12.0, 13.0)]);
            painter.circle_filled(p(12.0, 16.5), w * 0.8, color);
        }
        Icon::File => {
            // Separate closed page outline and inner fold corner to avoid acute-angle miter blobs
            closed(vec![p(6.5, 3.0), p(13.5, 3.0), p(17.5, 7.0), p(17.5, 21.0), p(6.5, 21.0)]);
            line(vec![p(13.5, 3.5), p(13.5, 7.0), p(17.0, 7.0)]);
            line(vec![p(9.2, 12.5), p(14.8, 12.5)]);
            line(vec![p(9.2, 16.0), p(13.2, 16.0)]);
        }
        Icon::Folder => {
            closed(vec![p(3.5, 6.0), p(9.5, 6.0), p(11.5, 8.5), p(20.5, 8.5), p(20.5, 19.0), p(3.5, 19.0)]);
        }
        Icon::Copy => {
            rect(8.5, 8.5, 20.0, 20.0, 2.0);
            line(vec![p(4.0, 15.5), p(4.0, 4.0), p(15.5, 4.0)]);
        }
        Icon::Download => {
            line(vec![p(12.0, 4.0), p(12.0, 15.0)]);
            line(vec![p(7.5, 10.5), p(12.0, 15.0), p(16.5, 10.5)]);
            line(vec![p(4.5, 15.5), p(4.5, 19.5), p(19.5, 19.5), p(19.5, 15.5)]);
        }
        Icon::Refresh => {
            // Lucide rotate-cw: near-full arc flowing into a right-angle corner arrowhead (reads clearly at 15pt)
            let (cx, cy, r) = (12.0_f32, 12.5_f32, 8.0_f32);
            let n = 40;
            let (a0, a1) = (0.0_f32, 5.5_f32);
            let mut pts: Vec<Pos2> = (0..=n)
                .map(|i| {
                    let a = a0 + (a1 - a0) * i as f32 / n as f32;
                    p(cx + r * a.cos(), cy + r * a.sin())
                })
                .collect();
            pts.push(p(20.0, 8.5));
            line(pts);
            line(vec![p(20.0, 3.5), p(20.0, 8.5), p(15.0, 8.5)]);
        }
        Icon::Scan => {
            line(vec![p(4.0, 9.0), p(4.0, 4.0), p(9.0, 4.0)]);
            line(vec![p(15.0, 4.0), p(20.0, 4.0), p(20.0, 9.0)]);
            line(vec![p(20.0, 15.0), p(20.0, 20.0), p(15.0, 20.0)]);
            line(vec![p(9.0, 20.0), p(4.0, 20.0), p(4.0, 15.0)]);
            line(vec![p(7.5, 12.0), p(16.5, 12.0)]);
        }
        Icon::TextBox => {
            rect(3.5, 5.5, 20.5, 18.5, 2.0);
            line(vec![p(7.5, 10.0), p(16.5, 10.0)]);
            line(vec![p(7.5, 14.0), p(13.5, 14.0)]);
        }
        Icon::ArrowDown => {
            line(vec![p(12.0, 4.5), p(12.0, 19.5)]);
            line(vec![p(6.5, 14.0), p(12.0, 19.5), p(17.5, 14.0)]);
        }
        Icon::ArrowRight => {
            line(vec![p(4.5, 12.0), p(19.5, 12.0)]);
            line(vec![p(14.0, 6.5), p(19.5, 12.0), p(14.0, 17.5)]);
        }
        Icon::Bookmark => {
            closed(vec![p(6.5, 3.5), p(17.5, 3.5), p(17.5, 20.5), p(12.0, 16.0), p(6.5, 20.5)]);
        }
        Icon::Wand => {
            line(vec![p(4.0, 20.0), p(14.5, 9.5)]);
            line(vec![p(17.0, 2.5), p(17.0, 7.5)]);
            line(vec![p(14.5, 5.0), p(19.5, 5.0)]);
            line(vec![p(20.0, 10.5), p(20.0, 13.5)]);
            line(vec![p(18.5, 12.0), p(21.5, 12.0)]);
            line(vec![p(9.0, 3.5), p(9.0, 6.5)]);
            line(vec![p(7.5, 5.0), p(10.5, 5.0)]);
        }
        Icon::Table => {
            rect(3.5, 4.5, 20.5, 19.5, 2.0);
            line(vec![p(3.5, 9.5), p(20.5, 9.5)]);
            line(vec![p(3.5, 14.5), p(20.5, 14.5)]);
            line(vec![p(10.0, 9.5), p(10.0, 19.5)]);
        }
        Icon::External => {
            line(vec![p(14.0, 4.0), p(20.0, 4.0), p(20.0, 10.0)]);
            line(vec![p(20.0, 4.0), p(11.0, 13.0)]);
            line(vec![p(17.5, 14.0), p(17.5, 19.5), p(4.5, 19.5), p(4.5, 6.5), p(10.0, 6.5)]);
        }
        Icon::Bell => {
            use std::f32::consts::PI;
            let mut pts = Vec::with_capacity(18);
            pts.push(p(5.0, 16.5));
            pts.push(p(6.8, 13.5));
            for i in 0..=12 {
                let a = PI + (i as f32 / 12.0) * PI;
                pts.push(p(12.0 + 5.0 * a.cos(), 10.0 + 5.2 * a.sin()));
            }
            pts.push(p(17.2, 13.5));
            pts.push(p(19.0, 16.5));
            pts.push(p(5.0, 16.5));
            line(pts);
            line(vec![p(12.0, 3.2), p(12.0, 4.8)]);
            line(vec![p(10.0, 18.5), p(10.8, 19.8), p(12.0, 20.2), p(13.2, 19.8), p(14.0, 18.5)]);
        }
        Icon::Edit => {
            closed(vec![p(16.0, 4.0), p(20.0, 8.0), p(9.0, 19.0), p(4.0, 20.0), p(5.0, 15.0)]);
            line(vec![p(13.5, 6.5), p(17.5, 10.5)]);
        }
        Icon::Eye => {
            use std::f32::consts::PI;
            let n = 18;
            let mut pts = Vec::with_capacity(n * 2 + 2);
            for i in 0..=n {
                let t = i as f32 / n as f32;
                pts.push(p(2.5 + 19.0 * t, 12.0 - 6.5 * (t * PI).sin()));
            }
            for i in 1..=n {
                let t = i as f32 / n as f32;
                pts.push(p(21.5 - 19.0 * t, 12.0 + 6.5 * (t * PI).sin()));
            }
            line(pts);
            circle(p(12.0, 12.0), 3.0);
        }
        Icon::Columns => {
            rect(3.5, 4.5, 20.5, 19.5, 2.0);
            line(vec![p(12.0, 4.5), p(12.0, 19.5)]);
        }
        Icon::Bug => {
            // Simplified beetle: round head + oval shell + 2 legs per side, so it stays legible at 15pt
            use std::f32::consts::PI;
            // Head: upper half-circle sitting on the shell
            let head: Vec<Pos2> = (0..=16)
                .map(|i| {
                    let a = PI + PI * i as f32 / 16.0;
                    p(12.0 + 3.2 * a.cos(), 8.6 + 3.0 * a.sin())
                })
                .collect();
            line(head);
            rect(7.0, 8.6, 17.0, 20.5, 5.0);
            line(vec![p(12.0, 11.5), p(12.0, 20.0)]);
            line(vec![p(9.4, 3.3), p(10.6, 5.9)]);
            line(vec![p(14.6, 3.3), p(13.4, 5.9)]);
            line(vec![p(3.5, 11.5), p(7.0, 12.8)]);
            line(vec![p(20.5, 11.5), p(17.0, 12.8)]);
            line(vec![p(3.5, 18.5), p(7.2, 16.8)]);
            line(vec![p(20.5, 18.5), p(16.8, 16.8)]);
        }
        Icon::Zap => {
            closed(vec![
                p(13.5, 3.0),
                p(5.5, 13.5),
                p(12.0, 13.5),
                p(10.5, 21.0),
                p(18.5, 10.5),
                p(12.0, 10.5),
            ]);
        }
        Icon::PanelRight => {
            rect(3.5, 4.5, 20.5, 19.5, 2.0);
            line(vec![p(15.0, 4.5), p(15.0, 19.5)]);
        }
        Icon::License => {
            // Certificate: page with text lines, its corner opened up for a ribboned seal
            line(vec![p(19.0, 10.0), p(19.0, 3.5), p(5.0, 3.5), p(5.0, 20.0), p(11.0, 20.0)]);
            line(vec![p(8.5, 7.5), p(15.5, 7.5)]);
            line(vec![p(8.5, 11.0), p(11.5, 11.0)]);
            circle(p(15.5, 14.5), 3.0);
            line(vec![p(13.8, 17.0), p(13.2, 21.5), p(15.5, 20.2), p(17.8, 21.5), p(17.2, 17.0)]);
        }
        Icon::Font => {
            line(vec![p(5.5, 19.5), p(12.0, 4.5), p(18.5, 19.5)]);
            line(vec![p(8.0, 14.5), p(16.0, 14.5)]);
        }
    }
}

/// Static icon (not clickable)
pub fn show(ui: &mut egui::Ui, icon: Icon, size: f32, color: Color32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    paint(ui.painter(), rect, icon, color);
    resp
}

/// Frameless icon button with a light hover background
pub fn button(ui: &mut egui::Ui, icon: Icon, tip: &str) -> Response {
    button_core(ui, None, icon, false, tip, ui.spacing().interact_size.y, 16.0)
}

/// Frameless icon button with an explicit id and active (selected) highlight
pub fn button_active(ui: &mut egui::Ui, id: egui::Id, icon: Icon, active: bool, tip: &str) -> Response {
    button_core(ui, Some(id), icon, active, tip, ui.spacing().interact_size.y, 16.0)
}

/// Tinted icon button with an optional corner notification dot.
pub fn notify_button(ui: &mut egui::Ui, icon: Icon, tint: Color32, soft_bg: Color32, dot: Option<Color32>, cutout: Color32, tip: &str) -> Response {
    let box_size = ui.spacing().interact_size.y;
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(box_size), Sense::click());
    let bg = if resp.is_pointer_button_down_on() {
        soft_bg.lerp_to_gamma(tint, 0.22)
    } else if resp.hovered() {
        soft_bg.lerp_to_gamma(tint, 0.12)
    } else {
        soft_bg
    };
    ui.painter().rect_filled(rect, CornerRadius::same(8), bg);
    paint(ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(16.0)), icon, tint);
    if let Some(dot_col) = dot {
        let c = Pos2::new(rect.right() - 6.5, rect.top() + 6.5);
        ui.painter().circle_filled(c, 4.3, cutout);
        ui.painter().circle_filled(c, 2.8, dot_col);
    }
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if tip.is_empty() { resp } else { resp.on_hover_text(tip) }
}

pub fn small_button(ui: &mut egui::Ui, icon: Icon, tip: &str) -> Response {
    button_core(ui, None, icon, false, tip, 22.0, 14.0)
}

/// Icon toggle: accent tint while on
pub fn toggle(ui: &mut egui::Ui, icon: Icon, on: &mut bool, tip: &str) -> Response {
    let mut resp = button_core(ui, None, icon, *on, tip, ui.spacing().interact_size.y, 16.0);
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    resp
}

#[derive(Clone, Copy, PartialEq)]
pub enum WinCtl {
    Minimize,
    Maximize,
    Restore,
    Close,
}

/// Window controls for the immersive title bar (min / max / restore / close), full bar height
pub fn window_button(ui: &mut egui::Ui, kind: WinCtl, tip: &str) -> Response {
    let size = Vec2::new(46.0, ui.available_height());
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let v = ui.visuals();
    let hot = resp.hovered() || resp.is_pointer_button_down_on();
    let mut color = v.text_color();
    if hot {
        let fill = if kind == WinCtl::Close {
            color = Color32::WHITE;
            if resp.is_pointer_button_down_on() { Color32::from_rgb(241, 112, 122) } else { Color32::from_rgb(196, 43, 28) }
        } else if resp.is_pointer_button_down_on() {
            v.widgets.active.weak_bg_fill
        } else {
            v.widgets.hovered.weak_bg_fill
        };
        ui.painter().rect_filled(rect, CornerRadius::ZERO, fill);
    }
    // Windows 11 style: pixel-snapped hairline strokes, 10x10 logical glyphs
    let painter = ui.painter();
    let ppp = painter.pixels_per_point().max(0.5);
    let w = crate::theme::hairline(ppp);
    let odd_px = ((w * ppp).round() as i32) % 2 == 1;
    let st = Stroke::new(w, color);
    let c = Pos2::new((rect.center().x * ppp).round() / ppp, (rect.center().y * ppp).round() / ppp);
    let h = (5.0 * ppp).round().max(4.0) / ppp;
    let off = (2.0 * ppp).round().max(2.0) / ppp;
    match kind {
        WinCtl::Minimize => {
            let y = snap_coord(c.y, odd_px, ppp);
            painter.line_segment([Pos2::new(c.x - h, y), Pos2::new(c.x + h, y)], st);
        }
        WinCtl::Maximize => {
            let sq = Rect::from_min_max(Pos2::new(c.x - h, c.y - h), Pos2::new(c.x + h, c.y + h));
            painter.rect_stroke(sq, CornerRadius::same(1), st, egui::StrokeKind::Inside);
        }
        WinCtl::Restore => {
            let front = Rect::from_min_max(Pos2::new(c.x - h, c.y - h + off), Pos2::new(c.x + h - off, c.y + h));
            painter.rect_stroke(front, CornerRadius::same(1), st, egui::StrokeKind::Inside);
            // Back window: draw only the exposed top and right edges, pixel-aligned to match Inside stroke
            let half = w * 0.5;
            let x0 = snap_coord(c.x - h + off + half, odd_px, ppp);
            let y0 = snap_coord(c.y - h + half, odd_px, ppp);
            let x1 = snap_coord(c.x + h - half, odd_px, ppp);
            let y1 = snap_coord(c.y + h - off - half, odd_px, ppp);
            painter.add(Shape::line(vec![Pos2::new(x0, front.top()), Pos2::new(x0, y0), Pos2::new(x1, y0), Pos2::new(x1, y1), Pos2::new(front.right(), y1)], st));
        }
        WinCtl::Close => {
            painter.line_segment([Pos2::new(c.x - h, c.y - h), Pos2::new(c.x + h, c.y + h)], st);
            painter.line_segment([Pos2::new(c.x + h, c.y - h), Pos2::new(c.x - h, c.y + h)], st);
        }
    }
    if tip.is_empty() { resp } else { resp.on_hover_text(tip) }
}

fn button_core(ui: &mut egui::Ui, id: Option<egui::Id>, icon: Icon, active: bool, tip: &str, box_size: f32, icon_size: f32) -> Response {
    let (auto_id, rect) = ui.allocate_space(Vec2::splat(box_size));
    let resp = ui.interact(rect, id.unwrap_or(auto_id), Sense::click());
    let enabled = ui.is_enabled();
    let v = ui.visuals();
    let r = CornerRadius::same(8);
    if active {
        let fill = if enabled && resp.hovered() {
            v.selection.bg_fill.lerp_to_gamma(v.hyperlink_color, 0.14)
        } else {
            v.selection.bg_fill
        };
        ui.painter().rect_filled(rect, r, fill);
        let hl = crate::theme::hairline(ui.ctx().pixels_per_point());
        ui.painter().rect_stroke(rect, r, Stroke::new(hl, v.hyperlink_color.gamma_multiply(0.35)), egui::StrokeKind::Inside);
    } else if enabled && (resp.hovered() || resp.is_pointer_button_down_on()) {
        let fill = if resp.is_pointer_button_down_on() { v.widgets.active.weak_bg_fill } else { v.widgets.hovered.weak_bg_fill };
        ui.painter().rect_filled(rect, r, fill);
    }
    let color = if !enabled {
        v.weak_text_color().gamma_multiply(0.5)
    } else if active {
        v.hyperlink_color
    } else if resp.hovered() {
        v.strong_text_color()
    } else {
        v.text_color()
    };
    paint(ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(icon_size)), icon, color);
    let resp = if enabled { resp.on_hover_cursor(egui::CursorIcon::PointingHand) } else { resp };
    if tip.is_empty() { resp } else { resp.on_hover_text(tip) }
}
