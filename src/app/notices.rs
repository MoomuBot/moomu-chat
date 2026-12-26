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
            0 => "Notifications".to_string(),
            1 => "1 notification".to_string(),
            n => format!("{n} notifications"),
        };
        let tone = if self.notices.open { Tone::Toggle(true) } else { Tone::Quiet };
        if widgets::icon_key(ui, rect, Id::unique("bell-key"), "bell", 16.0, &tip, tone).clicked() {
            self.notices.open = !self.notices.open;
        }
        if let Some(dot) = self.notices.dot() {
            ui.painter().circle_filled(pos2(rect.right() - 9.0, rect.top() + 9.0), 3.0, dot);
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
        let max_h = (screen.bottom() - at.y - 8.0).max(160.0);
        let mut act: Option<NoticeAction> = None;
        let mut clear: Option<String> = None;
        let mut clear_all = false;
        let needs = self.notices.list.iter().filter(|n| n.weight == Weight::NeedsYou).count();
        let resp = egui::Area::new(Id::unique("notices")).order(Order::Foreground).fixed_pos(at).show(ctx, |ui| {
            widgets::float_frame(0).show(ui, |ui| {
                ui.set_width(w);
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                // Header, 48: the title and how many need you, Clear all at the right.
                let (head_rect, _) = ui.allocate_exact_size(vec2(w, 48.0), Sense::hover());
                let title = ui.painter().layout_no_wrap("Notifications".into(), text_m(15.0), c.ink);
                let tw = title.size().x;
                ui.painter().galley(pos2(head_rect.left() + 16.0, head_rect.center().y - title.size().y / 2.0), title, c.ink);
                if needs > 0 {
                    let g = ui.painter().layout_no_wrap(needs.to_string(), text_m(12.0), c.danger);
                    let pill =
                        Rect::from_min_size(pos2(head_rect.left() + 16.0 + tw + 8.0, head_rect.center().y - 10.0), vec2((g.size().x + 12.0).max(20.0), 20.0));
                    ui.painter().rect_filled(pill, R_SM, c.danger.gamma_multiply(0.16));
                    ui.painter().galley(pill.center() - g.size() / 2.0, g, c.danger);
                }
                if !self.notices.list.is_empty() {
                    let label = "Clear all";
                    let kw = widgets::small_key_width(ui, label);
                    let r = Rect::from_min_size(pos2(head_rect.right() - 8.0 - kw, head_rect.center().y - 16.0), vec2(kw, 32.0));
                    if widgets::small_key_at(ui, r, Id::unique("notices-clear"), label, Tone::Quiet, true).clicked() {
                        clear_all = true;
                    }
                }
                ui.painter().hline(head_rect.x_range(), head_rect.bottom() - 0.5, Stroke::new(1.0, c.line));
                if self.notices.list.is_empty() {
                    let (r, _) = ui.allocate_exact_size(vec2(w, 144.0), Sense::hover());
                    let well = Rect::from_center_size(pos2(r.center().x, r.top() + 24.0 + 20.0), vec2(40.0, 40.0));
                    ui.painter().rect_filled(well, R_MD, c.bar);
                    icons::paint(ui.painter(), "bell", well.center(), 20.0, c.ink2);
                    ui.painter().text(pos2(r.center().x, well.bottom() + 16.0), Align2::CENTER_TOP, "You're all caught up", text_m(14.0), c.ink);
                    ui.painter().text(
                        pos2(r.center().x, well.bottom() + 16.0 + 20.0),
                        Align2::CENTER_TOP,
                        "Updates and alerts appear here.",
                        text(13.0),
                        c.muted,
                    );
                    return;
                }
                egui::ScrollArea::vertical().id_salt("notices-scroll").max_height(max_h - 48.0).auto_shrink([false, true]).show(ui, |ui| {
                    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                    let mut ordered: Vec<_> = self.notices.list.iter().rev().collect();
                    ordered.sort_by_key(|n| n.weight == Weight::News);
                    for (i, n) in ordered.into_iter().enumerate() {
                        // A 32 tile, the words beside it, when, and the one key under them.
                        let text_x = 16.0 + 32.0 + 12.0;
                        let text_w = w - text_x - 8.0 - 32.0 - 8.0;
                        let g = widgets::wrapped(ui.painter(), n.text.clone(), text(13.0), c.ink, text_w, 12);
                        let gh = g.size().y;
                        let key_h = if n.action.is_some() { 8.0 + 32.0 } else { 0.0 };
                        let h = 12.0 + gh + 4.0 + 16.0 + key_h + 12.0;
                        let (row, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
                        if i > 0 {
                            ui.painter().hline((row.left() + 16.0)..=(row.right() - 16.0), row.top(), Stroke::new(1.0, c.line));
                        }
                        let (icon, tint) = match (n.weight, n.action) {
                            (Weight::NeedsYou, _) => ("alert", c.danger),
                            (Weight::News, Some((_, NoticeAction::RestartToUpdate))) => ("dl", Hue::Accent.text()),
                            _ => ("info", c.ink2),
                        };
                        let tile = Rect::from_min_size(pos2(row.left() + 16.0, row.top() + 12.0), vec2(32.0, 32.0));
                        let fill = if tint == c.ink2 || (c.dark && tint == theme::accent_text()) { c.bar } else { tint.gamma_multiply(0.16) };
                        ui.painter().rect_filled(tile, R_SM, fill);
                        icons::paint(ui.painter(), icon, tile.center(), 16.0, tint);
                        let tx = row.left() + text_x;
                        let ty = row.top() + 12.0;
                        ui.painter().galley(pos2(tx, ty), g, c.ink);
                        let meta_y = ty + gh + 4.0;
                        let mut mx = tx;
                        if n.weight == Weight::NeedsYou {
                            let g = ui.painter().layout_no_wrap("Needs you".into(), text_m(12.0), c.danger);
                            mx += g.size().x;
                            ui.painter().galley(pos2(tx, meta_y), g, c.danger);
                            let dot = ui.painter().layout_no_wrap("  \u{b7}  ".into(), text(12.0), c.muted);
                            mx += dot.size().x;
                            ui.painter().galley(pos2(mx - dot.size().x, meta_y), dot, c.muted);
                        }
                        ui.painter().text(pos2(mx, meta_y), Align2::LEFT_TOP, &n.at, text(12.0), c.muted);
                        let xr = Rect::from_min_size(pos2(row.right() - 8.0 - 32.0, row.top() + 8.0), vec2(32.0, 32.0));
                        if widgets::icon_key(ui, xr, Id::unique(("notice-x", &n.key)), "x", 16.0, "Clear", Tone::Quiet).clicked() {
                            clear = Some(n.key.clone());
                        }
                        if let Some((label, a)) = n.action {
                            let kw = widgets::small_key_width(ui, label);
                            let r = Rect::from_min_size(pos2(tx, meta_y + 16.0 + 8.0), vec2(kw, 32.0));
                            let tone = if n.weight == Weight::NeedsYou { Tone::Primary } else { Tone::Plain };
                            if widgets::small_key_at(ui, r, Id::unique(("notice-act", &n.key)), label, tone, true).clicked() {
                                act = Some(a);
                                if n.weight == Weight::News {
                                    clear = Some(n.key.clone());
                                }
                            }
                        }
                    }
                });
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
            Some(NoticeAction::OpenSettings) => {
                self.settings_query.clear();
                self.settings_open = Some(settings_win::Section::Account);
            }
            _ => {}
        }
    }

    pub(super) fn restart_to_update(&mut self) {
        if !self.updating && std::env::var_os("MOOMU_CHAT_DEMO").is_none() {
            self.updating = true;
            let b = self.backend.clone();
            self.spawn(async move { b.install_update().await });
        }
    }
}
