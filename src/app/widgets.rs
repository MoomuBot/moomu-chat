//! The design guide's controls, drawn by hand: keys, icon keys, switches, text fields,
//! segmented choices, dropdowns, steppers, tags, floating boxes, menu rows and tooltips.
//!
//! Feedback follows the user's reduced motion preference.

use super::*;

/// How a key is filled.
#[derive(Clone, Copy, PartialEq)]
pub enum Tone {
    /// Bar fill at rest.
    Plain,
    /// No fill until hovered.
    Quiet,
    /// Ink fill with surface text.
    Primary,
    /// Red fill with light text.
    Danger,
    /// No fill until hovered, danger text.
    QuietDanger,
    /// The soft grey pill while on, plain while off.
    Toggle(bool),
}

/// The fill and ink for a key in its state.
fn key_colors(ui: &egui::Ui, id: Id, resp: &Response, tone: Tone, enabled: bool) -> (Color32, Color32) {
    let c = p();
    if !enabled {
        return (c.sunk, c.muted);
    }
    let pressed = resp.is_pointer_button_down_on();
    let t = hover_t(ui.ctx(), id.with("hover"), resp.hovered());
    match tone {
        Tone::Plain | Tone::Toggle(false) => (if pressed { c.barp } else { mix(c.bar, c.barh, t) }, c.ink),
        Tone::Quiet => (if pressed { c.barp } else { mix(Color32::TRANSPARENT, c.bar, t) }, c.ink),
        Tone::QuietDanger => (if pressed { c.barp } else { mix(Color32::TRANSPARENT, c.bar, t) }, c.danger),
        Tone::Primary => {
            let fill = theme::accent();
            (if pressed { mix(fill, Color32::BLACK, 0.16) } else { mix(fill, Color32::WHITE, t * 0.05) }, theme::ON_ACCENT)
        }
        Tone::Danger => (if pressed { mix(c.red, Color32::BLACK, 0.2) } else { mix(c.red, mix(c.red, Color32::BLACK, 0.12), t) }, ON_RED),
        Tone::Toggle(true) => (if pressed { c.barp } else { selected_fill(t) }, theme::accent_text()),
    }
}

fn selected_fill(hover: f32) -> Color32 {
    let c = p();
    if c.dark {
        mix(c.steel, c.barh, hover)
    } else {
        mix(c.steel, theme::accent_text(), hover * 0.08)
    }
}

// Lime needs a visible boundary against light panels.
fn accent_outline(ui: &egui::Ui, rect: Rect, radius: CornerRadius) {
    if !is_dark() {
        ui.painter().rect_stroke(rect, radius, Stroke::new(1.0, theme::accent_text()), egui::StrokeKind::Inside);
    }
}

/// Keyboard focus stays visible without changing the hit area.
pub fn focus_ring(ui: &egui::Ui, rect: Rect, resp: &Response, radius: CornerRadius) {
    if resp.has_focus() && !ui.ctx().input(|i| i.pointer.any_down()) {
        let r =
            CornerRadius { nw: radius.nw.saturating_add(2), ne: radius.ne.saturating_add(2), sw: radius.sw.saturating_add(2), se: radius.se.saturating_add(2) };
        ui.painter().rect_stroke(rect.expand(2.0), r, Stroke::new(1.5, p().focusbar), egui::StrokeKind::Inside);
    }
}

/// Width of a key with this label and icon, in Headline 16 with 16 padding.
pub fn key_width(ui: &egui::Ui, label: &str, icon: Option<&str>) -> f32 {
    let g = ui.painter().layout_no_wrap(label.to_string(), theme::text_m(14.0), p().ink);
    let icon_w = if icon.is_some() { 20.0 + if label.is_empty() { 0.0 } else { 8.0 } } else { 0.0 };
    (g.size().x + icon_w + 32.0).max(KEY)
}

/// The width of a 32 tall key: 14 type and 12 each side, as in Settings rows and menus. Moomu
/// Control's small keys and the site's `.btn.sm` keep the same proportions.
pub fn small_key_width(ui: &egui::Ui, label: &str) -> f32 {
    small_key_width_with(ui, label, None)
}

/// The width of a small key with an icon: 12, the 16 icon, 8, the label, 12.
pub fn small_key_width_with(ui: &egui::Ui, label: &str, icon: Option<&str>) -> f32 {
    let g = ui.painter().layout_no_wrap(label.to_string(), theme::text_m(13.0), p().ink);
    let icon_w = if icon.is_some() { 16.0 + if label.is_empty() { 0.0 } else { 8.0 } } else { 0.0 };
    (g.size().x + icon_w + 24.0).max(32.0)
}

/// A 32 tall key filling `rect`.
pub fn small_key_at(ui: &mut egui::Ui, rect: Rect, id: Id, label: &str, tone: Tone, enabled: bool) -> Response {
    key_font_at(ui, rect, id, label, None, theme::text_m(13.0), tone, enabled)
}

/// A 32 tall key with an icon, filling `rect`.
pub fn small_key_with(ui: &mut egui::Ui, rect: Rect, id: Id, label: &str, icon: Option<&str>, tone: Tone, enabled: bool) -> Response {
    key_font_at(ui, rect, id, label, icon, theme::text_m(13.0), tone, enabled)
}

/// A key filling `rect`.
pub fn key_at(ui: &mut egui::Ui, rect: Rect, id: Id, label: &str, icon: Option<&str>, tone: Tone, enabled: bool) -> Response {
    key_font_at(ui, rect, id, label, icon, theme::text_m(14.0), tone, enabled)
}

/// A key filling `rect` with its label in `font`.
#[allow(clippy::too_many_arguments)]
pub fn key_font_at(ui: &mut egui::Ui, rect: Rect, id: Id, label: &str, icon: Option<&str>, font: egui::FontId, tone: Tone, enabled: bool) -> Response {
    let resp = ui.interact(rect, id, if enabled { Sense::click() } else { Sense::hover() });
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
    let (fill, ink) = key_colors(ui, id, &resp, tone, enabled);
    ui.painter().rect_filled(rect, R_SM, fill);
    if matches!(tone, Tone::Plain | Tone::Toggle(false)) {
        ui.painter().rect_stroke(rect, R_SM, Stroke::new(1., p().line), egui::StrokeKind::Inside);
    } else if enabled && matches!(tone, Tone::Primary) {
        accent_outline(ui, rect, R_SM);
    }
    let isz = 16.0;
    let icon_w = if icon.is_some() { isz + if label.is_empty() { 0.0 } else { 8.0 } } else { 0.0 };
    let g = one_line(ui.painter(), label, font, ink, (rect.width() - icon_w - 8.0).max(1.0));
    let total = icon_w + g.size().x;
    let x = rect.center().x - total / 2.0;
    if let Some(name) = icon {
        icons::paint(ui.painter(), name, pos2(x + isz / 2.0, rect.center().y), isz, ink);
    }
    ui.painter().galley(pos2(x + icon_w, rect.center().y - g.size().y / 2.0), g, ink);
    focus_ring(ui, rect, &resp, R_SM);
    if enabled && resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp
}

/// A key with only an icon.
pub fn icon_key(ui: &mut egui::Ui, rect: Rect, id: Id, icon: &str, size: f32, tip_text: &str, tone: Tone) -> Response {
    let resp = ui.interact(rect, id, Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tip_text));
    let (fill, ink) = key_colors(ui, id, &resp, tone, true);
    ui.painter().rect_filled(rect, R_SM, fill);
    if matches!(tone, Tone::Primary) {
        accent_outline(ui, rect, R_SM);
    }
    let ink = if matches!(tone, Tone::Quiet) && !resp.hovered() && !matches!(icon, "bell" | "cog") { p().ink2 } else { ink };
    icons::paint(ui.painter(), icon, rect.center(), size, ink);
    focus_ring(ui, rect, &resp, R_SM);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    if !tip_text.is_empty() {
        tip(ui.ctx(), &resp, tip_text);
    }
    resp
}

/// The guide's tooltip: ink fill, surface text 13, after about half a second.
pub fn tip(ctx: &egui::Context, resp: &Response, text: &str) {
    let key = resp.id.with("tip-since");
    if !resp.hovered() || resp.is_pointer_button_down_on() {
        ctx.data_mut(|d| d.remove::<f64>(key));
        return;
    }
    let now = ctx.input(|i| i.time);
    let since = ctx.data_mut(|d| *d.get_temp_mut_or_insert_with(key, || now));
    if now - since < 0.5 {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(0.5 - (now - since) + 0.01));
        return;
    }
    let c = p();
    let painter = ctx.layer_painter(egui::LayerId::new(Order::Tooltip, Id::unique("moomu-tip")));
    let g = painter.layout(text.to_string(), theme::text(13.0), c.surface, 240.0);
    let size = g.size() + vec2(16.0, 8.0);
    let screen = ctx.content_rect();
    let r = resp.rect;
    let mut pos = pos2(r.center().x - size.x / 2.0, r.bottom() + 8.0);
    if pos.y + size.y > screen.bottom() - 8.0 {
        pos.y = r.top() - 8.0 - size.y;
    }
    pos.x = pos.x.clamp(screen.left() + 8.0, (screen.right() - size.x - 8.0).max(screen.left() + 8.0));
    let rect = Rect::from_min_size(pos, size);
    painter.rect_filled(rect, R_SM, c.ink);
    painter.galley(rect.min + vec2(8.0, 4.0), g, c.surface);
}

/// A compact switch with a full row hit area. Returns the response; flip on click.
pub fn switch(ui: &mut egui::Ui, rect: Rect, id: Id, on: bool) -> Response {
    let c = p();
    let resp = ui.interact(rect, id, Sense::click());
    let track = Rect::from_center_size(rect.center(), vec2(34.0, 20.0));
    let t = ui.ctx().animate_bool_with_time(id.with("knob"), on, if reduce_motion() { 0.0 } else { COLOR_TIME });
    // The switch needs more contrast than a divider against a dark panel.
    let off = if c.dark { Color32::from_gray(116) } else { c.edge };
    ui.painter().rect_filled(track, CornerRadius::same(12), mix(off, theme::accent(), t));
    if on {
        accent_outline(ui, track, CornerRadius::same(12));
    }
    let knob = pos2(track.left() + 10.0 + 14.0 * t, track.center().y);
    ui.painter().circle_filled(knob, 7.0, theme::ON_ACCENT);
    focus_ring(ui, track, &resp, CornerRadius::same(12));
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp
}

/// Inset field with a focus bar and an optional error outline.
#[allow(clippy::too_many_arguments)]
pub fn field_at(ui: &mut egui::Ui, rect: Rect, id: Id, text: &mut String, hint: &str, font: egui::FontId, enabled: bool, invalid: bool) -> Response {
    field_inner(ui, rect, id, text, hint, font, enabled, invalid, false)
}

/// A 32 tall search field with its icon at the left: 12, a 16 icon, 8, then the text, as
/// small keys are laid out.
pub fn search_field_at(ui: &mut egui::Ui, rect: Rect, id: Id, text: &mut String, hint: &str) -> Response {
    let c = p();
    let focused = ui.ctx().memory(|m| m.has_focus(id));
    let painter = ui.painter().clone();
    if focused {
        painter.rect_filled(rect, R_SM, c.bar);
        painter.rect_stroke(rect, R_SM, Stroke::new(1.0, c.focusbar), egui::StrokeKind::Inside);
    } else {
        painter.rect_filled(rect, R_SM, c.bar);
    }
    crate::icons::paint(&painter, "search", pos2(rect.left() + 12.0 + 8.0, rect.center().y), 16.0, c.muted);
    let inner = Rect::from_min_max(pos2(rect.left() + 36.0, rect.top()), pos2(rect.right() - 12.0, rect.bottom()));
    let font = theme::text(14.0);
    let resp = ui
        .scope_builder(UiBuilder::new().max_rect(inner), |ui| {
            ui.add(
                egui::TextEdit::singleline(text)
                    .id(id)
                    .frame(egui::Frame::NONE)
                    .hint_text(egui::RichText::new(hint).color(c.muted).font(font.clone()))
                    .font(font)
                    .text_color(c.ink)
                    .desired_width(inner.width())
                    .min_size(vec2(inner.width(), rect.height()))
                    .align(egui::Align2::LEFT_CENTER),
            )
        })
        .inner;
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::Text);
    }
    resp
}

#[allow(clippy::too_many_arguments)]
fn field_inner(
    ui: &mut egui::Ui,
    rect: Rect,
    id: Id,
    text: &mut String,
    hint: &str,
    font: egui::FontId,
    enabled: bool,
    invalid: bool,
    password: bool,
) -> Response {
    let c = p();
    let focused = ui.ctx().memory(|m| m.has_focus(id));
    let painter = ui.painter().clone();
    if !enabled {
        painter.rect_filled(rect, R_SM, c.sunk);
    } else if focused {
        painter.rect_filled(rect, R_SM, c.bar);
        painter.rect_stroke(rect, R_SM, Stroke::new(1.0, c.focusbar), egui::StrokeKind::Inside);
    } else {
        painter.rect_filled(rect, R_SM, c.bar);
    }
    if invalid && enabled {
        painter.rect_stroke(rect, R_SM, Stroke::new(1.0, c.danger), egui::StrokeKind::Inside);
    }
    let inner = rect.shrink2(vec2(16.0, 0.0));
    let resp = ui
        .scope_builder(UiBuilder::new().max_rect(inner), |ui| {
            ui.add_enabled(
                enabled,
                egui::TextEdit::singleline(text)
                    .id(id)
                    .password(password)
                    .frame(egui::Frame::NONE)
                    .hint_text(egui::RichText::new(hint).color(c.muted).font(font.clone()))
                    .font(font)
                    .text_color(if enabled { c.ink } else { c.muted })
                    .desired_width(inner.width())
                    .min_size(vec2(inner.width(), rect.height()))
                    .align(egui::Align2::LEFT_CENTER),
            )
        })
        .inner;
    if resp.hovered() && enabled {
        ui.ctx().set_cursor_icon(CursorIcon::Text);
    }
    resp
}

/// A segmented choice of up to three. Returns true when it changed.
pub fn segmented(ui: &mut egui::Ui, id: Id, choices: &[&str], value: &mut u8) -> bool {
    let c = p();
    let widths: Vec<f32> = choices.iter().map(|s| ui.painter().layout_no_wrap(s.to_string(), theme::text(14.0), c.ink).size().x + 24.0).collect();
    let total: f32 = widths.iter().sum::<f32>() + 4.0 * (choices.len().saturating_sub(1)) as f32 + 8.0;
    let (rect, _) = ui.allocate_exact_size(vec2(total, KEY), Sense::hover());
    let track = Rect::from_center_size(rect.center(), vec2(total, 34.0));
    ui.painter().rect_filled(track, R_SM, c.bar);
    let mut x = track.left() + 4.0;
    let mut changed = false;
    for (i, (label, w)) in choices.iter().zip(widths).enumerate() {
        let r = Rect::from_min_size(pos2(x, track.center().y - 14.0), vec2(w, 28.0));
        let hit = Rect::from_min_max(pos2(r.left(), rect.top()), pos2(r.right(), rect.bottom()));
        let rid = id.with(i);
        let resp = ui.interact(hit, rid, Sense::click());
        let chosen = *value as usize == i;
        let t = hover_t(ui.ctx(), rid.with("h"), resp.hovered());
        let fill = if chosen {
            selected_fill(t)
        } else if resp.is_pointer_button_down_on() {
            c.barp
        } else {
            mix(Color32::TRANSPARENT, c.barh, t)
        };
        ui.painter().rect_filled(r, R_SM, fill);
        let font = if chosen { theme::text_m(13.0) } else { theme::text(14.0) };
        ui.painter().text(r.center(), Align2::CENTER_CENTER, *label, font, if chosen { theme::accent_text() } else { c.ink2 });
        focus_ring(ui, r, &resp, R_SM);
        if resp.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        if resp.clicked() && !chosen {
            *value = i as u8;
            changed = true;
        }
        x += w + 4.0;
    }
    changed
}

/// A dropdown for four or more choices: a 32 tall key at least 128 wide, a 192 wide menu with a
/// check on the chosen item. Returns true when it changed.
pub fn dropdown(ui: &mut egui::Ui, id: Id, choices: &[&str], value: &mut u8) -> bool {
    let c = p();
    let current = choices.get(*value as usize).copied().unwrap_or_default();
    let label_w = choices.iter().map(|s| ui.painter().layout_no_wrap(s.to_string(), theme::text(14.0), c.ink).size().x).fold(0.0, f32::max);
    let w = (label_w + 48.0).max(128.0).min(ui.available_width().max(48.0));
    let (rect, _) = ui.allocate_exact_size(vec2(w, KEY), Sense::hover());
    let key_rect = Rect::from_center_size(rect.center(), vec2(w, 32.0));
    let resp = ui.interact(rect, id, Sense::click());
    let open_id = id.with("open");
    let mut open: bool = ui.data(|d| d.get_temp(open_id)).unwrap_or(false);
    let t = hover_t(ui.ctx(), id.with("h"), resp.hovered());
    let fill = if resp.is_pointer_button_down_on() {
        c.barp
    } else if open {
        c.barh
    } else {
        mix(c.bar, c.barh, t)
    };
    ui.painter().rect_filled(key_rect, R_SM, fill);
    ui.painter().rect_stroke(key_rect, R_SM, Stroke::new(1., c.line), egui::StrokeKind::Inside);
    let g = one_line(ui.painter(), current, theme::text(13.0), c.ink, w - 40.0);
    ui.painter().galley(pos2(key_rect.left() + 12.0, key_rect.center().y - g.size().y / 2.0), g, c.ink);
    icons::paint(ui.painter(), "caret", pos2(key_rect.right() - 16.0, key_rect.center().y), 16.0, c.ink2);
    focus_ring(ui, key_rect, &resp, R_SM);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let mut changed = false;
    if resp.clicked() {
        open = !open;
    }
    if open {
        let screen = ui.ctx().content_rect();
        let menu_w = 192.0_f32.max(w);
        let menu_h = choices.len() as f32 * KEY + 8.0;
        let x = (key_rect.right() - menu_w).clamp(screen.left() + 8.0, (screen.right() - menu_w - 8.0).max(screen.left() + 8.0));
        let mut y = key_rect.bottom() + 4.0;
        if y + menu_h > screen.bottom() - 8.0 {
            y = (key_rect.top() - 4.0 - menu_h).max(screen.top() + 8.0);
        }
        let area = egui::Area::new(id.with("menu")).order(Order::Foreground).fixed_pos(pos2(x, y)).show(ui.ctx(), |ui| {
            float_frame(4).show(ui, |ui| {
                ui.set_width(menu_w - 8.0);
                ui.spacing_mut().item_spacing.y = 0.0;
                for (i, label) in choices.iter().enumerate() {
                    let chosen = *value as usize == i;
                    let r = menu_row(ui, if chosen { Some("check") } else { None }, label, false, true);
                    if r.clicked() {
                        if !chosen {
                            *value = i as u8;
                            changed = true;
                        }
                        open = false;
                    }
                }
            });
        });
        let outside =
            ui.ctx().input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !area.response.rect.contains(p) && !rect.contains(p)));
        if outside || ui.ctx().input(|i| i.key_pressed(Key::Escape)) {
            open = false;
        }
    }
    ui.data_mut(|d| d.insert_temp(open_id, open));
    changed
}

/// − and + keys around a value with its unit. Returns true when it changed.
pub fn stepper(ui: &mut egui::Ui, id: Id, value: &mut u32, min: u32, max: u32, step: u32, unit: &str) -> bool {
    let c = p();
    let text = format!("{value} {unit}");
    let g = ui.painter().layout_no_wrap(text, theme::text(13.0), c.ink);
    let mid = g.size().x.max(56.0) + 16.0;
    let (rect, _) = ui.allocate_exact_size(vec2(KEY * 2.0 + mid, KEY), Sense::hover());
    let minus = Rect::from_min_size(rect.min, vec2(KEY, KEY));
    let plus = Rect::from_min_size(pos2(rect.right() - KEY, rect.top()), vec2(KEY, KEY));
    let draw_small = |ui: &mut egui::Ui, hit: Rect, rid: Id, icon: &str, enabled: bool| -> bool {
        let resp = ui.interact(hit, rid, if enabled { Sense::click() } else { Sense::hover() });
        let r = Rect::from_center_size(hit.center(), vec2(32.0, 32.0));
        let (fill, ink) = key_colors(ui, rid, &resp, Tone::Plain, enabled);
        ui.painter().rect_filled(r, R_SM, fill);
        icons::paint(ui.painter(), icon, r.center(), 16.0, ink);
        focus_ring(ui, r, &resp, R_SM);
        if enabled && resp.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        resp.clicked()
    };
    let mut changed = false;
    if draw_small(ui, minus, id.with("-"), "minus", *value > min) {
        *value = value.saturating_sub(step).max(min);
        changed = true;
    }
    if draw_small(ui, plus, id.with("+"), "plus", *value < max) {
        *value = (*value + step).min(max);
        changed = true;
    }
    ui.painter().galley(pos2(rect.center().x - g.size().x / 2.0, rect.center().y - g.size().y / 2.0), g, c.ink);
    changed
}

/// What sits in a tag's hue square.
#[derive(Clone, Copy)]
pub enum Glyph {
    Icon(&'static str),
}

/// A label key: a 24 point hue square (bright fill, deep glyph), then a bar-filled label
/// in Headline 14. No hue draws the square in bar with ink. Returns its width.
pub fn tag(painter: &egui::Painter, at: Pos2, hue: Option<Hue>, glyph: Glyph, label: &str) -> f32 {
    let c = p();
    let g = painter.layout_no_wrap(label.to_string(), head(14.0), c.ink);
    let sq = Rect::from_min_size(at, vec2(24.0, 24.0));
    let (fill, ink) = match hue {
        Some(h) => (h.bright(), h.deep()),
        None => (c.barh, c.ink),
    };
    painter.rect_filled(sq, CornerRadius { nw: 4, sw: 4, ne: 0, se: 0 }, fill);
    paint_glyph(painter, sq, glyph, ink);
    let lab = Rect::from_min_size(pos2(sq.right(), at.y), vec2(g.size().x + 16.0, 24.0));
    painter.rect_filled(lab, CornerRadius { nw: 0, sw: 0, ne: 4, se: 4 }, c.bar);
    painter.galley(pos2(lab.left() + 8.0, lab.center().y - g.size().y / 2.0), g, c.ink);
    24.0 + lab.width()
}

pub fn tag_width(painter: &egui::Painter, label: &str) -> f32 {
    24.0 + painter.layout_no_wrap(label.to_string(), head(14.0), p().ink).size().x + 16.0
}

/// The guide's shadow for floating boxes.
pub fn shadow() -> egui::Shadow {
    egui::Shadow { offset: [0, 8], blur: 24, spread: 0, color: p().shade }
}

/// A raised box with radius 8, the shadow and `pad` inside.
pub fn float_frame(pad: i8) -> egui::Frame {
    egui::Frame::new().fill(p().raised).corner_radius(R_MD).inner_margin(pad).shadow(shadow())
}

/// A 44 tall menu row: 16 icon, 8 gap, text 14, bar on hover. `icon_left` puts room for the
/// icon even when there is none, so a check list lines up.
pub fn menu_row(ui: &mut egui::Ui, icon: Option<&str>, text: &str, danger: bool, icon_left: bool) -> Response {
    let c = p();
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), KEY), Sense::click());
    let t = hover_t(ui.ctx(), resp.id.with("h"), resp.hovered());
    let fill = if resp.is_pointer_button_down_on() { c.barp } else { mix(Color32::TRANSPARENT, c.bar, t) };
    ui.painter().rect_filled(rect, R_SM, fill);
    let ink = if danger { c.danger } else { c.ink };
    let mut x = rect.left() + 12.0;
    if let Some(name) = icon {
        icons::paint(ui.painter(), name, pos2(x + 8.0, rect.center().y), 16.0, if danger { c.danger } else { c.ink2 });
    }
    if icon.is_some() || icon_left {
        x += 16.0 + 8.0;
    }
    ui.painter().text(pos2(x, rect.center().y), Align2::LEFT_CENTER, text, theme::text(14.0), ink);
    focus_ring(ui, rect, &resp, R_SM);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp
}

/// A 1px separator, 4 above and below, inset 8.
pub fn menu_sep(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 9.0), Sense::hover());
    ui.painter().hline((rect.left() + 8.0)..=(rect.right() - 8.0), rect.center().y, Stroke::new(1.0, p().line));
}

/// Text in one line that ends in an ellipsis when it would not fit.
pub fn one_line(painter: &egui::Painter, text: impl Into<String>, font: egui::FontId, color: Color32, width: f32) -> Arc<Galley> {
    let mut job = LayoutJob::single_section(text.into(), TextFormat { font_id: font, color, ..Default::default() });
    job.wrap.max_width = width.max(1.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    painter.layout_job(job)
}

/// Wrapped text up to `rows` lines.
pub fn wrapped(painter: &egui::Painter, text: impl Into<String>, font: egui::FontId, color: Color32, width: f32, rows: usize) -> Arc<Galley> {
    let mut job = LayoutJob::single_section(text.into(), TextFormat { font_id: font, color, ..Default::default() });
    job.wrap.max_width = width.max(1.0);
    job.wrap.max_rows = rows;
    painter.layout_job(job)
}

fn paint_glyph(painter: &egui::Painter, sq: Rect, glyph: Glyph, ink: Color32) {
    match glyph {
        Glyph::Icon(name) => icons::paint(painter, name, sq.center(), if icons::is_solid(name) { 16.0 } else { 14.0 }, ink),
    }
}
