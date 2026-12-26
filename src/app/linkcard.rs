//! Link previews: one slim card, drawn under a message or floating over chat on hover.

use super::widgets;
use super::*;
use crate::links::{self, Preview, State};

/// A preview laid out at a width: positions are relative to the card's top left.
pub struct CardLayout {
    pub size: egui::Vec2,
    site: Arc<Galley>,
    title: Arc<Galley>,
    desc: Option<Arc<Galley>>,
    text_at: Pos2,
    image: Option<(String, Rect)>,
}

/// The slim card: a 56 point picture on the left (or a 96 tall banner when large), one line each of
/// site, title and description, and an 8 point accent strip on the right edge. At most 320 wide.
pub fn build_card(painter: &egui::Painter, p: &Preview, s: &crate::settings::Settings, max_w: f32) -> CardLayout {
    let c = theme::p();
    let size = s.link_size.min(2);
    let w = max_w.clamp(160.0, 320.0);
    let has_image = s.link_image && size > 0 && p.image.is_some();
    let banner = size == 2 && has_image;
    let side = has_image && !banner;
    let show_desc = s.link_description && size > 0 && !p.description.is_empty();
    let text_x = if side { 8.0 + 56.0 + 8.0 } else { 16.0 };
    // 16 on the right, then the 8 point strip.
    let text_w = w - text_x - 16.0 - 8.0;
    let site = widgets::one_line(painter, p.site.clone(), theme::text(12.0), c.muted, text_w);
    let title_text = if p.title.trim().is_empty() { p.site.clone() } else { p.title.clone() };
    let title = widgets::one_line(painter, title_text, text_m(14.0), c.ink, text_w);
    let desc = show_desc.then(|| widgets::one_line(painter, p.description.clone(), theme::text(13.0), c.ink2, text_w));
    let text_h: f32 = 16.0 + 20.0 + if desc.is_some() { 20.0 } else { 0.0 };
    let mut top = 8.0;
    let mut image = None;
    if banner {
        image = p.image.clone().map(|u| (u, Rect::from_min_size(pos2(0.0, 0.0), vec2(w - 8.0, 96.0))));
        top = 96.0 + 8.0;
    }
    let content_h = if side { text_h.max(56.0) } else { text_h };
    if side {
        image = p.image.clone().map(|u| (u, Rect::from_min_size(pos2(8.0, top + (content_h - 56.0) / 2.0), vec2(56.0, 56.0))));
    }
    let text_y = top + (content_h - text_h) / 2.0;
    CardLayout { size: vec2(w, top + content_h + 8.0), site, title, desc, text_at: pos2(text_x, text_y), image }
}

/// Cuts the picture to fill a box without stretching it.
fn cover_uv(img: egui::Vec2, to: egui::Vec2) -> Rect {
    if img.x <= 0.0 || img.y <= 0.0 || to.x <= 0.0 || to.y <= 0.0 {
        return uv();
    }
    let (ia, ta) = (img.x / img.y, to.x / to.y);
    if ia > ta {
        let f = ta / ia;
        Rect::from_min_max(pos2((1.0 - f) / 2.0, 0.0), pos2((1.0 + f) / 2.0, 1.0))
    } else {
        let f = ia / ta;
        Rect::from_min_max(pos2(0.0, (1.0 - f) / 2.0), pos2(1.0, (1.0 + f) / 2.0))
    }
}

/// Draws a card with its top left at `at`. Returns true while the picture is still loading.
pub fn paint_card(painter: &egui::Painter, images: &Images, at: Pos2, card: &CardLayout) -> bool {
    let c = theme::p();
    let off = at.to_vec2();
    let rect = Rect::from_min_size(at, card.size);
    painter.rect_filled(rect, R_MD, c.raised);
    let strip = Rect::from_min_max(pos2(rect.right() - 8.0, rect.top()), rect.max);
    painter.rect_filled(strip, CornerRadius { nw: 0, sw: 0, ne: 8, se: 8 }, theme::accent_text());
    let mut loading = false;
    if let Some((url, r)) = &card.image {
        let r = r.translate(off);
        // The banner shares the card's top corners; the side picture takes the small radius.
        let radius = if r.width() > 56.5 { CornerRadius { nw: 8, ne: 0, sw: 0, se: 0 } } else { R_SM };
        match images.get(url) {
            Some(a) => {
                let tex = a.frame(0).0;
                painter.add(egui::epaint::RectShape::filled(r, radius, Color32::WHITE).with_texture(tex.id(), cover_uv(a.size, r.size())));
            }
            None => {
                painter.rect_filled(r, radius, c.sunk);
                loading = true;
            }
        }
    }
    let mut y = card.text_at.y;
    painter.galley(pos2(card.text_at.x, y + (16.0 - card.site.size().y) / 2.0) + off, card.site.clone(), c.muted);
    y += 16.0;
    painter.galley(pos2(card.text_at.x, y + (20.0 - card.title.size().y) / 2.0) + off, card.title.clone(), c.ink);
    y += 20.0;
    if let Some(d) = &card.desc {
        painter.galley(pos2(card.text_at.x, y + (20.0 - d.size().y) / 2.0) + off, d.clone(), c.ink2);
    }
    loading
}

/// The first link in a message that may get a preview, with its state.
pub fn first_link(images: &Images, s: &crate::settings::Settings, parts: &[Part]) -> Option<(String, State)> {
    let url = parts.iter().find_map(|p| match p {
        Part::Link { url, .. } if links::allowed(s, url) => Some(url.clone()),
        _ => None,
    })?;
    let st = images.links.get(&url);
    Some((url, st))
}

impl App {
    /// Shows the card for the link the pointer rests on, after a short pause.
    pub(super) fn link_hover_tick(&mut self, ctx: &egui::Context, now: f64) {
        let seen = self.link_seen.take();
        let s = crate::settings::get();
        let Some((url, r)) = seen.filter(|(u, _)| s.link_previews && s.link_mode == 0 && links::allowed(&s, u)) else {
            self.link_hover = None;
            return;
        };
        let since = match &self.link_hover {
            Some((u, t)) if *u == url => *t,
            _ => {
                self.link_hover = Some((url.clone(), now));
                now
            }
        };
        if now - since < 0.35 {
            ctx.request_repaint_after(std::time::Duration::from_millis(120));
            return;
        }
        let p = match self.images.links.get(&url) {
            State::Ready(p) => p,
            State::Loading => {
                ctx.request_repaint_after(std::time::Duration::from_millis(150));
                return;
            }
            // Say why, so a missing preview is never a mystery.
            State::Failed(why) => Arc::new(Preview { site: links::host(&url), title: "No preview for this link".into(), description: why, image: None }),
        };
        let screen = ctx.content_rect();
        let painter = ctx.layer_painter(egui::LayerId::new(Order::Tooltip, Id::unique("link-card")));
        let mut shown = (*s).clone();
        shown.link_size = shown.link_size.max(1);
        let card = build_card(&painter, &p, &shown, 320.0_f32.min(screen.width() - 16.0));
        let mut pos = pos2(r.left(), r.top() - 8.0 - card.size.y);
        if pos.y < TITLEBAR + CHANNEL_ROW + 8.0 {
            pos.y = r.bottom() + 8.0;
        }
        pos.x = pos.x.clamp(screen.left() + 8.0, (screen.right() - card.size.x - 8.0).max(screen.left() + 8.0));
        painter.add(widgets::shadow().as_shape(Rect::from_min_size(pos, card.size), R_MD));
        if paint_card(&painter, &self.images, pos, &card) {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }
}
