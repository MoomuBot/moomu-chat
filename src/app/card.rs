//! A person's card: who they are, what to do with them, and what they said in this chat.
//! It is its own window beside the main one, so chat stays readable while it is open. Where the
//! system can't make a second window it opens inside the main one instead.

use super::widgets::{self, Glyph, Tone};
use super::*;
use crate::ui_events::SubCheck;

pub struct Card {
    pub login: String,
    /// The chat the card was opened from: its moderation and messages are for this channel.
    pub channel: String,
    ban_armed_until: f64,
    copied_until: f64,
    /// This person's messages, newest last, drawn like the main chat.
    pub rows: VecDeque<Row>,
    text_cache: TextCache,
    pub profile: Option<Profile>,
    notes_open: bool,
    pub jump: bool,
    /// Where the window first opens, beside the main window; None leaves it to the system.
    at: Option<Pos2>,
    placed: bool,
    /// How tall the details above the messages came out last frame, so they can scroll when the
    /// window is short.
    info_h: f32,
}

/// The card window's size, and the smallest it can be made.
const CARD_SIZE: egui::Vec2 = vec2(420.0, 720.0);
const CARD_MIN: egui::Vec2 = vec2(360.0, 520.0);
/// From this width the messages move beside the details instead of under them.
const WIDE: f32 = 760.0;
/// The details column when the card is wide.
const SIDE: f32 = 400.0;
/// The messages keep at least this much of a narrow card.
const LIST_MIN: f32 = 200.0;

const TIMEOUTS: [(&str, u64, &str); 6] = [
    ("1s", 1, "Time out for one second"),
    ("1m", 60, "Time out for one minute"),
    ("10m", 600, "Time out for ten minutes"),
    ("1h", 3600, "Time out for an hour"),
    ("1d", 86400, "Time out for a day"),
    ("1w", 604800, "Time out for a week"),
];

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
    /// Where they chat: Twitch, or Kick or YouTube in a tab of its own or joined into yours.
    plat: crate::platform::Platform,
    name: String,
    name_col: Color32,
    login: String,
    channel: String,
    /// Their badges in this chat, as Twitch sent them with their latest message.
    badges: Vec<crate::emotes::Badge>,
    /// They have said something here, so their badges are known.
    seen: bool,
    is_mod: bool,
    is_vip: bool,
    is_self: bool,
    /// You can time out and ban them here.
    can_moderate: bool,
    /// You can make them a mod or VIP here: your own channel only.
    can_promote: bool,
    blocked: bool,
    no_hl: bool,
}

impl Who {
    fn sub_badge(&self) -> Option<&crate::emotes::Badge> {
        self.badges.iter().find(|b| b.set == "subscriber" || b.set == "founder")
    }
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
        let rows = room
            .history
            .get(&login)
            .into_iter()
            .flatten()
            .map(|entry| {
                self.seq += 1;
                entry.snapshot(self.seq)
            })
            .collect();
        let (b, ch, l) = (self.backend.clone(), channel.clone(), login.clone());
        if std::env::var_os("MOOMU_CHAT_DEMO").is_none() {
            self.spawn(async move { b.load_profile(ch, l).await });
        }
        self.ctx_menu = None;
        self.picker.open = false;
        let (at, placed) = self.card.as_ref().map_or((None, false), |c| (c.at, c.placed));
        self.card = Some(Card {
            login,
            channel,
            ban_armed_until: 0.0,
            copied_until: 0.0,
            rows,
            text_cache: TextCache::default(),
            profile: None,
            notes_open: false,
            jump: true,
            at,
            placed,
            info_h: 0.0,
        });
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
        let title = format!("{} \u{b7} Moomu Chat", card.profile.as_ref().map_or(card.login.as_str(), |p| p.name.as_str()));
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
        let id = egui::ViewportId::from_hash_of("moomu-card");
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
        if ctx.input(|i| i.viewport().close_requested()) || (ctx.input(|i| i.key_pressed(Key::Escape)) && !ctx.egui_wants_keyboard_input()) {
            asks.push(Ask::Close);
        }
        // The window has no system frame, so its edges resize it here.
        if !embedded {
            self.edges(&ctx);
        }

        // Title bar: mark, wordmark, "Viewer card", close. It drags the window.
        let bar = Rect::from_min_size(full.min, vec2(full.width(), TITLEBAR));
        let drag = ui.interact(bar.shrink2(vec2(0.0, 6.0)).translate(vec2(0.0, 3.0)), Id::unique("card-titlebar"), Sense::click_and_drag());
        if !embedded && drag.drag_started_by(egui::PointerButton::Primary) {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }
        super::chrome::brand(ui.painter(), bar.left() + 16.0, bar.center().y, "Viewer card");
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

        // Wide: details on the left, messages on the right. Narrow: messages under the details,
        // which scroll when there isn't room for both.
        let wide = full.width() >= WIDE;
        let below = bar.bottom();
        let info_rect = if wide {
            Rect::from_min_max(pos2(full.left(), below), pos2(full.left() + SIDE, full.bottom()))
        } else {
            let room = (full.bottom() - below - LIST_MIN).max(120.0);
            Rect::from_min_max(pos2(full.left(), below), pos2(full.right(), below + card.info_h.clamp(1.0, room)))
        };
        ui.painter().rect_filled(info_rect, 0.0, c.panel);
        if wide {
            ui.painter().vline(info_rect.right(), info_rect.y_range(), Stroke::new(1.0, c.line));
        } else {
            ui.painter().hline(info_rect.x_range(), info_rect.bottom() - 0.5, Stroke::new(1.0, c.line));
        }
        let mut measured = card.info_h;
        let mut info_ui = ui.new_child(egui::UiBuilder::new().max_rect(info_rect).id_salt("card-info"));
        egui::ScrollArea::vertical().id_salt(("card-info-scroll", &who.login)).auto_shrink([false, false]).show(&mut info_ui, |ui| {
            let w = ui.available_width();
            let (r, _) = ui.allocate_exact_size(vec2(w, card.info_h.max(1.0)), Sense::hover());
            let (left, inner) = (r.left() + 16.0, w - 32.0);
            let mut y = card_header(ui, &self.images, card.profile.as_ref(), &who, left, r.top() + 16.0, inner);
            y = card_facts(ui, card.profile.as_ref(), &who, left, y + 16.0, inner);
            y += 12.0;
            y = card_actions(ui, &who, copied, left, y, inner, &mut asks);
            if who.can_moderate || who.can_promote {
                y = card_moderation(ui, &who, armed, left, y + 24.0, inner, &mut asks);
            }
            y = section(ui, "Local preferences", left, y + 16.0);
            y = card_personal(ui, &who, card.notes_open, !note.is_empty(), left, y, inner, &mut asks);
            if card.notes_open {
                let nr = Rect::from_min_size(pos2(left, y + 8.0), vec2(inner, 96.0));
                notes_area(ui, nr, &mut new_note, Id::unique(("note", &prefs.owner_channel, &who.login)));
                y = nr.bottom();
            }
            measured = y + 16.0 - r.top();
        });
        if (measured - card.info_h).abs() > 0.5 {
            card.info_h = measured;
            ctx.request_repaint();
        }

        // Messages in this chat, count on the right.
        let (lx, rx, mut y) = if wide {
            (info_rect.right() + 8.0, full.right() - 16.0, below + 8.0)
        } else {
            (full.left() + 16.0, full.right() - 16.0, info_rect.bottom() + 8.0)
        };
        let painter = ui.painter().clone();
        let label = painter.layout_no_wrap("Messages".into(), text_sb(14.0), c.ink);
        painter.galley(pos2(lx, y + (24.0 - label.size().y) / 2.0), label, c.ink);
        let visible = card.rows.iter().filter(|r| !r.hidden(&prefs)).count();
        let n = painter.layout_no_wrap(visible.to_string(), theme::text(13.0), c.muted);
        painter.galley(pos2(rx - n.size().x, y + (24.0 - n.size().y) / 2.0), n, c.muted);
        y += 24.0 + 8.0;
        // The rows run to the window's edge, as in the main chat.
        let list = Rect::from_min_max(pos2(if wide { info_rect.right() - 8.0 } else { full.left() }, y), pos2(full.right(), full.bottom().max(y)));
        let mut open_for = None;
        if list.height() > 24.0 {
            if visible == 0 {
                let g = painter.layout_no_wrap("Nothing from them in this chat yet.".into(), theme::text(13.0), c.muted);
                painter.galley(pos2(lx, list.top()), g, c.muted);
            } else {
                {
                    let room = &self.rooms[ri];
                    let cx = LayoutCx {
                        colors: &room.name_colors,
                        shared: &room.live.shared,
                        avatars: &self.avatars,
                        room_id: &room.id,
                        room_name: &room.name,
                        mixed: room.mixed,
                    };
                    lay_out(&self.images, &mut card.rows, &mut card.text_cache, list.width(), &ui.painter_at(list), &cx);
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
        // Kick and YouTube names are mentioned as they show; their logins carry the platform.
        let mention = if who.plat == crate::platform::Platform::Twitch { login.clone() } else { who.name.replace(' ', "") };
        for a in asks {
            match a {
                Ask::Close => close = true,
                Ask::Copy(t) => {
                    ctx.copy_text(t);
                    card.copied_until = now + 1.5;
                }
                Ask::Open(url) => {
                    if open::that_detached(url).is_err() {
                        self.report(&ctx, "Couldn’t open the browser.", true);
                    }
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
                    if self.reply.as_ref().is_some_and(|(id, _)| crate::platform::Platform::of(id) != who.plat)
                        || !self.composer.is_empty() && self.typed_targets.as_deref() != Some(&[who.plat][..])
                    {
                        self.report(&ctx, format!("Finish the current draft before mentioning someone on {}.", who.plat.name()), true);
                        continue;
                    }
                    self.typed_targets = Some(vec![who.plat]);
                    let at = format!("@{} ", mention.trim_start_matches('@'));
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
            // The card already says which platform they're on, so the platform mark stays off it.
            ChatEvent::Msg { login: l, name, color, badges, .. } if *l == login => {
                Some((name.clone(), color.clone(), badges.iter().filter(|b| b.set != "platform").cloned().collect::<Vec<_>>()))
            }
            _ => None,
        });
        let seen = latest.is_some();
        let (name, color, badges) = latest.unwrap_or_else(|| (card.profile.as_ref().map_or(login.clone(), |p| p.name.clone()), String::new(), Vec::new()));
        let has = |sets: &[&str]| badges.iter().any(|b| sets.contains(&b.set.as_str()));
        let is_self = self.me.as_ref().is_some_and(|m| m.login == login || m.home == login);
        let is_broadcaster = login == room.login;
        let is_mod = has(&["moderator", "lead_moderator"]);
        let plat = crate::platform::Platform::of(&login);
        let twitch = plat == crate::platform::Platform::Twitch;
        // On Kick and YouTube the channel's owner carries a Broadcaster badge.
        let is_broadcaster = is_broadcaster || has(&["broadcaster"]);
        let prefs = crate::settings::get();
        Who {
            plat,
            name,
            name_col: if color.is_empty() { c.ink } else { name_color(&color) },
            is_vip: has(&["vip"]),
            is_mod,
            is_self,
            // Twitch lets mods act on viewers; only the broadcaster can act on another mod.
            can_moderate: room.moderator && !is_self && !is_broadcaster && (!is_mod || room.broadcaster),
            can_promote: room.broadcaster && !is_self && !is_broadcaster && twitch,
            blocked: prefs.is_blocked(&login),
            no_hl: prefs.no_highlight.contains(&login),
            channel: room.login.clone(),
            badges,
            seen,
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

/// A small muted heading over a group of keys. Returns where the group starts.
fn section(ui: &egui::Ui, label: &str, left: f32, top: f32) -> f32 {
    ui.painter().text(pos2(left, top + 8.0), Align2::LEFT_CENTER, label, text_sb(12.0), p().ink2);
    top + 16.0 + 8.0
}

/// One key on the card: its words, icon, look, hover text and what it asks for.
struct CardKey {
    label: String,
    icon: Option<&'static str>,
    tone: Tone,
    tip: String,
    ask: Ask,
    font: Option<egui::FontId>,
}

impl CardKey {
    fn new(label: impl Into<String>, icon: Option<&'static str>, tip: impl Into<String>, ask: Ask) -> Self {
        Self { label: label.into(), icon, tone: Tone::Plain, tip: tip.into(), ask, font: None }
    }

    fn tone(mut self, tone: Tone) -> Self {
        self.tone = tone;
        self
    }
}

/// Keys in rows across `w`: each row is filled edge to edge, and a key that doesn't fit starts
/// the next row. Returns the bottom.
fn key_rows(ui: &mut egui::Ui, salt: &str, keys: Vec<CardKey>, left: f32, top: f32, w: f32, asks: &mut Vec<Ask>) -> f32 {
    let gap = 6.0;
    let natural: Vec<f32> = keys.iter().map(|k| widgets::small_key_width_with(ui, &k.label, k.icon).max(KEY)).collect();
    // Break into rows by natural width.
    let mut rows: Vec<Vec<usize>> = vec![Vec::new()];
    let mut used = 0.0;
    for (i, nw) in natural.iter().enumerate() {
        let row = rows.last_mut().expect("there is always a row");
        let need = if row.is_empty() { *nw } else { used + gap + nw };
        if !row.is_empty() && need > w {
            rows.push(vec![i]);
            used = *nw;
        } else {
            row.push(i);
            used = need;
        }
    }
    let mut keys: Vec<Option<CardKey>> = keys.into_iter().map(Some).collect();
    let mut y = top;
    for row in rows.iter().filter(|r| !r.is_empty()) {
        let sum: f32 = row.iter().map(|&i| natural[i]).sum();
        let spare = (w - sum - gap * (row.len() as f32 - 1.0)).max(0.0) / row.len() as f32;
        let mut x = left;
        for &i in row {
            let Some(k) = keys[i].take() else { continue };
            let kw = (natural[i] + spare).min(w);
            let r = Rect::from_min_size(pos2(x, y), vec2(kw, KEY));
            let id = Id::unique(("card-key", salt, i));
            let resp = match &k.font {
                Some(f) => widgets::key_font_at(ui, r, id, &k.label, k.icon, f.clone(), k.tone, true),
                None => widgets::small_key_with(ui, r, id, &k.label, k.icon, k.tone, true),
            };
            if !k.tip.is_empty() {
                widgets::tip(ui.ctx(), &resp, &k.tip);
            }
            if resp.clicked() {
                asks.push(k.ask);
            }
            x += kw + gap;
        }
        y += KEY + gap;
    }
    y - gap
}

/// The words on a badge chip: Twitch's own title, shortened for the ones everyone knows.
fn badge_label(b: &crate::emotes::Badge) -> String {
    match b.set.as_str() {
        "broadcaster" => "Broadcaster".into(),
        "moderator" => "Moderator".into(),
        "lead_moderator" => "Lead moderator".into(),
        "vip" => "VIP".into(),
        "founder" => "Founder".into(),
        "subscriber" => match b.tier() {
            Some(t) if t > 1 => format!("Tier {t} subscriber"),
            _ => "Subscriber".into(),
        },
        _ if b.title.is_empty() => b.set.replace('_', " "),
        _ => b.title.clone(),
    }
}

/// A badge as Twitch draws it, with its name beside it. Returns the chip's width.
fn badge_chip(ui: &egui::Ui, images: &Images, at: Pos2, b: &crate::emotes::Badge, label: &str) -> f32 {
    let c = p();
    let painter = ui.painter();
    let g = painter.layout_no_wrap(label.to_string(), text_m(13.0), c.ink);
    let w = 4.0 + 20.0 + 8.0 + g.size().x + 8.0;
    let r = Rect::from_min_size(at, vec2(w, 28.0));
    painter.rect_filled(r, R_SM, c.bar);
    let icon = Rect::from_min_size(pos2(r.left() + 4.0, r.top() + 4.0), vec2(20.0, 20.0));
    if let Some((name, hue)) = crate::platform::parse_mark(&b.src) {
        let (fill, ink) = mark_colors(hue);
        painter.rect_filled(icon, 4.0, fill);
        icons::paint(painter, name, icon.center(), 14.0, ink);
    } else {
        match images.get(&b.src) {
            Some(a) => {
                painter.image(a.frame(0).0.id(), icon, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
            }
            None => {
                painter.rect_filled(icon, R_SM, c.barh);
            }
        }
    }
    painter.galley(pos2(icon.right() + 8.0, r.center().y - g.size().y / 2.0), g, c.ink);
    let resp = ui.interact(r, Id::unique(("card-badge", &b.set, &b.version)), Sense::hover());
    if !b.title.is_empty() && b.title != label {
        widgets::tip(ui.ctx(), &resp, &b.title);
    }
    w
}

/// Avatar 64, the name and @login beside it, then their Twitch badges as chips. Returns the bottom.
fn card_header(ui: &mut egui::Ui, images: &Images, profile: Option<&Profile>, who: &Who, left: f32, top: f32, w: f32) -> f32 {
    let c = p();
    let painter = ui.painter().clone();
    let av = Rect::from_min_size(pos2(left, top), vec2(64.0, 64.0));
    match profile.filter(|p| !p.avatar.is_empty()).and_then(|p| images.get(&p.avatar)) {
        Some(a) => {
            painter.add(
                egui::epaint::RectShape::filled(av, 32, Color32::WHITE).with_texture(a.frame(0).0.id(), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0))),
            );
        }
        None => {
            painter.circle_filled(av.center(), 32.0, c.bar);
            let letter = who.name.chars().next().unwrap_or('?').to_uppercase().to_string();
            painter.text(av.center(), Align2::CENTER_CENTER, letter, notch(24.0), who.name_col);
        }
    }
    let pt = av.right_bottom() - vec2(8.0, 8.0);
    painter.circle_filled(pt, 12.0, c.panel);
    platform_glyph(&painter, who.plat, pt, 15.0);
    let tx = av.right() + 16.0;
    let room = (left + w - tx).max(40.0);
    let mut lines: Vec<(Arc<Galley>, Color32)> = vec![(widgets::one_line(&painter, who.name.clone(), text_sb(20.0), who.name_col, room), who.name_col)];
    // "@login" only when it says something the name doesn't. Kick and YouTube say where instead.
    if who.plat == crate::platform::Platform::Twitch && who.name.to_lowercase() != who.login {
        lines.push((widgets::one_line(&painter, format!("@{}", who.login), theme::text(13.0), c.muted, room), c.muted));
    }
    if who.is_self {
        lines.push((widgets::one_line(&painter, "You", theme::text(13.0), c.muted, room), c.muted));
    }
    let h: f32 = lines.iter().map(|(g, _)| g.size().y).sum::<f32>() + 4.0 * (lines.len() as f32 - 1.0);
    let mut ty = av.center().y - h / 2.0;
    for (g, col) in lines {
        let gh = g.size().y;
        painter.galley(pos2(tx, ty), g, col);
        ty += gh + 4.0;
    }
    let mut bottom = av.bottom();

    // Their badges, as on Twitch, then Moomu Chat's own Blocked mark.
    let mut x = left;
    let mut y = bottom + 16.0;
    let mut any = false;
    for b in &who.badges {
        let label = badge_label(b);
        let cw = 4.0 + 20.0 + 8.0 + painter.layout_no_wrap(label.clone(), text_m(13.0), c.ink).size().x + 8.0;
        if x > left && x + cw > left + w {
            x = left;
            y += 28.0 + 8.0;
        }
        x += badge_chip(ui, images, pos2(x, y), b, &label) + 8.0;
        any = true;
    }
    if who.blocked {
        let tw = widgets::tag_width(&painter, "Blocked");
        if x > left && x + tw > left + w {
            x = left;
            y += 28.0 + 8.0;
        }
        widgets::tag(&painter, pos2(x, y + 2.0), None, Glyph::Icon("ban"), "Blocked");
        any = true;
    }
    if any {
        bottom = y + 28.0;
    }
    bottom
}

/// "Jul 17, 2020" from Twitch's "2020-07-17".
fn nice_day(day: &str) -> String {
    chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d").map(|d| d.format("%b %-d, %Y").to_string()).unwrap_or_else(|_| day.to_string())
}

/// About when a subscription that has run for `months` in all began. Twitch shares only the
/// count, so this lands mid-way through the month it most likely started in.
fn sub_start(months: u32, today: chrono::NaiveDate) -> Option<chrono::NaiveDate> {
    today.checked_sub_months(chrono::Months::new(months))?.checked_add_days(chrono::Days::new(15)).map(|d| d.min(today))
}

/// The Subscription fact and its hover text: what Twitch says for your own channel, else what
/// their badge says.
fn sub_text(check: &SubCheck, badge: Option<&crate::emotes::Badge>, seen: bool) -> (String, &'static str) {
    match (check, badge) {
        (SubCheck::Yes { tier, gift_from: Some(from) }, _) if !from.is_empty() => (format!("Tier {tier}, gift from {from}"), ""),
        (SubCheck::Yes { tier, gift_from: Some(_) }, _) => (format!("Tier {tier}, gifted"), ""),
        (SubCheck::Yes { tier, gift_from: None }, _) => (format!("Tier {tier}"), ""),
        (SubCheck::No, _) => ("Not subscribed".into(), ""),
        (_, Some(b)) if b.set == "founder" => ("Founder".into(), "One of the channel's first subscribers. Twitch doesn't share the tier."),
        (_, Some(b)) => (format!("Tier {}", b.tier().unwrap_or(1)), "From their subscriber badge in this chat"),
        (SubCheck::NoScope, None) => ("Sign in again to see".into(), "Sign out and sign in again so Twitch lets Moomu Chat see who subscribes to you"),
        (_, None) if seen => ("Not subscribed".into(), "Going by their badges in this chat"),
        (_, None) => ("Not known yet".into(), "Twitch shows this once they chat here"),
    }
}

/// Followers, account age, following and subscription, two to a row. Returns the bottom.
fn card_facts(ui: &mut egui::Ui, profile: Option<&Profile>, who: &Who, left: f32, top: f32, w: f32) -> f32 {
    let wait = || "Unavailable".to_string();
    let mut facts: Vec<(&str, String, String)> = if who.plat != crate::platform::Platform::Twitch {
        // Kick and YouTube share what their lines say, not followers or account age.
        let (label, none) = if who.plat == crate::platform::Platform::YouTube { ("Membership", "No badge") } else { ("Subscription", "No badge") };
        let value = match who.sub_badge() {
            Some(b) => b.title.clone(),
            None if who.seen => none.into(),
            None => "Not known yet".into(),
        };
        vec![("Chats on", who.plat.name().to_string(), String::new()), (label, value, "Going by their badges in this chat".into())]
    } else {
        Vec::new()
    };
    if !facts.is_empty() {
        return paint_facts(ui, facts, left, top, w);
    }
    facts = vec![
        ("Followers", profile.map_or_else(wait, |p| p.followers.map_or_else(wait, crate::lines::thousands)), String::new()),
        ("Account created", profile.map_or_else(wait, |p| if p.created.is_empty() { wait() } else { nice_day(&p.created) }), String::new()),
    ];
    match profile.map(|p| p.following_since.clone()) {
        None => facts.push(("Following since", wait(), String::new())),
        Some(Some(since)) => facts.push(("Following since", if since.is_empty() { "Not following".into() } else { nice_day(&since) }, String::new())),
        Some(None) => {}
    }
    let check = profile.map(|p| p.sub.clone()).unwrap_or_default();
    let badge = who.sub_badge();
    let (sub, tip) = sub_text(&check, badge, who.seen);
    facts.push(("Subscription", sub, tip.into()));
    let months = badge.and_then(|b| b.months).filter(|m| *m > 0);
    if let Some(m) = months {
        facts.push(("Subscribed for", if m == 1 { "1 month".into() } else { format!("{m} months") }, "Months in all, breaks left out".into()));
        let today = chrono::Local::now().date_naive();
        if let Some(d) = sub_start(m, today) {
            facts.push((
                "Subscribed since",
                format!("About {}", d.format("%b %Y")),
                "Twitch shares how many months, not the day it began. A break in the subscription makes the real start earlier.".into(),
            ));
        }
    }
    paint_facts(ui, facts, left, top, w)
}

/// Facts two to a row: a small label, the value under it. Returns the bottom.
fn paint_facts(ui: &mut egui::Ui, facts: Vec<(&str, String, String)>, left: f32, top: f32, w: f32) -> f32 {
    let c = p();
    let cw = (w - 16.0) / 2.0;
    let mut y = top;
    for (i, (label, value, tip)) in facts.into_iter().enumerate() {
        let x = left + (i % 2) as f32 * (cw + 16.0);
        if i > 0 && i % 2 == 0 {
            y += 40.0 + 16.0;
        }
        let painter = ui.painter();
        painter.text(pos2(x, y), Align2::LEFT_TOP, label, theme::text(12.0), c.muted);
        let v = widgets::one_line(painter, value, text_m(14.0), c.ink, cw);
        let vr = Rect::from_min_size(pos2(x, y + 16.0 + 4.0), vec2(v.size().x, 20.0));
        painter.galley(pos2(x, vr.top() + (20.0 - v.size().y) / 2.0), v, c.ink);
        if !tip.is_empty() {
            let resp = ui.interact(Rect::from_min_size(pos2(x, y), vec2(cw, 40.0)), Id::unique(("card-fact", label)), Sense::hover());
            widgets::tip(ui.ctx(), &resp, &tip);
        }
    }
    y + 40.0
}

/// Mention, Copy name and Open on its platform. Returns the bottom.
fn card_actions(ui: &mut egui::Ui, who: &Who, copied: bool, left: f32, top: f32, w: f32, asks: &mut Vec<Ask>) -> f32 {
    let mut keys = Vec::new();
    if !who.is_self {
        keys.push(CardKey::new("Mention", Some("at"), "Start a message to them in this chat", Ask::Mention));
    }
    let (label, icon) = if copied { ("Copied", "check") } else { ("Copy name", "copy") };
    let copy = if who.plat == crate::platform::Platform::Twitch { who.login.clone() } else { who.name.clone() };
    keys.push(CardKey::new(label, Some(icon), format!("Copy {copy} to the clipboard"), Ask::Copy(copy.clone())));
    let open = who.plat.name();
    keys.push(CardKey::new(open, Some("ext"), "Their channel, in your browser", Ask::Open(crate::platform::user_url(&who.login))));
    key_rows(ui, "chat", keys, left, top, w, asks)
}

/// Time outs, channel roles, then Unban and Ban apart from the rest. Returns the bottom.
fn card_moderation(ui: &mut egui::Ui, who: &Who, armed: bool, left: f32, top: f32, w: f32, asks: &mut Vec<Ask>) -> f32 {
    let mut y = top;
    if who.can_moderate || who.can_promote {
        let target = widgets::wrapped(ui.painter(), format!("{} · {}", who.plat.name(), who.name), text_sb(13.), p().ink, w, 3);
        y += target.size().y + 8.;
        ui.painter().galley(pos2(left, top), target, p().ink);
    }
    if who.can_moderate {
        y = section(ui, "Time out for", left, y);
        let keys = TIMEOUTS
            .iter()
            .filter(|(_, secs, _)| who.plat == crate::platform::Platform::Twitch || *secs >= 60)
            .map(|(label, secs, tip)| CardKey { font: Some(text_m(14.0)), ..CardKey::new(*label, None, *tip, Ask::Moderate("timeout", Some(*secs))) })
            .collect();
        // Six even keys in one row: these are narrow enough to always fit.
        y = even_row(ui, "timeout", keys, left, y, w, 4.0, asks) + 16.0;
    }
    let mut roles = Vec::new();
    if who.can_moderate && who.plat == crate::platform::Platform::Twitch {
        roles.push(CardKey::new("Shoutout", Some("star"), "Give them a shoutout in this chat", Ask::Moderate("shoutout", None)));
    }
    if who.can_promote {
        roles.push(if who.is_mod {
            CardKey::new("Remove mod", None, "Take away their moderator role", Ask::Moderate("unmod", None))
        } else {
            CardKey::new("Make mod", None, "Make them a moderator of your channel", Ask::Moderate("mod", None))
        });
        roles.push(if who.is_vip {
            CardKey::new("Remove VIP", None, "Take away their VIP role", Ask::Moderate("unvip", None))
        } else {
            CardKey::new("Make VIP", None, "Make them a VIP of your channel", Ask::Moderate("vip", None))
        });
    }
    if !roles.is_empty() {
        y = section(ui, "Channel", left, y);
        y = key_rows(ui, "roles", roles, left, y, w, asks) + 16.0;
    }
    if who.can_moderate {
        y = section(ui, "Channel access", left, y);
        let ban = if armed {
            CardKey::new("Confirm ban", Some("ban"), "Bans them from this chat until you unban them", Ask::Moderate("ban", None))
        } else {
            CardKey::new("Ban", Some("ban"), "Bans them from this chat until you unban them", Ask::ArmBan)
        };
        let keys = vec![
            CardKey::new("Unban", None, "Lets them chat here again", Ask::Moderate("unban", None)),
            ban.tone(if armed { Tone::Danger } else { Tone::QuietDanger }),
        ];
        y = even_row(ui, "ban", keys, left, y, w, 8.0, asks) + 16.0;
    }
    y - 16.0
}

/// Keys of one width side by side across `w`. Returns the bottom.
#[allow(clippy::too_many_arguments)]
fn even_row(ui: &mut egui::Ui, salt: &str, keys: Vec<CardKey>, left: f32, top: f32, w: f32, gap: f32, asks: &mut Vec<Ask>) -> f32 {
    let n = keys.len().max(1) as f32;
    let kw = (w - gap * (n - 1.0)) / n;
    for (i, k) in keys.into_iter().enumerate() {
        let r = Rect::from_min_size(pos2(left + i as f32 * (kw + gap), top), vec2(kw, KEY));
        let id = Id::unique(("card-even", salt, i));
        let resp = match &k.font {
            Some(f) => widgets::key_font_at(ui, r, id, &k.label, k.icon, f.clone(), k.tone, true),
            None => widgets::small_key_with(ui, r, id, &k.label, k.icon, k.tone, true),
        };
        if !k.tip.is_empty() {
            widgets::tip(ui.ctx(), &resp, &k.tip);
        }
        if resp.clicked() {
            asks.push(k.ask);
        }
    }
    top + KEY
}

/// Block, Ignore highlights and Notes: what Moomu Chat does with this person on this computer.
#[allow(clippy::too_many_arguments)]
fn card_personal(ui: &mut egui::Ui, who: &Who, notes_open: bool, has_note: bool, left: f32, top: f32, w: f32, asks: &mut Vec<Ask>) -> f32 {
    let keys = vec![
        CardKey::new(
            if who.blocked { "Blocked" } else { "Block" },
            None,
            if who.blocked { "Show their messages again" } else { "Hide their messages in Moomu Chat" },
            Ask::Block,
        )
        .tone(Tone::Toggle(who.blocked)),
        CardKey::new("Ignore highlights", None, if who.no_hl { "Highlight their messages again" } else { "Don't highlight their messages" }, Ask::Highlights)
            .tone(Tone::Toggle(who.no_hl)),
        CardKey::new(
            if has_note && !notes_open { "Notes \u{b7} 1" } else { "Notes" },
            Some("note"),
            if notes_open { "Hide notes" } else { "Notes about them, kept on this computer" },
            Ask::Notes,
        )
        .tone(Tone::Toggle(notes_open)),
    ];
    key_rows(ui, "personal", keys, left, top, w, asks)
}

/// The notes box: paper with a 1px edge at rest, raised with the 2px focus bar while typing.
fn notes_area(ui: &mut egui::Ui, r: Rect, text: &mut String, id: Id) {
    let c = p();
    let focused = ui.memory(|m| m.has_focus(id));
    ui.painter().rect_filled(r, R_SM, if focused { c.raised } else { c.paper });
    if focused {
        ui.painter().rect_stroke(r, R_SM, Stroke::new(1.0, c.focusbar), egui::StrokeKind::Inside);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emotes::Badge;

    fn badge(set: &str, version: &str, months: Option<u32>) -> Badge {
        Badge { set: set.into(), version: version.into(), months, title: String::new(), src: String::new(), srcset: String::new() }
    }

    #[test]
    fn a_subscription_starts_about_its_months_ago() {
        let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 5).unwrap();
        assert_eq!(sub_start(14, today).map(|d| d.format("%b %Y").to_string()), Some("Oct 2025".into()));
        assert_eq!(sub_start(1, today).map(|d| d.format("%b %Y").to_string()), Some("Nov 2026".into()));
        assert!(sub_start(0, today).is_some_and(|d| d <= today));
    }

    #[test]
    fn subscription_text_prefers_what_twitch_says() {
        let tier2 = badge("subscriber", "2012", Some(12));
        assert_eq!(sub_text(&SubCheck::Unknown, Some(&tier2), true).0, "Tier 2");
        assert_eq!(sub_text(&SubCheck::Yes { tier: 3, gift_from: None }, Some(&tier2), true).0, "Tier 3");
        assert_eq!(sub_text(&SubCheck::Yes { tier: 1, gift_from: Some("Kim".into()) }, None, false).0, "Tier 1, gift from Kim");
        assert_eq!(sub_text(&SubCheck::No, None, true).0, "Not subscribed");
        assert_eq!(sub_text(&SubCheck::Unknown, None, true).0, "Not subscribed");
        assert_eq!(sub_text(&SubCheck::Unknown, None, false).0, "Not known yet");
        assert_eq!(sub_text(&SubCheck::NoScope, None, true).0, "Sign in again to see");
        assert_eq!(sub_text(&SubCheck::Unknown, Some(&badge("founder", "0", Some(30))), true).0, "Founder");
    }

    #[test]
    fn badge_labels_name_the_tier() {
        assert_eq!(badge_label(&badge("subscriber", "3024", None)), "Tier 3 subscriber");
        assert_eq!(badge_label(&badge("subscriber", "6", None)), "Subscriber");
        assert_eq!(badge_label(&badge("moderator", "1", None)), "Moderator");
        assert_eq!(badge_label(&badge("glhf-pledge", "1", None)), "glhf-pledge");
        assert_eq!(nice_day("2020-07-17"), "Jul 17, 2020");
    }
}
