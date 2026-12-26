//! The chat box: reply bar, the field with its platform and emote keys, Tab completion, sent
//! history, the list of emotes or chat bot commands that opens while one is typed, and the
//! emote picker that opens over chat.

use super::widgets::{self, Tone};
use super::*;
use crate::backend::PickEmote;
use crate::commands::{self, Level};
use crate::platform::Platform;
use std::sync::mpsc;
use std::time::{Duration, Instant};

const RECENT_MAX: usize = 24;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum Tab {
    #[default]
    Recent,
    Set(&'static str),
    Emoji,
}

impl Tab {
    fn label(self) -> &'static str {
        match self {
            Self::Recent => "Recent",
            Self::Set("BetterTTV") => "BTTV",
            Self::Set("FrankerFaceZ") => "FFZ",
            Self::Set(name) => name,
            Self::Emoji => "Emoji",
        }
    }
}

type Sections = Vec<(String, Vec<Cell>)>;

#[derive(Default)]
pub struct Picker {
    pub open: bool,
    tab: Tab,
    query: String,
    hover: Option<Cell>,
    focus_search: bool,
    // A scrolling or animated grid only needs to paint visible cells.
    // Never rebuild thousands of emoji and their URLs on every frame.
    grid: Option<Arc<Sections>>,
}

impl Picker {
    pub(super) fn invalidate(&mut self, destination_changed: bool) {
        self.grid = None;
        self.hover = None;
        if destination_changed {
            self.tab = Tab::Recent;
        }
    }
}

#[derive(Clone)]
struct Cell {
    /// What picking it types.
    insert: String,
    url: String,
    name: String,
    set: String,
}

/// One row of the list over the message box.
#[derive(Clone)]
enum Pick {
    Emote(Cell),
    Command(commands::Match),
}

impl Pick {
    /// What picking it types.
    fn insert(&self) -> String {
        match self {
            Pick::Emote(c) => c.insert.clone(),
            Pick::Command(m) => format!("!{}", m.word),
        }
    }
}

/// The list that opens over the message box while ":name" or a "!command" is typed.
#[derive(Default)]
pub struct Suggest {
    /// Where the ":" or "!" is, in chars, and what follows it.
    start: usize,
    query: String,
    /// Changing the recipient or role updates an open list, even without typing.
    command_context: Option<(Level, Vec<Platform>)>,
    items: Vec<Pick>,
    /// Includes empty searches so a miss is only computed once per word.
    searched: bool,
    /// The one Tab or Enter would take.
    i: usize,
    /// The word whose list Esc closed; it stays closed until another word is typed.
    closed_at: Option<usize>,
    /// Where the list was last drawn, so a press on it isn't taken for a press elsewhere.
    rect: Option<Rect>,
    /// Which command list the rows came from, so they follow it when it changes.
    from: u64,
}

impl Suggest {
    fn is_open(&self) -> bool {
        !self.items.is_empty()
    }

    fn close(&mut self) {
        if self.is_open() {
            self.closed_at = Some(self.start);
        }
        self.items.clear();
        self.searched = false;
        self.rect = None;
    }

    /// The row Enter would take is exactly the command typed, so Enter sends it.
    fn typed_exactly(&self) -> bool {
        self.command_context.is_some() && matches!(self.items.get(self.i), Some(Pick::Command(m)) if m.word.eq_ignore_ascii_case(&self.query))
    }
}

/// A channel's chat bot commands, as Moomu last sent them.
struct Known {
    list: Arc<Vec<commands::Command>>,
    asked: Instant,
    waiting: Option<mpsc::Receiver<Result<Vec<commands::Command>, String>>>,
}

/// Commands by authenticated owner key or by public Twitch login. Asked for on open, again
/// every few minutes, and sooner when "!" is typed, so a command added on the dashboard shows
/// up here within half a minute.
#[derive(Default)]
pub struct BotCommands {
    by_login: HashMap<String, Known>,
    /// Goes up whenever a list changes.
    version: u64,
}

/// How old a list may get before it is asked for again: while chat is open, and while "!" is
/// being typed.
const COMMANDS_FRESH: Duration = Duration::from_secs(300);
const COMMANDS_TYPING: Duration = Duration::from_secs(30);

impl BotCommands {
    pub(super) fn invalidate_owner(&mut self) {
        // Dropping any old receivers prevents in-flight responses restoring stale commands.
        self.by_login.retain(|key, _| !key.starts_with("owner:"));
        self.version += 1;
    }

    fn get(&self, login: &str) -> Option<Arc<Vec<commands::Command>>> {
        self.by_login.get(login).map(|k| Arc::clone(&k.list))
    }

    /// Asks Moomu for `login`'s commands, unless a list younger than `fresh` is here or an
    /// answer is on its way.
    fn want(&mut self, rt: &tokio::runtime::Handle, ctx: &egui::Context, backend: &Arc<crate::backend::Backend>, login: &str, fresh: Duration) {
        if let Some(k) = self.by_login.get(login) {
            if k.waiting.is_some() || k.asked.elapsed() < fresh {
                return;
            }
        }
        let (tx, rx) = mpsc::channel();
        let (c, who, b) = (ctx.clone(), login.to_string(), backend.clone());
        rt.spawn(async move {
            let got = if let Some(key) = who.strip_prefix("owner:") {
                b.own_commands(key).await
            } else {
                match crate::moomu::http_client() {
                    Ok(http) => commands::fetch(&http, &who).await,
                    Err(e) => Err(e),
                }
            };
            let _ = tx.send(got);
            c.request_repaint();
        });
        let k = self.by_login.entry(login.to_string()).or_insert_with(|| Known { list: Arc::default(), asked: Instant::now(), waiting: None });
        k.asked = Instant::now();
        k.waiting = Some(rx);
    }

    /// Takes in the answers that arrived. A failed ask keeps the list there was.
    pub(super) fn receive(&mut self) {
        for (login, k) in self.by_login.iter_mut() {
            let Some(rx) = &k.waiting else { continue };
            match rx.try_recv() {
                Ok(Ok(list)) => {
                    k.waiting = None;
                    if *k.list != list {
                        k.list = Arc::new(list);
                        self.version += 1;
                    }
                }
                Ok(Err(e)) => {
                    log::info!("commands for {login}: {e}");
                    k.waiting = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => k.waiting = None,
            }
        }
    }
}

/// Emotes in the message box are drawn 24 tall.
const INLINE_H: f32 = 24.0;
/// Rows in the emote list at most.
const SUGGEST_MAX: usize = 8;

/// The word the caret is at the end of, when it opens a list: ":" and two or more more
/// characters for an emote, or "!" and what follows it at the start of the message for a chat
/// bot command. Where the ":" or "!" is, in chars, whether it is a command, and what follows.
fn trigger_word(text: &str, caret: usize) -> Option<(usize, bool, String)> {
    let chars: Vec<char> = text.chars().collect();
    if caret > chars.len() {
        return None;
    }
    let start = chars[..caret].iter().rposition(|c| c.is_whitespace()).map_or(0, |i| i + 1);
    let word = &chars[start..caret];
    let (first, rest) = word.split_first()?;
    let name = rest.iter().all(|c| c.is_alphanumeric() || *c == '_');
    // The bot reads a command only at the start of a message, spaces before it aside.
    let command = *first == '!' && name && chars[..start].iter().all(|c| c.is_whitespace());
    let emote = *first == ':' && rest.len() >= 2 && rest.iter().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-'));
    (command || emote).then(|| (start, command, rest.iter().collect()))
}

/// Where an emote is from, in a word or two, for the end of its row in the list.
fn short_set(set: &str) -> &str {
    set.split(',').next().unwrap_or(set)
}

fn editor_line(ui: &egui::Ui, font: &egui::FontId, emotes: bool) -> f32 {
    let natural = ui.fonts_mut(|f| f.row_height(font)) + ui.spacing().extra_text_line_spacing;
    natural.max(theme::reading_line()).max(if emotes { INLINE_H } else { 0.0 })
}

/// The message box's text, laid out with room for each emote. An emote's placeholder is laid
/// out as a space, and the character after it (always a space) starts far enough on to leave
/// the emote's width; the box then paints the emote in that gap.
fn inline_galley(ui: &egui::Ui, text: &str, font: &egui::FontId, ink: Color32, widths: &HashMap<char, f32>, wrap: f32) -> Arc<Galley> {
    let row = editor_line(ui, font, !widths.is_empty());
    let mut format = TextFormat::simple(font.clone(), ink);
    format.line_height = Some(row);
    let mut job = LayoutJob { keep_trailing_whitespace: true, ..Default::default() };
    job.wrap.max_width = wrap.max(1.0);
    if widths.is_empty() {
        job.append(text, 0.0, format);
        return ui.fonts_mut(|f| f.layout_job(job));
    }
    let space = ui.fonts_mut(|f| f.glyph_width(font, ' '));
    let mut run = String::new();
    let mut lead = 0.0_f32;
    for ch in text.chars() {
        match widths.get(&ch) {
            Some(w) => {
                if !run.is_empty() {
                    job.append(&run, lead, format.clone());
                    run.clear();
                    lead = 0.0;
                }
                job.append(" ", lead, format.clone());
                lead = (w - space).max(0.0);
            }
            None => run.push(ch),
        }
    }
    if !run.is_empty() {
        job.append(&run, lead, format);
    }
    ui.fonts_mut(|f| f.layout_job(job))
}

pub struct Completion {
    pub start: usize,
    pub after: String,
    pub options: Vec<String>,
    pub i: usize,
}

/// The emote set and service a picker emote belongs to, for the footer.
fn emote_cell(e: &PickEmote) -> Cell {
    let service = Tab::Set(e.e.by).label();
    let set = if e.e.global {
        format!("{service}, global")
    } else if e.e.by == "Twitch" {
        "Twitch, your emotes".to_string()
    } else {
        format!("{service}, channel")
    };
    Cell { insert: e.code.clone(), url: e.e.src.clone(), name: e.code.clone(), set }
}

fn emoji_cell(e: &'static emojis::Emoji) -> Option<Cell> {
    let (url, _) = emoji(e.as_str())?;
    Some(Cell { insert: e.as_str().to_string(), url, name: e.name().to_string(), set: "Emoji".into() })
}

fn group_name(g: emojis::Group) -> &'static str {
    use emojis::Group as G;
    match g {
        G::SmileysAndEmotion => "Smileys and emotion",
        G::PeopleAndBody => "People and body",
        G::AnimalsAndNature => "Animals and nature",
        G::FoodAndDrink => "Food and drink",
        G::TravelAndPlaces => "Travel and places",
        G::Activities => "Activities",
        G::Objects => "Objects",
        G::Symbols => "Symbols",
        G::Flags => "Flags",
    }
}

fn platform_max_len(p: Platform) -> usize {
    match p {
        Platform::YouTube => crate::youtube::MAX_LEN,
        Platform::Kick => crate::kick::MAX_LEN,
        Platform::Twitch => 500,
    }
}

/// Editing state is parked in the old room when a tab changes. Only the visible editor
/// interacts with egui. Its undo stack is keyed to the lifetime of the room.
#[derive(Default)]
pub(super) struct Draft {
    text: String,
    reply: Option<(String, String)>,
    pick: Option<Vec<Platform>>,
    targets: Option<Vec<Platform>>,
    inline: super::inline::Inline,
    sent_at: Option<usize>,
}

impl Draft {
    pub(super) fn reset_pick(&mut self) {
        self.pick = None;
    }
}

#[derive(Clone)]
pub(super) struct Outgoing {
    attempt: u64,
    text: String,
    reply: Option<(String, String)>,
    recipients: Vec<Platform>,
    failed: bool,
}

/// Account loss may be temporary. Keep only unsent text in memory, never the
/// previous account's undo stack, history, or credentials. Restore by exact
/// workspace and room, with the original recipients still pinned.
#[derive(Default)]
pub(super) struct DraftCache(std::collections::VecDeque<(String, String, Draft)>);

impl DraftCache {
    pub(super) fn keep(&mut self, owner: &crate::moomu::Me, rooms: &mut [Room]) {
        if owner.key.is_empty() {
            return;
        }
        for room in rooms {
            if room.draft.text.trim().is_empty() && room.draft.reply.is_none() {
                continue;
            }
            let mut d = std::mem::take(&mut room.draft);
            d.sent_at = None;
            self.0.retain(|(o, r, _)| o != &owner.key || r != &room.login);
            self.0.push_back((owner.key.clone(), room.login.clone(), d));
            if self.0.len() > 32 {
                self.0.pop_front();
            }
        }
    }

    pub(super) fn recover(&mut self, owner: &crate::moomu::Me, rooms: &mut [Room]) {
        for room in rooms {
            if let Some(i) = self.0.iter().position(|(o, r, _)| o == &owner.key && r == &room.login) {
                if let Some((_, _, draft)) = self.0.remove(i) {
                    if room.draft.text.is_empty() && room.draft.reply.is_none() {
                        room.draft = draft;
                    }
                }
            }
        }
    }
}

fn choices(targets: &[Platform]) -> Vec<Vec<Platform>> {
    let mut out: Vec<_> = targets.iter().map(|p| vec![*p]).collect();
    if let [a, b, c] = targets {
        out.extend([vec![*a, *b], vec![*a, *c], vec![*b, *c]]);
    }
    if targets.len() > 1 {
        out.push(targets.to_vec());
    }
    out
}

fn destinations(home: Platform, available: &[Platform], pick: Option<&[Platform]>, all: bool, reply: Option<&str>) -> Vec<Platform> {
    if let Some(id) = reply {
        return vec![Platform::of(id)];
    }
    match pick {
        Some(targets) => targets.to_vec(),
        None if all => available.to_vec(),
        None => vec![home],
    }
}

fn message_limit(recipients: &[Platform], reply: Option<&str>) -> usize {
    let limit = recipients.iter().copied().map(platform_max_len).min().unwrap_or(0);
    if recipients == [Platform::YouTube] {
        let prefix = reply.filter(|n| !n.is_empty()).map_or(0, |n| n.trim_start_matches('@').chars().count() + 2);
        limit.saturating_sub(prefix)
    } else {
        limit
    }
}

fn route_label(targets: &[Platform]) -> String {
    targets.iter().map(|p| p.name()).collect::<Vec<_>>().join(", ")
}

impl App {
    pub(super) fn freeze_drafts(&mut self) {
        self.save_draft();
        if let Some(owner) = &self.workspace {
            self.frozen_drafts.keep(owner, &mut self.rooms);
        }
    }

    pub(super) fn save_draft(&mut self) {
        if let Some(room) = self.rooms.get_mut(self.active) {
            room.draft = Draft {
                text: std::mem::take(&mut self.composer),
                reply: self.reply.take(),
                pick: self.send_pick.take(),
                targets: self.typed_targets.take(),
                inline: std::mem::take(&mut self.inline),
                sent_at: self.sent_at.take(),
            };
        }
    }

    pub(super) fn restore_draft(&mut self) {
        let d = self.rooms.get_mut(self.active).map(|r| std::mem::take(&mut r.draft)).unwrap_or_default();
        self.composer = d.text;
        self.reply = d.reply;
        self.send_pick = d.pick;
        self.typed_targets = d.targets;
        self.inline = d.inline;
        self.sent_at = d.sent_at;
        self.suggest = Default::default();
        self.completion = None;
        self.picker = Default::default();
        self.send_menu = false;
        self.focus_composer = true;
    }

    fn recall(&mut self, at: usize) {
        let Some(entry) = self.room().history_draft.get(at).cloned() else { return };
        self.composer = entry.text;
        self.typed_targets = Some(entry.recipients);
        self.reply = entry.reply;
        self.sent_at = Some(at);
    }

    /// A failed send is still recoverable with Up if another draft has replaced it.
    /// Only failed recipients are retained. A partial success must not be duplicated.
    pub(super) fn delivery(&mut self, ctx: &egui::Context, login: &str, attempt: u64, result: Result<(), String>, failed: Vec<Platform>) {
        let Err(why) = result else { return };
        let Some(i) = self.room_index(login) else { return };
        let room = &mut self.rooms[i];
        let Some(at) = room.history_draft.iter().position(|item| item.attempt == attempt) else { return };
        let latest = at + 1 == room.history_draft.len();
        let message = &mut room.history_draft[at];
        if failed.is_empty() {
            self.report(ctx, why, true);
            return;
        }
        message.recipients = failed;
        message.failed = true;
        let restored = if self.active == i {
            if latest && self.composer.is_empty() && self.reply.is_none() {
                self.recall(at);
                self.focus_composer = true;
                true
            } else {
                false
            }
        } else if latest && room.draft.text.is_empty() && room.draft.reply.is_none() {
            room.draft.text = message.text.clone();
            room.draft.reply = message.reply.clone();
            room.draft.targets = Some(message.recipients.clone());
            room.draft.sent_at = Some(at);
            true
        } else {
            false
        };
        let hint = if restored { "Draft restored." } else { "Use ↑ in an empty message to recover it." };
        self.report(ctx, format!("{hint} {why}"), true);
    }

    pub(super) fn send_targets_for(&self, room: &Room) -> Vec<Platform> {
        let home = self.me.as_ref().map(|m| m.home.as_str()).unwrap_or_default();
        let own = Platform::of(&room.login);
        if home.is_empty() || room.login != home || !crate::settings::get().merge_own {
            return vec![own];
        }
        let linked = |p: &Platform| self.accounts.get(p).is_some_and(|a| matches!(a.state, crate::ui_events::AccountState::On { .. }));
        [Platform::Kick, Platform::Twitch, Platform::YouTube].into_iter().filter(|p| *p == own || linked(p)).collect()
    }

    fn recipients(&self, available: &[Platform]) -> Vec<Platform> {
        destinations(
            Platform::of(&self.room().login),
            available,
            self.typed_targets.as_deref().or(self.send_pick.as_deref()),
            crate::settings::get().send_everywhere,
            self.reply.as_ref().map(|r| r.0.as_str()),
        )
    }

    fn cannot_send(&self, available: &[Platform], to: &[Platform]) -> Option<String> {
        if to.is_empty() {
            return Some("Choose a chat".into());
        }
        for p in to {
            if !available.contains(p)
                || (*p == Platform::Twitch && self.me.as_ref().is_none_or(|me| me.login.is_empty()))
                || (*p != Platform::Twitch && !self.accounts.get(p).is_some_and(|a| matches!(a.state, crate::ui_events::AccountState::On { .. })))
            {
                return Some(format!("{} disconnected", p.name()));
            }
            if *p == Platform::Twitch && matches!(self.problem, Some((Problem::Offline | Problem::Rejected | Problem::Allow, _))) {
                return Some("Twitch disconnected".into());
            }
        }
        let text = self.composer.trim_start();
        if text.starts_with('/') && !text.starts_with("//") && to != [Platform::Twitch] {
            let cmd = text.split_whitespace().next().unwrap_or("").to_lowercase();
            if cmd != "/block" && cmd != "/unblock" {
                return Some("Choose Twitch for commands".into());
            }
        }
        None
    }

    fn destination_row(&mut self, ui: &mut egui::Ui, bar: Rect, to: &[Platform], available: &[Platform], error: Option<&str>) {
        let c = p();
        let ctx = ui.ctx().clone();
        let cy = bar.center().y;
        let count = self.inline.sent_len(self.composer.trim());
        let max = message_limit(to, self.reply.as_ref().map(|r| r.1.as_str()));
        let counter = (count > 0 && (count >= max * 4 / 5 || crate::settings::get().show_length))
            .then(|| ui.painter().layout_no_wrap(format!("{count}/{max}"), mono(11.0), if count > max { c.danger } else { c.muted }));
        let mut end = bar.right() - 4.0;
        if let Some(g) = counter {
            end -= g.size().x;
            ui.painter().galley(pos2(end, cy - g.size().y * 0.5), g, c.muted);
            end -= 8.0;
        }
        let retry = self.sent_at.and_then(|n| self.room().history_draft.get(n)).is_some_and(|d| d.failed && d.recipients == to);
        if let Some((_, name)) = &self.reply {
            self.send_menu = false;
            let x = Rect::from_center_size(pos2(end - 13.0, cy), vec2(26.0, 26.0));
            platform_glyph(ui.painter(), to[0], pos2(bar.left() + 12.0, cy), 14.0);
            let label = error
                .map(String::from)
                .unwrap_or_else(|| format!("{} @{} on {}", if retry { "Retry" } else { "Reply to" }, name.trim_start_matches('@'), to[0].name()));
            let color = if error.is_some() { c.danger } else { c.ink2 };
            let g = widgets::one_line(ui.painter(), label, text_m(12.0), color, x.left() - bar.left() - 30.0);
            ui.painter().galley(pos2(bar.left() + 26.0, cy - g.size().y / 2.0), g, color);
            if widgets::icon_key(ui, x, Id::unique("reply-x"), "x", 15.0, "Cancel reply", Tone::Quiet).clicked() {
                self.reply = None;
                self.focus_composer = true;
            }
            return;
        }
        let can_choose = available.len() > 1 || to != available;
        let caption = if let Some(err) = error {
            err.to_owned()
        } else {
            let action = if retry { "Retry" } else { "Send to" };
            let label = format!("{action} {}", route_label(to));
            let width = end - bar.left() - 8.0 - 18.0 * to.len() as f32 - (if can_choose { 23.0 } else { 0.0 });
            if to.len() > 1 && ui.painter().layout_no_wrap(label.clone(), text_m(12.0), c.ink2).size().x > width {
                format!("{action} {} chats", to.len())
            } else {
                label
            }
        };
        let start = bar.left() + 5.0;
        let lead = to.len() as f32 * 18.0 + 3.0;
        let caret = if can_choose { 23.0 } else { 0.0 };
        let color = if error.is_some() { c.danger } else { c.ink2 };
        let g = widgets::one_line(ui.painter(), caption, text_m(12.0), color, end - start - lead - caret);
        let key = Rect::from_min_max(bar.min, pos2(start + lead + g.size().x + caret, bar.bottom()));
        let resp = ui.interact(key, Id::unique("send-to"), if can_choose { Sense::click() } else { Sense::hover() });
        if can_choose && (resp.hovered() || self.send_menu) {
            ui.painter().rect_filled(key, R_SM, c.bar);
            ctx.set_cursor_icon(CursorIcon::PointingHand);
        }
        for (i, p) in to.iter().enumerate() {
            platform_glyph(ui.painter(), *p, pos2(start + 7.0 + i as f32 * 18.0, cy), 14.0);
        }
        ui.painter().galley(pos2(start + lead, cy - g.size().y / 2.0), g, color);
        if !can_choose {
            self.send_menu = false;
            return;
        }
        icons::paint(ui.painter(), "caret", pos2(key.right() - 11.0, cy), 14.0, c.muted);
        widgets::focus_ring(ui, key, &resp, R_SM);
        if !self.send_menu {
            widgets::tip(&ctx, &resp, &format!("Choose where to send · {}", route_label(to)));
        }
        if resp.clicked() {
            self.send_menu = !self.send_menu;
            self.picker.open = false;
            self.suggest.close();
        }
        if self.send_menu {
            self.send_menu_ui(&ctx, key, available, to);
        }
    }

    fn send_menu_ui(&mut self, ctx: &egui::Context, key: Rect, targets: &[Platform], to: &[Platform]) {
        let c = p();
        let mut picked = None;
        let area = egui::Area::new(Id::unique("send-menu"))
            .order(Order::Foreground)
            .pivot(Align2::LEFT_BOTTOM)
            .fixed_pos(pos2(key.left(), key.top() - 6.0))
            .show(ctx, |ui| {
                widgets::float_frame(4).show(ui, |ui| {
                    ui.set_width(204.0);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let mut previous = 1;
                    for choice in choices(targets) {
                        let all = choice.len() > 1 && choice.len() == targets.len();
                        if previous != choice.len() {
                            widgets::menu_sep(ui);
                            previous = choice.len();
                        }
                        let label = if all { format!("All {} chats", choice.len()) } else { route_label(&choice) };
                        let r = widgets::menu_row(ui, None, &label, false, true);
                        let at = pos2(r.rect.left() + 20.0, r.rect.center().y);
                        if choice.len() > 1 {
                            icons::paint(ui.painter(), "chat", at, 16.0, c.ink2);
                        } else {
                            platform_glyph(ui.painter(), choice[0], at, 15.0);
                        }
                        if choice == to {
                            icons::paint(ui.painter(), "check", pos2(r.rect.right() - 18.0, r.rect.center().y), 16.0, theme::accent_text());
                        }
                        if r.clicked() {
                            picked = Some(choice);
                        }
                    }
                });
            });
        let outside =
            ctx.input(|inp| inp.pointer.any_pressed() && inp.pointer.interact_pos().is_some_and(|pt| !area.response.rect.contains(pt) && !key.contains(pt)));
        if picked.is_some() || outside || ctx.input_mut(|inp| inp.consume_key(Modifiers::NONE, Key::Escape)) {
            if let Some(pick) = picked {
                self.sent_at = None;
                self.send_pick = Some(pick);
                self.typed_targets = None;
            }
            self.send_menu = false;
            self.focus_composer = !outside;
        }
    }
}

impl App {
    fn picker_tabs(&self, to: &[Platform]) -> Vec<Tab> {
        let mut tabs = vec![Tab::Recent];
        if let [p] = to {
            tabs.push(Tab::Set(p.name()));
        }
        for source in ["7TV", "BetterTTV", "FrankerFaceZ"] {
            if self.room().catalog.view.items.iter().any(|e| e.e.by == source) {
                tabs.push(Tab::Set(source));
            }
        }
        tabs.push(Tab::Emoji);
        tabs
    }

    fn has_recents(&self) -> bool {
        self.recent_picks.iter().any(|code| emojis::get(code).is_some() || self.room().emote(code).is_some())
    }

    /// Search every source that the selected chat(s) actually understand.
    fn picker_sections(&self, tabs: &[Tab]) -> Sections {
        let room = self.room();
        let list = &room.catalog.view;
        let q = super::catalog::key(&self.picker.query);
        let by = |service: &str, global: bool| -> Vec<Cell> { list.search(&q).filter(|e| e.e.by == service && e.e.global == global).map(emote_cell).collect() };
        let mut out = Sections::new();
        let mut push = |head: &str, cells: Vec<Cell>| {
            if !cells.is_empty() {
                out.push((head.to_string(), cells));
            }
        };
        if !self.picker.query.trim().is_empty() {
            for tab in tabs {
                if let Tab::Set(service) = tab {
                    let mut cells = by(service, false);
                    cells.extend(by(service, true));
                    push(tab.label(), cells);
                }
            }
            let emoji = emojis::iter()
                .filter(|e| super::catalog::key(e.name()).contains(&q) || e.shortcodes().any(|s| super::catalog::key(s).contains(&q)))
                .filter_map(emoji_cell)
                .take(400)
                .collect();
            push("Emoji", emoji);
            return out;
        }
        match self.picker.tab {
            Tab::Recent => {
                let cells = self
                    .recent_picks
                    .iter()
                    .filter_map(|code| match emojis::get(code) {
                        Some(e) => emoji_cell(e),
                        None => room.emote(code).map(emote_cell),
                    })
                    .collect();
                push("Recently used", cells);
            }
            Tab::Set(service) => {
                let header = match service {
                    "Twitch" => "Your Twitch emotes",
                    "BetterTTV" => "Channel and shared",
                    _ => "Channel",
                };
                push(header, by(service, false));
                push("Global", by(service, true));
            }
            Tab::Emoji => {
                for g in emojis::Group::iter() {
                    push(group_name(g), g.emojis().filter_map(emoji_cell).collect());
                }
            }
        }
        out
    }

    /// Height the composer takes at the bottom of chat.
    pub(super) fn composer_height(&self, ui: &egui::Ui, width: f32) -> f32 {
        // Horizontal inset 24, send key and gap 48, editor padding and emote key 56.
        let font = theme::reading_font();
        let widths = self.inline_widths();
        let row = editor_line(ui, &font, !widths.is_empty());
        let h = inline_galley(ui, &self.composer, &font, p().ink, &widths, width - 128.0).size().y;
        50.0 + (h.clamp(row, 3.0 * row) + 12.0).max(40.0)
    }

    pub(super) fn composer(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let ctx = ui.ctx().clone();
        let c = p();
        let frame = rect.shrink2(vec2(12.0, 0.0));
        let bar = Rect::from_min_size(pos2(frame.left(), rect.top() + 4.0), vec2(frame.width(), 28.0));
        ui.painter().hline(rect.x_range(), rect.top() + 0.5, Stroke::new(1.0, c.line));
        let targets = self.send_targets_for(self.room());
        let to = self.recipients(&targets);
        let error = self.cannot_send(&targets, &to);
        self.destination_row(ui, bar, &to, &targets, error.as_deref());
        let emote_targets = self.emote_targets(&targets, &self.recipients(&targets));
        self.prepare_emotes(&ctx, &emote_targets);
        let field_rect = Rect::from_min_size(pos2(frame.left(), bar.bottom() + 4.0), vec2(frame.width() - 48.0, (frame.height() - 50.0).max(40.0)));
        let key_y = field_rect.bottom() - 40.0;
        let send_rect = Rect::from_min_size(pos2(frame.right() - 40.0, key_y), vec2(40.0, 40.0));
        let key_rect = Rect::from_min_size(pos2(field_rect.right() - 40.0, key_y), vec2(40.0, 40.0));
        let key_fill = key_rect.shrink(4.0);
        let id = Id::unique(("composer", self.room().editor_id));
        let focused = ctx.memory(|m| m.has_focus(id));
        self.normalize_composer(&ctx, id);

        // A feed update can arrive on the same frame as Tab. Never accept a
        // stale suggestion before this frame's text edit updates the list.
        if self.suggest.command_context.as_ref().is_some_and(|(level, selected)| {
            self.suggest.from != self.bot_commands.version || *level != self.command_level() || *selected != self.recipients(&targets)
        }) {
            self.suggest = Suggest::default();
        }

        // Keys the text field would otherwise take. With the list open, the arrows move
        // through it, Tab and Enter take the one shown, Esc closes it. Otherwise Tab completes
        // and Up and Down walk history.
        let mut accept = false;
        let listing = focused && self.suggest.is_open() && !self.send_menu;
        if listing {
            let n = self.suggest.items.len();
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowDown)) {
                self.suggest.i = (self.suggest.i + 1) % n;
            } else if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowUp)) {
                self.suggest.i = (self.suggest.i + n - 1) % n;
            } else if self.suggest.typed_exactly() && ctx.input(|i| i.key_pressed(Key::Enter)) {
                // "!uptime" typed in full: Enter sends it, as it would with no list open.
                self.suggest.close();
            } else if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Tab) || i.consume_key(Modifiers::NONE, Key::Enter)) {
                accept = true;
            } else if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
                self.suggest.close();
            }
        } else if focused && !self.send_menu {
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Tab)) {
                self.complete(&ctx, id, false);
            } else if ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::Tab)) {
                self.complete(&ctx, id, true);
            } else if !self.room().history_draft.is_empty()
                && (self.composer.is_empty() || self.sent_at.is_some())
                && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowUp))
            {
                let at = self.sent_at.map_or(self.room().history_draft.len() - 1, |a| a.saturating_sub(1)).min(self.room().history_draft.len() - 1);
                self.recall(at);
                set_cursor_end(&ctx, id, &self.composer);
            } else if let Some(prev) = self.sent_at.filter(|_| ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowDown))) {
                let at = prev + 1;
                if at >= self.room().history_draft.len() {
                    self.sent_at = None;
                    self.composer.clear();
                    self.reply = None;
                    self.typed_targets = None;
                } else {
                    self.recall(at);
                }
                set_cursor_end(&ctx, id, &self.composer);
            } else if ctx.input(|i| i.key_pressed(Key::Escape)) {
                if self.picker.open {
                    self.picker.open = false;
                } else if self.reply.is_some() {
                    self.reply = None;
                } else {
                    ctx.memory_mut(|m| m.surrender_focus(id));
                }
            }
        }
        if accept {
            self.accept_suggestion(&ctx, id);
        }

        let submit = focused && !self.send_menu && !self.picker.open && !accept && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
        let before = self.composer.clone();
        let widths = self.inline_widths();
        {
            let painter = ui.painter().clone();
            painter.rect_filled(field_rect, R_MD, if focused { c.bar } else { c.sunk });
            if focused {
                painter.rect_stroke(field_rect, R_MD, Stroke::new(1.0, mix(c.bar, c.focusbar, 0.57)), egui::StrokeKind::Inside);
            }
            let te = Rect::from_min_max(pos2(field_rect.left() + 12.0, field_rect.top() + 6.0), pos2(key_rect.left() - 4.0, field_rect.bottom() - 6.0));
            let hint = if self.reply.is_some() { "Reply…" } else { "Message…" };
            let font = theme::reading_font();
            let ink = c.ink;
            let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap: f32| inline_galley(ui, buf.as_str(), &font, ink, &widths, wrap);
            // Tab and Esc are the box's own while there is something to complete or a list to
            // close; they act there (above) and don't move focus away or drop it. An empty box
            // lets Tab move on to the emote key.
            let keys = egui::EventFilter {
                horizontal_arrows: true,
                vertical_arrows: true,
                tab: self.suggest.is_open() || !self.composer.is_empty(),
                escape: self.suggest.is_open() || self.picker.open || self.reply.is_some(),
            };
            let out = ui
                .scope_builder(UiBuilder::new().max_rect(te), |ui| {
                    ui.set_clip_rect(ui.clip_rect().intersect(te));
                    egui::ScrollArea::vertical()
                        .id_salt(id.with("scroll"))
                        // A paste into an empty field lays out on the following frame.
                        // Keep the last line visible until the user scrolls away.
                        .stick_to_bottom(true)
                        .max_height(te.height())
                        .min_scrolled_height(0.0)
                        .auto_shrink([false, false])
                        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                        .show(ui, |ui| {
                            egui::TextEdit::multiline(&mut self.composer)
                                .desired_rows(1)
                                .return_key(None)
                                .id(id)
                                .event_filter(keys)
                                .frame(egui::Frame::NONE)
                                .hint_text(egui::RichText::new(hint).font(font.clone()).color(c.muted))
                                .char_limit(5000)
                                .font(font.clone())
                                .text_color(c.ink)
                                .desired_width(te.width())
                                .min_size(vec2(te.width(), te.height()))
                                .align(egui::Align2::LEFT_CENTER)
                                .layouter(&mut layouter)
                                .show(ui)
                        })
                        .inner
                })
                .inner;
            self.paint_inline(ui, &out, &widths, te);
            if out.response.response.has_focus() {
                self.expand_copied(&ctx);
            }
        }
        // Soft-wrap visually, but keep the wire message on one line even after a paste.
        if self.composer.contains(['\n', '\r']) {
            self.composer = self.composer.replace(['\n', '\r'], " ");
        }
        if self.composer != before {
            self.completion = None;
            self.sent_at = None;
        }
        self.normalize_composer(&ctx, id);
        self.update_suggestions(&ctx, id, self.send_menu);
        let kid = Id::unique("emote-key");
        let kresp = ui.interact(key_rect, kid, Sense::click());
        let t = hover_t(&ctx, kid.with("h"), kresp.hovered());
        let fill = if self.picker.open {
            c.barh
        } else if kresp.is_pointer_button_down_on() {
            c.barp
        } else {
            mix(Color32::TRANSPARENT, c.bar, t)
        };
        ui.painter().rect_filled(key_fill, R_SM, fill);
        icons::paint(ui.painter(), "smile", key_fill.center(), 19.0, if self.picker.open { theme::accent_text() } else { c.ink2 });
        widgets::focus_ring(ui, key_fill, &kresp, R_SM);
        widgets::tip(&ctx, &kresp, if self.picker.open { "Close emotes" } else { "Emotes and emoji" });
        if kresp.hovered() {
            ctx.set_cursor_icon(CursorIcon::PointingHand);
        }
        if kresp.clicked() {
            self.picker.open = !self.picker.open;
            if self.picker.open {
                self.picker.focus_search = true;
                self.picker.query.clear();
                self.picker.invalidate(false);
                self.suggest.close();
            }
            self.focus_composer = !self.picker.open;
        }
        if self.focus_composer {
            self.focus_composer = false;
            ctx.memory_mut(|m| m.request_focus(id));
            set_cursor_end(&ctx, id, &self.composer);
        }
        if self.composer.trim().is_empty() {
            self.typed_targets = None;
        } else if self.typed_targets.is_none() && self.reply.is_none() {
            self.typed_targets = Some(self.recipients(&targets));
        }
        let actual = self.recipients(&targets);
        let limit = message_limit(&actual, self.reply.as_ref().map(|r| r.1.as_str()));
        let over = self.inline.sent_len(self.composer.trim()) > limit;
        let why = if over { Some(format!("Shorten your message to {limit} characters")) } else { self.cannot_send(&targets, &actual) };
        let ready = !self.composer.trim().is_empty() && why.is_none();
        let send = widgets::key_at(ui, send_rect, Id::unique("send-draft"), "", Some("send"), Tone::Primary, ready);
        widgets::tip(&ctx, &send, &why.clone().unwrap_or_else(|| format!("Send to {} (Enter)", route_label(&actual))));
        if (submit || send.clicked()) && !self.send_menu {
            if ready {
                self.submit(&ctx, actual);
            } else if let Some(reason) = why {
                self.say(&ctx, reason, true);
            }
            ctx.memory_mut(|m| m.request_focus(id));
        }
        if self.picker.open {
            self.picker_window(&ctx, field_rect, id, &emote_targets);
        }
        if self.suggest.is_open() && !self.picker.open && !self.send_menu {
            self.suggest_window(&ctx, field_rect, id);
        }
    }

    /// Re-reads the box so names followed by a space show as their emote, keeping the caret
    /// and any selection on the same characters.
    fn normalize_composer(&mut self, ctx: &egui::Context, id: Id) {
        let state = egui::TextEdit::load_state(ctx, id);
        let range = state.as_ref().and_then(|s| s.cursor.char_range());
        let caret = range.map(|r| r.primary.index.0);
        let room = self.rooms.get(self.active).unwrap_or(&self.no_room);
        let Some(n) = self.inline.normalize(&self.composer, caret, |code| room.emote(code).is_some_and(|e| !self.images.failed(&e.e.src))) else {
            return;
        };
        self.composer = n.text.clone();
        if let (Some(mut s), Some(r)) = (state, range) {
            let at = |c: egui::text::CCursor| egui::text::CCursor::new(n.at(c.index.0));
            s.cursor.set_char_range(Some(egui::text::CCursorRange::two(at(r.secondary), at(r.primary))));
            s.store(ctx, id);
        }
        ctx.request_repaint();
    }

    /// How wide each emote in the box is drawn: 24 tall, its own shape, 2 clear on each side
    /// so the caret beside it still shows.
    fn inline_widths(&self) -> HashMap<char, f32> {
        let mut out = HashMap::new();
        if !self.inline.any(&self.composer) {
            return out;
        }
        for ch in self.composer.chars() {
            let Some(e) = self.inline.code(ch).and_then(|code| self.room().emote(code)) else { continue };
            let aspect = match self.images.get(&e.e.src) {
                Some(a) if a.size.y > 0.0 => a.size.x / a.size.y,
                _ if e.e.w > 0 && e.e.h > 0 => e.e.w as f32 / e.e.h as f32,
                _ => 1.0,
            };
            out.insert(ch, (INLINE_H * aspect).clamp(INLINE_H * 0.5, INLINE_H * 4.0) + 4.0);
        }
        out
    }

    /// Paints each emote over its placeholder, clipped to the box, with the selection tint on
    /// top when it is selected.
    fn paint_inline(&self, ui: &egui::Ui, out: &egui::text_edit::TextEditOutput, widths: &HashMap<char, f32>, bounds: Rect) {
        if widths.is_empty() {
            return;
        }
        let c = p();
        let painter = ui.painter().with_clip_rect(out.text_clip_rect.intersect(bounds).intersect(ui.clip_rect()));
        let sel = out.cursor_range.filter(|r| !r.is_empty()).map(|r| {
            let (a, b) = (r.primary.index.0, r.secondary.index.0);
            (a.min(b), a.max(b))
        });
        let now_ms = (ui.ctx().input(|i| i.time) * 1000.0) as u64;
        let animate = crate::settings::get().media_moves();
        let mut next_frame: Option<u64> = None;
        for (i, ch) in self.composer.chars().enumerate() {
            if !widths.contains_key(&ch) {
                continue;
            }
            let Some(e) = self.inline.code(ch).and_then(|code| self.room().emote(code)) else { continue };
            let left = out.galley.pos_from_cursor(egui::text::CCursor::new(i));
            let next = out.galley.pos_from_cursor(egui::text::CCursor::new(i + 1));
            let right = if next.top() > left.top() { left.left() + widths[&ch] } else { next.left() };
            let slot = Rect::from_min_max(
                pos2(out.galley_pos.x + left.left() + 2.0, out.galley_pos.y + left.center().y - INLINE_H / 2.0),
                pos2(out.galley_pos.x + right - 2.0, out.galley_pos.y + left.center().y + INLINE_H / 2.0),
            );
            if slot.width() <= 0.0 {
                continue;
            }
            match self.images.get(&e.e.src) {
                Some(a) => {
                    let (tex, next) = if animate { a.frame(now_ms) } else { (a.frame(0).0, None) };
                    painter.image(tex.id(), fit_rect(slot, a.size), uv(), Color32::WHITE);
                    if let Some(n) = next {
                        next_frame = Some(next_frame.map_or(n, |m| m.min(n)));
                    }
                }
                None => {
                    painter.rect_filled(slot, R_SM, c.sunk);
                }
            }
            if sel.is_some_and(|(a, b)| i >= a && i < b) {
                painter.rect_filled(slot.expand2(vec2(2.0, 0.0)), 0.0, c.selection);
            }
        }
        if let Some(n) = next_frame {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(n.max(16)));
        }
    }

    /// Text copied or cut from the box carries the emotes' names, not their placeholders.
    fn expand_copied(&self, ctx: &egui::Context) {
        ctx.output_mut(|o| {
            for cmd in &mut o.commands {
                if let egui::OutputCommand::CopyText(t) = cmd {
                    if self.inline.any(t) {
                        *t = self.inline.expand(t);
                    }
                }
            }
        });
    }

    /// The owner's commands are shared across platforms, even without a Twitch login.
    /// Other people's public commands remain separate from the account's private endpoint.
    fn commands_login(&self) -> Option<String> {
        let room = self.rooms.get(self.active)?;
        if room.broadcaster || self.me.as_ref().is_some_and(|me| me.home == room.login) {
            if let Some(owner) = &self.workspace {
                return Some(format!("owner:{}", owner.key));
            }
        }
        match crate::platform::Platform::of(&room.login) {
            crate::platform::Platform::Twitch if !room.login.is_empty() => Some(room.login.clone()),
            _ if room.broadcaster => self.me.as_ref().map(|m| m.login.clone()).filter(|l| !l.is_empty()),
            _ => None,
        }
    }

    /// Keeps the open chat's bot commands at hand.
    pub(super) fn keep_commands(&mut self, ctx: &egui::Context) {
        if let Some(login) = self.commands_login() {
            self.bot_commands.want(&self.rt, ctx, &self.backend, &login, COMMANDS_FRESH);
        }
    }

    /// Who the person is in the open chat, for which commands to list. Being a subscriber or
    /// VIP isn't known here, so those commands show to everyone.
    fn command_level(&self) -> Level {
        match self.rooms.get(self.active) {
            Some(r) if r.broadcaster => Level::Broadcaster,
            Some(r) if r.moderator => Level::Moderator,
            _ => Level::Vip,
        }
    }

    /// Finds the ":name" or "!command" the caret is at the end of and lists what it could be.
    fn update_suggestions(&mut self, ctx: &egui::Context, id: Id, offline: bool) {
        // A press on the list takes focus from the box for a moment; keep the list for it.
        let on_list = self
            .suggest
            .rect
            .is_some_and(|r| ctx.input(|i| (i.pointer.any_down() || i.pointer.any_released()) && i.pointer.interact_pos().is_some_and(|p| r.contains(p))));
        if on_list && self.suggest.is_open() {
            return;
        }
        let focused = ctx.memory(|m| m.has_focus(id));
        let caret = egui::TextEdit::load_state(ctx, id).and_then(|s| s.cursor.char_range()).filter(|r| r.is_empty()).map(|r| r.primary.index.0);
        let found = match caret {
            Some(caret) if focused && !offline && !self.picker.open => trigger_word(&self.composer, caret),
            _ => None,
        };
        let Some((start, command, query)) = found else {
            self.suggest.items.clear();
            self.suggest.searched = false;
            self.suggest.rect = None;
            self.suggest.closed_at = None;
            return;
        };
        if command {
            if let Some(login) = self.commands_login() {
                self.bot_commands.want(&self.rt, ctx, &self.backend, &login, COMMANDS_TYPING);
            }
        }
        if self.suggest.closed_at == Some(start) {
            self.suggest.items.clear();
            return;
        }
        self.suggest.closed_at = None;
        let from = if command { self.bot_commands.version } else { 0 };
        let command_context = command.then(|| (self.command_level(), self.recipients(&self.send_targets_for(self.room()))));
        let same = self.suggest.start == start && self.suggest.command_context == command_context && self.suggest.query == query && self.suggest.from == from;
        if same && self.suggest.searched {
            return;
        }
        let keep = self.suggest.items.get(self.suggest.i).map(Pick::insert);
        self.suggest.items = match &command_context {
            Some((level, targets)) => self.command_suggestions(&query, *level, targets),
            None => self.suggestions(&query),
        };
        self.suggest.i = keep.and_then(|k| self.suggest.items.iter().position(|c| c.insert() == k)).unwrap_or(0);
        self.suggest.start = start;
        self.suggest.command_context = command_context;
        self.suggest.query = query;
        self.suggest.from = from;
        self.suggest.searched = true;
    }

    /// The open chat's bot commands that start with `query`, by name or alias.
    fn command_suggestions(&self, query: &str, level: Level, targets: &[Platform]) -> Vec<Pick> {
        let Some(list) = self.commands_login().and_then(|l| self.bot_commands.get(&l)) else {
            return Vec::new();
        };
        commands::matches(&list, query, level, targets).into_iter().map(Pick::Command).collect()
    }

    /// Emotes whose name starts with `query` come first, then ones that only hold it, then emoji
    /// by their short names, eight at most.
    fn suggestions(&self, query: &str) -> Vec<Pick> {
        let q = query.to_lowercase();
        let mut out: Vec<Cell> = self.room().catalog.view.best(query, false, SUGGEST_MAX).into_iter().map(emote_cell).collect();
        if out.len() < SUGGEST_MAX {
            // Each emoji goes by the short name that matched, as typed after the ":".
            let mut emoji: Vec<(&'static str, &'static emojis::Emoji)> =
                emojis::iter().filter_map(|e| e.shortcodes().filter(|s| s.starts_with(&q)).min_by_key(|s| s.len()).map(|s| (s, e))).collect();
            emoji.sort_by_key(|(code, _)| (code.len(), *code));
            out.extend(
                emoji.into_iter().filter_map(|(code, e)| emoji_cell(e).map(|cell| Cell { name: code.to_string(), ..cell })).take(SUGGEST_MAX - out.len()),
            );
        }
        out.into_iter().map(Pick::Emote).collect()
    }

    /// Puts the chosen emote, emoji or command in place of what was typed, with a space after it.
    fn accept_suggestion(&mut self, ctx: &egui::Context, id: Id) {
        let Some(pick) = self.suggest.items.get(self.suggest.i).cloned() else { return };
        let insert = pick.insert();
        let start = self.suggest.start;
        let end = start + 1 + self.suggest.query.chars().count();
        let chars: Vec<char> = self.composer.chars().collect();
        if end > chars.len() {
            self.suggest.close();
            return;
        }
        let head: String = chars[..start].iter().collect();
        let tail: String = chars[end..].iter().collect();
        let trail = if tail.starts_with(' ') { "" } else { " " };
        let text = format!("{head}{insert}{trail}{tail}");
        let pos = head.chars().count() + insert.chars().count() + 1;
        self.composer = text;
        let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
        state.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(pos))));
        state.store(ctx, id);
        ctx.memory_mut(|m| m.request_focus(id));
        self.suggest.items.clear();
        self.suggest.searched = false;
        self.completion = None;
        if let Pick::Emote(_) = pick {
            self.recent_picks.retain(|c| c != &insert);
            self.recent_picks.insert(0, insert);
            self.recent_picks.truncate(RECENT_MAX);
        }
        self.normalize_composer(ctx, id);
    }

    /// The list over the message box while ":name" or "!command" is typed: a raised box with a
    /// row for each match. An emote row has its picture at 24, its name and where it's from; a
    /// command row has the command, what it does in a column of its own, and who may use it.
    fn suggest_window(&mut self, ctx: &egui::Context, field: Rect, id: Id) {
        let c = p();
        let screen = ctx.content_rect();
        let room_above = field.top() - 8.0 - (TITLEBAR + CHANNEL_ROW + 8.0);
        let fit = ((room_above - 8.0) / KEY).floor().max(1.0) as usize;
        let rows = self.suggest.items.len().min(fit);
        if rows == 0 {
            return;
        }
        let h = rows as f32 * KEY + 8.0;
        let w = field.width().min(screen.width() - 32.0);
        let at = pos2(field.left(), field.top() - 4.0 - h);
        let now_ms = (ctx.input(|i| i.time) * 1000.0) as u64;
        let animate = crate::settings::get().media_moves();
        let mut next_frame: Option<u64> = None;
        let mut picked: Option<usize> = None;
        let current = self.suggest.i.min(self.suggest.items.len() - 1);
        let first = (current + 1).saturating_sub(rows);
        let items = &self.suggest.items[first..first + rows];
        let mut hovered: Option<usize> = None;
        let rect = Rect::from_min_size(at, vec2(w, h));
        self.suggest.rect = Some(rect);
        egui::Area::new(Id::unique("emote-suggest")).order(Order::Foreground).fixed_pos(at).show(ctx, |ui| {
            ui.painter().add(widgets::shadow().as_shape(rect, R_MD));
            ui.painter().rect_filled(rect, R_MD, c.raised);
            ui.allocate_exact_size(rect.size(), Sense::hover());
            // Commands line up in a column as wide as the longest one shown, so what each does
            // starts at the same place on every row.
            let name_font = text_sb(14.0);
            let name_col = items
                .iter()
                .take(rows)
                .filter_map(|p| match p {
                    Pick::Command(m) => Some(ui.painter().layout_no_wrap(format!("!{}", m.word), name_font.clone(), c.ink).size().x),
                    Pick::Emote(_) => None,
                })
                .fold(0.0_f32, f32::max)
                .min((w - 32.0) * 0.45);
            for (row_index, pick) in items.iter().enumerate() {
                let i = first + row_index;
                let row = Rect::from_min_size(pos2(rect.left() + 4.0, rect.top() + 4.0 + row_index as f32 * KEY), vec2(w - 8.0, KEY));
                let resp = ui.interact(row, Id::unique(("suggest-row", i)), Sense::click());
                if resp.hovered() {
                    hovered = Some(i);
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                }
                // The row Tab or Enter takes stands out from the list as clearly as a pressed key.
                let fill = if resp.is_pointer_button_down_on() {
                    c.barp
                } else if i == current {
                    c.barh
                } else {
                    Color32::TRANSPARENT
                };
                ui.painter().rect_filled(row, R_SM, fill);
                match pick {
                    Pick::Emote(cell) => {
                        let slot = Rect::from_min_size(pos2(row.left() + 8.0, row.center().y - 12.0), vec2(24.0, 24.0));
                        match self.images.get(&cell.url) {
                            Some(a) => {
                                let (tex, next) = if animate { a.frame(now_ms) } else { (a.frame(0).0, None) };
                                ui.painter().image(tex.id(), fit_rect(slot, a.size), uv(), Color32::WHITE);
                                if let Some(n) = next {
                                    next_frame = Some(next_frame.map_or(n, |m| m.min(n)));
                                }
                            }
                            None => {
                                ui.painter().rect_filled(slot, R_SM, c.sunk);
                            }
                        }
                        let set = short_set(&cell.set);
                        let sg = ui.painter().layout_no_wrap(set.to_string(), theme::text(13.0), c.muted);
                        let name_w = row.right() - 16.0 - sg.size().x - 16.0 - (slot.right() + 8.0);
                        let ng = widgets::one_line(ui.painter(), cell.name.clone(), theme::text(14.0), c.ink, name_w.max(24.0));
                        ui.painter().galley(pos2(slot.right() + 8.0, row.center().y - ng.size().y / 2.0), ng, c.ink);
                        ui.painter().galley(pos2(row.right() - 8.0 - sg.size().x, row.center().y - sg.size().y / 2.0), sg, c.muted);
                    }
                    Pick::Command(m) => {
                        // 16 in from the box, like the text in the message box, so "!so" here
                        // sits right over the "!so" typed there.
                        let left = row.left() + 12.0;
                        let ng = widgets::one_line(ui.painter(), format!("!{}", m.word), name_font.clone(), c.ink, name_col.max(24.0));
                        ui.painter().galley(pos2(left, row.center().y - ng.size().y / 2.0), ng, c.ink);
                        let lg = m.level.label().map(|l| ui.painter().layout_no_wrap(l.to_string(), theme::text(13.0), c.muted));
                        let about_x = left + name_col + 16.0;
                        let about_r = row.right() - 12.0 - lg.as_ref().map_or(0.0, |g| g.size().x + 16.0);
                        let mut job = LayoutJob::default();
                        if let Some(name) = &m.alias_of {
                            job.append("Same as ", 0.0, TextFormat { font_id: theme::text(13.0), color: c.ink2, ..Default::default() });
                            job.append(&format!("!{name}"), 0.0, TextFormat { font_id: text_sb(13.0), color: c.ink2, ..Default::default() });
                            if !m.about.is_empty() {
                                job.append(&m.about, 8.0, TextFormat { font_id: theme::text(13.0), color: c.muted, ..Default::default() });
                            }
                        } else {
                            job.append(&m.about, 0.0, TextFormat { font_id: theme::text(13.0), color: c.muted, ..Default::default() });
                        }
                        if about_r - about_x >= 48.0 {
                            job.wrap.max_width = about_r - about_x;
                            job.wrap.max_rows = 1;
                            job.wrap.break_anywhere = true;
                            let ag = ui.painter().layout_job(job);
                            ui.painter().galley(pos2(about_x, row.center().y - ag.size().y / 2.0), ag, c.muted);
                        }
                        if let Some(g) = lg {
                            ui.painter().galley(pos2(row.right() - 12.0 - g.size().x, row.center().y - g.size().y / 2.0), g, c.muted);
                        }
                    }
                }
                if resp.clicked() {
                    picked = Some(i);
                }
            }
        });
        if let Some(n) = next_frame {
            ctx.request_repaint_after(std::time::Duration::from_millis(n.max(16)));
        }
        if let Some(i) = hovered.filter(|i| ctx.input(|inp| inp.pointer.delta() != egui::Vec2::ZERO) || Some(*i) == picked) {
            self.suggest.i = i;
        }
        if let Some(i) = picked {
            self.suggest.i = i;
            self.accept_suggestion(ctx, id);
        }
    }

    fn submit(&mut self, ctx: &egui::Context, recipients: Vec<Platform>) {
        self.completion = None;
        let text = self.inline.expand(&self.composer).trim().to_string();
        let lower = text.to_lowercase();
        if lower.starts_with("/block ") || lower.starts_with("/unblock ") {
            let name = match self.resolve_block(text.split_whitespace().nth(1).unwrap_or_default()) {
                Ok(name) => name,
                Err(why) => {
                    self.say(ctx, why, true);
                    return;
                }
            };
            let mut prefs = crate::settings::get().as_ref().clone();
            let block = lower.starts_with("/block ");
            if block {
                prefs.block(&name);
            } else {
                prefs.unblock(&name);
            }
            crate::settings::set(prefs);
            self.composer.clear();
            self.report(ctx, if block { format!("Blocked {name}") } else { format!("Unblocked {name}") }, false);
        } else if !text.is_empty() {
            if let Some(at) = self.sent_at.take() {
                if self.room().history_draft.get(at).is_some_and(|d| d.failed && d.recipients == recipients && d.text == text && d.reply == self.reply) {
                    self.room_mut().history_draft.remove(at);
                }
            }
            self.composer.clear();
            self.suggest = Default::default();
            self.typed_targets = None;
            let reply = self.reply.take();
            self.seq += 1;
            let attempt = self.seq;
            let history = &mut self.room_mut().history_draft;
            history.push(Outgoing { attempt, failed: false, text: text.clone(), reply: reply.clone(), recipients: recipients.clone() });
            if history.len() > 50 {
                history.remove(0);
            }
            let (b, ch) = (self.backend.clone(), self.room().login.clone());
            self.spawn(async move { b.send_chat(ch, text, reply, recipients, attempt).await });
        }
    }

    /// Types `code` at the caret, with a space before it when needed and one after.
    fn insert_pick(&mut self, ctx: &egui::Context, id: Id, code: &str) {
        let caret = egui::TextEdit::load_state(ctx, id).and_then(|s| s.cursor.char_range()).map_or(self.composer.chars().count(), |r| r.primary.index.into());
        let byte = self.composer.char_indices().nth(caret).map_or(self.composer.len(), |(b, _)| b);
        let (head, tail) = self.composer.split_at(byte);
        let lead = if head.is_empty() || head.ends_with(' ') { "" } else { " " };
        let trail = if tail.starts_with(' ') { "" } else { " " };
        let ins = format!("{lead}{code}{trail}");
        let pos = head.chars().count() + ins.chars().count() + usize::from(tail.starts_with(' '));
        self.composer = format!("{head}{ins}{tail}");
        let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
        state.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(pos))));
        state.store(ctx, id);
        self.completion = None;
        self.recent_picks.retain(|c| c != code);
        self.recent_picks.insert(0, code.to_string());
        self.recent_picks.truncate(RECENT_MAX);
    }

    fn picker_window(&mut self, ctx: &egui::Context, field: Rect, composer_id: Id, to: &[Platform]) {
        let c = p();
        let screen = ctx.content_rect();
        let h = 400.0_f32.min(field.top() - 20.0).max(180.0);
        let rect = Rect::from_min_max(pos2(screen.left() + 16.0, field.top() - 8.0 - h), pos2(screen.right() - 16.0, field.top() - 8.0));
        let tabs = self.picker_tabs(to);
        if !tabs.contains(&self.picker.tab) || (self.picker.tab == Tab::Recent && !self.has_recents() && self.picker.grid.is_none()) {
            self.picker.tab = tabs[1];
            self.picker.invalidate(false);
        }
        use crate::backend::PickerStatus;
        let status = self.room().catalog.status(Platform::Twitch);
        let loading = self.room().catalog.loading();
        let mut refresh = false;
        let mut connect = false;
        let mut picked: Option<String> = None;
        let mut hover: Option<Cell> = None;
        let mut tab = self.picker.tab;
        let mut query = self.picker.query.clone();
        let searching = !query.trim().is_empty();
        let now_ms = (ctx.input(|i| i.time) * 1000.0) as u64;
        let mut next_frame: Option<u64> = None;
        let shown_hover = self.picker.hover.clone();
        egui::Area::new(Id::unique("picker")).order(Order::Foreground).fixed_pos(rect.min).show(ctx, |ui| {
            let painter = ui.painter().clone();
            painter.add(widgets::shadow().as_shape(rect, R_MD));
            painter.rect_filled(rect, R_MD, c.raised);
            ui.set_min_size(rect.size());
            let pad = 8.0;
            let (l, r) = (rect.left() + pad, rect.right() - pad);
            // Search.
            let search = Rect::from_min_size(pos2(l, rect.top() + pad), vec2(r - l - if to.is_empty() { 0.0 } else { 38.0 }, 32.0));
            if !to.is_empty() {
                let reload = Rect::from_min_size(pos2(r - 32.0, search.top()), vec2(32.0, 32.0));
                if loading && !theme::reduce_motion() {
                    ui.put(reload.shrink(7.0), egui::Spinner::new().size(18.0).color(c.muted));
                } else {
                    let key = widgets::key_at(ui, reload, Id::unique("refresh-emotes"), "", Some("refresh"), Tone::Quiet, !loading);
                    widgets::tip(ctx, &key, if loading { "Loading emotes" } else { "Refresh emotes" });
                    refresh = !loading && key.clicked();
                }
            }
            painter.rect_filled(search, R_SM, c.pane);
            icons::paint(&painter, "search", pos2(search.left() + 16.0, search.center().y), 16.0, c.muted);
            let sid = Id::unique("picker-search");
            if std::mem::take(&mut self.picker.focus_search) {
                ctx.memory_mut(|m| m.request_focus(sid));
            }
            let te = Rect::from_min_max(pos2(search.left() + 32.0, search.top()), pos2(search.right() - 8.0, search.bottom()));
            ui.scope_builder(UiBuilder::new().max_rect(te), |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut query)
                        .id(sid)
                        .frame(egui::Frame::NONE)
                        .hint_text(egui::RichText::new(if search.width() < 245.0 { "Search" } else { "Search emotes and emoji" }).color(c.muted))
                        .font(theme::text(14.0))
                        .text_color(c.ink)
                        .desired_width(te.width())
                        .min_size(vec2(te.width(), 32.0))
                        .align(egui::Align2::LEFT_CENTER),
                );
            });
            // Tabs.
            let mut x = l;
            let mut ty = search.bottom() + pad;
            // On the narrowest windows the providers wrap; never hide a source.
            let n = tabs.len();
            let cols = if r - l < n as f32 * 56.0 { n.div_ceil(2) } else { n };
            let tab_w = (r - l) / cols as f32;
            for (i, option) in tabs.iter().copied().enumerate() {
                if i == cols {
                    x = l;
                    ty += 30.0;
                }
                let tr = Rect::from_min_size(pos2(x, ty), vec2(tab_w, 28.0));
                let tid = Id::unique(("picker-tab", option));
                let resp = ui.interact(tr, tid, Sense::click());
                let on = !searching && tab == option;
                let ht = hover_t(ctx, tid.with("h"), resp.hovered());
                let fill = if on {
                    c.steel
                } else if resp.is_pointer_button_down_on() {
                    c.barp
                } else {
                    mix(Color32::TRANSPARENT, c.bar, ht)
                };
                painter.rect_filled(tr, R_SM, fill);
                painter.text(tr.center(), Align2::CENTER_CENTER, option.label(), text_m(12.0), if on { theme::accent_text() } else { c.ink2 });
                widgets::focus_ring(ui, tr, &resp, R_SM);
                if resp.hovered() {
                    ctx.set_cursor_icon(CursorIcon::PointingHand);
                }
                if resp.clicked() {
                    tab = option;
                    query.clear();
                }
                x = tr.right();
            }
            // Footer.
            let footer = Rect::from_min_max(pos2(rect.left(), rect.bottom() - if h < 236.0 { 0.0 } else { 48.0 }), rect.max);
            if footer.height() > 0.0 {
                painter.rect_filled(footer, CornerRadius { nw: 0, ne: 0, sw: 8, se: 8 }, c.side);
                match &shown_hover {
                    Some(cell) => {
                        let slot = Rect::from_center_size(pos2(footer.left() + 16.0 + 16.0, footer.center().y), vec2(32.0, 32.0));
                        let mut tx = slot.right() + 8.0;
                        if let Some(a) = self.images.get(&cell.url) {
                            let time = if crate::settings::get().media_moves() { now_ms } else { 0 };
                            painter.image(a.frame(time).0.id(), fit_rect(slot, a.size), uv(), Color32::WHITE);
                            if a.animated() && footer.width() > 320.0 {
                                let w = widgets::tag_width(&painter, "Animated");
                                widgets::tag(
                                    &painter,
                                    pos2(footer.right() - 16.0 - w, footer.center().y - 12.0),
                                    None,
                                    widgets::Glyph::Icon("spark"),
                                    "Animated",
                                );
                            }
                        } else {
                            tx = slot.left();
                        }
                        let name = widgets::one_line(
                            &painter,
                            cell.name.clone(),
                            text_m(14.0),
                            c.ink,
                            footer.right() - tx - if footer.width() > 320.0 { 120.0 } else { 12.0 },
                        );
                        let set = widgets::one_line(
                            &painter,
                            cell.set.clone(),
                            theme::text(13.0),
                            c.muted,
                            footer.right() - tx - if footer.width() > 320.0 { 120.0 } else { 12.0 },
                        );
                        let top = footer.center().y - (name.size().y + set.size().y) / 2.0;
                        painter.galley(pos2(tx, top), name.clone(), c.ink);
                        painter.galley(pos2(tx, top + name.size().y), set, c.muted);
                    }
                    None => {
                        let hint = match to {
                            [p] => format!("{}  ·  Type : in chat to search", p.name()),
                            [] => "Choose a connected chat".into(),
                            _ => "Choose one chat for native emotes".into(),
                        };
                        let g = widgets::one_line(&painter, hint, theme::text(12.0), c.muted, footer.width() - 32.0);
                        painter.galley(pos2(footer.left() + 16.0, footer.center().y - g.size().y / 2.0), g, c.muted);
                    }
                }
            }
            if self.picker.tab != tab || self.picker.query != query {
                self.picker.invalidate(false);
                self.picker.tab = tab;
                self.picker.query.clone_from(&query);
            }
            let searching = !query.trim().is_empty();
            let sections = self.picker.grid.clone().unwrap_or_else(|| {
                let grid = Arc::new(self.picker_sections(&tabs));
                self.picker.grid = Some(grid.clone());
                grid
            });
            // The grid.
            let grid = Rect::from_min_max(pos2(l, ty + 32.0 + pad), pos2(r, footer.top()));
            let cols = (((grid.width() + 4.0) / 48.0).floor() as usize).max(1);
            ui.scope_builder(UiBuilder::new().max_rect(grid), |ui| {
                ui.set_clip_rect(grid);
                egui::ScrollArea::vertical().id_salt(("picker-grid", self.room().editor_id, to, tab, searching)).auto_shrink([false, false]).show_viewport(
                    ui,
                    |ui, viewport| {
                        let origin = ui.min_rect().min;
                        let mut y = 0.0;
                        if to == [Platform::Twitch] && (tab == Tab::Set("Twitch") || searching) {
                            match status {
                                PickerStatus::NeedAccess => {
                                    let slot = Rect::from_min_size(origin + vec2(4.0, 4.0), vec2(grid.width() - 12.0, 32.0));
                                    let btn = widgets::small_key_with(ui, slot, Id::unique("allow-emotes"), "Connect Twitch emotes", None, Tone::Plain, true);
                                    widgets::tip(ctx, &btn, "Allow Moomu to see the Twitch emotes you can use.");
                                    connect = btn.clicked();
                                    y += 40.0;
                                }
                                PickerStatus::Unavailable => {
                                    let g = widgets::wrapped(
                                        ui.painter(),
                                        "Couldn't refresh Twitch emotes. Try again in a moment.",
                                        theme::text(12.0),
                                        c.muted,
                                        grid.width() - 16.0,
                                        3,
                                    );
                                    y += g.size().y + 10.0;
                                    ui.painter().galley(origin + vec2(4.0, 4.0), g, c.muted);
                                }
                                PickerStatus::Ready => {}
                            }
                        }
                        if sections.is_empty() {
                            let text = if loading {
                                "Loading emotes…".into()
                            } else if searching {
                                format!("Nothing matches \"{}\".", query.trim())
                            } else if tab == Tab::Recent {
                                "Emotes and emoji you use show up here.".to_string()
                            } else {
                                format!("No {} emotes available for this chat.", tab.label())
                            };
                            let g = widgets::wrapped(ui.painter(), text, theme::text(13.0), c.muted, grid.width() - 16.0, 3);
                            ui.painter().galley(origin + vec2(8.0, y + 12.0), g, c.muted);
                            ui.set_min_height(y + 64.0);
                            return;
                        }
                        for (head, cells) in sections.iter() {
                            y += 8.0;
                            let g = ui.painter().layout_no_wrap(head.clone(), theme::text(12.0), c.muted);
                            if y + 16.0 >= viewport.min.y && y <= viewport.max.y {
                                ui.painter().galley(origin + vec2(4.0, y), g, c.muted);
                            }
                            y += 16.0 + 4.0;
                            let rows = cells.len().div_ceil(cols);
                            let start = ((viewport.min.y - y) / 48.0).floor().max(0.0) as usize * cols;
                            let end = ((viewport.max.y - y) / 48.0).ceil().max(0.0) as usize * cols;
                            for (i, cell) in cells.iter().enumerate().take(end).skip(start) {
                                let (row, col) = (i / cols, i % cols);
                                let cy = y + row as f32 * 48.0;
                                if cy + 44.0 < viewport.min.y || cy > viewport.max.y {
                                    continue;
                                }
                                let cr = Rect::from_min_size(origin + vec2(col as f32 * 48.0, cy), vec2(44.0, 44.0));
                                let cid = Id::unique(("pick", head, &cell.insert));
                                let resp = ui.interact(cr, cid, Sense::click());
                                if resp.hovered() {
                                    ui.painter().rect_filled(cr, R_SM, if resp.is_pointer_button_down_on() { c.barp } else { c.bar });
                                    ctx.set_cursor_icon(CursorIcon::PointingHand);
                                    hover = Some(cell.clone());
                                }
                                match self.images.get(&cell.url) {
                                    Some(a) => {
                                        let animate = crate::settings::get().media_moves();
                                        let (tex, next) = if animate { a.frame(now_ms) } else { (a.frame(0).0, None) };
                                        ui.painter().image(
                                            tex.id(),
                                            fit_rect(Rect::from_center_size(cr.center(), vec2(32.0, 32.0)), a.size),
                                            uv(),
                                            Color32::WHITE,
                                        );
                                        if let Some(n) = next {
                                            next_frame = Some(next_frame.map_or(n, |m| m.min(n)));
                                        }
                                    }
                                    None => {
                                        ui.painter().rect_filled(Rect::from_center_size(cr.center(), vec2(32.0, 32.0)), R_SM, c.sunk);
                                    }
                                }
                                if resp.clicked() {
                                    picked = Some(cell.insert.clone());
                                }
                            }
                            y += rows as f32 * 48.0;
                        }
                        ui.set_min_height(y + 8.0);
                    },
                );
            });
        });
        if let Some(n) = next_frame {
            ctx.request_repaint_after(std::time::Duration::from_millis(n.max(16)));
        }
        if refresh {
            self.load_emotes(ctx, self.active, to, true);
            ctx.request_repaint();
        }
        if connect {
            let backend = self.backend.clone();
            self.spawn(async move { backend.connect_emotes().await });
        }
        if self.picker.hover.as_ref().map(|c| &c.insert) != hover.as_ref().map(|c| &c.insert) {
            self.picker.hover = hover;
            ctx.request_repaint();
        }
        if let Some(code) = picked {
            self.insert_pick(ctx, composer_id, &code);
            self.picker.grid = None;
            self.normalize_composer(ctx, composer_id);
            ctx.memory_mut(|m| m.request_focus(composer_id));
        }
        let pressed_outside = ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !rect.contains(p) && !field.contains(p)));
        if pressed_outside {
            self.picker.open = false;
        }
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.picker.open = false;
            self.focus_composer = true;
        }
    }

    pub(super) fn complete(&mut self, ctx: &egui::Context, id: Id, back: bool) {
        if self.completion.is_none() {
            let caret =
                egui::TextEdit::load_state(ctx, id).and_then(|s| s.cursor.char_range()).map_or(self.composer.chars().count(), |r| r.primary.index.into());
            let byte = self.composer.char_indices().nth(caret).map_or(self.composer.len(), |(b, _)| b);
            let before = &self.composer[..byte];
            let start = before.rfind(' ').map_or(0, |i| i + 1);
            let word = &before[start..];
            if word.is_empty() {
                return;
            }
            let at = word.starts_with('@');
            let q = word.trim_start_matches('@').to_lowercase();
            let mut options: Vec<String> = Vec::new();
            let prefs = crate::settings::get();
            if !at && prefs.emote_complete {
                options.extend(self.room().catalog.view.best(&q, true, 40).into_iter().map(|e| e.code.clone()));
            }
            if prefs.name_complete {
                options.extend(self.recent_names.iter().rev().filter(|n| n.to_lowercase().starts_with(&q)).take(20).map(|n| {
                    if at {
                        format!("@{n}")
                    } else {
                        n.clone()
                    }
                }));
            }
            options.dedup();
            if options.is_empty() {
                return;
            }
            let after = self.composer[byte..].strip_prefix(' ').unwrap_or(&self.composer[byte..]).to_string();
            self.completion = Some(Completion { start, after, options, i: usize::MAX });
        }
        let Some(comp) = self.completion.as_mut() else {
            return;
        };
        let n = comp.options.len();
        if n == 0 {
            self.completion = None;
            return;
        }
        comp.i = if comp.i == usize::MAX {
            if back {
                n - 1
            } else {
                0
            }
        } else if back {
            (comp.i + n - 1) % n
        } else {
            (comp.i + 1) % n
        };
        let choice = comp.options[comp.i].clone();
        let (start, after) = (comp.start, comp.after.clone());
        // A name at the very start of a message gets a comma, like "name, ".
        let is_emote = self.room().emote(&choice).is_some();
        let comma = crate::settings::get().mention_comma && start == 0 && !choice.starts_with('@') && !is_emote;
        let pick = if comma { format!("{choice}, ") } else { format!("{choice} ") };
        let head = self.composer.get(..start).unwrap_or_default().to_string();
        self.composer = format!("{head}{pick}{after}");
        let pos = head.chars().count() + pick.chars().count();
        let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
        state.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(pos))));
        state.store(ctx, id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Platform::*;

    #[test]
    fn send_menu_offers_all_nonempty_subsets_in_platform_order() {
        assert_eq!(choices(&[Kick]), vec![vec![Kick]]);
        assert_eq!(choices(&[Kick, Twitch]), vec![vec![Kick], vec![Twitch], vec![Kick, Twitch]]);
        let all = choices(&[Kick, Twitch, YouTube]);
        assert_eq!(all.len(), 7);
        assert_eq!(all[4], vec![Kick, YouTube]);
        assert_eq!(all[6], vec![Kick, Twitch, YouTube]);
    }

    #[test]
    fn disconnected_drafts_only_follow_the_same_owner_and_room() {
        let owner = |key: &str| crate::moomu::Me { key: key.to_string(), name: "Same".into(), handle: None };
        let mut cache = DraftCache::default();
        let mut rooms = [Room::new("maple".into())];
        rooms[0].draft.text = "private".into();
        rooms[0].draft.targets = Some(vec![Kick, Twitch]);
        rooms[0].draft.sent_at = Some(3);
        cache.keep(&owner("kick:42"), &mut rooms);
        assert!(rooms[0].draft.text.is_empty());
        cache.recover(&owner("twitch:42"), &mut rooms);
        assert!(rooms[0].draft.text.is_empty());
        let mut other = [Room::new("kick:maple".into())];
        cache.recover(&owner("kick:42"), &mut other);
        assert!(other[0].draft.text.is_empty());
        cache.recover(&owner("kick:42"), &mut rooms);
        assert_eq!(rooms[0].draft.text, "private");
        assert_eq!(rooms[0].draft.targets, Some(vec![Kick, Twitch]));
        assert_eq!(rooms[0].draft.sent_at, None);
        assert!(cache.0.is_empty());
    }

    #[test]
    fn partial_failure_pins_the_retry_and_preserves_newer_typing() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = App::new(&cc, rt.handle().clone());
        app.rooms = vec![Room::new("maple".into())];
        app.active = 0;
        app.composer = "hello".into();
        app.submit(&ctx, vec![Twitch, Kick, YouTube]);
        app.delivery(&ctx, "maple", app.seq, Err("Kick offline".into()), vec![Kick]);
        assert_eq!(app.composer, "hello");
        assert_eq!(app.recipients(&[Twitch, Kick, YouTube]), [Kick]);
        app.submit(&ctx, vec![Kick]);
        assert_eq!(app.room().history_draft.len(), 1);
        app.composer = "newer".into();
        app.delivery(&ctx, "maple", app.seq, Err("Still offline".into()), vec![Kick]);
        assert_eq!(app.composer, "newer");
        app.recall(0);
        assert_eq!(app.composer, "hello");
        assert_eq!(app.recipients(&[Twitch, Kick, YouTube]), [Kick]);
    }

    #[test]
    fn changing_destinations_and_replies_refilters_an_open_command_list() {
        // Keep network tasks parked while running the editor's real suggestion cache.
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = App::new(&cc, rt.handle().clone());
        app.workspace = Some(crate::moomu::Me { key: "kick:42".into(), name: "Maple".into(), handle: None });
        let mut room = Room::new("kick:maple".into());
        room.broadcaster = true;
        app.rooms.push(room);
        let list = commands::parse(&serde_json::json!({"commands":[
            {"name":"clip","platforms":["twitch"]},
            {"name":"music","platforms":["youtube","kick"]},
            {"name":"rules"}
        ]}));
        app.bot_commands.by_login.insert("owner:kick:42".into(), Known { list: Arc::new(list), asked: Instant::now(), waiting: None });
        app.composer = "!".into();
        let id = Id::unique("commands-editor");
        let mut frame = ctx.run_ui(egui::RawInput::default(), |ui| {
            let ctx = ui.ctx();
            ctx.memory_mut(|m| m.request_focus(id));
            set_cursor_end(ctx, id, &app.composer);
            let rows = |app: &mut App| {
                app.update_suggestions(ctx, id, false);
                app.suggest.items.iter().map(Pick::insert).collect::<Vec<_>>()
            };
            app.send_pick = Some(vec![Twitch]);
            assert_eq!(rows(&mut app), ["!clip", "!rules"]);
            app.send_pick = Some(vec![Kick]);
            assert_eq!(rows(&mut app), ["!music", "!rules"]);
            app.typed_targets = Some(vec![Twitch, Kick, YouTube]);
            assert_eq!(rows(&mut app), ["!rules"]);
            app.reply = Some(("yt:message".into(), "viewer".into()));
            assert_eq!(rows(&mut app), ["!music", "!rules"]);
            app.bot_commands.invalidate_owner();
            assert!(rows(&mut app).is_empty());
        });
        frame.textures_delta.clear();
    }

    #[test]
    fn explicit_selection_never_falls_back_after_a_disconnect() {
        let available = [Twitch, Kick];
        assert_eq!(destinations(Twitch, &available, Some(&[YouTube]), true, None), vec![YouTube]);
        assert_eq!(destinations(Twitch, &available, Some(&[Kick]), false, None), vec![Kick]);
        assert_eq!(destinations(Twitch, &available, None, false, None), vec![Twitch]);
        assert_eq!(destinations(Twitch, &available, None, true, None), available);
        assert_eq!(destinations(Twitch, &[Twitch], Some(&available), true, None), available);
    }

    #[test]
    fn replies_stay_on_their_platform_and_account_for_the_youtube_prefix() {
        let all = [Kick, Twitch, YouTube];
        assert_eq!(destinations(Twitch, &all, Some(&[Kick]), false, Some("yt:id")), vec![YouTube]);
        assert_eq!(destinations(Kick, &all, None, true, Some("kick:id")), vec![Kick]);
        assert_eq!(destinations(Twitch, &all, None, true, Some("twitch-id")), vec![Twitch]);
        assert_eq!(message_limit(&all, None), 200);
        assert_eq!(message_limit(&[YouTube], Some("Maple")), 193);
        assert_eq!(message_limit(&[YouTube], Some("@Maple")), 193);
        assert_eq!(message_limit(&[Kick], Some("Maple")), 500);
        assert_eq!(message_limit(&[Twitch], Some("Maple")), 500);
    }

    #[test]
    fn shortcode_search_keeps_hyphens_and_skips_the_final_colon() {
        assert_eq!(trigger_word("hi :face-red", 12), Some((3, false, "face-red".into())));
        assert_eq!(trigger_word(":face_red", 9), Some((0, false, "face_red".into())));
        assert!(trigger_word(":face-red:", 10).is_none());
        assert!(trigger_word("https://example", 15).is_none());
        let mut inline = super::super::inline::Inline::default();
        let text = "hi :face-red: there";
        let normalized = inline.normalize(text, None, |s| s == ":face-red:").unwrap();
        assert_eq!(inline.expand(&normalized.text), text);
        assert_eq!(inline.sent_len(&normalized.text), text.chars().count());
        assert_eq!(inline.normalize(&normalized.text, None, |_| false).unwrap().text, text);
    }

    #[test]
    fn reopening_a_room_creates_a_fresh_editor() {
        let first = Room::new("maple".into());
        let second = Room::new("maple".into());
        assert_ne!(first.editor_id, second.editor_id);
    }
}
