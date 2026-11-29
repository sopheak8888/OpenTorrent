//! The visual style. A calm neutral base with one user-chosen accent color.

use eframe::egui::{self, Color32, CornerRadius, Stroke, Visuals};

use crate::settings::{Accent, ThemeMode};

#[derive(Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub bg: Color32,
    pub sidebar: Color32,
    pub card: Color32,
    pub card_hover: Color32,
    pub border: Color32,
    pub text: Color32,
    pub dim: Color32,
    pub accent: Color32,
    pub accent_soft: Color32,
    pub good: Color32,
    pub warn: Color32,
    pub bad: Color32,
    pub track: Color32,
}

pub fn palette(dark: bool, accent: Accent) -> Palette {
    let [r, g, b] = accent.rgb();
    let accent = Color32::from_rgb(r, g, b);
    if dark {
        Palette {
            dark,
            bg: Color32::from_rgb(17, 19, 24),
            sidebar: Color32::from_rgb(11, 13, 17),
            card: Color32::from_rgb(24, 27, 34),
            card_hover: Color32::from_rgb(31, 35, 44),
            border: Color32::from_rgb(40, 44, 54),
            text: Color32::from_rgb(230, 232, 238),
            dim: Color32::from_rgb(138, 144, 160),
            accent,
            accent_soft: Color32::from_rgba_unmultiplied(r, g, b, 40),
            good: Color32::from_rgb(52, 211, 153),
            warn: Color32::from_rgb(251, 191, 36),
            bad: Color32::from_rgb(248, 113, 113),
            track: Color32::from_rgb(44, 48, 58),
        }
    } else {
        // Light colors from OpenTorrent res/values/colors.xml.
        // Alpha colors there are blended over white here.
        Palette {
            dark,
            bg: Color32::from_rgb(0xF8, 0xF8, 0xF8),      // bg_content
            sidebar: Color32::from_rgb(0xF1, 0xFB, 0xEF), // middle of bg_top_gradient
            card: Color32::WHITE,                         // bg_sheet
            card_hover: Color32::from_rgb(0xF2, 0xF4, 0xF2), // bg_search
            border: Color32::from_rgb(0xEE, 0xEE, 0xEE),  // line
            text: Color32::from_rgb(0x33, 0x33, 0x33),    // text_primary
            dim: Color32::from_rgb(0x99, 0x99, 0x99),     // text_secondary (#7F333333)
            accent,
            accent_soft: if accent == Color32::from_rgb(0x1C, 0xB7, 0x1C) {
                Color32::from_rgb(0xE9, 0xF6, 0xE9) // thumb_bg
            } else {
                Color32::from_rgba_unmultiplied(r, g, b, 34)
            },
            good: Color32::from_rgb(0x1C, 0xB7, 0x1C),
            warn: Color32::from_rgb(202, 138, 4),
            bad: Color32::from_rgb(220, 38, 38),
            // primary_track (#331CB71C) over white
            track: Color32::from_rgb(
                (255.0 - (255.0 - r as f32) * 0.2) as u8,
                (255.0 - (255.0 - g as f32) * 0.2) as u8,
                (255.0 - (255.0 - b as f32) * 0.2) as u8,
            ),
        }
    }
}

fn visuals(p: &Palette) -> Visuals {
    let mut v = if p.dark { Visuals::dark() } else { Visuals::light() };
    v.panel_fill = p.bg;
    v.window_fill = p.card;
    v.extreme_bg_color = if p.dark { Color32::from_rgb(14, 16, 20) } else { Color32::from_rgb(0xF2, 0xF4, 0xF2) };
    v.faint_bg_color = p.card_hover;
    v.window_corner_radius = CornerRadius::same(14);
    v.window_stroke = Stroke::new(1.0, p.border);
    v.hyperlink_color = p.accent;
    v.selection.bg_fill = p.accent;
    v.selection.stroke = Stroke::new(1.0, Color32::WHITE);
    v.override_text_color = Some(p.text);
    let r = CornerRadius::same(8);
    for w in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.corner_radius = r;
    }
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
    v.widgets.inactive.bg_fill = p.card_hover;
    v.widgets.inactive.weak_bg_fill = p.card_hover;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0, p.border);
    v.widgets.hovered.bg_fill = p.accent_soft;
    v.widgets.hovered.weak_bg_fill = p.accent_soft;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, p.accent);
    v.widgets.active.bg_fill = p.accent;
    v.widgets.active.weak_bg_fill = p.accent;
    v
}

pub fn apply(ctx: &egui::Context, mode: ThemeMode, accent: Accent) {
    ctx.set_theme(match mode {
        ThemeMode::System => egui::ThemePreference::System,
        ThemeMode::Light => egui::ThemePreference::Light,
        ThemeMode::Dark => egui::ThemePreference::Dark,
    });
    ctx.set_visuals_of(egui::Theme::Dark, visuals(&palette(true, accent)));
    ctx.set_visuals_of(egui::Theme::Light, visuals(&palette(false, accent)));
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = egui::vec2(8.0, 6.0);
        s.spacing.button_padding = egui::vec2(12.0, 6.0);
        s.spacing.interact_size.y = 28.0;
        s.text_styles.insert(egui::TextStyle::Body, egui::FontId::proportional(13.5));
        s.text_styles.insert(egui::TextStyle::Button, egui::FontId::proportional(13.5));
        s.text_styles.insert(egui::TextStyle::Small, egui::FontId::proportional(11.5));
        s.text_styles.insert(egui::TextStyle::Heading, egui::FontId::proportional(20.0));
    });
}

/// A tinted pill label.
pub fn chip(ui: &mut egui::Ui, text: &str, color: Color32) -> egui::Response {
    let [r, g, b, _] = color.to_array();
    egui::Frame::new()
        .fill(Color32::from_rgba_unmultiplied(r, g, b, 36))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(egui::Margin::symmetric(8, 2))
        .show(ui, |ui| ui.label(egui::RichText::new(text).size(11.0).color(color).strong()))
        .response
}

/// A thin progress bar with rounded ends.
pub fn thin_bar(ui: &mut egui::Ui, frac: f32, fill: Color32, track: Color32, height: f32) {
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, height), egui::Sense::hover());
    let r = CornerRadius::same((height / 2.0) as u8);
    ui.painter().rect_filled(rect, r, track);
    let f = frac.clamp(0.0, 1.0);
    if f > 0.0 {
        let mut fr = rect;
        fr.set_width((rect.width() * f).max(height));
        if fill == Color32::from_rgb(0x1C, 0xB7, 0x1C) {
            gradient_rect(ui.painter(), fr, Color32::from_rgb(0x99, 0xED, 0x53), fill);
        } else {
            ui.painter().rect_filled(fr, r, fill);
        }
    }
}

/// A left-to-right gradient bar with round ends, like OpenTorrent's tab indicator.
fn gradient_rect(painter: &egui::Painter, rect: egui::Rect, from: Color32, to: Color32) {
    let rad = rect.height() / 2.0;
    painter.circle_filled(egui::pos2(rect.left() + rad, rect.center().y), rad, from);
    painter.circle_filled(egui::pos2(rect.right() - rad, rect.center().y), rad, to);
    let inner = egui::Rect::from_min_max(
        egui::pos2(rect.left() + rad, rect.top()),
        egui::pos2((rect.right() - rad).max(rect.left() + rad), rect.bottom()),
    );
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(inner.left_top(), from);
    mesh.colored_vertex(inner.right_top(), to);
    mesh.colored_vertex(inner.right_bottom(), to);
    mesh.colored_vertex(inner.left_bottom(), from);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(egui::Shape::mesh(mesh));
}

/// A small two-line speed chart.
pub fn sparkline(ui: &mut egui::Ui, data: &[(f64, f64)], p: &Palette) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 46.0), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, CornerRadius::same(8), p.card);
    if data.len() < 2 {
        return;
    }
    let max = data.iter().map(|(d, u)| d.max(*u)).fold(1.0, f64::max);
    let n = data.len() as f32 - 1.0;
    let pt = |i: usize, v: f64| {
        egui::pos2(
            rect.left() + 4.0 + (rect.width() - 8.0) * i as f32 / n,
            rect.bottom() - 4.0 - (rect.height() - 8.0) * (v / max) as f32,
        )
    };
    let down: Vec<_> = data.iter().enumerate().map(|(i, (d, _))| pt(i, *d)).collect();
    let up: Vec<_> = data.iter().enumerate().map(|(i, (_, u))| pt(i, *u)).collect();
    painter.add(egui::Shape::line(up, Stroke::new(1.5, p.dim)));
    painter.add(egui::Shape::line(down, Stroke::new(2.0, p.accent)));
}

/// The OpenTorrent logo: a cyan download arrow over a tray on a dark rounded square.
/// The shapes follow OpenTorrent make_icon.py (drawn on a 192 px grid). Each pixel uses
/// 4x4 samples, so the edges stay smooth at every size.
pub fn logo_rgba(size: usize) -> Vec<u8> {
    const BG: [f32; 3] = [15.0, 17.0, 20.0];
    const CYAN: [f32; 3] = [79.0, 195.0, 247.0];
    const TRAY: [f32; 3] = [33.0, 38.0, 45.0];
    let k = 192.0 / size as f32;
    let sample = |x: f32, y: f32| -> ([f32; 3], f32) {
        let r = 42.0;
        let cx = x.clamp(r, 192.0 - r);
        let cy = y.clamp(r, 192.0 - r);
        let inside = ((x - cx).powi(2) + (y - cy).powi(2)).sqrt() <= r;
        if !inside {
            return ([0.0; 3], 0.0);
        }
        let mut col = BG;
        if (60.0..=104.0).contains(&y) && (88.0..=104.0).contains(&x) {
            col = CYAN;
        }
        let dy = y - 104.0;
        if (0.0..=34.0).contains(&dy) {
            let left = 88.0 - dy;
            let right = 104.0 + dy;
            if (x - left).abs() <= 8.0 || (x - right).abs() <= 8.0 {
                col = CYAN;
            }
        }
        if (138.0..=146.0).contains(&y) && (52.0..=140.0).contains(&x) {
            col = TRAY;
        }
        (col, 1.0)
    };
    let n = 4;
    let mut out = vec![0u8; size * size * 4];
    for py in 0..size {
        for px in 0..size {
            let (mut acc, mut a) = ([0.0f32; 3], 0.0f32);
            for sy in 0..n {
                for sx in 0..n {
                    let x = (px as f32 + (sx as f32 + 0.5) / n as f32) * k;
                    let y = (py as f32 + (sy as f32 + 0.5) / n as f32) * k;
                    let (c, al) = sample(x, y);
                    for i in 0..3 {
                        acc[i] += c[i] * al;
                    }
                    a += al;
                }
            }
            let i = (py * size + px) * 4;
            if a > 0.0 {
                for c in 0..3 {
                    out[i + c] = (acc[c] / a).round() as u8;
                }
            }
            out[i + 3] = (a / (n * n) as f32 * 255.0).round() as u8;
        }
    }
    out
}

pub fn app_icon() -> egui::IconData {
    let n = 256;
    egui::IconData { rgba: logo_rgba(n), width: n as u32, height: n as u32 }
}
