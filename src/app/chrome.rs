//! The title bar (mark, wordmark, window keys) and the channel row under it.

use super::widgets::{self, Tone};
use super::*;

/// The logo (Snout mark and moomu wordmark, both in ink) at 19 point type, then `name` in muted on
/// the same baseline: the left of every title bar. The logo sits centred on `cy` by its mark.
/// Returns where the name ends.
pub(super) fn brand(painter: &egui::Painter, left: f32, cy: f32, name: &str) {
    let c = p();
    let size = 19.0;
    let baseline = (cy + icons::LOGO_TOP * size / 1000.0 / 2.0).round();
    let right = icons::paint_logo(painter, left, baseline, size, c.ink);
    let g = painter.layout_no_wrap(name.to_string(), head(14.0), c.muted);
    let first = g.rows.first().map_or(g.size().y * 0.8, |r| r.pos.y + r.row.glyphs.first().map_or(g.size().y * 0.8, |gl| gl.pos.y));
    painter.galley(pos2(right + 8.0, baseline - first), g, c.muted);
}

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
        let painter = ui.painter().clone();
        let drag = ui.interact(rect, Id::unique("titlebar"), Sense::click_and_drag());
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
            let label = if rect.width() - 4.0 * KEY - 8.0 >= 152.0 { "Chat" } else { "" };
            brand(&painter, rect.left() + 16.0, rect.center().y, label);
        }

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
        // The bell and the status line: the one place the app speaks up (see notices.rs).
        let bell = key(3.0).translate(vec2(-8.0, 0.0));
        self.bell(ui, bell);
        self.status_line(&ctx, &painter, rect.left() + 16.0, bell.left() - 8.0, rect.center().y);
        self.notices_panel(&ctx, bell);
    }

    /// The chat tabs on the left; Keep on top and Settings on the right.
    pub(super) fn channel_row(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let ctx = ui.ctx().clone();
        let cy = rect.center().y;
        // Keys from the right, 8 in from the edge.
        let cog = Rect::from_min_size(pos2(rect.right() - 8.0 - KEY, cy - KEY / 2.0), vec2(KEY, KEY));
        let pin = cog.translate(vec2(-KEY, 0.0));
        let label = "Settings";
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
