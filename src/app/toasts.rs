//! Toasts: one-line reports that slide down from under the title bar, so they never cover new
//! chat. Up to three, newest on top. Errors and the update toast stay until dismissed.

use super::widgets;
use super::*;

/// What a toast's one key does.
#[derive(Clone, Copy, PartialEq)]
pub enum ToastAction {
    RestartToUpdate,
}

pub struct Toast {
    pub id: u64,
    pub text: String,
    pub icon: Option<&'static str>,
    /// The group's hue for the strip; None uses the strip token.
    pub hue: Option<Hue>,
    pub bad: bool,
    pub action: Option<(&'static str, ToastAction)>,
    pub born: f64,
    /// When it leaves by itself; None stays until dismissed.
    pub until: Option<f64>,
}

const MAX_TOASTS: usize = 3;
const STAY: f64 = 4.0;

impl App {
    pub(super) fn toast(&mut self, ctx: &egui::Context, text: impl Into<String>, bad: bool) {
        self.push_toast(ctx, text.into(), None, None, bad, None);
    }

    pub(super) fn push_toast(
        &mut self,
        ctx: &egui::Context,
        text: String,
        icon: Option<&'static str>,
        hue: Option<Hue>,
        bad: bool,
        action: Option<(&'static str, ToastAction)>,
    ) {
        let now = ctx.input(|i| i.time);
        self.toast_seq += 1;
        let stays = bad || action.is_some();
        self.toasts.push(Toast { id: self.toast_seq, text, icon, hue, bad, action, born: now, until: (!stays).then_some(now + STAY) });
        while self.toasts.len() > MAX_TOASTS {
            // Drop the oldest that would leave anyway; otherwise the oldest.
            let i = self.toasts.iter().position(|t| t.until.is_some()).unwrap_or(0);
            self.toasts.remove(i);
        }
        ctx.request_repaint();
    }

    pub(super) fn toasts(&mut self, ctx: &egui::Context, top: f32) {
        let now = ctx.input(|i| i.time);
        self.toasts.retain(|t| t.until.is_none_or(|u| u > now));
        if self.toasts.is_empty() {
            return;
        }
        let c = p();
        let screen = ctx.content_rect();
        let w = (screen.width() - 32.0).min(520.0);
        let x = screen.center().x - w / 2.0;
        let mut y = top;
        let mut soonest = f64::MAX;
        let mut dismiss: Option<u64> = None;
        let mut act: Option<ToastAction> = None;
        let ids: Vec<u64> = self.toasts.iter().rev().map(|t| t.id).collect();
        for id in ids {
            let Some(t) = self.toasts.iter().find(|t| t.id == id) else {
                continue;
            };
            let age = (now - t.born) as f32;
            let k = if reduce_motion() { 1.0 } else { (age / TOAST_TIME).clamp(0.0, 1.0) };
            // Ease out.
            let k = 1.0 - (1.0 - k) * (1.0 - k);
            if k < 1.0 {
                ctx.request_repaint();
            }
            if let Some(u) = t.until {
                soonest = soonest.min(u - now);
            }
            let h = 56.0;
            let rect = Rect::from_min_size(pos2(x, y - 16.0 * (1.0 - k)), vec2(w, h));
            y += h + 8.0;
            let layer = egui::LayerId::new(Order::Tooltip, Id::unique(("toast", t.id)));
            let painter = ctx.layer_painter(layer);
            let strip = if t.bad { c.red } else { t.hue.map_or(c.strip, |h| h.bright()) };
            let fade = |col: Color32| col.gamma_multiply(k);
            let mut sh = widgets::shadow();
            sh.color = fade(sh.color);
            painter.add(sh.as_shape(rect, R_MD));
            painter.rect_filled(rect, R_MD, fade(c.raised));
            let strip_rect = Rect::from_min_max(pos2(rect.right() - 8.0, rect.top()), rect.max);
            painter.rect_filled(strip_rect, CornerRadius { nw: 0, sw: 0, ne: 8, se: 8 }, fade(strip));
            // Keys from the right: the x, then the action key, 4 apart.
            let x_rect = Rect::from_min_size(pos2(strip_rect.left() - 4.0 - KEY, rect.center().y - KEY / 2.0), vec2(KEY, KEY));
            let mut text_right = x_rect.left() - 4.0;
            let mut action_rect = None;
            if let Some((label, _)) = t.action {
                let g = painter.layout_no_wrap(label.to_string(), head(16.0), c.ink);
                let r = Rect::from_min_size(pos2(x_rect.left() - 4.0 - (g.size().x + 16.0), rect.center().y - KEY / 2.0), vec2(g.size().x + 16.0, KEY));
                text_right = r.left() - 4.0;
                action_rect = Some((r, g));
            }
            let mut tx = rect.left() + 16.0;
            if let Some(icon) = t.icon {
                icons::paint(&painter, icon, pos2(tx + 10.0, rect.center().y), 20.0, fade(t.hue.map_or(c.ink, |h| h.text())));
                tx += 28.0;
            }
            let g = widgets::one_line(&painter, t.text.clone(), head_m(16.0), fade(c.ink), text_right - tx);
            painter.galley(pos2(tx, rect.center().y - g.size().y / 2.0), g, c.ink);
            // Interaction lives on the same layer so it sits over chat.
            let area = egui::Area::new(Id::unique(("toast-keys", t.id))).order(Order::Tooltip).fixed_pos(rect.min).interactable(true);
            let (aid, xid) = (Id::unique(("toast-act", t.id)), Id::unique(("toast-x", t.id)));
            let (has_action, toast_id) = (t.action, t.id);
            area.show(ctx, |ui| {
                ui.set_min_size(rect.size());
                if let (Some((r, g)), Some((_, a))) = (action_rect, has_action) {
                    let resp = ui.interact(r, aid, Sense::click());
                    let ht = hover_t(ctx, aid.with("h"), resp.hovered());
                    ui.painter().rect_filled(r, R_SM, if resp.is_pointer_button_down_on() { c.barp } else { mix(Color32::TRANSPARENT, c.bar, ht) });
                    ui.painter().galley(pos2(r.left() + 8.0, r.center().y - g.size().y / 2.0), g, c.ink);
                    if resp.hovered() {
                        ctx.set_cursor_icon(CursorIcon::PointingHand);
                    }
                    if resp.clicked() {
                        act = Some(a);
                        dismiss = Some(toast_id);
                    }
                }
                if widgets::icon_key(ui, x_rect, xid, "x", 20.0, "Dismiss", widgets::Tone::Quiet).clicked() {
                    dismiss = Some(toast_id);
                }
            });
        }
        if let Some(id) = dismiss {
            self.toasts.retain(|t| t.id != id);
        }
        if let Some(ToastAction::RestartToUpdate) = act {
            self.restart_to_update();
        }
        if soonest < f64::MAX {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(soonest.max(0.016)));
        }
    }

    pub(super) fn restart_to_update(&mut self) {
        if !self.updating {
            self.updating = true;
            let b = self.backend.clone();
            self.spawn(async move { b.install_update().await });
        }
    }
}
