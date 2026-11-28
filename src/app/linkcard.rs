//! Link previews: one card layout, drawn under a message or in a hover card.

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

fn wrapped(painter: &egui::Painter, text: &str, font: egui::FontId, color: Color32, width: f32, rows: usize) -> Arc<Galley> {
    let mut job = LayoutJob::single_section(text.to_string(), fmt(font, color));
    job.wrap.max_width = width;
    job.wrap.max_rows = rows;
    job.wrap.break_anywhere = true;
    painter.layout_job(job)
}

pub fn build_card(painter: &egui::Painter, p: &Preview, s: &crate::settings::Settings, max_w: f32) -> CardLayout {
    const PAD: f32 = 10.0;
    let size = s.link_size.min(2);
    let w = max_w.min([340.0, 400.0, 440.0][size as usize]).max(160.0);
    let show_image = s.link_image && size > 0 && p.image.is_some();
    let show_desc = s.link_description && size > 0 && !p.description.is_empty();
    let banner = size == 2 && show_image;
    let side = if show_image && !banner { 64.0 } else { 0.0 };
    let text_w = w - 2.0 * PAD - if side > 0.0 { side + PAD } else { 0.0 };
    let site = painter.layout_no_wrap(p.site.clone(), regular(11.5), FAINT);
    let title = wrapped(painter, &p.title, semibold(13.0), TEXT, text_w, if size == 0 { 1 } else { 2 });
    let desc = show_desc.then(|| wrapped(painter, &p.description, regular(12.0), MUTED, text_w, if size == 2 { 3 } else { 2 }));
    let text_h = site.size().y + 2.0 + title.size().y + desc.as_ref().map_or(0.0, |d| 3.0 + d.size().y);
    let mut image = None;
    let mut top = PAD;
    if banner {
        let h = ((w - 2.0 * PAD) * 0.5).min(180.0);
        image = p.image.clone().map(|u| (u, Rect::from_min_size(pos2(PAD, PAD), vec2(w - 2.0 * PAD, h))));
        top += h + PAD;
    }
    let (text_x, content_h) = if side > 0.0 {
        image = p.image.clone().map(|u| (u, Rect::from_min_size(pos2(PAD, PAD), vec2(side, side))));
        (PAD + side + PAD, text_h.max(side))
    } else {
        (PAD, text_h)
    };
    CardLayout { size: vec2(w, top + content_h + PAD), site, title, desc, text_at: pos2(text_x, top), image }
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
pub fn paint_card(painter: &egui::Painter, images: &Images, at: Pos2, c: &CardLayout, fill: Color32) -> bool {
    let off = at.to_vec2();
    painter.rect_filled(Rect::from_min_size(at, c.size), R_ITEM, fill);
    let mut loading = false;
    if let Some((url, r)) = &c.image {
        let r = r.translate(off);
        match images.get(url) {
            Some(a) => {
                let tex = a.frame(0).0;
                painter.add(egui::epaint::RectShape::filled(r, CornerRadius::same(6), Color32::WHITE).with_texture(tex.id(), cover_uv(a.size, r.size())));
            }
            None => {
                painter.rect_filled(r, CornerRadius::same(6), SURFACE_3);
                loading = true;
            }
        }
    }
    let mut y = c.text_at.y;
    painter.galley(pos2(c.text_at.x, y) + off, c.site.clone(), FAINT);
    y += c.site.size().y + 2.0;
    painter.galley(pos2(c.text_at.x, y) + off, c.title.clone(), TEXT);
    y += c.title.size().y + 3.0;
    if let Some(d) = &c.desc {
        painter.galley(pos2(c.text_at.x, y) + off, d.clone(), MUTED);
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
        let card = build_card(&painter, &p, &shown, screen.width() - 16.0);
        let mut pos = pos2(r.left(), r.top() - 8.0 - card.size.y);
        if pos.y < TITLEBAR + 4.0 {
            pos.y = r.bottom() + 8.0;
        }
        pos.x = pos.x.clamp(screen.left() + 8.0, (screen.right() - card.size.x - 8.0).max(screen.left() + 8.0));
        painter.add(shadow().as_shape(Rect::from_min_size(pos, card.size), R_ITEM));
        if paint_card(&painter, &self.images, pos, &card, SURFACE_2) {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }
}

use eframe::egui::Galley;
