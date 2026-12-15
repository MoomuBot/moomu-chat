//! Sign-in: through Moomu, which keeps Kick, Twitch and YouTube signed in for Moomu Chat and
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
        // One centred column, as Moomu Control's sign-in: the mark, a title, what signing in
        // does, where it stands, the one key, and where the sign-in is kept.
        let w = (rect.width() - 48.0).min(320.0);
        let painter = ui.painter().clone();
        let para = |text: &str, font: egui::FontId, color: Color32| widgets::wrapped(&painter, text, font, color, w, 8);
        let title = para("Moomu Chat", notch(26.0), c.ink);
        let lede = para("Read, reply and moderate across Kick, Twitch and YouTube in one window.", theme::text(14.0), c.muted);
        enum Step {
            Allow(String),
            Code(String),
            Done(String),
            Key(Option<String>),
        }
        let step = match (&allow_url, &moomu) {
            (Some(url), _) => Step::Allow(url.clone()),
            (None, MoomuState::Waiting { code }) => Step::Code(code.clone()),
            (None, MoomuState::On { name, .. }) => Step::Done(name.clone()),
            (None, MoomuState::Failed(why)) => Step::Key(Some(why.clone())),
            (None, _) => Step::Key(None),
        };
        let line = match &step {
            Step::Allow(_) => Some(para("Approve access on Twitch to finish signing in.", theme::text(14.0), c.ink)),
            Step::Code(_) => Some(para("Approve this code in your browser. If the page didn’t open, go to moomu.live/device.", theme::text(14.0), c.ink)),
            Step::Done(name) => Some(para(&format!("Loading {name}’s channels…"), theme::text(14.0), c.ink)),
            Step::Key(Some(why)) => Some(para(why, theme::text(14.0), c.danger)),
            Step::Key(None) => None,
        };
        let foot = para("You can use the same account as Moomu Control.", theme::text(13.0), c.muted);
        let gap = 16.0;
        let code_h = if matches!(step, Step::Code(_)) { 40.0 + gap } else { 0.0 };
        let key_h = if matches!(step, Step::Done(_)) { 0.0 } else { KEY + gap };
        let h = 40.0 + 24.0 + title.size().y + 8.0 + lede.size().y + 24.0 + line.as_ref().map_or(0.0, |g| g.size().y + gap) + code_h + key_h + foot.size().y;
        let x = rect.center().x - w / 2.0;
        let mut y = (rect.center().y - h / 2.0).max(rect.top() + 16.0);
        icons::paint(&painter, "snout", pos2(x + 22.0, y + 20.0), 44.0, theme::accent_text());
        y += 40.0 + 24.0;
        let mut put = |g: std::sync::Arc<egui::Galley>, after: f32| {
            let gh = g.size().y;
            painter.galley(pos2(x, y), g, c.ink);
            y += gh + after;
        };
        put(title, 8.0);
        put(lede, 24.0);
        if let Some(g) = line {
            put(g, gap);
        }
        match &step {
            Step::Allow(url) => {
                if widgets::key_at(
                    ui,
                    Rect::from_min_size(pos2(x, y), vec2(w, KEY)),
                    Id::unique("allow-twitch"),
                    "Allow on Twitch",
                    Some("ext"),
                    Tone::Primary,
                    true,
                )
                .clicked()
                {
                    allow_now = Some(url.clone());
                }
                y += KEY + gap;
            }
            Step::Code(code) => {
                let mut f = fmt(mono_m(if w < 280.0 { 22.0 } else { 26.0 }), c.ink);
                f.extra_letter_spacing = 1.28;
                let g = painter.layout_job(LayoutJob::single_section(code.clone(), f));
                painter.galley(pos2(x, y + 20.0 - g.size().y / 2.0), g, c.ink);
                let copy = Rect::from_min_size(pos2(x + w - KEY, y + 2.0), vec2(KEY, KEY));
                if widgets::icon_key(ui, copy, Id::unique("copy-code"), "copy", 16.0, "Copy code", Tone::Quiet).clicked() {
                    ui.ctx().copy_text(code.clone());
                }
                y += 40.0 + gap;
                if widgets::key_at(ui, Rect::from_min_size(pos2(x, y), vec2(w, KEY)), Id::unique("moomu-cancel"), "Cancel", None, Tone::Plain, true).clicked() {
                    moomu_cancel = true;
                }
                y += KEY + gap;
            }
            Step::Done(_) => {}
            Step::Key(_) => {
                let label = if busy {
                    "Opening browser…"
                } else if matches!(step, Step::Key(Some(_))) {
                    "Try again"
                } else {
                    "Sign in with Moomu"
                };
                if widgets::key_at(ui, Rect::from_min_size(pos2(x, y), vec2(w, KEY)), Id::unique("moomu-in"), label, None, Tone::Primary, !busy).clicked() {
                    moomu_in = true;
                }
                y += KEY + gap;
            }
        }
        painter.galley(pos2(x, y), foot, c.muted);
        if moomu_in {
            self.screen = Screen::SignIn { busy: true, allow: None };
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
