//! The title bar (leaf, wordmark, window keys) and the channel row under it.

use super::widgets::{self, Tone};
use super::*;

impl App {
    /// Minimise, maximise and close: 44 point keys with 16 point glyphs, no fill until hovered.
    /// Close hovers to ink with a paper glyph.
    fn win_key(&self, ui: &mut egui::Ui, rect: Rect, icon: &str, close: bool, tip: &str) -> Response {
        let c = p();
        let id = Id::unique(("win-key", icon));
        let resp = ui.interact(rect, id, Sense::click());
        let t = hover_t(ui.ctx(), id.with("h"), resp.hovered());
        let pressed = resp.is_pointer_button_down_on();
        let (fill, ink) = if close {
            (mix(Color32::TRANSPARENT, c.ink, t), mix(c.ink2, c.paper, t))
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
        let c = p();
        let painter = ui.painter().clone();
        let drag = ui.interact(rect, Id::unique("titlebar"), Sense::click_and_drag());
        if drag.double_clicked() {
            let max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
            ctx.send_viewport_cmd(ViewportCommand::Maximized(!max));
        } else if drag.drag_started_by(egui::PointerButton::Primary) {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }
        let cy = rect.center().y;
        let mut x = rect.left() + 16.0;
        icons::paint_leaf(&painter, Rect::from_min_size(pos2(x, cy - 11.0), vec2(15.0, 22.0)));
        x += 15.0 + 8.0;
        let word = painter.layout_no_wrap("Sylva".into(), notch(19.0), c.ink);
        painter.galley(pos2(x, cy - word.size().y / 2.0), word.clone(), c.ink);
        x += word.size().x + 8.0;
        let app = painter.layout_no_wrap("Chat".into(), head(14.0), c.muted);
        // Sit "Chat" on the wordmark's baseline.
        painter.galley(pos2(x, cy - word.size().y / 2.0 + (word.size().y - app.size().y) * 0.62), app, c.muted);

        let key = |i: f32| Rect::from_min_size(pos2(rect.right() - KEY * (i + 1.0), rect.top() + (rect.height() - KEY) / 2.0), vec2(KEY, KEY));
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
    }

    /// The chat tabs on the left; Keep on top and Settings on the right.
    pub(super) fn channel_row(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let ctx = ui.ctx().clone();
        let painter = ui.painter().clone();
        let cy = rect.center().y;
        // Keys from the right, 8 in from the edge.
        let cog = Rect::from_min_size(pos2(rect.right() - 8.0 - KEY, cy - KEY / 2.0), vec2(KEY, KEY));
        let pin = cog.translate(vec2(-KEY, 0.0));
        let label = if self.update.is_some() { "Settings, update ready" } else { "Settings" };
        if widgets::icon_key(
            ui,
            cog,
            Id::unique("settings-key"),
            "cog",
            20.0,
            label,
            if self.settings_open.is_some() { Tone::Toggle(true) } else { Tone::Quiet },
        )
        .clicked()
        {
            self.toggle_settings();
        }
        if self.update.is_some() {
            painter.circle_filled(pos2(cog.right() - 8.0 - 4.0, cog.top() + 8.0 + 4.0), 4.0, Hue::Moss.text());
        }
        let pin_tip = if self.pinned { "Stop keeping on top" } else { "Keep on top" };
        let pin_tone = if self.pinned { Tone::Toggle(true) } else { Tone::Quiet };
        if widgets::icon_key(ui, pin, Id::unique("pin-key"), "pin", 20.0, pin_tip, pin_tone).clicked() {
            self.pinned = !self.pinned;
            let level = if self.pinned { egui::WindowLevel::AlwaysOnTop } else { egui::WindowLevel::Normal };
            ctx.send_viewport_cmd(ViewportCommand::WindowLevel(level));
        }
        if self.me.is_some() {
            self.channel_tabs(ui, rect, pin.left());
        }
    }
}
