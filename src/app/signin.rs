//! Sign-in: through Moomu, which keeps Twitch, Kick and YouTube signed in for Moomu Chat and
//! Moomu Control. Nothing else to set up.

use super::widgets::{self, Tone};
use super::*;
use crate::ui_events::MoomuState;

impl App {
    pub(super) fn sign_in(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let c = p();
        let moomu = self.moomu.clone();
        let Screen::SignIn { busy, allow } = &mut self.screen else {
            return;
        };
        let allow_url = allow.clone();
        let busy = *busy;
        let mut moomu_in = false;
        let mut moomu_cancel = false;
        let mut allow_now: Option<String> = None;
        let w = (rect.width() - 32.0).min(400.0);
        let inner = Rect::from_min_max(pos2(rect.center().x - w / 2.0, rect.top() + 16.0), pos2(rect.center().x + w / 2.0, rect.bottom() - 32.0));
        ui.scope_builder(UiBuilder::new().max_rect(inner), |ui| {
            egui::ScrollArea::vertical().id_salt("sign-in").auto_shrink([false, false]).show(ui, |ui| {
                ui.set_width(w);
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                ui.add_space(32.0);
                let painter = ui.painter().clone();
                let say = |ui: &mut egui::Ui, text: &str, color: Color32| {
                    let g = widgets::wrapped(&painter, text, theme::text(14.0), color, w, 6);
                    let (r, _) = ui.allocate_exact_size(g.size(), Sense::hover());
                    painter.galley(r.min, g, color);
                };
                let t = widgets::wrapped(&painter, "Sign in to Moomu", head_m(28.0), c.ink, w, 2);
                let (r, _) = ui.allocate_exact_size(vec2(w, t.size().y.max(36.0)), Sense::hover());
                painter.galley(r.min, t, c.ink);
                ui.add_space(8.0);
                say(ui, "Moomu keeps Twitch, Kick and YouTube signed in for Moomu Chat and Moomu Control. Sign in once and both apps are ready.", c.ink2);
                ui.add_space(24.0);
                match (&allow_url, &moomu) {
                    (Some(url), _) => {
                        say(ui, "One step left: allow Moomu on Twitch. Moomu Chat carries on by itself once you do.", c.ink2);
                        ui.add_space(16.0);
                        let (kr, _) = ui.allocate_exact_size(vec2(w, KEY), Sense::hover());
                        if widgets::key_at(ui, kr, Id::unique("allow-twitch"), "Allow on Twitch", Some("ext"), Tone::Primary, true).clicked() {
                            allow_now = Some(url.clone());
                        }
                    }
                    (None, MoomuState::Waiting { code }) => {
                        say(ui, "Approve this code on the Moomu page that opened.", c.ink2);
                        ui.add_space(16.0);
                        let mut f = fmt(mono_m(32.0), c.ink);
                        f.extra_letter_spacing = 1.28;
                        let g = painter.layout_job(LayoutJob::single_section(code.clone(), f));
                        let (r, _) = ui.allocate_exact_size(vec2(w, 40.0), Sense::hover());
                        painter.galley(pos2(r.left(), r.center().y - g.size().y / 2.0), g, c.ink);
                        ui.add_space(16.0);
                        let (kr, _) = ui.allocate_exact_size(vec2(w, KEY), Sense::hover());
                        let cw = widgets::key_width(ui, "Cancel", None);
                        if widgets::key_at(ui, Rect::from_min_size(kr.min, vec2(cw, KEY)), Id::unique("moomu-cancel"), "Cancel", None, Tone::Plain, true).clicked() {
                            moomu_cancel = true;
                        }
                    }
                    (None, MoomuState::On { name, .. }) => {
                        say(ui, &format!("Signed in to Moomu as {name}. Getting your Twitch sign-in from Moomu."), c.ink2);
                    }
                    (None, state) => {
                        if let MoomuState::Failed(why) = state {
                            say(ui, why, c.danger);
                            ui.add_space(16.0);
                        }
                        let (kr, _) = ui.allocate_exact_size(vec2(w, KEY), Sense::hover());
                        if widgets::key_at(ui, kr, Id::unique("moomu-in"), "Sign in with Moomu", None, Tone::Primary, !busy).clicked() {
                            moomu_in = true;
                        }
                    }
                }
                ui.add_space(16.0);
            });
        });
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
    }
}
