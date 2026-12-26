//! Selecting chat text with the mouse: drag across words and messages, then Ctrl+C.

use super::*;
use eframe::egui::text::CCursor;

/// A spot in the chat: a row, an item in it, and a character in that item.
#[derive(Clone, Copy, PartialEq)]
pub struct SelPoint {
    pub seq: u64,
    pub item: usize,
    pub ch: usize,
}

#[derive(Clone, Copy)]
pub struct Sel {
    pub a: SelPoint,
    pub b: SelPoint,
    pub dragging: bool,
}

/// Row index, item, character: the order text reads in.
pub type Pos = (usize, usize, usize);

pub fn item_len(it: &Item) -> usize {
    match &it.kind {
        ItemKind::Galley(g) => g.text().chars().count(),
        _ => 1,
    }
}

/// egui measures cursor stops from the left edge. For a shaped right-to-left
/// word the first logical character is at the opposite end. This conversion
/// also maps the logical selection back to the rectangle to highlight.
fn cursor_index(text: &str, index: usize) -> usize {
    if !text.is_ascii() && unicode_bidi::get_base_direction(text) == unicode_bidi::Direction::Rtl {
        text.chars().count().saturating_sub(index)
    } else {
        index
    }
}

/// The spot under the pointer in a row, or None if the row has nothing to select.
pub fn point_at(seq: u64, l: &Layout, rrect: Rect, p: Pos2) -> Option<SelPoint> {
    let mut best: Option<(f32, usize, Rect)> = None;
    for (i, it) in l.items.iter().enumerate() {
        if matches!(it.kind, ItemKind::Preview(_) | ItemKind::Icon(_) | ItemKind::Square { .. } | ItemKind::Mark { .. } | ItemKind::Rule) {
            continue;
        }
        let r = it.rect.translate(rrect.min.to_vec2());
        let dy = if p.y < r.top() {
            r.top() - p.y
        } else if p.y > r.bottom() {
            p.y - r.bottom()
        } else {
            0.0
        };
        let dx = if p.x < r.left() {
            r.left() - p.x
        } else if p.x > r.right() {
            p.x - r.right()
        } else {
            0.0
        };
        let cost = dy * 1000.0 + dx;
        if best.as_ref().is_none_or(|b| cost < b.0) {
            best = Some((cost, i, r));
        }
    }
    let (_, i, r) = best?;
    let it = &l.items[i];
    let len = item_len(it);
    let ch = match &it.kind {
        ItemKind::Galley(g) => {
            let visual = if p.x <= r.left() {
                0
            } else if p.x >= r.right() {
                len
            } else {
                g.cursor_from_pos(p - r.min).index.0.min(len)
            };
            cursor_index(g.text(), visual)
        }
        _ => (p.x > r.center().x) as usize,
    };
    Some(SelPoint { seq, item: i, ch })
}

/// The part of an item that is selected, as a character range.
pub fn span(range: (Pos, Pos), ri: usize, ii: usize, len: usize) -> Option<(usize, usize)> {
    let (s, e) = range;
    if (ri, ii) < (s.0, s.1) || (ri, ii) > (e.0, e.1) {
        return None;
    }
    let lo = if (ri, ii) == (s.0, s.1) { s.2 } else { 0 };
    let hi = if (ri, ii) == (e.0, e.1) { e.2 } else { len };
    (hi > lo).then_some((lo, hi))
}

/// Boxes behind the selected characters of a word or line of text, relative to the galley.
pub fn galley_boxes(g: &Galley, lo: usize, hi: usize) -> Vec<Rect> {
    let (a, b) = (cursor_index(g.text(), lo), cursor_index(g.text(), hi));
    let (lo, hi) = (a.min(b), a.max(b));
    let ra = g.pos_from_cursor(CCursor::new(lo));
    let rb = g.pos_from_cursor(CCursor::new(hi));
    if (ra.min.y - rb.min.y).abs() < 1.0 {
        return vec![Rect::from_min_max(pos2(ra.min.x, ra.min.y), pos2(rb.min.x.max(ra.min.x + 1.0), ra.max.y))];
    }
    let w = g.size().x;
    let mut v = vec![Rect::from_min_max(ra.min, pos2(w, ra.max.y))];
    if rb.min.y > ra.max.y {
        v.push(Rect::from_min_max(pos2(0.0, ra.max.y), pos2(w, rb.min.y)));
    }
    v.push(Rect::from_min_max(pos2(0.0, rb.min.y), pos2(rb.min.x, rb.max.y)));
    v
}

#[test]
fn maps_rtl_cursor_stops_back_to_the_original_text() {
    assert_eq!(cursor_index("שלום", 0), 4);
    assert_eq!(cursor_index("שלום", 4), 0);
    assert_eq!(cursor_index("سلام", 1), 3);
    assert_eq!(cursor_index("한국어", 1), 1);
    assert_eq!(cursor_index("123", 0), 0);
}

impl App {
    /// The selection as two ordered positions, if both ends are still in the chat.
    pub(super) fn sel_range(&self) -> Option<(Pos, Pos)> {
        let s = self.sel?;
        let find = |seq: u64| self.room().rows.iter().position(|r| r.seq == seq);
        let a = (find(s.a.seq)?, s.a.item, s.a.ch);
        let b = (find(s.b.seq)?, s.b.item, s.b.ch);
        (a != b).then_some(if a <= b { (a, b) } else { (b, a) })
    }

    pub(super) fn selection_text(&self) -> String {
        let Some((s, e)) = self.sel_range() else {
            return String::new();
        };
        let mut lines = Vec::new();
        for (ri, row) in self.room().rows.iter().enumerate().take(e.0 + 1).skip(s.0) {
            if row.gone || row.hidden(&crate::settings::get()) {
                continue;
            }
            let Some(l) = &row.layout else { continue };
            if ri > s.0 && ri < e.0 {
                lines.push(row.plain());
                continue;
            }
            let mut line = String::new();
            for (ii, it) in l.items.iter().enumerate() {
                let Some((lo, hi)) = span((s, e), ri, ii, item_len(it)) else {
                    continue;
                };
                match &it.kind {
                    ItemKind::Galley(g) => line.extend(g.text().chars().skip(lo).take(hi - lo)),
                    ItemKind::Image { tip: Some(t), .. } if t.by != "Badge" && t.by != "Emoji" => {
                        line.push_str(&t.name);
                        line.push(' ');
                    }
                    ItemKind::Gif { tip: Some(t), .. } => {
                        line.push_str(&format!("[{}] ", t.name));
                    }
                    _ => {}
                }
            }
            let line = line.trim().to_string();
            if !line.is_empty() {
                lines.push(line);
            }
        }
        lines.join("\n")
    }

    /// Starts, extends and ends a selection from what the rows saw this frame, and answers Ctrl+C.
    pub(super) fn selection_step(&mut self, ctx: &egui::Context, out: &RowsOut, list_rect: Rect) {
        let pointer = ctx.input(|i| i.pointer.hover_pos());
        if ctx.input(|i| i.pointer.primary_pressed()) && pointer.is_some_and(|p| list_rect.contains(p)) && !self.ctx_menu.is_some() {
            self.sel = None;
        }
        if let Some(p) = out.drag_start {
            self.sel = Some(Sel { a: p, b: p, dragging: true });
        }
        if let Some(s) = &mut self.sel {
            if s.dragging {
                if let Some(h) = out.head {
                    s.b = h;
                }
                if !ctx.input(|i| i.pointer.primary_down()) {
                    s.dragging = false;
                }
                ctx.request_repaint();
            }
        }
        if self.sel.is_some() && self.sel_range().is_none() && !self.sel.as_ref().is_some_and(|s| s.dragging) {
            self.sel = None;
        }
        if self.sel_range().is_some() && ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy))) {
            let text = self.selection_text();
            if !text.is_empty() {
                ctx.copy_text(text);
            }
        }
    }
}

impl App {
    /// How far to scroll this frame, in points (positive moves the view up): the mouse wheel at the
    /// chosen speed, eased over the chosen time, and middle-click autoscroll.
    /// Only the list's own layer takes the wheel: over an open menu, picker or card, that one
    /// scrolls and the list behind it stays put.
    pub(super) fn scroll_input(&self, ctx: &egui::Context, layer: egui::LayerId, salt: &str, area: Rect, pointer: Option<Pos2>) -> f32 {
        let s = crate::settings::get();
        let now = ctx.input(|i| i.time);
        let dt = ctx.input(|i| i.stable_dt).min(0.1);
        let over = pointer.is_some_and(|p| area.contains(p) && ctx.layer_id_at(p).is_none_or(|top| top == layer));

        // Middle click starts autoscroll: the farther the pointer is from where it began, the faster.
        let aid = Id::unique(("autoscroll", salt));
        let mut auto: Option<(Pos2, f64)> = ctx.data(|d| d.get_temp::<Option<(Pos2, f64)>>(aid)).flatten();
        let (middle_down, any_down, middle_up, esc) = ctx.input(|i| {
            (
                i.pointer.button_pressed(egui::PointerButton::Middle),
                i.pointer.any_pressed(),
                i.pointer.button_released(egui::PointerButton::Middle),
                i.key_pressed(Key::Escape),
            )
        });
        if let Some((_, since)) = auto {
            if any_down || esc || (middle_up && now - since > 0.35) {
                auto = None;
            }
        } else if middle_down && over && self.ctx_menu.is_none() {
            auto = pointer.map(|p| (p, now));
        }
        let mut step = 0.0;
        if let (Some((origin, _)), Some(pt)) = (auto, pointer) {
            let dy = pt.y - origin.y;
            let v = ((dy.abs() - 10.0).max(0.0) * 9.0).min(2500.0) * dy.signum();
            step -= v * dt;
            ctx.set_cursor_icon(CursorIcon::AllScroll);
            let painter = ctx.layer_painter(egui::LayerId::new(Order::Foreground, Id::unique(("autoscroll-mark", salt))));
            let pal = p();
            painter.add(egui::Shape::circle_filled(origin, 16.0, pal.raised));
            painter.circle_stroke(origin, 16.0, Stroke::new(1.0, pal.edge));
            let c = if dy < -10.0 { pal.ink } else { pal.muted };
            painter.add(egui::Shape::convex_polygon(vec![origin + vec2(0.0, -9.0), origin + vec2(-5.0, -3.0), origin + vec2(5.0, -3.0)], c, Stroke::NONE));
            let c = if dy > 10.0 { pal.ink } else { pal.muted };
            painter.add(egui::Shape::convex_polygon(vec![origin + vec2(0.0, 9.0), origin + vec2(-5.0, 3.0), origin + vec2(5.0, 3.0)], c, Stroke::NONE));
            ctx.request_repaint();
        }
        ctx.data_mut(|d| d.insert_temp(aid, auto));

        let id = Id::unique(("wheel", salt));
        let mut pending: f32 = ctx.data(|d| d.get_temp(id)).unwrap_or(0.0);
        if over {
            let speed = crate::settings::SCROLL_SPEEDS[(s.scroll_speed as usize).min(5)];
            let add: f32 = ctx.input(|i| {
                i.events
                    .iter()
                    .filter_map(|e| match e {
                        egui::Event::MouseWheel { unit, delta, modifiers, .. } if !modifiers.any() => Some(match unit {
                            egui::MouseWheelUnit::Point => delta.y,
                            egui::MouseWheelUnit::Line => delta.y * 40.0,
                            egui::MouseWheelUnit::Page => delta.y * area.height(),
                        }),
                        _ => None,
                    })
                    .sum()
            });
            pending += add * speed;
        }
        if pending != 0.0 {
            let tau = crate::settings::SCROLL_SMOOTH[(s.scroll_smooth as usize).min(3)];
            let mut part = if tau <= 0.0 { pending } else { pending * (1.0 - (-dt / tau).exp()) };
            if (pending - part).abs() < 0.5 {
                part = pending;
            }
            pending -= part;
            step += part;
            if pending != 0.0 {
                ctx.request_repaint();
            }
        }
        ctx.data_mut(|d| d.insert_temp(id, pending));
        step
    }
}
