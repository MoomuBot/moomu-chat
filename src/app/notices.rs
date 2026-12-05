//! How Moomu Chat tells you things. Nothing floats over chat and nothing moves it: everything
//! lives in the title bar.
//!
//! * The status line: one quiet line in place of the logo and the app's name for what just happened ("Copied",
//!   "Timed out viewer"), gone after a few seconds. An error shows there in red for a moment.
//! * The bell: what needs you, or waits for you, stays in its list until you act on it or it
//!   stops being true. A dot on the bell says something in it is new: red when it needs you,
//!   the accent for news such as an update. Opening the list marks news as seen; what needs you keeps
//!   its dot until it is fixed or cleared.

use super::widgets;
use super::*;

/// What a notice's one key does.
#[derive(Clone, Copy, PartialEq)]
pub enum NoticeAction {
    RestartToUpdate,
    OpenSettings,
}

/// Whether a notice needs you, or only waits for you.
#[derive(Clone, Copy, PartialEq)]
pub enum Weight {
    NeedsYou,
    News,
}

pub struct Notice {
    /// The same key again replaces the notice instead of adding one.
    pub key: String,
    pub text: String,
    pub weight: Weight,
    pub action: Option<(&'static str, NoticeAction)>,
    /// When it came, as the clock showed it.
    pub at: String,
    pub unread: bool,
}

struct Status {
    text: String,
    bad: bool,
    until: f64,
}

#[derive(Default)]
pub struct Notices {
    list: Vec<Notice>,
    status: Option<Status>,
    pub open: bool,
    /// The demo opened the list once (MOOMU_CHAT_DEMO_NOTICES=open).
    demo_opened: bool,
}

/// How long the status line keeps a line, and an error.
const SAY: f64 = 3.0;
const SAY_BAD: f64 = 6.0;
/// The most notices kept; the oldest go first.
const KEEP: usize = 30;
const PANEL_W: f32 = 360.0;

fn clock() -> String {
    chrono::Local::now().format("%-I:%M %p").to_string()
}

impl Notices {
    /// Red while anything in the list needs you; the accent while only news is new.
    fn dot(&self) -> Option<Color32> {
        if self.list.iter().any(|n| n.weight == Weight::NeedsYou) {
            Some(p().danger)
        } else if self.list.iter().any(|n| n.unread) {
            Some(Hue::Accent.text())
        } else {
            None
        }
    }
}

impl App {
    /// A passing line in the title bar. `bad` lines are red there and also wait in the bell.
    pub(super) fn report(&mut self, ctx: &egui::Context, text: impl Into<String>, bad: bool) {
        let text = text.into();
        if bad {
            self.post_notice(format!("err:{text}"), text.clone(), Weight::NeedsYou, None);
        }
        self.say(ctx, text, bad);
    }

    pub(super) fn say(&mut self, ctx: &egui::Context, text: String, bad: bool) {
        let now = ctx.input(|i| i.time);
        self.notices.status = Some(Status { text, bad, until: now + if bad { SAY_BAD } else { SAY } });
        ctx.request_repaint();
    }

    /// Puts a notice in the bell's list, or replaces the one with the same key.
    pub(super) fn post_notice(&mut self, key: impl Into<String>, text: impl Into<String>, weight: Weight, action: Option<(&'static str, NoticeAction)>) {
        let (key, text) = (key.into(), text.into());
        let list = &mut self.notices.list;
        if let Some(n) = list.iter_mut().find(|n| n.key == key) {
            if n.text != text {
                n.unread = true;
                n.at = clock();
            }
            n.text = text;
            n.weight = weight;
            n.action = action;
            return;
        }
        list.push(Notice { key, text, weight, action, at: clock(), unread: true });
        while list.len() > KEEP {
            list.remove(0);
        }
    }

    /// Takes a notice out, once what it said is no longer true.
    pub(super) fn drop_notice(&mut self, key: &str) {
        self.notices.list.retain(|n| n.key != key);
        if self.notices.list.is_empty() {
            self.notices.open = false;
        }
    }

    /// Whether the status line has something up now.
    pub(super) fn speaking(&self, ctx: &egui::Context) -> bool {
        let now = ctx.input(|i| i.time);
        self.notices.status.as_ref().is_some_and(|s| s.until > now)
    }

    /// The status line, from `left` up to `right` on `cy`, cut short with an ellipsis when it
    /// doesn't fit.
    pub(super) fn status_line(&mut self, ctx: &egui::Context, painter: &egui::Painter, left: f32, right: f32, cy: f32) {
        let now = ctx.input(|i| i.time);
        let Some(s) = &self.notices.status else {
            return;
        };
        if s.until <= now {
            self.notices.status = None;
            return;
        }
        ctx.request_repaint_after(std::time::Duration::from_secs_f64((s.until - now).min(0.25)));
        let width = right - left;
        if width < 48.0 {
            return;
        }
        let c = p();
        // Fades in its last half second, unless motion is reduced.
        let k = if reduce_motion() { 1.0 } else { ((s.until - now) / 0.5).clamp(0.0, 1.0) as f32 };
        let color = if s.bad { c.danger } else { c.muted }.gamma_multiply(k);
        let g = widgets::one_line(painter, s.text.clone(), text(14.0), color, width);
        painter.galley(pos2(left, cy - g.size().y / 2.0), g, color);
    }

    /// The bell key, with its dot.
    pub(super) fn bell(&mut self, ui: &mut egui::Ui, rect: Rect) {
        if !self.notices.list.is_empty() && !self.notices.demo_opened && std::env::var("MOOMU_CHAT_DEMO_NOTICES").is_ok_and(|v| v == "open") {
            self.notices.demo_opened = true;
            self.notices.open = true;
        }
        let n = self.notices.list.len();
        let tip = match n {
            0 => "Notices".to_string(),
            1 => "1 notice".to_string(),
            n => format!("{n} notices"),
        };
        let tone = if self.notices.open { Tone::Toggle(true) } else { Tone::Quiet };
        if widgets::icon_key(ui, rect, Id::unique("bell-key"), "bell", 20.0, &tip, tone).clicked() {
            self.notices.open = !self.notices.open;
        }
        if let Some(dot) = self.notices.dot() {
            ui.painter().circle_filled(pos2(rect.right() - 12.0, rect.top() + 12.0), 4.0, dot);
        }
    }

    /// The bell's list, under the bell. Closes on Escape or a click outside it.
    pub(super) fn notices_panel(&mut self, ctx: &egui::Context, bell: Rect) {
        if !self.notices.open {
            return;
        }
        for n in &mut self.notices.list {
            if n.weight == Weight::News {
                n.unread = false;
            }
        }
        let c = p();
        let screen = ctx.content_rect();
        let w = PANEL_W.min(screen.width() - 16.0);
        let x = (bell.right() - w).clamp(screen.left() + 8.0, screen.right() - w - 8.0);
        let at = pos2(x, bell.bottom() + 4.0);
        let mut act: Option<NoticeAction> = None;
        let mut clear: Option<String> = None;
        let mut clear_all = false;
        let resp = egui::Area::new(Id::unique("notices")).order(Order::Foreground).fixed_pos(at).show(ctx, |ui| {
            widgets::float_frame(8).show(ui, |ui| {
                ui.set_width(w - 16.0);
                ui.spacing_mut().item_spacing.y = 0.0;
                // Header: the title, and Clear all when there is something to clear.
                let (head_rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), KEY), Sense::hover());
                ui.painter().text(pos2(head_rect.left() + 8.0, head_rect.center().y), Align2::LEFT_CENTER, "Notices", head(16.0), c.ink);
                if !self.notices.list.is_empty() {
                    let label = "Clear all";
                    let kw = widgets::key_width(ui, label, None);
                    let r = Rect::from_min_size(pos2(head_rect.right() - kw, head_rect.top()), vec2(kw, KEY));
                    if widgets::key_at(ui, r, Id::unique("notices-clear"), label, None, Tone::Quiet, true).clicked() {
                        clear_all = true;
                    }
                }
                if self.notices.list.is_empty() {
                    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 56.0), Sense::hover());
                    ui.painter().text(pos2(r.left() + 8.0, r.center().y), Align2::LEFT_CENTER, "Nothing needs you", text(14.0), c.muted);
                    return;
                }
                for n in self.notices.list.iter().rev() {
                    widgets::menu_sep(ui);
                    let width = ui.available_width();
                    let x_rect_w = KEY;
                    let act_w = n.action.map_or(0.0, |(l, _)| widgets::key_width(ui, l, None) + 4.0);
                    let text_w = width - 8.0 - 28.0 - act_w - x_rect_w - 4.0;
                    let g = widgets::wrapped(ui.painter(), n.text.clone(), text(14.0), c.ink, text_w, 3);
                    let h = (g.size().y + 16.0 + 16.0).max(56.0);
                    let (row, _) = ui.allocate_exact_size(vec2(width, h), Sense::hover());
                    let (icon, tint) = match (n.weight, n.action) {
                        (Weight::NeedsYou, _) => ("alert", c.danger),
                        (Weight::News, Some((_, NoticeAction::RestartToUpdate))) => ("dl", Hue::Accent.text()),
                        _ => ("info", c.ink2),
                    };
                    let top = row.top() + 8.0;
                    icons::paint(ui.painter(), icon, pos2(row.left() + 8.0 + 10.0, top + 10.0), 20.0, tint);
                    let tx = row.left() + 8.0 + 28.0;
                    let gh = g.size().y;
                    ui.painter().galley(pos2(tx, top), g, c.ink);
                    ui.painter().text(pos2(tx, top + gh + 2.0), Align2::LEFT_TOP, &n.at, text(12.0), c.muted);
                    let xr = Rect::from_min_size(pos2(row.right() - KEY, row.center().y - KEY / 2.0), vec2(KEY, KEY));
                    if widgets::icon_key(ui, xr, Id::unique(("notice-x", &n.key)), "x", 16.0, "Clear", Tone::Quiet).clicked() {
                        clear = Some(n.key.clone());
                    }
                    if let Some((label, a)) = n.action {
                        let kw = act_w - 4.0;
                        let r = Rect::from_min_size(pos2(xr.left() - 4.0 - kw, xr.top()), vec2(kw, KEY));
                        if widgets::key_at(ui, r, Id::unique(("notice-act", &n.key)), label, None, Tone::Quiet, true).clicked() {
                            act = Some(a);
                            if n.weight == Weight::News {
                                clear = Some(n.key.clone());
                            }
                        }
                    }
                }
            });
        });
        let (esc, clicked_away) = ctx.input(|i| {
            let away = i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !resp.response.rect.contains(p) && !bell.contains(p));
            (i.key_pressed(Key::Escape), away)
        });
        if clear_all {
            self.notices.list.clear();
        }
        if let Some(k) = clear {
            self.notices.list.retain(|n| n.key != k);
        }
        if esc || clicked_away || act.is_some() {
            self.notices.open = false;
        }
        match act {
            Some(NoticeAction::RestartToUpdate) => self.restart_to_update(),
            Some(NoticeAction::OpenSettings) if self.settings_open.is_none() => self.toggle_settings(),
            _ => {}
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
