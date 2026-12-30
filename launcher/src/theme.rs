//! The launcher's look, after the game's main menu: dark navy, rounded blue buttons with a bright
//! rim and a glow, light blue text, a wide display face for titles, tabs and buttons (Orbitron,
//! SIL OFL 1.1, `assets/OFL.txt`). No picture of the game is used.

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Mesh, Painter, Pos2, Rect, Response, Sense,
    Shadow, Stroke, StrokeKind, TextStyle, Ui, Vec2, pos2, vec2,
};

pub const NAVY_DEEP: Color32 = Color32::from_rgb(5, 11, 34);
pub const NAVY: Color32 = Color32::from_rgb(10, 24, 70);
pub const PANEL: Color32 = Color32::from_rgba_premultiplied(8, 18, 54, 235);
pub const BLUE: Color32 = Color32::from_rgb(40, 92, 214);
pub const BLUE_BRIGHT: Color32 = Color32::from_rgb(96, 168, 255);
pub const CYAN: Color32 = Color32::from_rgb(110, 190, 255);
pub const TEXT: Color32 = Color32::from_rgb(214, 226, 255);
pub const TEXT_DIM: Color32 = Color32::from_rgb(132, 156, 210);

/// The display face (titles, tabs, buttons).
pub fn display(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("display".into()))
}

pub fn install(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert("orbitron".into(), FontData::from_static(include_bytes!("../assets/Orbitron.ttf")).into());
    fonts.families.insert(FontFamily::Name("display".into()), vec!["orbitron".into()]);
    ctx.set_fonts(fonts);

    let mut style = (*ctx.global_style()).clone();
    style.text_styles = [
        (TextStyle::Heading, display(22.0)),
        (TextStyle::Body, FontId::proportional(15.0)),
        (TextStyle::Button, FontId::proportional(15.0)),
        (TextStyle::Small, FontId::proportional(12.0)),
        (TextStyle::Monospace, FontId::monospace(13.0)),
    ]
    .into();
    style.spacing.item_spacing = vec2(10.0, 12.0);
    style.spacing.button_padding = vec2(12.0, 6.0);
    style.spacing.interact_size = vec2(40.0, 30.0);
    style.spacing.icon_width = 20.0;
    style.spacing.icon_width_inner = 11.0;
    style.spacing.combo_width = 230.0;
    style.spacing.slider_width = 320.0;

    let v = &mut style.visuals;
    *v = egui::Visuals::dark();
    v.override_text_color = Some(TEXT);
    v.panel_fill = NAVY_DEEP;
    v.window_fill = NAVY;
    v.window_stroke = Stroke::new(1.5, BLUE);
    v.window_corner_radius = CornerRadius::same(10);
    v.menu_corner_radius = CornerRadius::same(10);
    v.popup_shadow = Shadow { offset: [0, 6], blur: 18, spread: 0, color: Color32::from_black_alpha(160) };
    v.extreme_bg_color = Color32::from_rgb(6, 16, 50);
    v.selection.bg_fill = BLUE;
    v.selection.stroke = Stroke::new(1.0, TEXT);
    v.hyperlink_color = CYAN;
    v.slider_trailing_fill = true;
    let w = &mut v.widgets;
    let radius = CornerRadius::same(15);
    w.noninteractive.bg_stroke = Stroke::new(1.0, Color32::from_rgb(34, 64, 150));
    w.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    w.inactive.bg_fill = Color32::from_rgb(12, 30, 92);
    w.inactive.weak_bg_fill = Color32::from_rgb(12, 30, 92);
    w.inactive.bg_stroke = Stroke::new(1.5, BLUE);
    w.inactive.fg_stroke = Stroke::new(1.5, TEXT);
    w.inactive.corner_radius = radius;
    w.hovered.bg_fill = Color32::from_rgb(20, 46, 130);
    w.hovered.weak_bg_fill = Color32::from_rgb(20, 46, 130);
    w.hovered.bg_stroke = Stroke::new(2.0, BLUE_BRIGHT);
    w.hovered.fg_stroke = Stroke::new(1.5, Color32::WHITE);
    w.hovered.corner_radius = radius;
    w.hovered.expansion = 0.0;
    w.active.bg_fill = Color32::from_rgb(30, 64, 170);
    w.active.weak_bg_fill = Color32::from_rgb(30, 64, 170);
    w.active.bg_stroke = Stroke::new(2.0, CYAN);
    w.active.fg_stroke = Stroke::new(1.5, Color32::WHITE);
    w.active.corner_radius = radius;
    w.active.expansion = 0.0;
    w.open = w.hovered;
    ctx.set_global_style(style);
}

/// A vertical gradient from `top` to `bottom`.
pub fn gradient(painter: &Painter, rect: Rect, top: Color32, bottom: Color32) {
    let mut mesh = Mesh::default();
    mesh.colored_vertex(rect.left_top(), top);
    mesh.colored_vertex(rect.right_top(), top);
    mesh.colored_vertex(rect.left_bottom(), bottom);
    mesh.colored_vertex(rect.right_bottom(), bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 2, 3);
    painter.add(mesh);
}

/// The window's background: deep navy with faint diagonal brushing, as the menu's metal.
pub fn background(painter: &Painter, rect: Rect) {
    gradient(painter, rect, Color32::from_rgb(12, 28, 82), NAVY_DEEP);
    let line = Stroke::new(1.0, Color32::from_rgba_unmultiplied(120, 160, 255, 7));
    let mut x = rect.left() - rect.height();
    while x < rect.right() {
        painter.line_segment([pos2(x, rect.bottom()), pos2(x + rect.height(), rect.top())], line);
        x += 6.0;
    }
}

/// A soft glow around a rounded rectangle: rims growing outward, fading.
pub fn glow(painter: &Painter, rect: Rect, radius: u8, color: Color32, strength: f32) {
    for i in 1..=6 {
        let a = (strength * 46.0 / i as f32) as u8;
        let r = rect.expand(i as f32 * 1.6);
        painter.rect_stroke(r, CornerRadius::same(radius.saturating_add(i * 2)), Stroke::new(1.6, color.gamma_multiply_u8(a)), StrokeKind::Outside);
    }
}

/// A framed panel as the menu's: dark glass, a double blue rim.
pub fn panel(painter: &Painter, rect: Rect) {
    painter.rect_filled(rect, CornerRadius::same(12), PANEL);
    painter.rect_stroke(rect, CornerRadius::same(12), Stroke::new(2.0, BLUE), StrokeKind::Inside);
    painter.rect_stroke(rect.shrink(4.0), CornerRadius::same(9), Stroke::new(1.0, Color32::from_rgba_unmultiplied(96, 168, 255, 50)), StrokeKind::Inside);
}

/// A pill button in the menu's style: gradient body, bright rim, light text in the display
/// face; a glow when hovered or `lit` (the selected tab, the main action).
pub fn pill(ui: &mut Ui, text: &str, size: Vec2, lit: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let p = ui.painter();
    let hover = response.hovered();
    let down = response.is_pointer_button_down_on();
    let r = (rect.height() / 2.0).min(255.0) as u8;
    if hover || lit {
        glow(p, rect, r, if lit { CYAN } else { BLUE_BRIGHT }, if hover && lit { 1.3 } else { 1.0 });
    }
    let (top, bottom) = match (down, lit, hover) {
        (true, ..) => (Color32::from_rgb(22, 52, 150), Color32::from_rgb(40, 90, 210)),
        (_, true, _) => (Color32::from_rgb(40, 92, 214), Color32::from_rgb(14, 40, 128)),
        (_, _, true) => (Color32::from_rgb(28, 64, 170), Color32::from_rgb(10, 28, 92)),
        _ => (Color32::from_rgb(18, 44, 130), Color32::from_rgb(6, 18, 64)),
    };
    // the body: a gradient clipped to the pill (two half circles and a middle)
    let body = rect.shrink(1.0);
    p.rect_filled(body, CornerRadius::same(r), bottom);
    let shine = Rect::from_min_max(pos2(body.left() + r as f32 * 0.6, body.top() + 2.0), pos2(body.right() - r as f32 * 0.6, body.center().y));
    gradient(p, shine, top.gamma_multiply(0.9), Color32::from_rgba_unmultiplied(top.r(), top.g(), top.b(), 0));
    let rim = if hover || lit { BLUE_BRIGHT } else { BLUE };
    p.rect_stroke(rect, CornerRadius::same(r), Stroke::new(2.0, rim), StrokeKind::Inside);
    p.rect_stroke(rect.shrink(3.0), CornerRadius::same(r.saturating_sub(3)), Stroke::new(1.0, Color32::from_rgba_unmultiplied(170, 210, 255, 40)), StrokeKind::Inside);
    let color = if hover || lit { Color32::WHITE } else { TEXT };
    p.text(rect.center(), egui::Align2::CENTER_CENTER, spaced(text), display(size.y * 0.42), color);
    response
}

/// A smaller pill for actions inside a tab, as wide as its text.
pub fn button(ui: &mut Ui, text: &str) -> Response {
    let width = ui.painter().layout_no_wrap(spaced(text), display(13.0), TEXT).size().x + 44.0;
    pill(ui, text, vec2(width, 32.0), false)
}

/// Upper case with thin spaces between letters, as the menu's lettering.
pub fn spaced(text: &str) -> String {
    let mut s = String::new();
    for (i, c) in text.to_uppercase().chars().enumerate() {
        if i > 0 {
            s.push('\u{2009}');
        }
        s.push(c);
    }
    s
}

/// A section title: display face in light blue, a thin rule under it.
pub fn section(ui: &mut Ui, text: &str) {
    ui.add_space(4.0);
    let galley = ui.painter().layout_no_wrap(spaced(text), display(13.0), CYAN);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), galley.size().y + 8.0), Sense::hover());
    ui.painter().galley(rect.left_top(), galley, CYAN);
    let y = rect.bottom() - 2.0;
    gradient_line(ui.painter(), pos2(rect.left(), y), rect.width());
}

fn gradient_line(p: &Painter, at: Pos2, width: f32) {
    let rect = Rect::from_min_size(at, vec2(width, 1.0));
    let mut mesh = Mesh::default();
    let (a, b) = (Color32::from_rgba_unmultiplied(96, 168, 255, 160), Color32::from_rgba_unmultiplied(96, 168, 255, 0));
    mesh.colored_vertex(rect.left_top(), a);
    mesh.colored_vertex(rect.right_top(), b);
    mesh.colored_vertex(rect.left_bottom(), a);
    mesh.colored_vertex(rect.right_bottom(), b);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 2, 3);
    p.add(mesh);
}
