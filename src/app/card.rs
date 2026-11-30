//! A person's card: who they are, what to do with them, and what they said in this chat.
//! It is its own window beside the main one, so chat stays readable while it is open. Where the
//! system can't make a second window it opens inside the main one instead.

use super::widgets::{self, Glyph, Tone};
use super::*;

pub struct Card {
    pub login: String,
    /// The chat the card was opened from: its moderation and messages are for this channel.
    pub channel: String,
    ban_armed_until: f64,
    copied_until: f64,
    /// This person's messages, newest last, drawn like the main chat.
    pub rows: VecDeque<Row>,
    pub profile: Option<Profile>,
    notes_open: bool,
    pub jump: bool,
    /// Where the window first opens, beside the main window; None leaves it to the system.
    at: Option<Pos2>,
    placed: bool,
}

/// The card window's size, and the smallest it can be made.
const CARD_SIZE: egui::Vec2 = vec2(384.0, 640.0);
const CARD_MIN: egui::Vec2 = vec2(320.0, 480.0);

const TIMEOUTS: [(&str, u64); 6] = [("1s", 1), ("1m", 60), ("10m", 600), ("1h", 3600), ("1d", 86400), ("1w", 604800)];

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

/// What the card knows about the person and about you in this chat.
struct Who {
    name: String,
    name_col: Color32,
    login: String,
    channel: String,
    is_mod: bool,
    is_vip: bool,
    is_sub: bool,
    is_broadcaster: bool,
    is_self: bool,
    /// You can time out and ban them here.
    can_moderate: bool,
    /// You can make them a mod or VIP here: your own channel only.
    can_promote: bool,
    blocked: bool,
    no_hl: bool,
}

impl App {
    /// Opens a person's card for the open chat.
    pub(super) fn open_card(&mut self, login: String) {
        let ri = self.active;
        self.open_card_in(login, ri);
    }

    /// Opens a person's card for the chat at `ri`. A card already open swaps its person and keeps
    /// its window where it is.
    fn open_card_in(&mut self, login: String, ri: usize) {
        let Some(room) = self.rooms.get(ri) else {
            return;
        };
        let channel = room.login.clone();
        let history: Vec<ChatEvent> = room.history.get(&login).map(|h| h.iter().cloned().collect()).unwrap_or_default();
        // Messages that were deleted or cleared stay struck through.
        let gone: HashSet<String> = room.rows.iter().chain(room.held.iter()).filter(|r| r.gone).filter_map(|r| r.id().map(str::to_string)).collect();
        let mut rows = VecDeque::new();
        for ev in history {
            self.seq += 1;
            let mut r = Row::new(self.seq, ev);
            r.gone = r.id().is_some_and(|id| gone.contains(id));
            rows.push_back(r);
        }
        let (b, ch, l) = (self.backend.clone(), channel.clone(), login.clone());
        self.spawn(async move { b.load_profile(ch, l).await });
        self.ctx_menu = None;
        self.picker.open = false;
        let (at, placed) = self.card.as_ref().map_or((None, false), |c| (c.at, c.placed));
        self.card = Some(Card { login, channel, ban_armed_until: 0.0, copied_until: 0.0, rows, profile: None, notes_open: false, jump: true, at, placed });
    }

    /// Shows the open card as its own window.
    pub(super) fn card_window(&mut self, ctx: &egui::Context) {
        let Some(card) = &mut self.card else {
            return;
        };
        if !card.placed {
            card.at = card_spot(ctx);
            card.placed = true;
        }
        let title = format!("{} \u{b7} Sylva Chat", card.profile.as_ref().map_or(card.login.as_str(), |p| p.name.as_str()));
        let mut builder = egui::ViewportBuilder::default()
            .with_title(title)
            .with_inner_size(CARD_SIZE)
            .with_min_inner_size(CARD_MIN)
            .with_decorations(false)
            .with_resizable(true);
        if let Some(at) = card.at {
            builder = builder.with_position(at);
        }
        if self.pinned {
            builder = builder.with_window_level(egui::WindowLevel::AlwaysOnTop);
        }
        let id = egui::ViewportId::from_hash_of("sylva-card");
        ctx.show_viewport_immediate(id, builder, |ui, class| self.card_ui(ui, class));
    }

    fn card_ui(&mut self, ui: &mut egui::Ui, class: egui::ViewportClass) {
        let Some(mut card) = self.card.take() else {
            return;
        };
        // The chat was left: nothing on the card can act any more.
        let Some(ri) = self.room_index(&card.channel) else {
            return;
        };
        let ctx = ui.ctx().clone();
        let c = p();
        let now = ctx.input(|i| i.time);
        let embedded = class == egui::ViewportClass::EmbeddedWindow;
        let full = if embedded { ui.max_rect() } else { ctx.content_rect() };
        ui.painter().rect_filled(full, 0.0, c.paper);
        let mut asks: Vec<Ask> = Vec::new();
        if ctx.input(|i| i.viewport().close_requested()) {
            asks.push(Ask::Close);
        }

        // Title bar: leaf, wordmark, "Viewer card", close. It drags the window.
        let bar = Rect::from_min_size(full.min, vec2(full.width(), TITLEBAR));
        let drag = ui.interact(bar, Id::unique("card-titlebar"), Sense::click_and_drag());
        if !embedded && drag.drag_started_by(egui::PointerButton::Primary) {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }
        let cy = bar.center().y;
        let mut x = bar.left() + 16.0;
        icons::paint_leaf(ui.painter(), Rect::from_min_size(pos2(x, cy - 11.0), vec2(15.0, 22.0)));
        x += 15.0 + 8.0;
        let word = ui.painter().layout_no_wrap("Sylva".into(), notch(19.0), c.ink);
        ui.painter().galley(pos2(x, cy - word.size().y / 2.0), word.clone(), c.ink);
        x += word.size().x + 8.0;
        let app = ui.painter().layout_no_wrap("Viewer card".into(), head(14.0), c.muted);
        ui.painter().galley(pos2(x, cy - word.size().y / 2.0 + (word.size().y - app.size().y) * 0.62), app, c.muted);
        let xr = Rect::from_min_size(pos2(bar.right() - KEY - 2.0, bar.top() + (bar.height() - KEY) / 2.0), vec2(KEY, KEY));
        if widgets::icon_key(ui, xr, Id::unique("card-close"), "win-close", 16.0, "Close", Tone::Quiet).clicked() {
            asks.push(Ask::Close);
        }

        let who = self.who(&card, ri);
        let prefs = crate::settings::get();
        let note = prefs.notes.get(&who.login).cloned().unwrap_or_default();
        let mut new_note = note.clone();
        let armed = card.ban_armed_until > now;
        let copied = card.copied_until > now;
        for until in [card.ban_armed_until, card.copied_until] {
            if until > now {
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(until - now + 0.01));
            }
        }

        let body = Rect::from_min_max(pos2(full.left() + 16.0, bar.bottom() + 8.0), pos2(full.right() - 16.0, full.bottom()));
        let w = body.width();
        let mut y = card_header(ui, &self.images, card.profile.as_ref(), &who, body.left(), body.top(), w);
        y = card_stats(ui, card.profile.as_ref(), body.left(), y + 16.0, w);
        y = card_actions(ui, &who, copied, body.left(), y + 16.0, w, &mut asks);
        if who.can_moderate {
            y = card_moderation(ui, &who, armed, body.left(), y + 16.0, w, &mut asks);
        }

        // The footer: what Sylva Chat does with this person, on this computer.
        let foot = Rect::from_min_max(pos2(body.left(), full.bottom() - 8.0 - KEY), pos2(body.right(), full.bottom() - 8.0));
        card_footer(ui, &who, card.notes_open, !note.is_empty(), foot, &mut asks);
        let mut list_bottom = foot.top() - 8.0;
        if card.notes_open {
            let nr = Rect::from_min_max(pos2(body.left(), list_bottom - 96.0), pos2(body.right(), list_bottom));
            if nr.top() > y + 24.0 + 24.0 + 8.0 + 48.0 {
                notes_area(ui, nr, &mut new_note, Id::unique(("note", &who.login)));
                list_bottom = nr.top() - 8.0;
            }
        }

        // Messages in this chat, count on the right.
        y += 24.0;
        let painter = ui.painter().clone();
        let label = painter.layout_no_wrap("Messages".into(), head(16.0), c.ink);
        painter.galley(pos2(body.left(), y + (24.0 - label.size().y) / 2.0), label, c.ink);
        let n = painter.layout_no_wrap(card.rows.len().to_string(), mono(13.0), c.muted);
        painter.galley(pos2(body.right() - n.size().x, y + (24.0 - n.size().y) / 2.0), n, c.muted);
        y += 24.0 + 8.0;
        // The rows run to the window's edges, as in the main chat.
        let list = Rect::from_min_max(pos2(full.left(), y), pos2(full.right(), list_bottom.max(y)));
        let mut open_for = None;
        if list.height() > 24.0 {
            if card.rows.is_empty() {
                let g = painter.layout_no_wrap("Nothing in this chat yet.".into(), theme::text(13.0), c.muted);
                painter.galley(pos2(body.left(), list.top()), g, c.muted);
            } else {
                {
                    let room = &self.rooms[ri];
                    let cx = LayoutCx { colors: &room.name_colors, shared: &room.live.shared };
                    lay_out(&self.images, &mut card.rows, list.width(), &ui.painter_at(list), &cx);
                }
                let jump = std::mem::take(&mut card.jump);
                let mut out = self.paint_rows(ui, &card.rows, list, "card-chat", jump, now);
                // The message menu belongs to the main window; the card's list has none.
                out.opened = None;
                open_for = self.take_row_hits(&ctx, out, now, Some(&who.login));
            }
        }

        if ctx.input(|i| i.key_pressed(Key::Escape)) && !ctx.memory(|m| m.focused().is_some()) {
            asks.push(Ask::Close);
        }
        let mut close = false;
        let mut changed = new_note != note;
        let mut s = prefs.as_ref().clone();
        let login = who.login.clone();
        for a in asks {
            match a {
                Ask::Close => close = true,
                Ask::Copy(t) => {
                    ctx.copy_text(t);
                    card.copied_until = now + 1.5;
                }
                Ask::Open(url) => {
                    let _ = open::that_detached(url);
                }
                Ask::Moderate(what, secs) => {
                    let (b, ch, l) = (self.backend.clone(), who.channel.clone(), login.clone());
                    self.act(async move { b.moderate(&ch, what, l, None, secs).await });
                    if what == "ban" {
                        card.ban_armed_until = 0.0;
                    }
                }
                Ask::ArmBan => {
                    card.ban_armed_until = now + 3.0;
                    ctx.request_repaint_after(std::time::Duration::from_millis(3010));
                }
                Ask::Mention => {
                    // A mention goes to the chat the card is for.
                    if self.active != ri {
                        self.open_tab(ri);
                    }
                    let at = format!("@{login} ");
                    if !self.composer.contains(&at) {
                        if !self.composer.is_empty() && !self.composer.ends_with(' ') {
                            self.composer.push(' ');
                        }
                        self.composer.push_str(&at);
                    }
                    self.focus_composer = true;
                    ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, ViewportCommand::Focus);
                }
                Ask::Block => {
                    if who.blocked {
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
        if close {
            return;
        }
        self.card = Some(card);
        if let Some((l, _)) = open_for {
            self.open_card_in(l, ri);
        }
    }

    fn who(&self, card: &Card, ri: usize) -> Who {
        let c = p();
        let room = &self.rooms[ri];
        let login = card.login.clone();
        let latest = room.rows.iter().chain(room.held.iter()).chain(card.rows.iter()).rev().find_map(|r| match &r.ev {
            ChatEvent::Msg { login: l, name, color, badges, .. } if *l == login => {
                Some((name.clone(), color.clone(), badges.iter().map(|b| b.title.to_lowercase()).collect::<Vec<_>>()))
            }
            _ => None,
        });
        let (name, color, titles) = latest.unwrap_or_else(|| (card.profile.as_ref().map_or(login.clone(), |p| p.name.clone()), String::new(), Vec::new()));
        let is_self = self.me.as_ref().is_some_and(|m| m.login == login);
        let is_broadcaster = login == room.login;
        let is_mod = titles.iter().any(|t| t == "moderator" || t == "lead moderator");
        let prefs = crate::settings::get();
        Who {
            name,
            name_col: if color.is_empty() { c.ink } else { name_color(&color) },
            is_vip: titles.iter().any(|t| t == "vip"),
            is_sub: titles.iter().any(|t| t.contains("subscriber") || t.contains("founder")),
            is_mod,
            is_broadcaster,
            is_self,
            // Twitch lets mods act on viewers; only the broadcaster can act on another mod.
            can_moderate: room.moderator && !is_self && !is_broadcaster && (!is_mod || room.broadcaster),
            can_promote: room.broadcaster && !is_self,
            blocked: prefs.is_blocked(&login),
            no_hl: prefs.no_highlight.contains(&login),
            channel: room.login.clone(),
            login,
        }
    }
}

/// Beside the main window: on its right where the screen has room, else on its left.
fn card_spot(ctx: &egui::Context) -> Option<Pos2> {
    let (outer, monitor) = ctx.input(|i| (i.viewport().outer_rect, i.viewport().monitor_size));
    let (outer, monitor) = (outer?, monitor?);
    let y = outer.top().clamp(0.0, (monitor.y - CARD_SIZE.y).max(0.0));
    if outer.right() + 8.0 + CARD_SIZE.x <= monitor.x {
        Some(pos2(outer.right() + 8.0, y))
    } else if outer.left() - 8.0 - CARD_SIZE.x >= 0.0 {
        Some(pos2(outer.left() - 8.0 - CARD_SIZE.x, y))
    } else {
        None
    }
}

/// Avatar 48, then the name, @login and role tags. Returns the bottom.
fn card_header(ui: &mut egui::Ui, images: &Images, profile: Option<&Profile>, who: &Who, left: f32, top: f32, w: f32) -> f32 {
    let c = p();
    let painter = ui.painter().clone();
    let av = Rect::from_min_size(pos2(left, top), vec2(48.0, 48.0));
    match profile.filter(|p| !p.avatar.is_empty()).and_then(|p| images.get(&p.avatar)) {
        Some(a) => {
            ui.put(av, egui::Image::new((a.frame(0).0.id(), av.size())).corner_radius(24));
        }
        None => {
            painter.circle_filled(av.center(), 24.0, c.bar);
            icons::paint(&painter, "user", av.center(), 24.0, c.ink2);
        }
    }
    let tx = av.right() + 16.0;
    let room = (left + w - tx).max(40.0);
    let name = widgets::one_line(&painter, who.name.clone(), text_sb(20.0), who.name_col, room);
    painter.galley(pos2(tx, top + (28.0 - name.size().y) / 2.0), name, who.name_col);
    let mut tags: Vec<(Option<Hue>, &str)> = Vec::new();
    if who.is_broadcaster {
        tags.push((Some(Hue::Blue), "Broadcaster"));
    }
    if who.is_mod {
        tags.push((Some(Hue::Moss), "Moderator"));
    }
    if who.is_vip {
        tags.push((Some(Hue::Lilac), "VIP"));
    }
    if who.is_sub {
        tags.push((Some(Hue::Lilac), "Subscriber"));
    }
    if who.blocked {
        tags.push((None, "Blocked"));
    }
    let ly = top + 28.0;
    let mut x = tx;
    // "@login" only when it says something the name doesn't.
    if who.name.to_lowercase() != who.login {
        let g = widgets::one_line(&painter, format!("@{}", who.login), theme::text(13.0), c.muted, room);
        painter.galley(pos2(x, ly + (20.0 - g.size().y) / 2.0), g.clone(), c.muted);
        x += g.size().x + 8.0;
    }
    // Tags sit on the @login line where they fit, then wrap once below it.
    let mut bottom = top + 48.0;
    let mut row_y = ly - 2.0;
    for (hue, label) in tags {
        let tw = widgets::tag_width(&painter, label);
        if x + tw > left + w {
            if row_y > ly {
                break;
            }
            x = tx;
            row_y = ly + 24.0;
        }
        widgets::tag(&painter, pos2(x, row_y), hue, Glyph::Dot, label);
        bottom = bottom.max(row_y + 24.0);
        x += tw + 4.0;
    }
    bottom
}

/// Followers, Created, and Following where you can see it, as columns. Returns the bottom.
fn card_stats(ui: &mut egui::Ui, profile: Option<&Profile>, left: f32, top: f32, w: f32) -> f32 {
    let c = p();
    let painter = ui.painter();
    let wait = || "\u{2026}".to_string();
    let mut cols: Vec<(&str, String)> = vec![
        ("Followers", profile.map_or_else(wait, |p| p.followers.map_or_else(wait, crate::lines::thousands))),
        ("Created", profile.map_or_else(wait, |p| if p.created.is_empty() { wait() } else { p.created.clone() })),
    ];
    match profile.map(|p| p.following_since.clone()) {
        None => cols.push(("Following", wait())),
        Some(Some(since)) => cols.push(("Following", if since.is_empty() { "Not following".into() } else { since })),
        Some(None) => {}
    }
    let n = cols.len() as f32;
    let cw = (w - 16.0 * (n - 1.0)) / n;
    for (i, (label, value)) in cols.into_iter().enumerate() {
        let x = left + i as f32 * (cw + 16.0);
        painter.text(pos2(x, top), Align2::LEFT_TOP, label, theme::text(12.0), c.muted);
        let v = widgets::one_line(painter, value, text_m(14.0), c.ink, cw);
        painter.galley(pos2(x, top + 16.0 + (20.0 - v.size().y) / 2.0), v, c.ink);
    }
    top + 36.0
}

/// Mention, Open on Twitch and Copy name. Returns the bottom.
fn card_actions(ui: &mut egui::Ui, who: &Who, copied: bool, left: f32, top: f32, w: f32, asks: &mut Vec<Ask>) -> f32 {
    let copy = Rect::from_min_size(pos2(left + w - KEY, top), vec2(KEY, KEY));
    let rest = w - KEY - 8.0;
    let mut keys: Vec<(&str, &str, Ask)> = Vec::new();
    if !who.is_self {
        keys.push(("Mention", "at", Ask::Mention));
    }
    keys.push(("Open on Twitch", "ext", Ask::Open(format!("https://www.twitch.tv/{}", who.login))));
    let n = keys.len() as f32;
    let kw = (rest - 8.0 * (n - 1.0)) / n;
    for (i, (label, icon, ask)) in keys.into_iter().enumerate() {
        let r = Rect::from_min_size(pos2(left + i as f32 * (kw + 8.0), top), vec2(kw, KEY));
        if widgets::key_at(ui, r, Id::unique(("card-key", label)), label, Some(icon), Tone::Plain, true).clicked() {
            asks.push(ask);
        }
    }
    let (icon, tip) = if copied { ("check", "Copied") } else { ("copy", "Copy name") };
    if widgets::icon_key(ui, copy, Id::unique("card-copy"), icon, 20.0, tip, Tone::Plain).clicked() {
        asks.push(Ask::Copy(who.login.clone()));
    }
    top + KEY
}

/// Time outs in one row, then Unban and Ban, then Shoutout and, in your own chat, mod and VIP.
fn card_moderation(ui: &mut egui::Ui, who: &Who, armed: bool, left: f32, top: f32, w: f32, asks: &mut Vec<Ask>) -> f32 {
    let c = p();
    ui.painter().text(pos2(left, top + 8.0), Align2::LEFT_CENTER, "Time out", theme::text(12.0), c.muted);
    let mut y = top + 16.0 + 4.0;
    let n = TIMEOUTS.len() as f32;
    let cw = (w - 4.0 * (n - 1.0)) / n;
    for (i, (label, secs)) in TIMEOUTS.iter().enumerate() {
        let r = Rect::from_min_size(pos2(left + i as f32 * (cw + 4.0), y), vec2(cw, KEY));
        if widgets::key_font_at(ui, r, Id::unique(("timeout", *secs)), label, None, mono_m(14.0), Tone::Plain, true).clicked() {
            asks.push(Ask::Moderate("timeout", Some(*secs)));
        }
    }
    y += KEY + 8.0;
    let half = (w - 8.0) / 2.0;
    if widgets::key_at(ui, Rect::from_min_size(pos2(left, y), vec2(half, KEY)), Id::unique("card-unban"), "Unban", None, Tone::Plain, true).clicked() {
        asks.push(Ask::Moderate("unban", None));
    }
    let ban = Rect::from_min_size(pos2(left + half + 8.0, y), vec2(half, KEY));
    let resp = widgets::key_at(ui, ban, Id::unique("card-ban"), if armed { "Sure? Ban" } else { "Ban" }, None, Tone::Danger, true);
    widgets::tip(ui.ctx(), &resp, "Bans them from this chat until you unban them");
    if resp.clicked() {
        asks.push(if armed { Ask::Moderate("ban", None) } else { Ask::ArmBan });
    }
    y += KEY + 8.0;
    let mut more: Vec<(&str, Ask)> = vec![("Shoutout", Ask::Moderate("shoutout", None))];
    if who.can_promote {
        more.push((if who.is_mod { "Remove mod" } else { "Make mod" }, Ask::Moderate(if who.is_mod { "unmod" } else { "mod" }, None)));
        more.push((if who.is_vip { "Remove VIP" } else { "Make VIP" }, Ask::Moderate(if who.is_vip { "unvip" } else { "vip" }, None)));
    }
    let m = more.len() as f32;
    let mw = (w - 8.0 * (m - 1.0)) / m;
    for (i, (label, ask)) in more.into_iter().enumerate() {
        let r = Rect::from_min_size(pos2(left + i as f32 * (mw + 8.0), y), vec2(mw, KEY));
        if widgets::key_at(ui, r, Id::unique(("card-more", label)), label, None, Tone::Plain, true).clicked() {
            asks.push(ask);
        }
    }
    y + KEY
}

/// Block, Ignore highlights and Notes: toggles that hold for this person in Sylva Chat.
fn card_footer(ui: &mut egui::Ui, who: &Who, notes_open: bool, has_note: bool, r: Rect, asks: &mut Vec<Ask>) {
    let mut x = r.left();
    for (label, on, ask) in [("Block", who.blocked, Ask::Block), ("Ignore highlights", who.no_hl, Ask::Highlights)] {
        let kw = widgets::key_width(ui, label, None);
        let kr = Rect::from_min_size(pos2(x, r.top()), vec2(kw, KEY));
        let resp = widgets::key_at(ui, kr, Id::unique(("card-toggle", label)), label, None, Tone::Toggle(on), true);
        let tip = match (label, on) {
            ("Block", false) => "Hide their messages in Sylva Chat",
            ("Block", true) => "Show their messages again",
            (_, false) => "Don't highlight their messages",
            _ => "Highlight their messages again",
        };
        widgets::tip(ui.ctx(), &resp, tip);
        if resp.clicked() {
            asks.push(ask);
        }
        x += kw + 8.0;
    }
    let nr = Rect::from_min_size(pos2(r.right() - KEY, r.top()), vec2(KEY, KEY));
    let tip = if notes_open {
        "Hide notes"
    } else if has_note {
        "Notes"
    } else {
        "Add notes"
    };
    if widgets::icon_key(ui, nr, Id::unique("card-notes"), "note", 20.0, tip, Tone::Toggle(notes_open)).clicked() {
        asks.push(Ask::Notes);
    }
    if has_note && !notes_open {
        ui.painter().circle_filled(pos2(nr.right() - 8.0 - 4.0, nr.top() + 8.0 + 4.0), 4.0, Hue::Blue.text());
    }
}

/// The notes box: paper with a 1px edge at rest, raised with the 2px focus bar while typing.
fn notes_area(ui: &mut egui::Ui, r: Rect, text: &mut String, id: Id) {
    let c = p();
    let focused = ui.memory(|m| m.has_focus(id));
    ui.painter().rect_filled(r, R_SM, if focused { c.raised } else { c.paper });
    if focused {
        ui.painter().rect_filled(Rect::from_min_max(pos2(r.left(), r.bottom() - 2.0), r.max), CornerRadius { nw: 0, ne: 0, sw: 4, se: 4 }, c.focusbar);
    } else {
        ui.painter().rect_stroke(r, R_SM, Stroke::new(1.0, c.edge), egui::StrokeKind::Inside);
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
