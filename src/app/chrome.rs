//! The title bar (mark, wordmark, window keys) and the channel row under it.

use super::widgets::{self, Tone};
use super::*;

/// Align the product name with the lower-case wordmark, below the horns.
pub(super) fn brand(painter: &egui::Painter, left: f32, cy: f32, name: &str) {
    let c = p();
    let right = icons::paint_logo(painter, left, cy, 15.0, c.ink);
    painter.text(pos2(right + 8.0, cy + 1.0), Align2::LEFT_CENTER, name, text_m(13.0), c.muted);
}

impl App {
    fn win_key(&self, ui: &mut egui::Ui, rect: Rect, icon: &str, close: bool, tip: &str) -> Response {
        let c = p();
        let id = Id::unique(("win-key", icon));
        let resp = ui.interact(rect, id, Sense::click());
        let t = hover_t(ui.ctx(), id.with("h"), resp.hovered() || resp.has_focus());
        let pressed = resp.is_pointer_button_down_on();
        let (fill, ink) = if close {
            (mix(Color32::TRANSPARENT, c.red, t), mix(c.muted, Color32::WHITE, t))
        } else {
            (if pressed { c.barp } else { mix(Color32::TRANSPARENT, c.bar, t) }, c.ink2)
        };
        ui.painter().rect_filled(rect, 0.0, fill);
        icons::paint(ui.painter(), icon, rect.center(), 16.0, ink);
        widgets::tip(ui.ctx(), &resp, tip);
        resp
    }

    pub(super) fn titlebar(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let ctx = ui.ctx().clone();
        let painter = ui.painter().clone();
        const WINDOW_KEY: f32 = 40.0;
        let tools = if self.me.is_some() { 2.0 } else { 1.0 };
        let bell_rect = Rect::from_center_size(pos2(rect.right() - 3.0 * WINDOW_KEY - 4.0 - KEY * (tools - 0.5), rect.center().y), vec2(34.0, 34.0));
        let drag_area = Rect::from_min_max(rect.min, pos2(bell_rect.left(), rect.bottom()));
        let drag = ui.interact(drag_area, Id::unique("titlebar"), Sense::click_and_drag());
        if drag.double_clicked() {
            let max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
            ctx.send_viewport_cmd(ViewportCommand::Maximized(!max));
        } else if drag.drag_started_by(egui::PointerButton::Primary) {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }
        // While the status line has something to say it takes the place of the logo and the app
        // name, so it has room in a narrow window.
        let speaking = self.speaking(&ctx);
        if !speaking {
            // The full lockup takes 140 pt plus breathing room before the bell.
            if drag_area.width() >= 104.0 {
                let label = if drag_area.width() >= 141.0 { "Chat" } else { "" };
                brand(&painter, rect.left() + 16.0, rect.center().y, label);
            } else {
                icons::paint(&painter, "snout", pos2(rect.left() + 25.0, rect.center().y), 18.0, p().ink);
                painter.text(pos2(rect.left() + 41.0, rect.center().y), Align2::LEFT_CENTER, "Chat", text_m(13.0), p().muted);
            }
        }

        let key = |i: f32| Rect::from_min_size(pos2(rect.right() - WINDOW_KEY * (i + 1.0), rect.top()), vec2(WINDOW_KEY, rect.height()));
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        if self.win_key(ui, key(0.0), "win-close", true, "Close").clicked() {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
        if self.win_key(ui, key(1.0), if maximized { "win-restore" } else { "win-max" }, false, if maximized { "Restore" } else { "Maximize" }).clicked() {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
        }
        if self.win_key(ui, key(2.0), "win-min", false, "Minimize").clicked() {
            ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
        }
        // The bell and the status line: the one place the app speaks up (see notices.rs).
        let bell = bell_rect;
        if self.me.is_some() {
            let cog = bell.translate(vec2(KEY, 0.0));
            let tone = if self.settings_open.is_some() { Tone::Toggle(true) } else { Tone::Quiet };
            if widgets::icon_key(ui, cog, Id::unique("settings-key"), "cog", 16.0, "Settings (Ctrl+,)", tone).clicked()
                || ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Comma))
            {
                self.toggle_settings();
            }
        }
        self.bell(ui, bell);
        self.status_line(&ctx, &painter, rect.left() + 16.0, bell.left() - 8.0, rect.center().y);
        self.notices_panel(&ctx, bell);
    }

    /// Tabs and chat-specific actions.
    pub(super) fn channel_row(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let ctx = ui.ctx().clone();
        let cy = rect.center().y;
        ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, p().line));
        // Keys from the right, 8 in from the edge.
        let pin = Rect::from_min_size(pos2(rect.right() - 8.0 - KEY, cy - KEY / 2.0), vec2(KEY, KEY));
        let pin_tip = if self.pinned { "Stop keeping on top" } else { "Keep on top" };
        let pin_tone = if self.pinned { Tone::Toggle(true) } else { Tone::Quiet };
        if widgets::icon_key(ui, pin, Id::unique("pin-key"), "pin", 17.0, pin_tip, pin_tone).clicked() {
            self.pinned = !self.pinned;
            let level = if self.pinned { egui::WindowLevel::AlwaysOnTop } else { egui::WindowLevel::Normal };
            ctx.send_viewport_cmd(ViewportCommand::WindowLevel(level));
        }
        if self.me.is_some() {
            self.channel_tabs(ui, rect, pin.left());
        }
    }
}
