//! A person's card: who they are, what to do with them here and on Twitch, and their messages.
//! It opens over chat on the scrim, inset 8 16 16, and closes on Escape, a click outside or x.

use super::widgets::{self, Glyph, Tone};
use super::*;

pub struct Card {
    pub login: String,
    ban_armed_until: f64,
    /// This person's messages, newest last, drawn like the main chat.
    pub rows: VecDeque<Row>,
    pub profile: Option<Profile>,
    notes_open: bool,
    pub jump: bool,
    width: f32,
}

const TIMEOUTS: [(&str, u64); 8] = [("1s", 1), ("30s", 30), ("1m", 60), ("5m", 300), ("30m", 1800), ("1h", 3600), ("1d", 86400), ("1w", 604800)];

/// What a press on the card asks for.
enum Ask {
    Close,
    Copy(String),
    Open(String),
    Moderate(&'static str, Option<u64>),
    Mention,
    ArmBan,
    Block,
    Highlights,
    Notes,
}

impl App {
    pub(super) fn open_card(&mut self, login: String) {
        let mut rows = VecDeque::new();
        if let Some(h) = self.history.get(&login) {
            for ev in h {
                self.seq += 1;
                rows.push_back(Row::new(self.seq, ev.clone()));
            }
        }
        // Messages that were deleted or cleared stay struck through.
        for r in self.rows.iter().chain(self.held.iter()).filter(|r| r.gone) {
            if let Some(id) = r.id() {
                if let Some(c) = rows.iter_mut().find(|c| c.id() == Some(id)) {
                    c.gone = true;
                }
            }
        }
        let b = self.backend.clone();
        let l = login.clone();
        self.spawn(async move { b.load_profile(l).await });
        self.ctx_menu = None;
        self.picker.open = false;
        self.card = Some(Card { login, ban_armed_until: 0.0, rows, profile: None, notes_open: false, jump: true, width: 0.0 });
    }

    /// Draws the open card over `chat`.
    pub(super) fn person_card(&mut self, ctx: &egui::Context, chat: Rect, now: f64) {
        let Some(mut card) = self.card.take() else {
            return;
        };
        let c = p();
        let login = card.login.clone();
        let rect = Rect::from_min_max(pos2(chat.left() + 16.0, chat.top() + 8.0), pos2(chat.right() - 16.0, chat.bottom() - 16.0));
        if rect.width() < 120.0 || rect.height() < 160.0 {
            self.card = Some(card);
            return;
        }
        // The scrim dims chat behind and takes its clicks.
        let scrim = egui::LayerId::new(Order::Middle, Id::unique("card-scrim"));
        ctx.layer_painter(scrim).rect_filled(chat, 0.0, c.scrim);
        egui::Area::new(Id::unique("card-scrim-hit")).order(Order::Middle).fixed_pos(chat.min).show(ctx, |ui| {
            ui.allocate_exact_size(chat.size(), Sense::click_and_drag());
        });

        let latest = self.rows.iter().chain(self.held.iter()).rev().find_map(|r| match &r.ev {
            ChatEvent::Msg { login: l, name, color, badges, .. } if *l == login => {
                Some((name.clone(), color.clone(), badges.iter().map(|b| b.title.to_lowercase()).collect::<Vec<_>>()))
            }
            _ => None,
        });
        let (name, color, titles) = latest.unwrap_or_else(|| (card.profile.as_ref().map_or(login.clone(), |p| p.name.clone()), String::new(), Vec::new()));
        let name_col = if color.is_empty() { c.ink } else { name_color(&color) };
        let is_self = self.me.as_ref().is_some_and(|m| m.login == login);
        let moderator = self.me.is_some() && !is_self;
        let is_vip = titles.iter().any(|t| t == "vip");
        let is_mod = titles.iter().any(|t| t == "moderator");
        let is_sub = titles.iter().any(|t| t.contains("subscriber") || t.contains("founder"));
        let prefs = crate::settings::get();
        let blocked = prefs.is_blocked(&login);
        let no_hl = prefs.no_highlight.contains(&login);
        let note = prefs.notes.get(&login).cloned().unwrap_or_default();
        let mut new_note = note.clone();
        let armed = card.ban_armed_until > now;
        if armed {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(card.ban_armed_until - now + 0.01));
        }
        let mut asks: Vec<Ask> = Vec::new();

        let inner_w = rect.width() - 48.0;
        let list_w = inner_w;
        if (list_w - card.width).abs() > 0.5 {
            card.width = list_w;
            for r in &mut card.rows {
                r.layout = None;
            }
        }
        {
            let cx = LayoutCx { colors: &self.name_colors, shared: &self.live.shared };
            lay_out(&self.images, &mut card.rows, list_w, &ctx.layer_painter(egui::LayerId::new(Order::Foreground, Id::unique("card-measure"))), &cx);
        }
        let jump = std::mem::take(&mut card.jump);
        let mut out: Option<RowsOut> = None;
        let notes_open = card.notes_open;
        let profile = card.profile.clone();
        let count = card.rows.len();

        let area = egui::Area::new(Id::unique("card")).order(Order::Foreground).fixed_pos(rect.min).show(ctx, |ui| {
            ui.set_min_size(rect.size());
            ui.set_max_size(rect.size());
            let painter = ui.painter().clone();
            painter.add(widgets::shadow().as_shape(rect, R_MD));
            painter.rect_filled(rect, R_MD, c.raised);
            // Close, 8 from the top and right.
            let xr = Rect::from_min_size(pos2(rect.right() - 8.0 - KEY, rect.top() + 8.0), vec2(KEY, KEY));
            let content = rect.shrink(24.0);
            // The top part scrolls by itself when the window is short; messages get at least 160.
            let top_max = (content.height() - 24.0 - 24.0 - 8.0 - 160.0).max(120.0);
            let top_rect = Rect::from_min_size(content.min, vec2(content.width(), top_max));
            let mut used = 0.0;
            ui.scope_builder(UiBuilder::new().max_rect(top_rect), |ui| {
                let sa = egui::ScrollArea::vertical().id_salt("card-top").max_height(top_max).auto_shrink([false, true]).show(ui, |ui| {
                    ui.set_width(inner_w);
                    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                    card_top(
                        ui,
                        &self.images,
                        &mut CardTop {
                            name: &name,
                            name_col,
                            login: &login,
                            profile: profile.as_ref(),
                            is_mod,
                            is_vip,
                            is_sub,
                            blocked,
                            no_hl,
                            is_self,
                            moderator,
                            armed,
                            notes_open,
                            note: &mut new_note,
                        },
                        &mut asks,
                    );
                });
                used = sa.content_size.y.min(top_max);
            });
            // Messages, count on the right.
            let my = content.top() + used + 24.0;
            let label = painter.layout_no_wrap("Messages".into(), head(16.0), c.ink);
            painter.galley(pos2(content.left(), my + (24.0 - label.size().y) / 2.0), label, c.ink);
            let n = painter.layout_no_wrap(count.to_string(), mono(13.0), c.muted);
            painter.galley(pos2(content.right() - n.size().x, my + (24.0 - n.size().y) / 2.0), n, c.muted);
            let list = Rect::from_min_max(pos2(rect.left() + 24.0, my + 24.0 + 8.0), pos2(rect.right() - 24.0, rect.bottom() - 8.0));
            if list.height() > 20.0 {
                if card.rows.is_empty() {
                    let g = painter.layout_no_wrap("Nothing in chat yet.".into(), theme::text(13.0), c.muted);
                    painter.galley(pos2(list.left(), list.top() + 8.0), g, c.muted);
                } else {
                    out = Some(self.paint_rows(ui, &card.rows, list, "card-chat", jump, now));
                }
            }
            if widgets::icon_key(ui, xr, Id::unique("card-close"), "x", 20.0, "Close", Tone::Quiet).clicked() {
                asks.push(Ask::Close);
            }
        });

        let mut open_for: Option<(String, Pos2)> = None;
        if let Some(o) = out {
            open_for = self.take_row_hits(ctx, o, now, Some(&login));
        }
        let mut close = false;
        let mut changed = new_note != note;
        let mut s = prefs.as_ref().clone();
        for a in asks {
            match a {
                Ask::Close => close = true,
                Ask::Copy(t) => {
                    ctx.copy_text(t);
                    self.toast(ctx, "Copied", false);
                }
                Ask::Open(url) => {
                    let _ = open::that_detached(url);
                }
                Ask::Moderate(what, secs) => {
                    let (b, l) = (self.backend.clone(), login.clone());
                    self.act(async move { b.moderate(what, l, None, secs).await });
                    if what == "ban" {
                        card.ban_armed_until = 0.0;
                    }
                }
                Ask::ArmBan => {
                    card.ban_armed_until = now + 3.0;
                    ctx.request_repaint_after(std::time::Duration::from_millis(3010));
                }
                Ask::Mention => {
                    let at = format!("@{login} ");
                    if !self.composer.contains(&at) {
                        if !self.composer.is_empty() && !self.composer.ends_with(' ') {
                            self.composer.push(' ');
                        }
                        self.composer.push_str(&at);
                    }
                    self.focus_composer = true;
                    close = true;
                }
                Ask::Block => {
                    if blocked {
                        s.unblock(&login);
                    } else {
                        s.block(&login);
                    }
                    changed = true;
                }
                Ask::Highlights => {
                    if !s.no_highlight.remove(&login) {
                        s.no_highlight.insert(login.clone());
                    }
                    changed = true;
                }
                Ask::Notes => card.notes_open = !card.notes_open,
            }
        }
        if changed {
            if new_note.trim().is_empty() {
                s.notes.remove(&login);
            } else {
                s.notes.insert(login.clone(), new_note);
            }
            crate::settings::set(s);
        }
        let in_menu = self.menu_rect.is_some_and(|r| ctx.input(|i| i.pointer.interact_pos().is_some_and(|p| r.contains(p))));
        let pressed_outside = ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !area.response.rect.contains(p))) && !in_menu;
        if let Some((l, _)) = open_for {
            self.card = Some(card);
            self.open_card(l);
            return;
        }
        if close || pressed_outside || (ctx.input(|i| i.key_pressed(Key::Escape)) && self.ctx_menu.is_none() && !ctx.memory(|m| m.focused().is_some())) {
            return;
        }
        self.card = Some(card);
    }
}

struct CardTop<'a> {
    name: &'a str,
    name_col: Color32,
    login: &'a str,
    profile: Option<&'a Profile>,
    is_mod: bool,
    is_vip: bool,
    is_sub: bool,
    blocked: bool,
    no_hl: bool,
    is_self: bool,
    moderator: bool,
    armed: bool,
    notes_open: bool,
    note: &'a mut String,
}

/// Header, facts, keys, "In Sylva Chat" and moderation, top to bottom.
fn card_top(ui: &mut egui::Ui, images: &Images, t: &mut CardTop, asks: &mut Vec<Ask>) {
    let c = p();
    let w = ui.available_width();
    // Header: the avatar, then name and tags. Room on the right for the close key.
    let (head_r, _) = ui.allocate_exact_size(vec2(w, 64.0), Sense::hover());
    let av = Rect::from_min_size(head_r.min, vec2(64.0, 64.0));
    let pic = t.profile.filter(|p| !p.avatar.is_empty()).and_then(|p| images.get(&p.avatar));
    match pic {
        Some(a) => {
            ui.put(av, egui::Image::new((a.frame(0).0.id(), av.size())).corner_radius(32));
        }
        None => {
            ui.painter().circle_filled(av.center(), 32.0, c.bar);
            icons::paint(ui.painter(), "user", av.center(), 24.0, c.ink2);
        }
    }
    let tx = av.right() + 16.0;
    let name_w = (head_r.right() - tx - KEY + 16.0).max(40.0);
    let g = widgets::one_line(ui.painter(), t.name.to_string(), text_sb(20.0), t.name_col, name_w);
    let mut tags: Vec<(Option<Hue>, &str)> = Vec::new();
    if t.is_mod {
        tags.push((Some(Hue::Lilac), "Moderator"));
    }
    if t.is_vip {
        tags.push((Some(Hue::Lilac), "VIP"));
    }
    if t.is_sub {
        tags.push((Some(Hue::Lilac), "Subscriber"));
    }
    if t.blocked {
        tags.push((None, "Blocked"));
    }
    let name_y = if tags.is_empty() { head_r.center().y - 14.0 } else { head_r.top() + 4.0 };
    ui.painter().galley(pos2(tx, name_y + (28.0 - g.size().y) / 2.0), g, t.name_col);
    let mut x = tx;
    for (hue, label) in tags {
        let tw = widgets::tag_width(ui.painter(), label);
        if x + tw > head_r.right() {
            break;
        }
        widgets::tag(ui.painter(), pos2(x, name_y + 28.0 + 4.0), hue, Glyph::Dot, label);
        x += tw + 4.0;
    }

    // Facts.
    ui.add_space(16.0);
    let dots = || "\u{2026}".to_string();
    let facts = [
        ("Followers", t.profile.map_or_else(dots, |p| p.followers.map_or_else(dots, crate::lines::thousands))),
        ("Account created", t.profile.map_or_else(dots, |p| if p.created.is_empty() { dots() } else { p.created.clone() })),
        ("Following since", t.profile.map_or_else(dots, |p| p.following_since.clone().unwrap_or_else(|| "Not following".into()))),
    ];
    for (i, (label, value)) in facts.iter().enumerate() {
        let (r, _) = ui.allocate_exact_size(vec2(w, 40.0), Sense::hover());
        if i > 0 {
            ui.painter().hline(r.x_range(), r.top(), Stroke::new(1.0, c.line));
        }
        ui.painter().text(pos2(r.left(), r.center().y), Align2::LEFT_CENTER, *label, theme::text(14.0), c.muted);
        let v = widgets::one_line(ui.painter(), value.clone(), text_m(14.0), c.ink, r.width() * 0.6);
        ui.painter().galley(pos2(r.right() - v.size().x, r.center().y - v.size().y / 2.0), v, c.ink);
    }

    // Keys, two columns.
    ui.add_space(16.0);
    let mut keys: Vec<(&str, Ask)> =
        vec![("Copy name", Ask::Copy(t.login.to_string())), ("Open on Twitch", Ask::Open(format!("https://www.twitch.tv/{}", t.login)))];
    if t.moderator {
        keys.push((if t.is_mod { "Remove mod" } else { "Make mod" }, Ask::Moderate(if t.is_mod { "unmod" } else { "mod" }, None)));
        keys.push((if t.is_vip { "Remove VIP" } else { "Make VIP" }, Ask::Moderate(if t.is_vip { "unvip" } else { "vip" }, None)));
        keys.push(("Shoutout", Ask::Moderate("shoutout", None)));
    }
    if !t.is_self {
        keys.push(("Mention", Ask::Mention));
    }
    let col = (w - 8.0) / 2.0;
    let n = keys.len();
    let rows = n.div_ceil(2);
    let (grid, _) = ui.allocate_exact_size(vec2(w, rows as f32 * KEY + (rows.saturating_sub(1)) as f32 * 8.0), Sense::hover());
    for (i, (label, ask)) in keys.into_iter().enumerate() {
        let (row, colx) = (i / 2, i % 2);
        let span = i == n - 1 && n % 2 == 1;
        let r =
            Rect::from_min_size(pos2(grid.left() + colx as f32 * (col + 8.0), grid.top() + row as f32 * (KEY + 8.0)), vec2(if span { w } else { col }, KEY));
        if widgets::key_at(ui, r, Id::unique(("card-key", label)), label, None, Tone::Plain, true).clicked() {
            asks.push(ask);
        }
    }

    // In Sylva Chat.
    ui.add_space(32.0);
    let (hr, _) = ui.allocate_exact_size(vec2(w, 24.0), Sense::hover());
    ui.painter().text(pos2(hr.left(), hr.center().y), Align2::LEFT_CENTER, "In Sylva Chat", head(16.0), c.ink);
    ui.add_space(8.0);
    for (label, on, ask) in [("Block", t.blocked, Ask::Block), ("Ignore highlights", t.no_hl, Ask::Highlights)] {
        let (r, _) = ui.allocate_exact_size(vec2(w, KEY), Sense::hover());
        ui.painter().text(pos2(r.left(), r.center().y), Align2::LEFT_CENTER, label, theme::text(14.0), c.ink);
        let sw = Rect::from_min_size(pos2(r.right() - 48.0, r.top()), vec2(48.0, KEY));
        if widgets::switch(ui, sw, Id::unique(("card-switch", label)), on).clicked() {
            asks.push(ask);
        }
    }
    ui.add_space(8.0);
    let notes_label = if t.notes_open {
        "Hide notes"
    } else if t.note.is_empty() {
        "Add notes"
    } else {
        "Notes"
    };
    let nw = widgets::key_width(ui, notes_label, Some("note"));
    let (nr, _) = ui.allocate_exact_size(vec2(w, KEY), Sense::hover());
    if widgets::key_at(ui, Rect::from_min_size(nr.min, vec2(nw, KEY)), Id::unique("card-notes"), notes_label, Some("note"), Tone::Plain, true).clicked() {
        asks.push(Ask::Notes);
    }
    if t.notes_open {
        ui.add_space(8.0);
        let id = Id::unique(("note", t.login));
        notes_area(ui, &mut *t.note, id);
    }

    // Moderation.
    if t.moderator {
        ui.add_space(32.0);
        let (hr, _) = ui.allocate_exact_size(vec2(w, 24.0), Sense::hover());
        ui.painter().text(pos2(hr.left(), hr.center().y), Align2::LEFT_CENTER, "Time out", head(16.0), c.ink);
        ui.add_space(8.0);
        let cw = (w - 12.0) / 4.0;
        let (grid, _) = ui.allocate_exact_size(vec2(w, KEY * 2.0 + 4.0), Sense::hover());
        for (i, (label, secs)) in TIMEOUTS.iter().enumerate() {
            let r = Rect::from_min_size(pos2(grid.left() + (i % 4) as f32 * (cw + 4.0), grid.top() + (i / 4) as f32 * (KEY + 4.0)), vec2(cw, KEY));
            if widgets::key_font_at(ui, r, Id::unique(("timeout", *secs)), label, None, mono_m(14.0), Tone::Plain, true).clicked() {
                asks.push(Ask::Moderate("timeout", Some(*secs)));
            }
        }
        ui.add_space(8.0);
        let (kr, _) = ui.allocate_exact_size(vec2(w, KEY), Sense::hover());
        let unban = Rect::from_min_size(kr.min, vec2(col, KEY));
        let ban = Rect::from_min_size(pos2(kr.left() + col + 8.0, kr.top()), vec2(col, KEY));
        if widgets::key_at(ui, unban, Id::unique("card-unban"), "Unban", None, Tone::Plain, true).clicked() {
            asks.push(Ask::Moderate("unban", None));
        }
        let resp = widgets::key_at(ui, ban, Id::unique("card-ban"), if t.armed { "Sure? Ban" } else { "Ban" }, None, Tone::Danger, true);
        widgets::tip(ui.ctx(), &resp, "Bans them from chat until you unban them");
        if resp.clicked() {
            asks.push(if t.armed { Ask::Moderate("ban", None) } else { Ask::ArmBan });
        }
    }
    ui.add_space(4.0);
}

/// The notes box: paper with a 1px edge at rest, raised with the 2px focus bar while typing.
fn notes_area(ui: &mut egui::Ui, text: &mut String, id: Id) {
    let c = p();
    let w = ui.available_width();
    let (r, _) = ui.allocate_exact_size(vec2(w, 96.0), Sense::hover());
    let focused = ui.memory(|m| m.has_focus(id));
    ui.painter().rect_filled(r, R_MD, if focused { c.raised } else { c.paper });
    if focused {
        ui.painter().rect_filled(Rect::from_min_max(pos2(r.left(), r.bottom() - 2.0), r.max), CornerRadius { nw: 0, ne: 0, sw: 8, se: 8 }, c.focusbar);
    } else {
        ui.painter().rect_stroke(r, R_MD, Stroke::new(1.0, c.edge), egui::StrokeKind::Inside);
    }
    let inner = r.shrink2(vec2(16.0, 8.0));
    ui.put(
        inner,
        egui::TextEdit::multiline(text)
            .id(id)
            .frame(egui::Frame::NONE)
            .font(theme::text(14.0))
            .text_color(c.ink)
            .hint_text(egui::RichText::new("Notes about this person, only on this computer").color(c.muted))
            .desired_width(inner.width())
            .desired_rows(3),
    );
}
