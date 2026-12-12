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

/// The picker's tabs, in order.
const TABS: [&str; 6] = ["Recent", "Twitch", "7TV", "BTTV", "FFZ", "Emoji"];
const RECENT_MAX: usize = 24;

#[derive(Default)]
pub struct Picker {
    pub open: bool,
    pub tab: u8,
    pub query: String,
    /// What the pointer rests on, for the footer.
    hover: Option<Cell>,
    focus_search: bool,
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
    /// The list is chat bot commands, not emotes.
    commands: bool,
    items: Vec<Pick>,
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
        self.rect = None;
    }

    /// The row Enter would take is exactly the command typed, so Enter sends it.
    fn typed_exactly(&self) -> bool {
        self.commands && matches!(self.items.get(self.i), Some(Pick::Command(m)) if m.word.eq_ignore_ascii_case(&self.query))
    }
}

/// A channel's chat bot commands, as Moomu last sent them.
struct Known {
    list: Arc<Vec<commands::Command>>,
    asked: Instant,
    waiting: Option<mpsc::Receiver<Result<Vec<commands::Command>, String>>>,
}

/// Each channel's chat bot commands, by Twitch login. Asked for when a channel opens, again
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
    fn get(&self, login: &str) -> Option<Arc<Vec<commands::Command>>> {
        self.by_login.get(login).map(|k| Arc::clone(&k.list))
    }

    /// Asks Moomu for `login`'s commands, unless a list younger than `fresh` is here or an
    /// answer is on its way.
    fn want(&mut self, rt: &tokio::runtime::Handle, ctx: &egui::Context, login: &str, fresh: Duration) {
        if let Some(k) = self.by_login.get(login) {
            if k.waiting.is_some() || k.asked.elapsed() < fresh {
                return;
            }
        }
        let (tx, rx) = mpsc::channel();
        let (c, who) = (ctx.clone(), login.to_string());
        rt.spawn(async move {
            let got = match crate::moomu::http_client() {
                Ok(http) => commands::fetch(&http, &who).await,
                Err(e) => Err(e),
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
    let emote = *first == ':' && rest.len() >= 2 && name;
    (command || emote).then(|| (start, command, rest.iter().collect()))
}

/// Where an emote is from, in a word or two, for the end of its row in the list.
fn short_set(set: &str) -> &str {
    match set.split(',').next().unwrap_or(set) {
        s if s.ends_with("'s emotes") => "Twitch",
        s => s,
    }
}

/// The message box's text, laid out with room for each emote. An emote's placeholder is laid
/// out as a space, and the character after it (always a space) starts far enough on to leave
/// the emote's width; the box then paints the emote in that gap.
fn inline_galley(ui: &egui::Ui, text: &str, font: &egui::FontId, ink: Color32, widths: &HashMap<char, f32>) -> Arc<Galley> {
    let row = ui.fonts_mut(|f| f.row_height(font)) + ui.spacing().extra_text_line_spacing;
    let mut format = TextFormat::simple(font.clone(), ink);
    format.line_height = Some(row);
    let mut job = LayoutJob { keep_trailing_whitespace: true, ..Default::default() };
    job.wrap.max_width = f32::INFINITY;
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
fn set_of(e: &PickEmote, channel: &str) -> String {
    let service = match e.e.by {
        "BetterTTV" => "BTTV",
        "FrankerFaceZ" => "FFZ",
        other => other,
    };
    if e.e.global {
        format!("{service}, global")
    } else if e.e.by == "Twitch" {
        format!("{channel}'s emotes")
    } else {
        format!("{service}, channel")
    }
}

fn emote_cell(e: &PickEmote, channel: &str) -> Cell {
    Cell { insert: e.code.clone(), url: e.e.src.clone(), name: e.code.clone(), set: set_of(e, channel) }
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

impl App {
    /// The longest message every platform it goes to takes.
    fn max_len(&self) -> usize {
        let targets = self.send_targets();
        match self.send_to(&targets) {
            Some(p) => platform_max_len(p),
            None => targets.iter().map(|p| platform_max_len(*p)).min().unwrap_or_else(|| platform_max_len(Platform::of(&self.room().login))),
        }
    }

    /// The platforms a message from the open tab can go to: your own tab's platform and the
    /// chats joined into it, in the same order as everywhere else. One or none elsewhere.
    pub(super) fn send_targets(&self) -> Vec<Platform> {
        let Some(room) = self.rooms.get(self.active) else { return Vec::new() };
        let home = self.me.as_ref().map(|m| m.home.as_str()).unwrap_or_default();
        if home.is_empty() || room.login != home {
            return vec![Platform::of(&room.login)];
        }
        let own = Platform::of(home);
        let merged = crate::settings::get().merge_own;
        let linked = |p: &Platform| self.accounts.get(p).is_some_and(|a| matches!(a.state, crate::ui_events::AccountState::On { .. }));
        [Platform::Kick, Platform::Twitch, Platform::YouTube].into_iter().filter(|p| *p == own || (merged && linked(p))).collect()
    }

    /// Where the next message goes: every platform in `targets` (None) or just one.
    pub(super) fn send_to(&self, targets: &[Platform]) -> Option<Platform> {
        if targets.len() < 2 {
            return None;
        }
        match self.send_pick {
            Some(pick) if pick.is_none_or(|p| targets.contains(&p)) => pick,
            _ if crate::settings::get().send_everywhere => None,
            _ => Some(Platform::of(&self.room().login)),
        }
    }

    /// Small platform tiles, overlapping when there are several, centred on `at`.
    fn paint_targets(painter: &egui::Painter, at: Pos2, list: &[Platform], size: f32, edge: Color32) {
        let step = size * 0.5;
        let w = size + step * list.len().saturating_sub(1) as f32;
        let mut x = at.x - w / 2.0;
        for p in list {
            let r = Rect::from_min_size(pos2(x, at.y - size / 2.0), vec2(size, size));
            let Some((icon, hue)) = crate::platform::parse_mark(&p.mark().src).map(|(i, h)| (i.to_string(), h.to_string())) else { continue };
            let (fill, ink) = super::mark_colors(&hue);
            if list.len() > 1 {
                painter.rect_filled(r.expand(1.5), 5.5, edge);
            }
            painter.rect_filled(r, 4.0, fill);
            icons::paint(painter, &icon, r.center(), size * 0.75, ink);
            x += step;
        }
    }

    /// The key at the start of the chat box in your own tab: where the message goes, and a
    /// menu to send it everywhere or on one platform. Returns how much of the field it takes.
    fn send_key(&mut self, ui: &mut egui::Ui, field: Rect, fill_under: Color32, offline: bool) -> f32 {
        let targets = self.send_targets();
        if targets.len() < 2 {
            self.send_menu = false;
            return 0.0;
        }
        let ctx = ui.ctx().clone();
        let c = p();
        let to = self.send_to(&targets);
        let key = Rect::from_min_size(field.min, vec2(KEY, KEY));
        let fill_rect = key.shrink(4.0);
        let id = Id::unique("send-to");
        let resp = ui.interact(key, id, if offline { Sense::hover() } else { Sense::click() });
        let t = hover_t(&ctx, id.with("h"), resp.hovered());
        let fill = if self.send_menu {
            c.barh
        } else if resp.is_pointer_button_down_on() {
            c.barp
        } else {
            mix(Color32::TRANSPARENT, c.bar, t)
        };
        ui.painter().rect_filled(fill_rect, R_SM, fill);
        // The ring between overlapping tiles takes the colour behind them.
        let edge = if self.send_menu { c.barh } else { fill_under };
        match to {
            Some(p) => Self::paint_targets(ui.painter(), fill_rect.center(), &[p], 20.0, edge),
            None => Self::paint_targets(ui.painter(), fill_rect.center(), &targets, 16.0, edge),
        }
        widgets::focus_ring(ui, fill_rect, &resp, R_SM);
        let tip = match to {
            Some(p) => format!("Sending on {} only", p.name()),
            None => "Sending on every platform here".to_string(),
        };
        widgets::tip(&ctx, &resp, &tip);
        if resp.hovered() && !offline {
            ctx.set_cursor_icon(CursorIcon::PointingHand);
        }
        if resp.clicked() {
            self.send_menu = !self.send_menu;
            self.picker.open = false;
            self.focus_composer = true;
        }
        if self.send_menu && !offline {
            self.send_menu_ui(&ctx, key, &targets, to);
        } else {
            self.send_menu = false;
        }
        KEY
    }

    /// The menu over the platform key: every platform, then each one.
    fn send_menu_ui(&mut self, ctx: &egui::Context, key: Rect, targets: &[Platform], to: Option<Platform>) {
        let c = p();
        let w = 224.0;
        let mut picked: Option<Option<Platform>> = None;
        let mut choices: Vec<Option<Platform>> = vec![None];
        choices.extend(targets.iter().copied().map(Some));
        let area = egui::Area::new(Id::unique("send-menu"))
            .order(Order::Foreground)
            .pivot(Align2::LEFT_BOTTOM)
            .fixed_pos(pos2(key.left(), key.top() - 4.0))
            .show(ctx, |ui| {
                widgets::float_frame(4).show(ui, |ui| {
                    ui.set_width(w - 8.0);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for choice in &choices {
                        let label = match choice {
                            None => "Every platform".to_string(),
                            Some(p) => format!("{} only", p.name()),
                        };
                        let r = widgets::menu_row(ui, None, &label, false, true);
                        let at = pos2(r.rect.left() + 12.0 + 8.0, r.rect.center().y);
                        match choice {
                            None => Self::paint_targets(ui.painter(), at, targets, 12.0, c.raised),
                            Some(p) => Self::paint_targets(ui.painter(), at, &[*p], 16.0, c.raised),
                        }
                        if *choice == to {
                            icons::paint(ui.painter(), "check", pos2(r.rect.right() - 12.0 - 8.0, r.rect.center().y), 16.0, c.ink);
                        }
                        if r.clicked() {
                            picked = Some(*choice);
                        }
                    }
                });
            });
        if let Some(pick) = picked {
            self.send_pick = Some(pick);
        }
        let outside =
            ctx.input(|inp| inp.pointer.any_pressed() && inp.pointer.interact_pos().is_some_and(|pt| !area.response.rect.contains(pt) && !key.contains(pt)));
        if picked.is_some() || outside || ctx.input_mut(|inp| inp.consume_key(Modifiers::NONE, Key::Escape)) {
            self.send_menu = false;
            self.focus_composer = true;
        }
    }
}

impl App {
    /// The picker's groups for the open tab, or for a search across everything.
    fn picker_sections(&self) -> Vec<(String, Vec<Cell>)> {
        let room = self.room();
        let channel = if room.name.is_empty() { room.login.clone() } else { room.name.clone() };
        let q = self.picker.query.trim().to_lowercase();
        let by = |service: &str, global: bool| -> Vec<Cell> {
            self.room()
                .picker_emotes
                .iter()
                .filter(|e| e.e.by == service && e.e.global == global && (q.is_empty() || e.code.to_lowercase().contains(&q)))
                .map(|e| emote_cell(e, &channel))
                .collect()
        };
        let mut out: Vec<(String, Vec<Cell>)> = Vec::new();
        let mut push = |head: String, cells: Vec<Cell>| {
            if !cells.is_empty() {
                out.push((head, cells));
            }
        };
        if !q.is_empty() {
            for (service, label) in [("Twitch", "Twitch"), ("7TV", "7TV"), ("BetterTTV", "BTTV"), ("FrankerFaceZ", "FFZ")] {
                let mut cells = by(service, false);
                cells.extend(by(service, true));
                push(label.into(), cells);
            }
            let emoji: Vec<Cell> =
                emojis::iter().filter(|e| e.name().contains(&q) || e.shortcodes().any(|s| s.contains(&q))).filter_map(emoji_cell).take(400).collect();
            push("Emoji".into(), emoji);
            return out;
        }
        match self.picker.tab {
            0 => {
                let cells = self
                    .recent_picks
                    .iter()
                    .filter_map(|code| match emojis::get(code) {
                        Some(e) => emoji_cell(e),
                        None => self.room().picker_emotes.iter().find(|e| &e.code == code).map(|e| emote_cell(e, &channel)),
                    })
                    .collect();
                push("Used lately".into(), cells);
            }
            1 => {
                push(format!("{channel}'s emotes"), by("Twitch", false));
                push("Global".into(), by("Twitch", true));
            }
            2 => {
                push("Channel".into(), by("7TV", false));
                push("Global".into(), by("7TV", true));
            }
            3 => {
                push("Channel and shared".into(), by("BetterTTV", false));
                push("Global".into(), by("BetterTTV", true));
            }
            4 => {
                push("Channel".into(), by("FrankerFaceZ", false));
                push("Global".into(), by("FrankerFaceZ", true));
            }
            _ => {
                for g in emojis::Group::iter() {
                    push(group_name(g).into(), g.emojis().filter_map(emoji_cell).collect());
                }
            }
        }
        out
    }

    /// Height the composer takes at the bottom of chat.
    pub(super) fn composer_height(&self) -> f32 {
        8.0 + if self.reply.is_some() { KEY + 4.0 } else { 0.0 } + KEY + 16.0
    }

    pub(super) fn composer(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let ctx = ui.ctx().clone();
        let c = p();
        // Twitch's chat dropping holds up Twitch tabs only; Kick and YouTube carry on.
        let offline = matches!(self.problem, Some((Problem::Offline, _))) && Platform::of(&self.room().login) == Platform::Twitch;
        let mut inner = Rect::from_min_max(pos2(rect.left() + 16.0, rect.top() + 8.0), pos2(rect.right() - 16.0, rect.bottom() - 16.0));
        if let Some((_, name)) = self.reply.clone() {
            let bar = Rect::from_min_size(inner.min, vec2(inner.width(), KEY));
            icons::paint(ui.painter(), "reply", pos2(bar.left() + 8.0, bar.center().y), 16.0, c.muted);
            let x = Rect::from_min_size(pos2(bar.right() - KEY, bar.top()), vec2(KEY, KEY));
            let mut job = LayoutJob::default();
            job.append("Replying to ", 0.0, fmt(theme::text(13.0), c.muted));
            job.append(&format!("@{name}"), 0.0, fmt(text_sb(13.0), c.ink));
            job.wrap.max_width = x.left() - bar.left() - 24.0 - 8.0;
            job.wrap.max_rows = 1;
            job.wrap.break_anywhere = true;
            let g = ui.painter().layout_job(job);
            ui.painter().galley(pos2(bar.left() + 24.0, bar.center().y - g.size().y / 2.0), g, c.ink);
            if widgets::icon_key(ui, x, Id::unique("reply-x"), "x", 20.0, "Cancel reply", Tone::Quiet).clicked() {
                self.reply = None;
            }
            inner.min.y += KEY + 4.0;
        }
        // Fixed targets keep the message, emotes and send actions in the same
        // places while typing. Preserve room for the draft in narrow windows.
        let send_rect = Rect::from_min_size(pos2(inner.right() - KEY, inner.top()), vec2(KEY, KEY));
        let field_rect = Rect::from_min_size(inner.min, vec2(inner.width() - KEY - 8.0, KEY));
        let key_rect = Rect::from_min_size(pos2(field_rect.right() - KEY, field_rect.top()), vec2(KEY, KEY));
        let key_fill = key_rect.shrink(4.0);
        let id = Id::unique("composer");
        let focused = ctx.memory(|m| m.has_focus(id));
        self.normalize_composer(&ctx, id);

        // Keys the text field would otherwise take. With the list open, the arrows move
        // through it, Tab and Enter take the one shown, Esc closes it. Otherwise Tab completes
        // and Up and Down walk history.
        let mut accept = false;
        let listing = focused && !offline && self.suggest.is_open();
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
        } else if focused && !offline {
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Tab)) {
                self.complete(&ctx, id, false);
            } else if ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::Tab)) {
                self.complete(&ctx, id, true);
            } else if !self.sent.is_empty()
                && (self.composer.is_empty() || self.sent_at.is_some())
                && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowUp))
            {
                let at = self.sent_at.map_or(self.sent.len() - 1, |a| a.saturating_sub(1)).min(self.sent.len() - 1);
                self.sent_at = Some(at);
                self.composer = self.sent[at].clone();
                set_cursor_end(&ctx, id, &self.composer);
            } else if let Some(prev) = self.sent_at.filter(|_| ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowDown))) {
                let at = prev + 1;
                if at >= self.sent.len() {
                    self.sent_at = None;
                    self.composer.clear();
                } else {
                    self.sent_at = Some(at);
                    self.composer = self.sent[at].clone();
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

        // The field, then the counter and the emote key inside it.
        let show_len = field_rect.width() >= 264.0 && crate::settings::get().show_length && !self.composer.is_empty() && !offline;
        let count = self.inline.sent_len(&self.composer);
        let max = self.max_len();
        let counter = show_len.then(|| ui.painter().layout_no_wrap(format!("{count}/{max}"), mono(13.0), if count > max { c.danger } else { c.muted }));
        let text_right = key_rect.left() - counter.as_ref().map_or(0.0, |g| g.size().x + 8.0);
        let mut submit = false;
        let before = self.composer.clone();
        let before_state = egui::TextEdit::load_state(&ctx, id);
        // Width of each emote in the box, by its placeholder.
        let widths = self.inline_widths();
        let targets = self.send_targets();
        let hint = match self.send_to(&targets) {
            _ if offline => "Sending waits for Twitch".to_string(),
            Some(p) => format!("Send on {}", p.name()),
            None => "Send a message".to_string(),
        };
        let under = if offline {
            c.sunk
        } else if focused {
            c.bar
        } else {
            c.panel
        };
        {
            let painter = ui.painter().clone();
            painter.rect_filled(field_rect, R_SM, under);
            if focused && !offline {
                let line = Rect::from_min_max(pos2(field_rect.left() + 7.0, field_rect.bottom() - 2.0), pos2(field_rect.right() - 7.0, field_rect.bottom()));
                painter.rect_filled(line, 1.0, c.focusbar);
            }
            let lead = self.send_key(ui, field_rect, under, offline);
            let edit_rect = Rect::from_min_max(pos2(field_rect.left() + (lead - 8.0).max(0.0), field_rect.top()), pos2(text_right, field_rect.bottom()));
            let te = Rect::from_min_max(pos2(edit_rect.left() + 16.0, edit_rect.top()), pos2(edit_rect.right() - 8.0, edit_rect.bottom()));
            let font = theme::text(14.0);
            let ink = c.ink;
            let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, _wrap: f32| inline_galley(ui, buf.as_str(), &font, ink, &widths);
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
                    ui.add_enabled_ui(!offline, |ui| {
                        egui::TextEdit::singleline(&mut self.composer)
                            .id(id)
                            .event_filter(keys)
                            .frame(egui::Frame::NONE)
                            .hint_text(egui::RichText::new(hint.as_str()).color(c.muted))
                            .font(theme::text(14.0))
                            .text_color(c.ink)
                            .desired_width(te.width())
                            .min_size(vec2(te.width(), KEY))
                            .align(egui::Align2::LEFT_CENTER)
                            .layouter(&mut layouter)
                            .show(ui)
                    })
                    .inner
                })
                .inner;
            if out.response.response.lost_focus() && ctx.input(|i| i.key_pressed(Key::Enter)) {
                submit = true;
            }
            self.paint_inline(ui, &out, &widths);
            if out.response.response.has_focus() {
                self.expand_copied(&ctx);
            }
        }
        if self.composer != before {
            // Twitch and Kick take 500 characters and YouTube 200, counting each emote by its name.
            if self.inline.sent_len(&self.composer) > self.max_len() {
                self.composer = before;
                if let Some(s) = before_state {
                    s.store(&ctx, id);
                }
            } else {
                self.completion = None;
            }
        }
        self.normalize_composer(&ctx, id);
        self.update_suggestions(&ctx, id, offline);
        if let Some(g) = counter {
            ui.painter().galley(pos2(key_fill.left() - 4.0 - 8.0 - g.size().x, field_rect.center().y - g.size().y / 2.0), g, c.ink);
        }
        let kid = Id::unique("emote-key");
        let kresp = ui.interact(key_rect, kid, if offline { Sense::hover() } else { Sense::click() });
        let t = hover_t(&ctx, kid.with("h"), kresp.hovered());
        let fill = if self.picker.open {
            c.barh
        } else if kresp.is_pointer_button_down_on() {
            c.barp
        } else {
            mix(Color32::TRANSPARENT, c.bar, t)
        };
        ui.painter().rect_filled(key_fill, R_SM, fill);
        icons::paint(
            ui.painter(),
            "smile",
            key_fill.center(),
            20.0,
            if self.picker.open {
                c.ink
            } else if offline {
                c.muted
            } else {
                c.ink2
            },
        );
        widgets::focus_ring(ui, key_fill, &kresp, R_SM);
        widgets::tip(&ctx, &kresp, if self.picker.open { "Close emotes" } else { "Emotes and emoji" });
        if kresp.hovered() && !offline {
            ctx.set_cursor_icon(CursorIcon::PointingHand);
        }
        if kresp.clicked() {
            self.picker.open = !self.picker.open;
            if self.picker.open {
                self.picker.focus_search = false;
                self.picker.query.clear();
                self.suggest.close();
                if self.recent_picks.is_empty() && self.picker.tab == 0 {
                    self.picker.tab = 1;
                }
            }
            self.focus_composer = true;
        }
        if self.focus_composer {
            self.focus_composer = false;
            ctx.memory_mut(|m| m.request_focus(id));
            set_cursor_end(&ctx, id, &self.composer);
        }
        let ready = !offline && !self.composer.trim().is_empty();
        let send = widgets::key_at(ui, send_rect, Id::unique("send-draft"), "", Some("send"), if ready { Tone::Primary } else { Tone::Plain }, ready);
        widgets::tip(&ctx, &send, "Send message (Enter)");
        submit |= ready && send.clicked();
        if submit && !offline {
            self.submit(&ctx);
            ctx.memory_mut(|m| m.request_focus(id));
        }
        if self.picker.open && !offline {
            self.picker_window(&ctx, field_rect, id);
        } else {
            self.picker.open = false;
        }
        if self.suggest.is_open() && !self.picker.open && !offline {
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
        let Some(n) = self.inline.normalize(&self.composer, caret, |code| room.emote_index.contains_key(code)) else {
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
    fn paint_inline(&self, ui: &egui::Ui, out: &egui::text_edit::TextEditOutput, widths: &HashMap<char, f32>) {
        if widths.is_empty() {
            return;
        }
        let c = p();
        let painter = ui.painter().with_clip_rect(out.text_clip_rect);
        let sel = out.cursor_range.filter(|r| !r.is_empty()).map(|r| {
            let (a, b) = (r.primary.index.0, r.secondary.index.0);
            (a.min(b), a.max(b))
        });
        let now_ms = (ui.ctx().input(|i| i.time) * 1000.0) as u64;
        let animate = crate::settings::get().animate;
        let mut next_frame: Option<u64> = None;
        for (i, ch) in self.composer.chars().enumerate() {
            if !widths.contains_key(&ch) {
                continue;
            }
            let Some(e) = self.inline.code(ch).and_then(|code| self.room().emote(code)) else { continue };
            let left = out.galley.pos_from_cursor(egui::text::CCursor::new(i));
            let right = out.galley.pos_from_cursor(egui::text::CCursor::new(i + 1));
            let slot = Rect::from_min_max(
                pos2(out.galley_pos.x + left.left() + 2.0, out.galley_pos.y + left.center().y - INLINE_H / 2.0),
                pos2(out.galley_pos.x + right.left() - 2.0, out.galley_pos.y + left.center().y + INLINE_H / 2.0),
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

    /// The Twitch channel whose bot answers in the open chat: the chat's own, or yours in your
    /// own Kick or YouTube chat, where Moomu's bot answers too.
    fn commands_login(&self) -> Option<String> {
        let room = self.rooms.get(self.active)?;
        match crate::platform::Platform::of(&room.login) {
            crate::platform::Platform::Twitch if !room.login.is_empty() => Some(room.login.clone()),
            _ if room.broadcaster => self.me.as_ref().map(|m| m.login.clone()).filter(|l| !l.is_empty()),
            _ => None,
        }
    }

    /// Keeps the open chat's bot commands at hand.
    pub(super) fn keep_commands(&mut self, ctx: &egui::Context) {
        if let Some(login) = self.commands_login() {
            self.bot_commands.want(&self.rt, ctx, &login, COMMANDS_FRESH);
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
            self.suggest.rect = None;
            self.suggest.closed_at = None;
            return;
        };
        if command {
            if let Some(login) = self.commands_login() {
                self.bot_commands.want(&self.rt, ctx, &login, COMMANDS_TYPING);
            }
        }
        if self.suggest.closed_at == Some(start) {
            self.suggest.items.clear();
            return;
        }
        self.suggest.closed_at = None;
        let from = if command { self.bot_commands.version } else { 0 };
        let same = self.suggest.start == start && self.suggest.commands == command && self.suggest.query == query && self.suggest.from == from;
        if same && !self.suggest.items.is_empty() {
            return;
        }
        let keep = self.suggest.items.get(self.suggest.i).map(Pick::insert);
        self.suggest.items = if command { self.command_suggestions(&query) } else { self.suggestions(&query) };
        self.suggest.i = keep.and_then(|k| self.suggest.items.iter().position(|c| c.insert() == k)).unwrap_or(0);
        self.suggest.start = start;
        self.suggest.commands = command;
        self.suggest.query = query;
        self.suggest.from = from;
    }

    /// The open chat's bot commands that start with `query`, by name or alias.
    fn command_suggestions(&self, query: &str) -> Vec<Pick> {
        let Some(list) = self.commands_login().and_then(|l| self.bot_commands.get(&l)) else {
            return Vec::new();
        };
        commands::matches(&list, query, self.command_level()).into_iter().map(Pick::Command).collect()
    }

    /// Emotes whose name starts with `query` come first, then ones that only hold it, then emoji
    /// by their short names, eight at most.
    fn suggestions(&self, query: &str) -> Vec<Pick> {
        let room = self.room();
        let channel = if room.name.is_empty() { room.login.clone() } else { room.name.clone() };
        let q = query.to_lowercase();
        let mut starts: Vec<&PickEmote> = Vec::new();
        let mut holds: Vec<&PickEmote> = Vec::new();
        for e in &room.picker_emotes {
            let code = e.code.to_lowercase();
            if code.starts_with(&q) {
                starts.push(e);
            } else if code.contains(&q) {
                holds.push(e);
            }
        }
        // Shorter names first: the closest to what's typed. The channel's own emotes win a tie.
        let rank = |e: &&PickEmote| (e.code.chars().count(), e.e.global, e.code.to_lowercase());
        starts.sort_by_key(rank);
        holds.sort_by_key(rank);
        let mut out: Vec<Cell> = Vec::new();
        for e in starts.into_iter().chain(holds) {
            if out.len() >= SUGGEST_MAX {
                break;
            }
            if !out.iter().any(|c| c.insert == e.code) {
                out.push(emote_cell(e, &channel));
            }
        }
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
        if self.inline.sent_len(&text) > self.max_len() {
            self.suggest.close();
            return;
        }
        let pos = head.chars().count() + insert.chars().count() + 1;
        self.composer = text;
        let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
        state.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(pos))));
        state.store(ctx, id);
        ctx.memory_mut(|m| m.request_focus(id));
        self.suggest.items.clear();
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
        let animate = crate::settings::get().animate;
        let mut next_frame: Option<u64> = None;
        let mut picked: Option<usize> = None;
        let items = self.suggest.items.clone();
        let current = self.suggest.i.min(rows - 1);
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
            for (i, pick) in items.iter().take(rows).enumerate() {
                let row = Rect::from_min_size(pos2(rect.left() + 4.0, rect.top() + 4.0 + i as f32 * KEY), vec2(w - 8.0, KEY));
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

    fn submit(&mut self, ctx: &egui::Context) {
        let text = self.inline.expand(&self.composer).trim().to_string();
        let lower = text.to_lowercase();
        if lower.starts_with("/block ") || lower.starts_with("/unblock ") {
            let name = text.split_whitespace().nth(1).unwrap_or_default().trim_start_matches('@').to_lowercase();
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
            self.sent.push(text.clone());
            if self.sent.len() > 50 {
                self.sent.remove(0);
            }
            self.sent_at = None;
            self.composer.clear();
            self.suggest.close();
            self.suggest.closed_at = None;
            let reply = self.reply.take();
            let targets = self.send_targets();
            // Elsewhere than your own tab there is one platform, and the setting decides.
            let to = match targets.len() {
                0 | 1 => targets.first().copied().filter(|_| !crate::settings::get().send_everywhere),
                _ => self.send_to(&targets),
            };
            let (b, ch) = (self.backend.clone(), self.room().login.clone());
            self.act(async move { b.send_chat(ch, text, reply, to).await });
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
        if self.inline.sent_len(&self.composer) + ins.chars().count() > self.max_len() {
            return;
        }
        let pos = head.chars().count() + ins.chars().count();
        self.composer = format!("{head}{ins}{tail}");
        let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
        state.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(pos))));
        state.store(ctx, id);
        self.completion = None;
        self.recent_picks.retain(|c| c != code);
        self.recent_picks.insert(0, code.to_string());
        self.recent_picks.truncate(RECENT_MAX);
    }

    fn picker_window(&mut self, ctx: &egui::Context, field: Rect, composer_id: Id) {
        let c = p();
        let screen = ctx.content_rect();
        let h = 400.0_f32.min(screen.height() - 176.0).max(176.0);
        let rect = Rect::from_min_max(pos2(screen.left() + 16.0, field.top() - 8.0 - h), pos2(screen.right() - 16.0, field.top() - 8.0));
        let sections = self.picker_sections();
        let mut picked: Option<String> = None;
        let mut hover: Option<Cell> = None;
        let mut tab = self.picker.tab;
        let mut query = std::mem::take(&mut self.picker.query);
        let searching = !query.trim().is_empty();
        let now_ms = (ctx.input(|i| i.time) * 1000.0) as u64;
        let mut next_frame: Option<u64> = None;
        let shown_hover = self.picker.hover.clone();
        let area = egui::Area::new(Id::unique("picker")).order(Order::Foreground).fixed_pos(rect.min).show(ctx, |ui| {
            let painter = ui.painter().clone();
            painter.add(widgets::shadow().as_shape(rect, R_MD));
            painter.rect_filled(rect, R_MD, c.raised);
            ui.set_min_size(rect.size());
            let pad = 8.0;
            let (l, r) = (rect.left() + pad, rect.right() - pad);
            // Search.
            let search = Rect::from_min_size(pos2(l, rect.top() + pad), vec2(r - l, 32.0));
            painter.rect_filled(search, R_SM, c.pane);
            icons::paint(&painter, "search", pos2(search.left() + 16.0, search.center().y), 16.0, c.muted);
            let sid = Id::unique("picker-search");
            let te = Rect::from_min_max(pos2(search.left() + 32.0, search.top()), pos2(search.right() - 8.0, search.bottom()));
            ui.scope_builder(UiBuilder::new().max_rect(te), |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut query)
                        .id(sid)
                        .frame(egui::Frame::NONE)
                        .hint_text(egui::RichText::new("Search emotes and emoji").color(c.muted))
                        .font(theme::text(14.0))
                        .text_color(c.ink)
                        .desired_width(te.width())
                        .min_size(vec2(te.width(), 32.0))
                        .align(egui::Align2::LEFT_CENTER),
                );
            });
            // Tabs.
            let mut x = l;
            let ty = search.bottom() + pad;
            for (i, label) in TABS.iter().enumerate() {
                let g = painter.layout_no_wrap(label.to_string(), theme::text(14.0), c.ink);
                let tr = Rect::from_min_size(pos2(x, ty), vec2(g.size().x + 16.0, 32.0));
                if tr.right() > r {
                    break;
                }
                let tid = Id::unique(("picker-tab", i));
                let resp = ui.interact(tr, tid, Sense::click());
                let on = !searching && tab as usize == i;
                let ht = hover_t(ctx, tid.with("h"), resp.hovered());
                let fill = if on {
                    c.barh
                } else if resp.is_pointer_button_down_on() {
                    c.barp
                } else {
                    mix(Color32::TRANSPARENT, c.bar, ht)
                };
                painter.rect_filled(tr, R_SM, fill);
                painter.galley(pos2(tr.left() + 8.0, tr.center().y - g.size().y / 2.0), g, if on { c.ink } else { c.ink2 });
                if resp.hovered() {
                    ctx.set_cursor_icon(CursorIcon::PointingHand);
                }
                if resp.clicked() {
                    tab = i as u8;
                    query.clear();
                }
                x = tr.right() + 4.0;
            }
            // Footer.
            let footer = Rect::from_min_max(pos2(rect.left(), rect.bottom() - 48.0), rect.max);
            painter.rect_filled(footer, CornerRadius { nw: 0, ne: 0, sw: 8, se: 8 }, c.side);
            match &shown_hover {
                Some(cell) => {
                    let slot = Rect::from_center_size(pos2(footer.left() + 16.0 + 16.0, footer.center().y), vec2(32.0, 32.0));
                    let mut tx = slot.right() + 8.0;
                    if let Some(a) = self.images.get(&cell.url) {
                        painter.image(a.frame(now_ms).0.id(), fit_rect(slot, a.size), uv(), Color32::WHITE);
                        if a.animated() {
                            let w = widgets::tag_width(&painter, "Animated");
                            widgets::tag(&painter, pos2(footer.right() - 16.0 - w, footer.center().y - 12.0), None, widgets::Glyph::Icon("spark"), "Animated");
                        }
                    } else {
                        tx = slot.left();
                    }
                    let name = widgets::one_line(&painter, cell.name.clone(), text_m(14.0), c.ink, footer.right() - tx - 16.0 - 112.0);
                    let set = widgets::one_line(&painter, cell.set.clone(), theme::text(13.0), c.muted, footer.right() - tx - 16.0 - 112.0);
                    let top = footer.center().y - (name.size().y + set.size().y) / 2.0;
                    painter.galley(pos2(tx, top), name.clone(), c.ink);
                    painter.galley(pos2(tx, top + name.size().y), set, c.muted);
                }
                None => {
                    let g = widgets::one_line(&painter, "Pick an emote or emoji to add it. Enter sends.", theme::text(13.0), c.muted, footer.width() - 32.0);
                    painter.galley(pos2(footer.left() + 16.0, footer.center().y - g.size().y / 2.0), g, c.muted);
                }
            }
            // The grid.
            let grid = Rect::from_min_max(pos2(l, ty + 32.0 + pad), pos2(r, footer.top()));
            let cols = (((grid.width() + 4.0) / 48.0).floor() as usize).max(1);
            ui.scope_builder(UiBuilder::new().max_rect(grid), |ui| {
                ui.set_clip_rect(grid);
                egui::ScrollArea::vertical().id_salt(("picker-grid", tab, searching)).auto_shrink([false, false]).show_viewport(ui, |ui, viewport| {
                    let origin = ui.min_rect().min;
                    let mut y = 0.0;
                    if sections.is_empty() {
                        let text = if searching {
                            format!("Nothing matches \"{}\".", query.trim())
                        } else if tab == 0 {
                            "Emotes and emoji you use show up here.".to_string()
                        } else {
                            "Nothing here yet.".to_string()
                        };
                        let g = widgets::wrapped(ui.painter(), text, theme::text(13.0), c.muted, grid.width() - 16.0, 3);
                        ui.painter().galley(origin + vec2(8.0, 16.0), g, c.muted);
                        ui.set_min_height(64.0);
                        return;
                    }
                    for (head, cells) in &sections {
                        y += 8.0;
                        let g = ui.painter().layout_no_wrap(head.clone(), theme::text(12.0), c.muted);
                        if y + 16.0 >= viewport.min.y && y <= viewport.max.y {
                            ui.painter().galley(origin + vec2(4.0, y), g, c.muted);
                        }
                        y += 16.0 + 4.0;
                        let rows = cells.len().div_ceil(cols);
                        for (i, cell) in cells.iter().enumerate() {
                            let (row, col) = (i / cols, i % cols);
                            let cy = y + row as f32 * 48.0;
                            if cy + 44.0 < viewport.min.y || cy > viewport.max.y {
                                continue;
                            }
                            let cr = Rect::from_min_size(origin + vec2(col as f32 * 48.0, cy), vec2(44.0, 44.0));
                            let cid = Id::unique(("pick", head, i));
                            let resp = ui.interact(cr, cid, Sense::click());
                            if resp.hovered() {
                                ui.painter().rect_filled(cr, R_SM, if resp.is_pointer_button_down_on() { c.barp } else { c.bar });
                                ctx.set_cursor_icon(CursorIcon::PointingHand);
                                hover = Some(cell.clone());
                            }
                            match self.images.get(&cell.url) {
                                Some(a) => {
                                    let animate = crate::settings::get().animate;
                                    let (tex, next) = if animate { a.frame(now_ms) } else { (a.frame(0).0, None) };
                                    ui.painter().image(tex.id(), fit_rect(Rect::from_center_size(cr.center(), vec2(32.0, 32.0)), a.size), uv(), Color32::WHITE);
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
                });
            });
        });
        if let Some(n) = next_frame {
            ctx.request_repaint_after(std::time::Duration::from_millis(n.max(16)));
        }
        self.picker.tab = tab;
        self.picker.query = query;
        if hover.is_some() || !area.response.hovered() {
            self.picker.hover = hover;
        }
        if let Some(code) = picked {
            self.insert_pick(ctx, composer_id, &code);
            self.focus_composer = !ctx.memory(|m| m.has_focus(Id::unique("picker-search")));
        }
        let pressed_outside = ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !rect.contains(p) && !field.contains(p)));
        if pressed_outside {
            self.picker.open = false;
        }
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.picker.open = false;
            self.focus_composer = true;
        }
        let _ = self.picker.focus_search;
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
                options.extend(self.room().picker_emotes.iter().map(|e| &e.code).filter(|c| c.to_lowercase().starts_with(&q)).take(40).cloned());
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
            let after = self.composer[byte..].to_string();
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
