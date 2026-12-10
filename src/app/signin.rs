//! Sign-in: through Moomu, which keeps Twitch and Kick signed in for good, or with your own
//! Twitch app's Client ID and a code to enter on Twitch while Moomu Chat waits.

use super::widgets::{self, Tone};
use super::*;
use crate::ui_events::MoomuState;

const STEPS: [&str; 3] = [
    "Open dev.twitch.tv/console/apps and register an application.",
    "Set Client Type to Public. For the redirect URL, use http://localhost.",
    "Paste the Client ID below.",
];

impl App {
    pub(super) fn sign_in(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let c = p();
        let moomu = self.moomu.clone();
        let Screen::SignIn { client_id, prefilled, code, busy, allow } = &mut self.screen else {
            return;
        };
        let allow_url = allow.clone();
        let mut moomu_in = false;
        let mut moomu_cancel = false;
        let mut allow_now: Option<String> = None;
        let w = (rect.width() - 32.0).min(400.0);
        let inner = Rect::from_min_max(pos2(rect.center().x - w / 2.0, rect.top() + 16.0), pos2(rect.center().x + w / 2.0, rect.bottom() - 32.0));
        let mut start: Option<String> = None;
        let mut cancel = false;
        let mut open_url: Option<String> = None;
        let mut copied = false;
        ui.scope_builder(UiBuilder::new().max_rect(inner), |ui| {
            egui::ScrollArea::vertical().id_salt("sign-in").auto_shrink([false, false]).show(ui, |ui| {
                ui.set_width(w);
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                ui.add_space(16.0);
                let painter = ui.painter().clone();
                let t = widgets::wrapped(&painter, "Sign in to Twitch", head_m(28.0), c.ink, w, 2);
                let (r, _) = ui.allocate_exact_size(vec2(w, t.size().y.max(36.0)), Sense::hover());
                painter.galley(r.min, t, c.ink);
                ui.add_space(8.0);
                let lede = widgets::wrapped(
                    &painter,
                    "Moomu Chat reads your chat, sends messages as you, and deletes, times out and bans for you.",
                    theme::text(14.0),
                    c.ink2,
                    w,
                    6,
                );
                let (r, _) = ui.allocate_exact_size(lede.size(), Sense::hover());
                painter.galley(r.min, lede, c.ink2);
                ui.add_space(24.0);
                // Through Moomu: one sign-in that Moomu Chat and Moomu Control share, renewed by Moomu.
                let say = |ui: &mut egui::Ui, text: &str, color: Color32| {
                    let g = widgets::wrapped(&painter, text, theme::text(14.0), color, w, 6);
                    let (r, _) = ui.allocate_exact_size(g.size(), Sense::hover());
                    painter.galley(r.min, g, color);
                };
                let (r, _) = ui.allocate_exact_size(vec2(w, 20.0), Sense::hover());
                painter.text(pos2(r.left(), r.center().y), Align2::LEFT_CENTER, "With Moomu", text_m(14.0), c.ink);
                ui.add_space(8.0);
                match (&allow_url, &moomu) {
                    (Some(url), _) => {
                        say(ui, "One step left: allow Moomu on Twitch. Moomu Chat carries on by itself once you do, and stays signed in for good.", c.ink2);
                        ui.add_space(16.0);
                        let (kr, _) = ui.allocate_exact_size(vec2(w, KEY), Sense::hover());
                        if widgets::key_at(ui, kr, Id::unique("allow-twitch"), "Allow on Twitch", Some("ext"), Tone::Primary, true).clicked() {
                            allow_now = Some(url.clone());
                        }
                    }
                    (None, MoomuState::Waiting { code }) => {
                        say(ui, "Approve this code on the Moomu page that opened. Twitch asks once to allow Moomu right after.", c.ink2);
                        ui.add_space(8.0);
                        let mut f = fmt(mono_m(32.0), c.ink);
                        f.extra_letter_spacing = 1.28;
                        let g = painter.layout_job(LayoutJob::single_section(code.clone(), f));
                        let (r, _) = ui.allocate_exact_size(vec2(w, 40.0), Sense::hover());
                        painter.galley(pos2(r.left(), r.center().y - g.size().y / 2.0), g, c.ink);
                        ui.add_space(8.0);
                        if widgets::link(ui, "Cancel").clicked() {
                            moomu_cancel = true;
                        }
                    }
                    (None, MoomuState::On { name, .. }) => {
                        say(ui, &format!("Signed in to Moomu as {name}. Getting your Twitch sign-in from Moomu."), c.ink2);
                    }
                    (None, state) => {
                        if let MoomuState::Failed(why) = state {
                            say(ui, why, c.danger);
                            ui.add_space(8.0);
                        }
                        say(ui, "Sign in once, and Moomu keeps Twitch and Kick signed in for Moomu Chat and Moomu Control. No Twitch app of your own needed.", c.ink2);
                        ui.add_space(16.0);
                        let (kr, _) = ui.allocate_exact_size(vec2(w, KEY), Sense::hover());
                        if widgets::key_at(ui, kr, Id::unique("moomu-in"), "Sign in with Moomu", None, Tone::Primary, !*busy).clicked() {
                            moomu_in = true;
                        }
                    }
                }
                ui.add_space(32.0);
                painter.hline(inner.x_range(), ui.cursor().top(), Stroke::new(1.0, c.line));
                ui.add_space(24.0);
                let (r, _) = ui.allocate_exact_size(vec2(w, 20.0), Sense::hover());
                painter.text(pos2(r.left(), r.center().y), Align2::LEFT_CENTER, "Or with your own Twitch app", text_m(14.0), c.ink);
                ui.add_space(8.0);
                say(ui, "Twitch can sign this way out every so often, and only Moomu Chat uses it.", c.muted);
                ui.add_space(16.0);
                if *prefilled {
                    let g = widgets::wrapped(&painter, "Moomu Control's Client ID is filled in. Keep it, or paste another.", theme::text(13.0), c.muted, w, 4);
                    let (r, _) = ui.allocate_exact_size(g.size(), Sense::hover());
                    painter.galley(r.min, g, c.muted);
                    ui.add_space(16.0);
                } else if client_id.trim().is_empty() && code.is_none() {
                    let (r, _) = ui.allocate_exact_size(vec2(w, 20.0), Sense::hover());
                    painter.text(pos2(r.left(), r.center().y), Align2::LEFT_CENTER, "You need a Twitch app first", text_m(14.0), c.ink);
                    ui.add_space(8.0);
                    for (i, s) in STEPS.iter().enumerate() {
                        let g = widgets::wrapped(&painter, *s, theme::text(14.0), c.ink2, w - 40.0, 4);
                        let h = (g.size().y).max(24.0) + 24.0;
                        let (r, resp) = ui.allocate_exact_size(vec2(w, h), if i == 0 { Sense::click() } else { Sense::hover() });
                        painter.hline(r.x_range(), r.top(), Stroke::new(1.0, c.line));
                        let sq = Rect::from_min_size(pos2(r.left(), r.top() + 12.0), vec2(24.0, 24.0));
                        painter.rect_filled(sq, R_SM, c.bar);
                        painter.text(sq.center(), Align2::CENTER_CENTER, (i + 1).to_string(), mono_m(12.0), c.ink);
                        painter.galley(pos2(sq.right() + 16.0, r.top() + 12.0 + (24.0 - g.size().y.min(24.0)) / 2.0), g, c.ink2);
                        if i == 0 {
                            if resp.hovered() {
                                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                            }
                            if resp.clicked() {
                                open_url = Some("https://dev.twitch.tv/console/apps".into());
                            }
                        }
                    }
                    ui.add_space(16.0);
                }
                // The Client ID.
                let (r, _) = ui.allocate_exact_size(vec2(w, 20.0), Sense::hover());
                painter.text(pos2(r.left(), r.center().y), Align2::LEFT_CENTER, "Client ID", text_m(14.0), c.ink);
                ui.add_space(8.0);
                let (fr, _) = ui.allocate_exact_size(vec2(w, KEY), Sense::hover());
                let field = widgets::field_at(ui, fr, Id::unique("client-id"), client_id, "a1b2c3d4\u{2026}", mono(16.0), !*busy, false);
                let enter = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                ui.add_space(24.0);
                let (kr, _) = ui.allocate_exact_size(vec2(w, KEY), Sense::hover());
                let ready = !*busy && !client_id.trim().is_empty();
                if (widgets::key_at(ui, kr, Id::unique("continue"), "Continue on Twitch", None, Tone::Plain, ready).clicked() || (enter && ready)) && ready {
                    *busy = true;
                    start = Some(client_id.trim().to_string());
                }
                if let Some(dc) = code.as_ref() {
                    ui.add_space(32.0);
                    let g = widgets::wrapped(&painter, "Enter this code on the Twitch page that opened.", theme::text(14.0), c.ink2, w, 3);
                    let (r, _) = ui.allocate_exact_size(g.size(), Sense::hover());
                    painter.galley(r.min, g, c.ink2);
                    ui.add_space(8.0);
                    let mut f = fmt(mono_m(32.0), c.ink);
                    f.extra_letter_spacing = 1.28;
                    let job = LayoutJob::single_section(dc.user_code.clone(), f);
                    let g = painter.layout_job(job);
                    let (r, _) = ui.allocate_exact_size(vec2(w, 40.0), Sense::hover());
                    painter.galley(pos2(r.left(), r.center().y - g.size().y / 2.0), g, c.ink);
                    ui.add_space(8.0);
                    let cw = widgets::key_width(ui, "Copy code", Some("copy"));
                    let (r, _) = ui.allocate_exact_size(vec2(w, KEY), Sense::hover());
                    if widgets::key_at(ui, Rect::from_min_size(r.min, vec2(cw, KEY)), Id::unique("copy-code"), "Copy code", Some("copy"), Tone::Plain, true)
                        .clicked()
                    {
                        ui.ctx().copy_text(dc.user_code.clone());
                        copied = true;
                    }
                    ui.add_space(16.0);
                    let g = painter.layout_no_wrap("Waiting for you to approve.".into(), theme::text(14.0), c.ink2);
                    let (r, _) = ui.allocate_exact_size(vec2(w, 20.0), Sense::hover());
                    painter.galley(pos2(r.left(), r.center().y - g.size().y / 2.0), g, c.ink2);
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 16.0;
                        if widgets::link(ui, "Open the page again").clicked() {
                            open_url = Some(dc.verification_uri.clone());
                        }
                        if widgets::link(ui, "Cancel").clicked() {
                            cancel = true;
                        }
                    });
                }
                ui.add_space(16.0);
            });
        });
        if let Some(url) = open_url {
            let _ = open::that_detached(url);
        }
        if moomu_in {
            let b = self.backend.clone();
            self.rt.spawn(async move { b.moomu_sign_in().await });
        }
        if moomu_cancel {
            let b = self.backend.clone();
            self.rt.spawn(async move { b.cancel_moomu_sign_in().await });
        }
        if let Some(url) = allow_now {
            let b = self.backend.clone();
            self.rt.spawn(async move { b.allow_on_twitch(url).await });
        }
        if cancel {
            *code = None;
            *busy = false;
            let b = self.backend.clone();
            self.rt.spawn(async move { b.cancel_sign_in().await });
        }
        if copied {
            let ctx = ui.ctx().clone();
            self.report(&ctx, "Code copied", false);
        }
        if let Some(id) = start {
            self.saved_client_id = id.clone();
            let b = self.backend.clone();
            self.rt.spawn(async move { b.sign_in(id).await });
        }
    }
}
