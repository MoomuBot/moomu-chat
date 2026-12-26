//! Channels: one room per Twitch chat the person is in, the tabs that switch between them, and
//! joining and leaving. Each room keeps its own lines, live band, people and scroll place, so a
//! tab comes back exactly as it was left.

use super::band::LiveState;
use super::widgets::{self, Tone};
use super::*;

/// One channel's chat as the window keeps it.
#[derive(Default)]
pub struct Room {
    pub draft: composer::Draft,
    pub history_draft: Vec<composer::Outgoing>,
    pub editor_id: u64,
    /// The channel's login, lowercase.
    pub login: String,
    /// Twitch's id for it, once joined.
    pub id: String,
    /// Its display name, once joined.
    pub name: String,
    pub rows: VecDeque<Row>,
    pub text_cache: TextCache,
    pub held: VecDeque<Row>,
    /// Height of rows dropped from the top since the last paint, so a scrolled-up view stays put.
    pub trim_px: std::cell::Cell<f32>,
    /// Messages that arrived while scrolled up.
    pub unseen: usize,
    pub at_bottom: bool,
    pub anchor: std::cell::Cell<Option<search::Anchor>>,
    pub seek: std::cell::Cell<Option<search::Anchor>>,
    pub find: search::Find,
    pub youtube_pause: Option<(&'static str, f64)>,
    pub jump: bool,
    pub loading: bool,
    /// Everyone's messages here, newest last, for their card.
    pub history: HashMap<String, VecDeque<Row>>,
    pub removed: VecDeque<String>,
    /// Logins that already chatted this stream, and those Twitch flagged.
    pub chatted: HashSet<String>,
    pub flagged: HashMap<String, Mark>,
    /// Name colours by login, for coloured mentions.
    pub name_colors: HashMap<String, String>,
    pub live: LiveState,
    pub catalog: super::catalog::Catalog,
    /// The person may moderate here: their own channel, or one they are a moderator in.
    pub moderator: bool,
    /// It is the person's own channel.
    pub broadcaster: bool,
    /// New messages since the tab was last open, and whether one of them highlights the person.
    pub unread: usize,
    pub mentioned: bool,
    /// Whether the channel is streaming, once Twitch has said.
    pub on_air: Option<bool>,
    /// Lines from more than one platform have shown here.
    pub mixed: bool,
}

impl Room {
    pub fn new(login: String) -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        // A fresh editor for a re-opened tab prevents undo crossing a room or a sign-in.
        static EDITOR: AtomicU64 = AtomicU64::new(1);
        Self {
            editor_id: EDITOR.fetch_add(1, Ordering::Relaxed),
            name: crate::platform::label(&login),
            login,
            at_bottom: true,
            loading: true,
            ..Self::default()
        }
    }

    /// Only emotes valid at the actual destination can appear in this draft.
    pub fn emote(&self, code: &str) -> Option<&PickEmote> {
        self.catalog.view.get(code)
    }

    /// Lets waiting lines into the list. `paused` holds them while the pointer moves over chat.
    pub fn release_held(&mut self, paused: bool) {
        if paused || self.held.is_empty() {
            return;
        }
        if !self.at_bottom {
            self.unseen += self.held.len();
        }
        self.rows.extend(self.held.drain(..));
        while self.rows.len() > MAX_ROWS {
            if let Some(r) = self.rows.pop_front() {
                self.trim_px.set(self.trim_px.get() + r.layout.as_ref().map_or(0.0, |l| l.height));
            }
        }
    }
}

/// The chats to be in when your own tab is `me`: the saved list, or your own chat the first time.
pub fn saved_channels(me: &str) -> Vec<String> {
    match &crate::settings::get().channels {
        Some(list) => {
            let mut out: Vec<String> = Vec::new();
            for c in list.iter().filter_map(|c| crate::platform::room_key(c)) {
                if !out.contains(&c) {
                    out.push(c);
                }
            }
            out
        }
        None if !me.is_empty() => vec![me.to_string()],
        None => Vec::new(),
    }
}

/// Where the join box is, and what it says.
#[derive(Default)]
pub struct JoinBox {
    pub open: bool,
    pub text: String,
    pub error: Option<String>,
    pub focus: bool,
}

/// What a press on a tab or its menu asks for.
#[derive(Clone, Copy, PartialEq)]
enum TabAct {
    Open(usize),
    Menu(usize, Pos2),
    Leave(usize),
}

/// A tab's right-click menu.
pub struct TabMenu {
    pub index: usize,
    pub at: Pos2,
}

const TAB_H: f32 = 32.0;
const TAB_GAP: f32 = 3.0;
const JOIN_W: f32 = 288.0;

impl App {
    /// The room on screen. With no channels it is an empty room that never fills.
    pub(super) fn room(&self) -> &Room {
        self.rooms.get(self.active).unwrap_or(&self.no_room)
    }

    pub(super) fn room_mut(&mut self) -> &mut Room {
        match self.rooms.get_mut(self.active) {
            Some(r) => r,
            None => &mut self.no_room,
        }
    }

    pub(super) fn room_index(&self, login: &str) -> Option<usize> {
        self.rooms.iter().position(|r| r.login == login)
    }

    /// Saves the tab order and the open tab, so the next launch opens the same chats.
    pub(super) fn save_channels(&self) {
        let mut s = crate::settings::get().as_ref().clone();
        let list: Vec<String> = self.rooms.iter().map(|r| r.login.clone()).collect();
        let active = self.room().login.clone();
        if s.channels.as_ref() != Some(&list) || s.active_channel != active {
            s.channels = Some(list);
            s.active_channel = active;
            crate::settings::set(s);
        }
    }

    /// Opens tab `i`: what was unread there is read now.
    pub(super) fn open_tab(&mut self, i: usize) {
        if i >= self.rooms.len() || i == self.active {
            return;
        }
        self.save_draft();
        self.active = i;
        self.restore_draft();
        self.ctx_menu = None;
        self.sel = None;
        let r = self.room_mut();
        r.unread = 0;
        r.mentioned = false;
        r.jump = r.at_bottom;
        self.save_channels();
    }

    /// Adds a tab for `input` and joins its chat; opens it when it is already there.
    pub(super) fn join_channel(&mut self, input: &str) -> Result<(), String> {
        let login = crate::platform::room_key(input).ok_or_else(|| "Type a Twitch name, or paste a Kick or YouTube link.".to_string())?;
        if let Some(i) = self.room_index(&login) {
            self.open_tab(i);
            return Ok(());
        }
        self.rooms.push(Room::new(login.clone()));
        let i = self.rooms.len() - 1;
        if i == 0 {
            self.active = usize::MAX;
        }
        self.open_tab(i);
        let b = self.backend.clone();
        self.spawn(async move { b.join(login).await });
        Ok(())
    }

    /// Closes tab `i` and leaves that chat.
    pub(super) fn leave_channel(&mut self, i: usize) {
        if i >= self.rooms.len() {
            return;
        }
        let closing_active = self.active == i;
        let room = self.rooms.remove(i);
        if self.card.as_ref().is_some_and(|c| c.channel == room.login) {
            self.card = None;
        }
        if self.active > i || (self.active == i && self.active >= self.rooms.len()) {
            self.active = self.active.saturating_sub(1);
        }
        self.ctx_menu = None;
        self.sel = None;
        if closing_active {
            self.restore_draft();
        }
        if let Some(r) = self.rooms.get_mut(self.active) {
            r.unread = 0;
            r.mentioned = false;
        }
        let b = self.backend.clone();
        let login = room.login;
        self.spawn(async move { b.leave(&login).await });
        self.save_channels();
    }

    /// Moves tab `i` by `by` places, keeping the open tab open.
    pub(super) fn move_tab(&mut self, i: usize, by: isize) {
        let n = self.rooms.len();
        let Some(j) = i.checked_add_signed(by).filter(|j| *j < n) else { return };
        if i >= n {
            return;
        }
        self.rooms.swap(i, j);
        if self.active == i {
            self.active = j;
        } else if self.active == j {
            self.active = i;
        }
        self.save_channels();
    }

    /// The tabs, a key to join another chat, then Keep on top and Settings on the right. Tabs
    /// that don't fit scroll sideways under the wheel; the keys never move.
    pub(super) fn channel_tabs(&mut self, ui: &mut egui::Ui, rect: Rect, keys_left: f32) {
        let ctx = ui.ctx().clone();
        let c = p();
        let cy = rect.center().y;
        let prefs = crate::settings::get();
        // Room for the tabs: from 16 in, up to the join key.
        let join = Rect::from_min_size(pos2(keys_left - KEY, cy - KEY / 2.0), vec2(KEY, KEY));
        let strip = Rect::from_min_max(pos2(rect.left() + 8.0, rect.top()), pos2(join.left(), rect.bottom()));
        let painter = ui.painter_at(strip);
        // Every tab is measured in the open tab's weight, so opening one never moves the others.
        let widths: Vec<(Arc<Galley>, f32)> = self
            .rooms
            .iter()
            .enumerate()
            .map(|(i, r)| {
                let wide = widgets::one_line(&painter, r.name.clone(), text_sb(14.0), c.ink, (strip.width() - 52.0).clamp(50.0, 192.0));
                let g = if i == self.active { wide.clone() } else { widgets::one_line(&painter, r.name.clone(), text_m(14.0), c.muted, wide.size().x) };
                (g, 9.0 + 16.0 + 7.0 + wide.size().x + 10.0)
            })
            .collect();
        let total: f32 = widths.iter().map(|w| w.1).sum::<f32>() + TAB_GAP * widths.len().saturating_sub(1) as f32;
        let room_w = strip.width();
        let max_off = (total - room_w).max(0.0);
        let off_id = Id::unique("tab-scroll");
        let mut off: f32 = ctx.data(|d| d.get_temp(off_id)).unwrap_or(0.0);
        if ui.rect_contains_pointer(strip) {
            let d = ctx.input(|i| i.smooth_scroll_delta);
            off -= if d.x != 0.0 { d.x } else { d.y };
        }
        // Keep the open tab in view when it changes.
        let shown_id = Id::unique("tab-shown");
        let shown: Option<usize> = ctx.data(|d| d.get_temp(shown_id));
        if shown != Some(self.active) {
            let start: f32 = widths.iter().take(self.active).map(|w| w.1 + TAB_GAP).sum();
            let end = start + widths.get(self.active).map_or(0.0, |w| w.1);
            if start < off {
                off = start;
            } else if end > off + room_w {
                off = end - room_w;
            }
            ctx.data_mut(|d| d.insert_temp(shown_id, self.active));
        }
        off = off.clamp(0.0, max_off);
        ctx.data_mut(|d| d.insert_temp(off_id, off));

        let mut act: Option<TabAct> = None;
        let mut x = strip.left() - off;
        for (i, (room, (g, w))) in self.rooms.iter().zip(widths.iter()).enumerate() {
            let r = Rect::from_min_size(pos2(x, cy - TAB_H / 2.0), vec2(*w, TAB_H));
            x += w + TAB_GAP;
            if r.right() < strip.left() || r.left() > strip.right() {
                continue;
            }
            let hit = r.expand2(vec2(TAB_GAP / 2.0, (KEY - TAB_H) / 2.0)).intersect(strip);
            let id = Id::unique(("tab", room.login.as_str()));
            let resp = ui.interact(hit, id, Sense::click());
            let on = i == self.active;
            let t = hover_t(&ctx, id.with("h"), resp.hovered());
            let plat = crate::platform::Platform::of(&room.login);
            let state = if room.loading {
                "Joining"
            } else {
                match room.on_air {
                    Some(true) => "Live",
                    Some(false) => "Offline",
                    None => "",
                }
            };
            let fill = if resp.is_pointer_button_down_on() { c.barp } else { mix(Color32::TRANSPARENT, c.bar, t) };
            painter.rect_filled(r, R_SM, fill);
            if on {
                let y = rect.bottom() - 2.0;
                painter.rect_filled(Rect::from_min_size(pos2(r.left() + 6.0, y), vec2(r.width() - 12.0, 2.0)), 1.0, c.focusbar);
            }
            if room.login == self.me.as_ref().map_or("", |m| m.home.as_str()) && self.send_targets_for(room).len() > 1 {
                icons::paint(&painter, "chat", pos2(r.left() + 16.0, cy), 17.0, if on { theme::accent_text() } else { c.muted });
            } else {
                platform_glyph(&painter, plat, pos2(r.left() + 16.0, cy), 15.0);
            }
            painter.galley(pos2(r.left() + 32.0, cy - g.size().y / 2.0), g.clone(), if on { c.ink } else { c.muted });
            if prefs.unread_dots && !on && (room.unread > 0 || room.mentioned) {
                // In the pill's top right corner, so it takes no room and opening a tab moves nothing.
                let dot = pos2(r.right() - 6.0, r.top() + 6.0);
                painter.circle_filled(dot, 3.0, if room.mentioned { c.danger } else { c.ink2 });
            }
            if resp.has_focus() {
                painter.rect_stroke(r, R_SM, Stroke::new(1.0, c.focusbar), egui::StrokeKind::Inside);
            }
            let mut tip = room.name.clone();
            if self.send_targets_for(room).len() > 1 {
                tip.push_str(" (merged chat)");
            } else {
                tip.push_str(" on ");
                tip.push_str(plat.name());
            }
            if !state.is_empty() {
                tip.push_str(", ");
                tip.push_str(state);
            }
            if room.broadcaster {
                tip.push_str(", your channel");
            } else if room.moderator {
                tip.push_str(", you moderate");
            }
            if room.mentioned {
                tip.push_str(", mentions you");
            } else if room.unread > 0 {
                tip.push_str(&format!(", {} new", if room.unread > 99 { "99+".into() } else { room.unread.to_string() }));
            }
            widgets::tip(&ctx, &resp, &tip);
            if resp.hovered() {
                ctx.set_cursor_icon(CursorIcon::PointingHand);
            }
            if resp.clicked() {
                act = Some(TabAct::Open(i));
            } else if resp.middle_clicked() {
                act = Some(TabAct::Leave(i));
            } else if resp.secondary_clicked() {
                act = Some(TabAct::Menu(i, ctx.input(|inp| inp.pointer.interact_pos()).unwrap_or(r.left_bottom())));
            }
        }
        // Fades at the cut edges say there are more tabs that way.
        let fade = |x0: f32, x1: f32, from_left: bool| {
            let steps = 8;
            for s in 0..steps {
                let a = (s as f32 + 0.5) / steps as f32;
                let alpha = if from_left { 1.0 - a } else { a };
                let w = (x1 - x0) / steps as f32;
                let rr = Rect::from_min_max(pos2(x0 + w * s as f32, rect.top()), pos2(x0 + w * (s + 1) as f32, rect.bottom()));
                painter.rect_filled(rr, 0.0, c.paper.gamma_multiply(alpha));
            }
        };
        if off > 0.5 {
            fade(strip.left(), strip.left() + 24.0, true);
        }
        if off < max_off - 0.5 {
            fade(strip.right() - 24.0, strip.right(), false);
        }

        let join_tip = if self.rooms.is_empty() { "Join a chat" } else { "Join another chat" };
        let join_tone = if self.join_box.open { Tone::Toggle(true) } else { Tone::Quiet };
        if widgets::icon_key(ui, join, Id::unique("join-key"), "plus", 17.0, join_tip, join_tone).clicked() {
            self.join_box.open = !self.join_box.open;
            self.join_box.focus = self.join_box.open;
            self.join_box.error = None;
        }
        let ctrl = ctx.input(|i| i.modifiers.command);
        if ctrl && ctx.input(|i| i.key_pressed(Key::T)) {
            self.join_box.open = true;
            self.join_box.focus = true;
            self.join_box.error = None;
        }
        // Ctrl+Tab and Ctrl+Shift+Tab step through tabs; Ctrl+1 to 9 pick one.
        if ctrl && !self.rooms.is_empty() {
            let n = self.rooms.len();
            if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Tab)) {
                act = Some(TabAct::Open((self.active + 1) % n));
            } else if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Tab)) {
                act = Some(TabAct::Open((self.active + n - 1) % n));
            }
            let nums = [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9];
            for (k, key) in nums.iter().enumerate() {
                if ctx.input(|i| i.key_pressed(*key)) {
                    act = Some(TabAct::Open(if k == 8 { n - 1 } else { k.min(n - 1) }));
                }
            }
        }
        match act {
            Some(TabAct::Open(i)) => self.open_tab(i),
            Some(TabAct::Leave(i)) => self.leave_channel(i),
            Some(TabAct::Menu(i, at)) => self.tab_menu = Some(TabMenu { index: i, at }),
            None => {}
        }
        self.join_popover(&ctx, join);
        self.tab_menu_ui(&ctx);
    }

    /// The box under the join key: a channel name and Join.
    fn join_popover(&mut self, ctx: &egui::Context, key: Rect) {
        if !self.join_box.open {
            return;
        }
        let c = p();
        let screen = ctx.content_rect();
        let x = (key.right() - JOIN_W).clamp(screen.left() + 8.0, (screen.right() - JOIN_W - 8.0).max(screen.left() + 8.0));
        let at = pos2(x, key.bottom() + 4.0);
        let field_id = Id::unique("join-field");
        let mut submit = false;
        let mut close = ctx.input(|i| i.key_pressed(Key::Escape));
        let area = egui::Area::new(Id::unique("join-box")).order(Order::Foreground).fixed_pos(at).show(ctx, |ui| {
            widgets::float_frame(16).show(ui, |ui| {
                ui.set_width(JOIN_W - 32.0);
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                let w = ui.available_width();
                let (hr, _) = ui.allocate_exact_size(vec2(w, 24.0), Sense::hover());
                ui.painter().text(pos2(hr.left(), hr.center().y), Align2::LEFT_CENTER, "Join a chat", head(16.0), c.ink);
                ui.add_space(4.0);
                let note = widgets::wrapped(
                    ui.painter(),
                    "Enter a Twitch name, Kick link or YouTube link. Other Kick rooms are send only. YouTube needs an open live chat.",
                    theme::text(13.0),
                    c.muted,
                    w,
                    5,
                );
                let (nr, _) = ui.allocate_exact_size(vec2(w, note.size().y), Sense::hover());
                ui.painter().galley(nr.min, note, c.muted);
                ui.add_space(16.0);
                let jw = widgets::key_width(ui, "Join", None);
                let (row, _) = ui.allocate_exact_size(vec2(w, KEY), Sense::hover());
                let field = Rect::from_min_max(pos2(row.left(), row.center().y - 16.0), pos2(row.right() - jw - 8.0, row.center().y + 16.0));
                let resp =
                    widgets::field_at(ui, field, field_id, &mut self.join_box.text, "Channel name", theme::text(14.0), true, self.join_box.error.is_some());
                if std::mem::take(&mut self.join_box.focus) {
                    resp.request_focus();
                }
                if resp.changed() {
                    self.join_box.error = None;
                }
                if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    submit = true;
                }
                let kr = Rect::from_min_size(pos2(row.right() - jw, row.top()), vec2(jw, KEY));
                let has_text = !self.join_box.text.trim().is_empty();
                if widgets::key_at(ui, kr, Id::unique("join-go"), "Join", None, Tone::Primary, has_text).clicked() {
                    submit = true;
                }
                if let Some(e) = &self.join_box.error {
                    ui.add_space(8.0);
                    let g = widgets::wrapped(ui.painter(), e.clone(), theme::text(13.0), c.danger, w, 3);
                    let (er, _) = ui.allocate_exact_size(vec2(w, g.size().y), Sense::hover());
                    ui.painter().galley(er.min, g, c.danger);
                }
            });
        });
        if submit {
            let text = self.join_box.text.clone();
            match self.join_channel(&text) {
                Ok(()) => {
                    self.join_box = JoinBox::default();
                    self.focus_composer = true;
                }
                Err(e) => {
                    self.join_box.error = Some(e);
                    self.join_box.focus = true;
                }
            }
        }
        let pressed_outside =
            ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|pt| !area.response.rect.contains(pt) && !key.contains(pt)));
        if close || pressed_outside {
            close = true;
        }
        if close {
            self.join_box.open = false;
            self.join_box.error = None;
        }
    }

    /// Right-click on a tab: move it, or leave that chat.
    fn tab_menu_ui(&mut self, ctx: &egui::Context) {
        let Some(m) = &self.tab_menu else { return };
        let (i, at) = (m.index, m.at);
        if i >= self.rooms.len() {
            self.tab_menu = None;
            return;
        }
        let n = self.rooms.len();
        let screen = ctx.content_rect();
        let w = 224.0;
        let x = at.x.clamp(screen.left() + 8.0, (screen.right() - w - 8.0).max(screen.left() + 8.0));
        let mut picked: Option<u8> = None;
        let area = egui::Area::new(Id::unique("tab-menu")).order(Order::Foreground).fixed_pos(pos2(x, at.y.max(TITLEBAR + 8.0))).show(ctx, |ui| {
            widgets::float_frame(4).show(ui, |ui| {
                ui.set_width(w - 8.0);
                ui.spacing_mut().item_spacing.y = 0.0;
                if i > 0 && widgets::menu_row(ui, None, "Move left", false, false).clicked() {
                    picked = Some(0);
                }
                if i + 1 < n && widgets::menu_row(ui, None, "Move right", false, false).clicked() {
                    picked = Some(1);
                }
                let open_label = format!("Open on {}", crate::platform::Platform::of(&self.rooms[i].login).name());
                if widgets::menu_row(ui, Some("ext"), &open_label, false, false).clicked() {
                    picked = Some(3);
                }
                widgets::menu_sep(ui);
                if widgets::menu_row(ui, Some("x"), "Leave chat", true, false).clicked() {
                    picked = Some(2);
                }
            });
        });
        match picked {
            Some(0) => self.move_tab(i, -1),
            Some(1) => self.move_tab(i, 1),
            Some(2) => self.leave_channel(i),
            Some(3) => {
                let _ = open::that_detached(crate::platform::chat_url(&self.rooms[i].login));
            }
            _ => {}
        }
        let outside = ctx.input(|inp| inp.pointer.any_pressed() && inp.pointer.interact_pos().is_some_and(|pt| !area.response.rect.contains(pt)));
        if picked.is_some() || outside || ctx.input(|inp| inp.key_pressed(Key::Escape)) {
            self.tab_menu = None;
        }
    }

    /// The chat area with no channels open: a short way to join one.
    pub(super) fn no_channels(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let c = p();
        let painter = ui.painter_at(rect);
        let w = 288.0_f32.min(rect.width() - 32.0).max(1.0);
        let mine = self.me.as_ref().map(|m| m.home.clone()).unwrap_or_default();
        let needs_platform = mine.is_empty() && self.workspace.is_some();
        let twitch_permission = needs_platform && matches!(self.problem, Some((Problem::Allow, _)));
        let (heading, message) = if twitch_permission {
            ("Allow Twitch chat", "Moomu needs permission to read and send messages in your Twitch chat.")
        } else if needs_platform {
            ("Connect a chat", "Choose a streaming account in Moomu. Its chat will open here when it’s ready.")
        } else {
            ("You aren't in any chats", "Join your own channel or any other to read and talk in its chat.")
        };
        let title = painter.layout_no_wrap(heading.into(), text_m(14.0), c.ink);
        let mut job = LayoutJob::single_section(message.into(), fmt(theme::text(13.0), c.muted));
        job.wrap.max_width = w;
        job.halign = egui::Align::Center;
        let body = painter.layout_job(job);
        let label = if twitch_permission {
            "Allow on Twitch".to_string()
        } else if needs_platform {
            "Open Connections".to_string()
        } else if mine.is_empty() {
            "Join a chat".to_string()
        } else {
            format!("Join {}", crate::platform::bare(&mine).trim_start_matches('@'))
        };
        let kw = widgets::key_width(ui, &label, None);
        let h = 40.0 + 8.0 + 20.0 + body.size().y + 16.0 + KEY;
        let top = rect.center().y - h / 2.0;
        let sq = Rect::from_center_size(pos2(rect.center().x, top + 20.0), vec2(40.0, 40.0));
        painter.rect_filled(sq, R_SM, c.bar);
        icons::paint(&painter, "chat", sq.center(), 24.0, c.ink2);
        painter.galley(pos2(rect.center().x - title.size().x / 2.0, sq.bottom() + 8.0 + (20.0 - title.size().y) / 2.0), title, c.ink);
        let by = sq.bottom() + 8.0 + 20.0;
        painter.galley(pos2(rect.center().x, by), body.clone(), c.muted);
        let kr = Rect::from_min_size(pos2(rect.center().x - kw / 2.0, by + body.size().y + 16.0), vec2(kw, KEY));
        if widgets::key_at(ui, kr, Id::unique("join-own"), &label, None, Tone::Primary, true).clicked() {
            if twitch_permission {
                if let Some(url) = self.allow_url.clone() {
                    let b = self.backend.clone();
                    self.spawn(async move { b.allow_on_twitch(url).await });
                }
            } else if needs_platform {
                self.open_dashboard(ui.ctx(), crate::moomu::Page::Connections);
            } else if mine.is_empty() {
                self.join_box.open = true;
                self.join_box.focus = true;
            } else if let Err(e) = self.join_channel(&mine) {
                self.report(ui.ctx(), e, true);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(n: usize) -> VecDeque<Row> {
        (0..n as u64).map(|i| Row::new(i, ChatEvent::Sys { text: format!("line {i}") })).collect()
    }

    #[test]
    fn held_lines_wait_while_paused_then_land_once() {
        let mut r = Room::new("chan".into());
        r.held = rows(3);
        r.release_held(true);
        assert_eq!((r.rows.len(), r.held.len()), (0, 3));
        r.release_held(false);
        assert_eq!((r.rows.len(), r.held.len(), r.unseen), (3, 0, 0));
    }

    #[test]
    fn a_scrolled_up_room_counts_what_it_missed_and_keeps_its_cap() {
        let mut r = Room::new("chan".into());
        r.at_bottom = false;
        r.held = rows(MAX_ROWS + 50);
        r.release_held(false);
        assert_eq!(r.unseen, MAX_ROWS + 50);
        assert_eq!(r.rows.len(), MAX_ROWS);
    }
}
