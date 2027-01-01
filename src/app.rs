//! The window: title bar, channel row, sign-in, notices, the live band, the chat list, the
//! composer, the person's card, the context menu, notices and the Settings window.
//!
//! The chat list lays each line out once (words, emotes, badges placed by hand so emotes sit
//! inline) and keeps that until the width, the theme or a setting changes. Only rows on screen
//! are painted. While the pointer moves over chat, new lines wait below so nothing slides out
//! from under the mouse.

use crate::backend::{Backend, PickEmote};
use crate::icons;
use crate::images::Images;
use crate::lines::{ChatEvent, Part};
use crate::platform::Platform;
use crate::theme::{self, *};
use crate::ui_events::{Problem, Profile, Ui as Event, User};
use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{
    self, pos2, vec2, Align2, Color32, CornerRadius, CursorIcon, Galley, Id, Key, Modifiers, Order, Pos2, Rect, Response, Sense, Stroke, UiBuilder,
    ViewportCommand,
};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::mpsc::Receiver;
use std::sync::Arc;

mod band;
mod bidi;
mod card;
mod catalog;
mod chrome;
mod composer;
mod inline;
mod linkcard;
mod menu;
mod notices;
mod rooms;
mod search;
mod select;
mod settings_win;
mod signin;
mod visibility;
mod widgets;

use rooms::{JoinBox, Room, TabMenu};
use select::{Sel, SelPoint};
use widgets::Tone;

const MAX_ROWS: usize = 800;
const MAX_HELD: usize = 2000;
const PAD_X: f32 = 16.0;

const EMOTE_H: f32 = 28.0;
const BADGE: f32 = 16.0;
/// How tall a chat GIF is drawn, at the default emote size.
const GIF_H: f32 = 112.0;

// ---------- Layout of one line ----------

enum ItemKind {
    Galley(Arc<Galley>),
    Image {
        url: String,
        emote: bool,
        layers: Vec<(String, egui::Vec2)>,
        tip: Option<Arc<Tip>>,
    },
    /// A GIF from Twitch's GIF keyboard, on a line of its own, by its URL.
    Gif {
        url: String,
        tip: Option<Arc<Tip>>,
    },
    /// Shared Chat: the round picture of the channel a message was sent in.
    Avatar {
        url: String,
        tip: Option<Arc<Tip>>,
    },
    /// A small line icon, like the reply arrow.
    Icon(&'static str),
    /// A small square drawn from the app's own icons: where a line comes from, and Kick and
    /// YouTube roles.
    Mark {
        fill: Color32,
        ink: Color32,
        icon: String,
        title: String,
    },
    /// An activity row's 40 point square with its icon.
    Square {
        fill: Color32,
        ink: Color32,
        icon: &'static str,
    },
    /// The day divider's hairline.
    Rule,
    Preview(Arc<linkcard::CardLayout>),
}

/// What the hover card shows for an emote, emoji or badge.
struct Tip {
    name: String,
    by: String,
    big: String,
}

/// The largest picture in an emote's `srcset`, for the hover card.
fn big_url(src: &str, srcset: &str) -> String {
    if let Some(base) = src.strip_suffix("/1.0") {
        return format!("{base}/3.0");
    }
    srcset.split(',').filter_map(|s| s.split_whitespace().next()).next_back().unwrap_or(src).to_string()
}

const TWEMOJI: &str = "https://cdn.jsdelivr.net/gh/jdecked/twemoji@v15.1.0/assets/72x72";

/// A picture and name for one grapheme when it is an emoji. Plain symbols such as (c) stay text.
fn emoji(g: &str) -> Option<(String, String)> {
    let first = g.chars().next()?;
    if g.chars().count() == 1 && (first as u32) < 0x2100 {
        return None;
    }
    let e = emojis::get(g).or_else(|| emojis::get(&g.replace('\u{fe0f}', "")))?;
    // Twemoji names files by code point, without U+FE0F unless the emoji joins with U+200D.
    let keep_fe0f = g.contains('\u{200d}');
    let hex: Vec<String> = g.chars().filter(|c| keep_fe0f || *c != '\u{fe0f}').map(|c| format!("{:x}", c as u32)).collect();
    Some((format!("{TWEMOJI}/{}.png", hex.join("-")), e.name().to_string()))
}

/// What clicking an item does.
#[derive(Clone)]
enum Hit {
    Name(String),
    Link(String),
}

struct Item {
    rect: Rect,
    kind: ItemKind,
    hit: Option<Hit>,
    dim: bool,
}

struct Layout {
    width: f32,
    height: f32,
    items: Vec<Item>,
    /// The highlight that tints the row, if any.
    tint: Option<Tint>,
    /// Laid out before some emote's size was known; redo once it is.
    provisional: Vec<String>,
}

impl Layout {
    fn empty(width: f32) -> Self {
        Self { width, height: 0.0, items: Vec::new(), tint: None, provisional: Vec::new() }
    }
}

/// What Twitch or this session found about a chatter that can make their message stand out.
#[derive(Clone, Copy, PartialEq, Default, Debug)]
enum Mark {
    #[default]
    None,
    FirstStream,
    FirstEver,
    Suspicious,
    Restricted,
}

/// Why a message stands out, most important first. The first one tints the row and draws its
/// edge; every one gets its label on the line above the message, as Twitch does it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Flag {
    Restricted,
    Suspicious,
    ReplyMe,
    Mention,
    HypeChat,
    FirstEver,
    FirstStream,
}

impl Flag {
    fn label(self) -> &'static str {
        match self {
            Flag::Restricted => "Restricted",
            Flag::Suspicious => "Suspicious",
            Flag::ReplyMe => "Replying to you",
            Flag::Mention => "Mentions you",
            Flag::HypeChat => "Hype Chat",
            Flag::FirstEver => "First message",
            Flag::FirstStream => "First this stream",
        }
    }

    fn tint(self) -> Tint {
        match self {
            Flag::Restricted | Flag::Suspicious => Tint::Red,
            Flag::ReplyMe | Flag::Mention | Flag::HypeChat | Flag::FirstEver => Tint::Accent,
            Flag::FirstStream => Tint::Grey,
        }
    }

    /// Someone talking to the person: these light the tab's dot red.
    fn is_about_you(self) -> bool {
        matches!(self, Flag::ReplyMe | Flag::Mention)
    }
}

/// A highlight's colour: the row's wash, its 2px edge and its label.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tint {
    Red,
    Accent,
    Grey,
}

/// Twitch's own highlight red, for the edge in the dark theme.
const TWITCH_RED: Color32 = Color32::from_rgb(0xe1, 0x32, 0x32);

impl Tint {
    fn hue(self) -> Option<Hue> {
        match self {
            Tint::Red => None,
            Tint::Accent => Some(Hue::Accent),
            Tint::Grey => Some(Hue::Grey),
        }
    }

    /// The label: the hue as text on paper, or danger for red.
    fn ink(self) -> Color32 {
        self.hue().map_or(p().danger, Hue::text)
    }

    /// The 2px edge: the hue as text, so it holds 3:1 on paper in both themes.
    fn edge(self) -> Color32 {
        match (self.hue(), is_dark()) {
            (None, true) => TWITCH_RED,
            (None, false) => p().danger,
            (Some(h), _) => h.text(),
        }
    }

    /// Keep attention on the message, with extra contrast when hovered.
    fn wash(self, hover: bool) -> Color32 {
        // Keep the accent on the edge and label. The row itself is charcoal.
        if is_dark() && self == Tint::Accent {
            return if hover { p().bar } else { p().panel };
        }
        let base = match self.hue() {
            None => TWITCH_RED,
            Some(Hue::Grey) => p().edge,
            Some(h) => h.bright(),
        };
        let a = if is_dark() { 0.13 } else { 0.07 } + if hover { 0.07 } else { 0.0 };
        base.gamma_multiply(a)
    }
}

/// The highlights a row shows under the current settings, most important first.
fn row_flags(row: &Row, prefs: &crate::settings::Settings) -> Vec<Flag> {
    let ChatEvent::Msg { login, hl, reply_me, paid, .. } = &row.ev else {
        return Vec::new();
    };
    let quiet = prefs.no_highlight.contains(login.as_str());
    let mut v = Vec::new();
    match row.mark {
        Mark::Restricted if prefs.hl_suspicious => v.push(Flag::Restricted),
        Mark::Suspicious if prefs.hl_suspicious && !quiet => v.push(Flag::Suspicious),
        _ => {}
    }
    if !quiet && prefs.hl_mention {
        if *reply_me {
            v.push(Flag::ReplyMe);
        } else if *hl {
            v.push(Flag::Mention);
        }
    }
    if paid.is_some() {
        v.push(Flag::HypeChat);
    }
    match row.mark {
        Mark::FirstEver if prefs.hl_first_ever && !quiet => v.push(Flag::FirstEver),
        Mark::FirstStream if prefs.hl_first_stream && !quiet => v.push(Flag::FirstStream),
        _ => {}
    }
    v
}

/// Short, left-aligned context, above the highlighted message.
fn flag_label(painter: &egui::Painter, text: &str, color: Color32) -> Arc<Galley> {
    painter.layout_job(LayoutJob::single_section(text.to_owned(), fmt(text_sb(11.5), color)))
}

struct Row {
    seq: u64,
    ev: ChatEvent,
    gone: bool,
    layout: Option<Layout>,
    failed_emote: std::cell::Cell<bool>,
    mark: Mark,
    /// A blocked user's message, shown faded because blocked messages are set to show.
    faded: bool,
}

impl Row {
    fn new(seq: u64, ev: ChatEvent) -> Self {
        Self { seq, ev, gone: false, layout: None, failed_emote: Default::default(), mark: Mark::None, faded: false }
    }
    fn login(&self) -> Option<&str> {
        match &self.ev {
            ChatEvent::Msg { login, .. } => Some(login),
            ChatEvent::Event { login, parts, .. } if !login.is_empty() && !parts.is_empty() => Some(login),
            _ => None,
        }
    }
    fn id(&self) -> Option<&str> {
        match &self.ev {
            ChatEvent::Msg { id, .. } | ChatEvent::Event { id, .. } if !id.is_empty() => Some(id),
            _ => None,
        }
    }
    /// "name: text" with emotes as their codes, for copying.
    fn plain(&self) -> String {
        match &self.ev {
            ChatEvent::Msg { name, parts, .. } => format!("{name}: {}", plain(parts)),
            ChatEvent::Event { head, parts, .. } if parts.is_empty() => head.clone(),
            ChatEvent::Event { head, parts, .. } => format!("{head}: {}", plain(parts)),
            ChatEvent::Sys { text } | ChatEvent::Divider { text } => text.clone(),
            _ => String::new(),
        }
    }
}

fn plain(parts: &[Part]) -> String {
    parts
        .iter()
        .map(|p| match p {
            Part::Text { v } | Part::Link { v, .. } | Part::Mention { v, .. } => v.clone(),
            Part::Emote { code, layers, .. } => {
                let mut s = code.clone();
                for l in layers {
                    s.push(' ');
                    s.push_str(&l.code);
                }
                s
            }
            Part::Gif { title, .. } => format!("[{title}]"),
        })
        .collect()
}

fn clock(ms: u64) -> String {
    use chrono::TimeZone;
    let t = if ms == 0 { chrono::Local::now() } else { chrono::Local.timestamp_millis_opt(ms as i64).single().unwrap_or_else(chrono::Local::now) };
    crate::settings::get().time_text(t)
}

/// What a row's layout needs to know beyond the row: people's name colours, for mentions, and
/// who is in Shared Chat, for the tag.
struct LayoutCx<'a> {
    colors: &'a HashMap<String, String>,
    shared: &'a [crate::live::Participant],
    /// Channel pictures by channel id, for Shared Chat.
    avatars: &'a HashMap<String, String>,
    /// The chat's own channel: its id and display name.
    room_id: &'a str,
    room_name: &'a str,
    /// The tab has lines from more than one platform, so Twitch lines get their mark too.
    mixed: bool,
}

/// Lays out words, emotes and badges in lines that wrap at `right`.
struct Flow<'a> {
    painter: &'a egui::Painter,
    images: &'a Images,
    left: f32,
    right: f32,
    x: f32,
    y: f32,
    line: Vec<Item>,
    // The message can read right to left. Its timestamp, badges and author stay put.
    body: Option<(usize, unicode_bidi::Level)>,
    items: Vec<Item>,
    provisional: Vec<String>,
    dim: bool,
}

impl<'a> Flow<'a> {
    fn new(painter: &'a egui::Painter, images: &'a Images, left: f32, right: f32, y: f32) -> Self {
        Self { painter, images, left, right, x: left, y, line: Vec::new(), body: None, items: Vec::new(), provisional: Vec::new(), dim: false }
    }

    /// Allow a small optical overhang for emotes, while keeping adjacent rows separate.
    fn break_line(&mut self) {
        if let Some((start, level)) = &mut self.body {
            bidi::position(&mut self.line[*start..], *level);
            *start = 0;
        }
        let h = self
            .line
            .iter()
            .map(|i| match i.kind {
                ItemKind::Image { .. } => (i.rect.height() - 2.0).max(theme::reading_line()),
                _ => i.rect.height(),
            })
            .fold(theme::reading_line(), f32::max);
        for mut it in self.line.drain(..) {
            let dy = self.y + (h - it.rect.height()) / 2.0 - it.rect.top();
            it.rect = it.rect.translate(vec2(0.0, dy));
            self.items.push(it);
        }
        self.y += h;
        self.x = self.left;
    }

    fn place(&mut self, size: egui::Vec2, kind: ItemKind, hit: Option<Hit>, gap_after: f32) {
        if self.x > self.left && self.x + size.x > self.right {
            self.break_line();
        }
        let rect = Rect::from_min_size(pos2(self.x, 0.0), size);
        self.line.push(Item { rect, kind, hit, dim: self.dim });
        self.x += size.x + gap_after;
    }

    fn galley(&mut self, g: Arc<Galley>, hit: Option<Hit>) {
        let size = g.size();
        if size.x > self.right - self.left && self.x > self.left {
            // A word longer than the whole line: wrap it on its own.
            self.break_line();
        }
        self.place(size, ItemKind::Galley(g), hit, 0.0);
    }

    fn text(&mut self, text: &str, format: TextFormat, hit: Option<Hit>) {
        // One galley per word (with its trailing space) so lines can wrap between words.
        let width = self.right - self.left;
        let twemoji = crate::settings::get().twemoji;
        for word in text.split_inclusive(' ') {
            if !twemoji || word.is_ascii() {
                self.word(word.to_owned(), &format, width, hit.clone());
                continue;
            }
            // Emoji show as pictures, so every system shows them in colour.
            let mut run = String::new();
            for g in unicode_segmentation::UnicodeSegmentation::graphemes(word, true) {
                match emoji(g).filter(|_| twemoji) {
                    Some((url, name)) => {
                        if !run.is_empty() {
                            self.word(std::mem::take(&mut run), &format, width, hit.clone());
                        }
                        let tip = Some(Arc::new(Tip { name, by: "Emoji".into(), big: url.clone() }));
                        self.place(vec2(20.0, 20.0), ItemKind::Image { url, emote: false, layers: Vec::new(), tip }, hit.clone(), 1.0);
                    }
                    None => run.push_str(g),
                }
            }
            if !run.is_empty() {
                self.word(run, &format, width, hit.clone());
            }
        }
    }

    fn word(&mut self, word: String, format: &TextFormat, width: f32, hit: Option<Hit>) {
        // A space between two scripts can have a different bidi level from
        // either word. Keep it selectable and let it move independently.
        if self.body.is_some() {
            if let Some(run) = word.strip_suffix(' ') {
                if !run.is_empty() {
                    self.word(run.to_owned(), format, width, hit.clone());
                }
                let mut job = LayoutJob::single_section(" ".into(), format.clone());
                job.keep_trailing_whitespace = true;
                let g = self.painter.layout_job(job);
                let w = g.size().x.min((self.right - self.x).max(0.0));
                self.place(vec2(w, g.size().y), ItemKind::Galley(g), hit, 0.0);
                return;
            }
        }
        let mut job = LayoutJob::single_section(word, format.clone());
        job.wrap.max_width = width.max(1.0);
        job.wrap.break_anywhere = true;
        let g = self.painter.layout_job(job);
        self.galley(g, hit);
    }

    fn emote(&mut self, url: &str, w: u32, h: u32, layers: Vec<(String, egui::Vec2)>, gap: f32, tip: Option<Arc<Tip>>) {
        let size = self.emote_size(url, w, h);
        self.place(size, ItemKind::Image { url: url.to_string(), emote: true, layers, tip }, None, gap);
    }

    fn emote_size(&mut self, url: &str, w: u32, h: u32) -> egui::Vec2 {
        let eh = EMOTE_H * crate::settings::get().emote_scale();
        let max_w = (self.right - self.left).max(eh);
        if w > 0 && h > 0 {
            return vec2((eh * w as f32 / h as f32).min(max_w), eh);
        }
        match self.images.get(url) {
            Some(a) if a.size.y > 0.0 => vec2((eh * a.size.x / a.size.y).min(max_w), eh),
            _ => {
                self.provisional.push(url.to_string());
                vec2(eh, eh)
            }
        }
    }

    /// A chat GIF on a line of its own, as tall as GIF_H (scaled with emotes) and no wider than
    /// the line. Until it has loaded it holds a 16:9 space; if it can't be loaded its title shows
    /// instead, in brackets as Twitch writes it.
    fn gif(&mut self, url: &str, title: &str, format: TextFormat) {
        if self.images.gif_failed(url) {
            self.text(&format!("[{title}]"), format, None);
            return;
        }
        if self.x > self.left || !self.line.is_empty() {
            self.break_line();
        }
        self.y += 4.0;
        let h = GIF_H * crate::settings::get().emote_scale();
        let max_w = (self.right - self.left).max(1.0);
        let size = match self.images.gif(url) {
            Some(a) if a.size.x > 0.0 && a.size.y > 0.0 => {
                let w = h * a.size.x / a.size.y;
                if w > max_w {
                    vec2(max_w, max_w * a.size.y / a.size.x)
                } else {
                    vec2(w, h)
                }
            }
            _ => {
                self.provisional.push(Images::gif_key(url));
                vec2((h * 16.0 / 9.0).min(max_w), h)
            }
        };
        let tip = Some(Arc::new(Tip { name: title.to_string(), by: "GIF".into(), big: String::new() }));
        let rect = Rect::from_min_size(pos2(self.left, 0.0), size);
        self.line.push(Item { rect, kind: ItemKind::Gif { url: url.to_string(), tip }, hit: None, dim: self.dim });
        self.break_line();
        self.y += 4.0;
    }

    fn finish(mut self) -> (Vec<Item>, f32, Vec<String>) {
        if !self.line.is_empty() {
            self.break_line();
        }
        (self.items, self.y, self.provisional)
    }
}

fn fmt(font: egui::FontId, color: Color32) -> TextFormat {
    TextFormat { font_id: font, color, ..Default::default() }
}

/// A name colour that reads on the paper of the theme in use.
fn name_color(hex: &str) -> Color32 {
    theme::viewer_color(theme::parse_hex(hex), crate::settings::get().name_tone)
}

fn layout_parts(flow: &mut Flow, parts: &[Part], color: Color32, gone: bool, cx: &LayoutCx) {
    flow.body = bidi::direction(parts).map(|level| (flow.line.len(), level));
    let c = p();
    let prefs = crate::settings::get();
    let text_color = if gone { c.muted } else { color };
    let strike = |mut f: TextFormat| {
        if gone {
            f.strikethrough = Stroke::new(1.0, c.muted);
        }
        f
    };
    for part in parts {
        match part {
            Part::Text { v } => flow.text(v, strike(fmt(theme::reading_font(), text_color)), None),
            Part::Mention { v, login } => {
                let font = if prefs.bold_mentions { theme::reading_name(true) } else { theme::reading_font() };
                let col = match cx.colors.get(&login.to_lowercase()) {
                    Some(hex) if prefs.color_mentions && !gone => name_color(hex),
                    _ => text_color,
                };
                flow.text(v, strike(fmt(font, col)), Some(Hit::Name(login.clone())))
            }
            Part::Link { v, url } => {
                let link = theme::accent_text();
                let mut f = fmt(theme::reading_font(), if gone { c.muted } else { link });
                f.underline = Stroke::new(1.0, if gone { c.muted } else { link.gamma_multiply(0.6) });
                flow.text(v, strike(f), Some(Hit::Link(url.clone())));
            }
            Part::Emote { code, e, layers } => {
                if !prefs.emotes || flow.images.failed(&e.src) {
                    let mut all = code.clone();
                    for l in layers {
                        all.push(' ');
                        all.push_str(&l.code);
                    }
                    all.push(' ');
                    flow.text(&all, strike(fmt(theme::reading_font(), text_color)), None);
                    continue;
                }
                let tip = prefs.hover_cards.then(|| Arc::new(Tip { name: code.clone(), by: e.by.to_string(), big: big_url(&e.src, &e.srcset) }));
                let layers = layers.iter().map(|l| (l.e.src.clone(), vec2(l.e.w as f32, l.e.h as f32))).collect();
                flow.dim = gone;
                flow.emote(&e.src, e.w, e.h, layers, if prefs.emote_gap { 4.0 } else { 0.0 }, tip);
                flow.dim = false;
            }
            Part::Gif { title, url } => {
                let f = strike(fmt(theme::reading_font(), text_color));
                if prefs.gifs && !gone {
                    flow.gif(url, title, f);
                } else {
                    flow.text(&format!("[{title}] "), f, None);
                }
            }
        }
    }
}

fn platform_glyph(painter: &egui::Painter, platform: crate::platform::Platform, center: Pos2, size: f32) {
    use crate::platform::Platform;
    let icon = match platform {
        Platform::Kick => "p-kick",
        Platform::Twitch => "p-twitch",
        Platform::YouTube => "p-yt",
    };
    let color = platform_color(platform.hue());
    icons::paint(painter, icon, center, size, color);
}

fn platform_color(hue: &str) -> Color32 {
    match hue {
        "kick" if !is_dark() => Color32::from_rgb(0x21, 0x96, 0x05),
        "kick" => Hue::Kick.bright(),
        "youtube" => Color32::from_rgb(255, 43, 51),
        "twitch" if is_dark() => Color32::from_rgb(172, 110, 255),
        _ => Hue::Twitch.bright(),
    }
}

/// A mark's fill and ink by its hue: the platforms' own colours, the accent for the channel's
/// own people, and grey for the rest.
fn mark_colors(hue: &str) -> (Color32, Color32) {
    let h = match hue {
        "twitch" => Hue::Twitch,
        "kick" => Hue::Kick,
        "youtube" => Hue::YouTube,
        "accent" => Hue::Accent,
        _ => Hue::Grey,
    };
    (h.bright(), h.deep())
}

/// Places a mark badge in the flow.
fn place_mark(flow: &mut Flow, icon: &str, hue: &str, title: &str) {
    let (fill, ink) = if icon.starts_with("p-") { (Color32::TRANSPARENT, platform_color(hue)) } else { mark_colors(hue) };
    flow.place(vec2(BADGE, BADGE), ItemKind::Mark { fill, ink, icon: icon.to_string(), title: title.to_string() }, None, 5.0);
}

/// Which of the "visible badges" groups a badge falls in.
fn badge_visible(prefs: &crate::settings::Settings, title: &str) -> bool {
    let t = title.to_lowercase();
    if ["broadcaster", "moderator", "vip", "staff", "admin", "global moderator", "lead moderator"].iter().any(|k| t == *k) {
        prefs.badge_authority
    } else if t.starts_with("predicted") || t.contains("prediction") {
        prefs.badge_prediction
    } else if t.contains("subscriber") || t.contains("founder") {
        prefs.badge_subscriber
    } else {
        prefs.badge_vanity
    }
}

/// A deleted message cut to `n` characters.
fn shorten(parts: &[Part], n: usize) -> Vec<Part> {
    let mut left = n;
    let mut out = Vec::new();
    for p in parts {
        let len = match p {
            Part::Text { v } | Part::Link { v, .. } | Part::Mention { v, .. } => v.chars().count(),
            Part::Emote { .. } | Part::Gif { .. } => 2,
        };
        if len <= left {
            left -= len;
            out.push(p.clone());
            continue;
        }
        if let Part::Text { v } = p {
            out.push(Part::Text { v: format!("{}…", v.chars().take(left).collect::<String>()) });
        }
        break;
    }
    out
}

/// The hue and icon of an activity row's square: the colour of the platform it came from, or
/// the accent for a tip through Moomu (a Super Chat stays YouTube red).
fn activity_look(kind: &str, login: &str) -> (Option<Hue>, &'static str) {
    let from = Some(Hue::of_platform(login));
    match kind {
        "sub" | "gift" => (from, "sstar"),
        "prime" => (from, "crown"),
        "bits" => (from, "gem"),
        "tip" => (Some(if login.starts_with("yt:") { Hue::YouTube } else { Hue::Accent }), "dollar"),
        "raid" => (from, "raid"),
        "redemption" => (from, "spark"),
        "announcement" => (from, "mega"),
        _ => (None, "info"),
    }
}

fn layout_row(row: &Row, width: f32, painter: &egui::Painter, images: &Images, cx: &LayoutCx) -> Layout {
    let c = p();
    let right = width - PAD_X;
    let prefs = crate::settings::get();
    if row.hidden(&prefs) {
        return Layout::empty(width);
    }
    let pad_y = match prefs.density {
        0 => 2.0,
        2 => 8.0,
        _ => 5.0,
    } + if prefs.separators { 1.0 } else { 0.0 };
    match &row.ev {
        ChatEvent::Msg { login, name, color, badges, parts, action, reply, ts, origin, paid, .. } => {
            let mut items: Vec<Item> = Vec::new();
            let mut y = pad_y;
            // A fixed timestamp gutter lets continuation lines follow the name column.
            let clock_g = prefs.timestamps.then(|| painter.layout_no_wrap(clock(*ts), mono(11.0), c.muted));
            let gutter = clock_g.as_ref().map_or(0.0, |g| (g.size().x.max(33.0) + 9.0).ceil());
            let start = PAD_X + gutter;
            let flags = row_flags(row, &prefs);
            if !flags.is_empty() {
                let mut x = start;
                for f in &flags {
                    let text = match (f, paid) {
                        (Flag::HypeChat, Some(amount)) => format!("{} {amount}", f.label()),
                        _ => f.label().to_string(),
                    };
                    let g = flag_label(painter, &text, f.tint().ink());
                    if x + g.size().x > right {
                        break;
                    }
                    let advance = g.size().x + 12.0;
                    items.push(Item {
                        rect: Rect::from_min_size(pos2(x, y + (16.0 - g.size().y) / 2.0), g.size()),
                        kind: ItemKind::Galley(g),
                        hit: None,
                        dim: false,
                    });
                    x += advance;
                }
                y += 17.0;
            }
            if let Some(r) = reply.as_ref().filter(|r| prefs.reply_context && !prefs.is_blocked(&r.login) && !row.gone) {
                let x = start + 20.0;
                let g = widgets::one_line(painter, format!("@{}  {}", r.name.trim_start_matches('@'), r.body), theme::text(12.0), c.muted, right - x);
                items.push(Item { rect: Rect::from_min_size(pos2(start, y + 2.0), vec2(14.0, 14.0)), kind: ItemKind::Icon("reply"), hit: None, dim: false });
                items.push(Item {
                    rect: Rect::from_min_size(pos2(x, y + (18.0 - g.size().y) / 2.0), g.size()),
                    kind: ItemKind::Galley(g),
                    hit: None,
                    dim: false,
                });
                y += 19.0;
            }
            let mut flow = Flow::new(painter, images, start, right, y);
            if let Some(g) = clock_g {
                items.push(Item {
                    rect: Rect::from_min_size(pos2(start - 9.0 - g.size().x, y + (theme::reading_line() - g.size().y) / 2.0), g.size()),
                    kind: ItemKind::Galley(g),
                    hit: None,
                    dim: false,
                });
            }
            // Shared Chat: the picture of the channel it was sent in, this one's included.
            if prefs.shared_badge && crate::platform::Platform::of(login) == crate::platform::Platform::Twitch {
                let from = origin.as_deref().or((!cx.shared.is_empty()).then_some(cx.room_id)).filter(|id| !id.is_empty());
                if let Some(id) = from {
                    let who = cx.shared.iter().find(|s| s.id == id).map(|s| s.name.as_str()).or((id == cx.room_id).then_some(cx.room_name));
                    let url = cx.avatars.get(id).cloned().unwrap_or_default();
                    let tip = Some(Arc::new(Tip { name: who.unwrap_or("Shared Chat").to_string(), by: "Shared Chat".into(), big: url.clone() }));
                    flow.place(vec2(BADGE, BADGE), ItemKind::Avatar { url, tip }, None, 4.0);
                }
            }
            // Where the line comes from: Kick and YouTube lines carry their mark, and Twitch lines
            // get theirs in a tab that mixes platforms.
            if prefs.platform_marks && cx.mixed && crate::platform::Platform::of(login) == crate::platform::Platform::Twitch {
                let m = crate::platform::Platform::Twitch.mark();
                if let Some((icon, hue)) = crate::platform::parse_mark(&m.src) {
                    place_mark(&mut flow, icon, hue, &m.title);
                }
            }
            for b in badges.iter() {
                if let Some((icon, hue)) = crate::platform::parse_mark(&b.src) {
                    let shown = if b.set == "platform" { prefs.platform_marks } else { badge_visible(&prefs, &b.title) };
                    if shown {
                        place_mark(&mut flow, icon, hue, &b.title);
                    }
                    continue;
                }
                if !badge_visible(&prefs, &b.title) {
                    continue;
                }
                let tip = Some(Arc::new(Tip { name: b.title.clone(), by: "Badge".into(), big: big_url(&b.src, &b.srcset) }));
                flow.place(vec2(BADGE, BADGE), ItemKind::Image { url: b.src.clone(), emote: false, layers: Vec::new(), tip }, None, 4.0);
            }
            let ncolor = name_color(color);
            let g = widgets::one_line(painter, name, theme::reading_name(prefs.name_bold), ncolor, (right - start - 12.0).max(32.0));
            flow.place(g.size(), ItemKind::Galley(g), Some(Hit::Name(login.clone())), 0.0);
            if *action {
                flow.x += 4.0;
            } else {
                // Keep punctuation with the name when the row is almost full.
                let g = painter.layout_no_wrap(": ".into(), theme::reading_font(), c.muted);
                flow.place(g.size(), ItemKind::Galley(g), None, 1.0);
            }
            let old = matches!(row.ev, ChatEvent::Msg { old: true, .. });
            let body = if *action {
                ncolor
            } else if (old && prefs.dim_history) || prefs.is_blocked(login) {
                c.ink2
            } else {
                c.ink
            };
            let cut;
            let shown: &[Part] = if row.gone && prefs.deleted_len > 0 {
                cut = shorten(parts, prefs.deleted_len as usize);
                &cut
            } else {
                parts
            };
            layout_parts(&mut flow, shown, body, row.gone, cx);
            let (more, h, mut provisional) = flow.finish();
            items.extend(more);
            let mut height = h + pad_y;
            if prefs.link_previews && prefs.link_mode == 1 && !row.gone {
                if let Some((url, st)) = linkcard::first_link(images, &prefs, parts) {
                    match st {
                        crate::links::State::Ready(pv) => {
                            let card = linkcard::build_card(painter, &pv, &prefs, width - 2.0 * PAD_X);
                            let rect = Rect::from_min_size(pos2(PAD_X, h + 4.0), card.size);
                            items.push(Item { rect, kind: ItemKind::Preview(Arc::new(card)), hit: Some(Hit::Link(url)), dim: false });
                            height = rect.bottom() + pad_y;
                        }
                        crate::links::State::Loading => provisional.push(format!("link:{url}")),
                        crate::links::State::Failed(why) => {
                            let g = widgets::one_line(painter, format!("No preview: {why}"), theme::text(13.0), c.muted, width - 2.0 * PAD_X);
                            let rect = Rect::from_min_size(pos2(PAD_X, h + 4.0), g.size());
                            items.push(Item { rect, kind: ItemKind::Galley(g), hit: None, dim: false });
                            height = rect.bottom() + pad_y;
                        }
                    }
                }
            }
            let tint = flags.first().map(|f| f.tint());
            Layout { width, height, items, tint, provisional }
        }
        ChatEvent::Event { head: title, login, name, color, parts, kind, amount, .. } => {
            let (hue, icon) = activity_look(kind, login);
            let (fill, ink) = match hue {
                Some(Hue::Accent) if c.dark => (c.bar, theme::accent_text()),
                Some(h) => (theme::mix(c.panel, h.text(), 0.12), h.text()),
                None => (c.bar, c.ink2),
            };
            let platform = crate::platform::Platform::of(login);
            let brand_icon = match platform {
                crate::platform::Platform::Kick => "p-kick",
                crate::platform::Platform::Twitch => "p-twitch",
                crate::platform::Platform::YouTube => "p-yt",
            };
            let show_platform = prefs.platform_marks && !matches!(hue, Some(Hue::Accent));
            let mut items =
                vec![Item { rect: Rect::from_min_size(pos2(PAD_X, 9.0), vec2(30.0, 30.0)), kind: ItemKind::Square { fill, ink, icon }, hit: None, dim: false }];
            if show_platform {
                // Origin and event type use the same two columns as time and platform in chat.
                items[0].rect = Rect::from_min_size(pos2(PAD_X, 9.0), vec2(32.0, 32.0));
                items.push(Item {
                    rect: Rect::from_min_size(pos2(PAD_X + 42.0, 10.0), vec2(16.0, 16.0)),
                    kind: ItemKind::Mark {
                        fill: Color32::TRANSPARENT,
                        ink: platform_color(platform.hue()),
                        icon: brand_icon.into(),
                        title: platform.name().into(),
                    },
                    hit: None,
                    dim: false,
                });
            }
            let x = PAD_X + if show_platform { 63.0 } else { 42.0 };
            let mut r = right;
            if let Some(a) = amount.as_ref().filter(|a| !title.contains(a.as_str())) {
                let g = widgets::one_line(painter, a, text_b(13.0), c.ink, (right - x) * 0.45);
                r = right - g.size().x - 8.0;
                items.push(Item {
                    rect: Rect::from_min_size(pos2(right - g.size().x, 8.0 + (20.0 - g.size().y) / 2.0), g.size()),
                    kind: ItemKind::Galley(g),
                    hit: None,
                    dim: false,
                });
            }
            let mut job = LayoutJob::single_section(title.clone(), fmt(theme::reading_name(prefs.name_bold), c.ink));
            job.wrap.max_width = (r - x).max(1.0);
            job.wrap.break_anywhere = false;
            let g = painter.layout_job(job);
            let th = (g.size().y).max(20.0);
            // The title names the person; a click on it opens their card.
            let hit = (!login.is_empty()).then(|| Hit::Name(login.clone()));
            items.push(Item {
                rect: Rect::from_min_size(pos2(x, 8.0 + (20.0 - g.size().y.min(20.0)) / 2.0), g.size()),
                kind: ItemKind::Galley(g),
                hit,
                dim: false,
            });
            let mut text_h = th;
            let mut provisional = Vec::new();
            if !parts.is_empty() {
                // The amount only occupies the first line. Give the message the full column.
                let mut flow = Flow::new(painter, images, x, right, 8.0 + th);
                if !name.is_empty() && !title.contains(name.as_str()) {
                    let g = painter.layout_no_wrap(name.clone(), theme::reading_name(prefs.name_bold), name_color(color));
                    flow.place(g.size(), ItemKind::Galley(g), Some(Hit::Name(login.clone())), 0.0);
                    let g = painter.layout_no_wrap(": ".into(), theme::reading_font(), c.ink);
                    flow.place(g.size(), ItemKind::Galley(g), None, 0.0);
                }
                let cut;
                let shown = if row.gone && prefs.deleted_len > 0 {
                    cut = shorten(parts, prefs.deleted_len as usize);
                    &cut[..]
                } else {
                    parts
                };
                layout_parts(&mut flow, shown, c.ink, row.gone, cx);
                let (more, h, prov) = flow.finish();
                items.extend(more);
                provisional = prov;
                text_h = h - 8.0;
            }
            if text_h < 30.0 {
                for item in items.iter_mut().skip(1) {
                    item.rect = item.rect.translate(vec2(0.0, (30.0 - text_h) * 0.5));
                }
            }
            Layout { width, height: 8.0 + text_h.max(32.0) + 8.0, items, tint: None, provisional }
        }
        ChatEvent::Sys { text } => {
            let mut job = LayoutJob::single_section(text.clone(), fmt(theme::text(13.0), c.muted));
            job.wrap.max_width = (width - 2.0 * PAD_X).max(1.0);
            let g = painter.layout_job(job);
            let rect = Rect::from_min_size(pos2(PAD_X, 4.0), g.size());
            Layout {
                width,
                height: g.size().y.max(20.0) + 8.0,
                items: vec![Item { rect, kind: ItemKind::Galley(g), hit: None, dim: false }],
                tint: None,
                provisional: vec![],
            }
        }
        ChatEvent::Divider { text } => {
            let g = painter.layout_no_wrap(text.clone(), text_m(12.0), c.muted);
            let label = Rect::from_min_size(pos2(PAD_X, 16.0), g.size());
            let rule = Rect::from_min_max(pos2(label.right() + 8.0, label.center().y - 0.5), pos2(right, label.center().y + 0.5));
            let items =
                vec![Item { rect: label, kind: ItemKind::Galley(g), hit: None, dim: false }, Item { rect: rule, kind: ItemKind::Rule, hit: None, dim: false }];
            Layout { width, height: 16.0 + 16.0 + 8.0, items, tint: None, provisional: vec![] }
        }
        _ => Layout::empty(width),
    }
}

// ---------- The app ----------

enum Screen {
    Starting,
    SignIn { busy: bool, allow: Option<String> },
    Chat,
}

/// What drawing a list of rows found.
struct RowsOut {
    clicked: Option<(Hit, Pos2)>,
    opened: Option<(u64, Pos2)>,
    hover_tip: Option<(Arc<Tip>, Rect, String)>,
    hover_link: Option<(String, Rect)>,
    /// A drag that started on text this frame, and the text under the pointer while dragging.
    drag_start: Option<SelPoint>,
    head: Option<SelPoint>,
    next_frame: Option<u64>,
    at_bottom: bool,
}

/// egui discards its galley cache whenever the shared glyph atlas is recreated.
/// Compare a tiny cached layout each frame, in this list's viewport. A theme or
/// font change can rebuild the atlas *after* the settings pass, as can a DPI
/// change or an atlas filling up. Old glyph UVs must never cross that boundary.
#[derive(Default)]
struct TextCache(Option<Arc<Galley>>);
impl TextCache {
    fn fresh(&mut self, painter: &egui::Painter) -> bool {
        let sample = painter.layout_no_wrap("M".into(), theme::reading_font(), Color32::WHITE);
        let fresh = self.0.as_ref().is_some_and(|old| Arc::ptr_eq(old, &sample));
        self.0 = Some(sample);
        fresh
    }
}

/// Lays out the rows that are new or changed.
fn lay_out(images: &Images, rows: &mut VecDeque<Row>, cache: &mut TextCache, width: f32, painter: &egui::Painter, cx: &LayoutCx) {
    let fresh = cache.fresh(painter);
    for r in rows {
        if let Some(l) = r.layout.as_ref().filter(|_| fresh) {
            if !r.failed_emote.take() && l.width == width && (l.provisional.is_empty() || !l.provisional.iter().any(|u| images.ready(u))) {
                continue;
            }
        }
        r.layout = Some(layout_row(r, width, painter, images, cx));
    }
}

/// Where a list is scrolled: following the bottom, or held at an offset.
#[derive(Clone, Copy, Debug, PartialEq)]
struct ScrollMem {
    follow: bool,
    off: f32,
}

/// Scrolling down to within this many points of the bottom picks following back up, so a scroll
/// that lands a little short while a burst of messages comes in still counts as back at live chat.
const FOLLOW_SLOP: f32 = 22.0;

impl ScrollMem {
    /// Applies this frame's scrolling, `step` points up (negative is down), to a list that can
    /// scroll as far as `max_off`.
    fn scrolled(self, step: f32, max_off: f32) -> ScrollMem {
        if step == 0.0 {
            return ScrollMem { follow: self.follow, off: if self.follow { max_off } else { self.off.min(max_off) } };
        }
        let base = if self.follow { max_off } else { self.off.min(max_off) };
        let off = (base - step).clamp(0.0, max_off);
        // Any scroll up leaves the bottom; a scroll down that ends near it follows again.
        let follow = off >= max_off - if step < 0.0 { FOLLOW_SLOP } else { 1.0 };
        ScrollMem { follow, off: if follow { max_off } else { off } }
    }

    /// Takes the scroll area's own offset when the person moved its scroll bar (or dragged on a
    /// touch screen). The scroll area never moves the list by itself: see [`app_scrolled`].
    fn moved_by_bar(self, area_off: f32, max_off: f32, pressed: bool) -> ScrollMem {
        if !pressed || (area_off - self.off).abs() <= 1.5 {
            return self;
        }
        let off = area_off.clamp(0.0, max_off);
        ScrollMem { follow: off >= max_off - 1.0, off }
    }
}

/// The scroll area of a list of rows, held at `off`. The mouse wheel is handled by the app.
fn list_area(salt: &str, off: f32) -> egui::ScrollArea {
    egui::ScrollArea::vertical()
        .id_salt(salt)
        .stick_to_bottom(false)
        .vertical_scroll_offset(off)
        .auto_shrink([false, false])
        .scroll_source(egui::scroll_area::ScrollSource { mouse_wheel: false, ..Default::default() })
}

/// Makes the scroll areas in `ui` go exactly where the app puts them. egui's own physics would
/// otherwise take an offset past last frame's end (the bottom, once new lines arrive) as an
/// overscroll and spring it back, which reads as the person scrolling up and stops chat following.
fn app_scrolled(ui: &mut egui::Ui) {
    let k = &mut ui.spacing_mut().scroll.kinetic;
    k.rubber_band = false;
    k.decay_time = 0.0;
}

pub struct App {
    rt: tokio::runtime::Handle,
    backend: Arc<Backend>,
    rx: Receiver<Event>,
    images: Images,
    screen: Screen,
    me: Option<User>,
    /// The signed-in account's avatar and name, for Settings > Account.
    me_profile: Option<Profile>,
    /// The chats the person is in, in tab order, and the open one.
    rooms: Vec<Room>,
    active: usize,
    /// Stands in for the open room while there are no channels, so nothing has to check.
    no_room: Room,
    join_box: JoinBox,
    tab_menu: Option<TabMenu>,
    seq: u64,
    width: f32,
    pause_until: f64,
    ctx_menu: Option<menu::CtxMenu>,
    menu_rect: Option<Rect>,
    card: Option<card::Card>,
    settings_open: Option<settings_win::Section>,
    settings_query: String,
    sel: Option<Sel>,
    /// What is wrong with the Twitch account or connection, shown as a notice with ways out.
    problem: Option<(Problem, String)>,
    /// Where Twitch allows Moomu, when [`Problem::Allow`] shows.
    allow_url: Option<String>,
    /// Reconnect chat was pressed and chat is not back yet.
    retrying: bool,
    reconnecting: bool,
    link_seen: Option<(String, Rect)>,
    link_hover: Option<(String, f64)>,
    composer: String,
    frozen_drafts: composer::DraftCache,
    reply: Option<(String, String)>,
    /// Explicit selection and the exact recipients held while a draft is in progress.
    send_pick: Option<Vec<crate::platform::Platform>>,
    typed_targets: Option<Vec<crate::platform::Platform>>,
    send_menu: bool,
    sent_at: Option<usize>,
    completion: Option<composer::Completion>,
    /// Emotes shown as pictures in the message box.
    inline: inline::Inline,
    /// The list that opens while ":name" or "!command" is typed.
    suggest: composer::Suggest,
    /// Each channel's chat bot commands, for that list.
    bot_commands: composer::BotCommands,
    picker: composer::Picker,
    recent_picks: Vec<String>,
    recent_names: Vec<String>,
    notices: notices::Notices,
    /// Moomu, which brings your own Kick chat in.
    moomu: crate::ui_events::MoomuState,
    workspace: Option<crate::moomu::Me>,
    checks: Option<crate::moomu::Checks>,
    update: Option<String>,
    updating: bool,
    /// When the person last pressed Check now, in egui seconds.
    checked_at: Option<f64>,
    checking: bool,
    check_failed: bool,
    pinned: bool,
    focus_composer: bool,
    /// The settings and theme the rows were laid out with.
    shown_settings: Option<Arc<crate::settings::Settings>>,
    shown_dark: Option<bool>,
    /// Shared Chat: channel pictures by channel id, and the ids already asked for.
    avatars: HashMap<String, String>,
    avatars_asked: HashSet<String>,
    /// Kick and YouTube: where each sign-in stands, with the app it uses.
    accounts: HashMap<crate::platform::Platform, PlatformAccount>,
}

/// A Kick or YouTube sign-in as the window knows it.
#[derive(Clone, Default)]
pub struct PlatformAccount {
    pub state: crate::ui_events::AccountState,
    pub client_id: String,
    pub has_secret: bool,
}

const PINNED_KEY: &str = "pinned";
const SETTINGS_KEY: &str = "settings";
const RECENT_KEY: &str = "recent-emotes";

/// Whether the window draws dark: the setting, or the system's when it follows the system.
fn wants_dark(ctx: &egui::Context, theme_setting: u8) -> bool {
    // The sample chat can be shown in either theme for checking the look (MOOMU_CHAT_DEMO_THEME=light).
    if std::env::var_os("MOOMU_CHAT_DEMO").is_some() {
        if let Ok(t) = std::env::var("MOOMU_CHAT_DEMO_THEME") {
            return t != "light";
        }
    }
    match theme_setting {
        0 => true,
        1 => false,
        _ => ctx.system_theme().is_none_or(|t| t == egui::Theme::Dark),
    }
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, rt: tokio::runtime::Handle) -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = cc.egui_ctx.clone();
        let notify: crate::ui_events::Notify = Arc::new(move |e| {
            let _ = tx.send(e);
            ctx.request_repaint();
        });
        let backend = Backend::new(notify);
        let pinned = cc.storage.and_then(|s| s.get_string(PINNED_KEY)).as_deref() == Some("1");
        if let Some(json) = cc.storage.and_then(|s| s.get_string(SETTINGS_KEY)) {
            crate::settings::load(&json);
        }
        let recent_picks = cc
            .storage
            .and_then(|s| s.get_string(RECENT_KEY))
            .map(|s| s.lines().filter(|l| !l.is_empty()).take(24).map(str::to_string).collect())
            .unwrap_or_default();
        theme::install_fonts(&cc.egui_ctx);
        let prefs = crate::settings::get();
        theme::set_reduce_motion(prefs.reduce_motion);
        theme::apply(&cc.egui_ctx, wants_dark(&cc.egui_ctx, prefs.theme));
        if pinned {
            cc.egui_ctx.send_viewport_cmd(ViewportCommand::WindowLevel(egui::WindowLevel::AlwaysOnTop));
        }
        {
            let b = backend.clone();
            rt.spawn(async move {
                b.restore().await;
                if std::env::var_os("MOOMU_CHAT_DEMO").is_some() {
                    return;
                }
                b.check_for_update().await;
                loop {
                    tokio::time::sleep(std::time::Duration::from_secs(6 * 3600)).await;
                    b.check_for_update().await;
                }
            });
            // Which channels are streaming, for their tabs.
            let b = backend.clone();
            rt.spawn(async move {
                if std::env::var_os("MOOMU_CHAT_DEMO").is_some() {
                    return;
                }
                loop {
                    tokio::time::sleep(std::time::Duration::from_secs(60)).await;
                    b.check_on_air(None).await;
                }
            });
        }
        Self {
            images: Images::new(cc.egui_ctx.clone(), rt.clone()),
            rt,
            backend,
            rx,
            screen: Screen::Starting,
            me: None,
            me_profile: None,
            rooms: Vec::new(),
            active: 0,
            no_room: Room { loading: false, ..Room::new(String::new()) },
            join_box: JoinBox::default(),
            tab_menu: None,
            seq: 0,
            width: 0.0,
            pause_until: 0.0,
            ctx_menu: None,
            menu_rect: None,
            card: None,
            settings_open: None,
            settings_query: String::new(),
            sel: None,
            problem: None,
            allow_url: None,
            retrying: false,
            reconnecting: false,
            link_seen: None,
            link_hover: None,
            composer: String::new(),
            frozen_drafts: Default::default(),
            reply: None,
            typed_targets: None,
            sent_at: None,
            completion: None,
            inline: inline::Inline::default(),
            suggest: composer::Suggest::default(),
            bot_commands: composer::BotCommands::default(),
            picker: composer::Picker::default(),
            recent_picks,
            recent_names: Vec::new(),
            notices: notices::Notices::default(),
            moomu: crate::ui_events::MoomuState::Off,
            workspace: None,
            checks: None,
            update: None,
            updating: false,
            checked_at: None,
            checking: false,
            check_failed: false,
            pinned,
            focus_composer: false,
            send_pick: None,
            send_menu: false,
            shown_settings: None,
            shown_dark: None,
            avatars: HashMap::new(),
            avatars_asked: HashSet::new(),
            accounts: HashMap::new(),
        }
    }

    fn spawn<F: std::future::Future<Output = ()> + Send + 'static>(&self, f: F) {
        self.rt.spawn(f);
    }

    /// Runs a chat action and shows what it says (or its error) in the title bar.
    fn act<F>(&self, f: F)
    where
        F: std::future::Future<Output = Result<Option<String>, String>> + Send + 'static,
    {
        let b = self.backend.clone();
        self.spawn(async move {
            match f.await {
                Ok(Some(text)) => b.note(text, false),
                Ok(None) => {}
                Err(e) => b.note(e, true),
            }
        });
    }

    fn sign_out(&mut self) {
        self.problem = None;
        self.retrying = false;
        let b = self.backend.clone();
        self.spawn(async move { b.sign_out().await });
    }

    /// Signs out and straight back in through Moomu, so Twitch asks for every permission again.
    fn reconnect_account(&mut self) {
        self.reconnecting = true;
        self.problem = None;
        let b = self.backend.clone();
        self.spawn(async move { b.sign_out().await });
    }

    fn reconnect_chat(&mut self) {
        self.problem = None;
        self.retrying = true;
        let b = self.backend.clone();
        let channels: Vec<String> = self.rooms.iter().map(|r| r.login.clone()).collect();
        self.spawn(async move { b.reconnect_chat(channels).await });
    }

    fn toggle_settings(&mut self) {
        self.settings_open = match self.settings_open {
            Some(_) => None,
            None => Some(settings_win::Section::General),
        };
    }

    /// Lays everything out again after a theme or setting change.
    /// Asks Twitch for the pictures of Shared Chat channels not asked for yet.
    fn ask_avatars(&mut self, ids: Vec<String>) {
        if std::env::var_os("MOOMU_CHAT_DEMO").is_some() {
            return;
        }
        let new: Vec<String> = ids.into_iter().filter(|id| !id.is_empty() && !id.starts_with("demo") && self.avatars_asked.insert(id.clone())).collect();
        if new.is_empty() {
            return;
        }
        let b = self.backend.clone();
        self.spawn(async move { b.channel_avatars(new).await });
    }

    fn relayout_all(&mut self) {
        for r in self.rooms.iter_mut().flat_map(|room| room.rows.iter_mut().chain(room.held.iter_mut())) {
            r.layout = None;
        }
        if let Some(c) = &mut self.card {
            for r in &mut c.rows {
                r.layout = None;
            }
        }
    }

    /// Follows the theme setting (and the system theme) and redoes layouts when settings change.
    fn sync_settings(&mut self, ctx: &egui::Context) {
        let s = crate::settings::get();
        let dark = wants_dark(ctx, s.theme);
        if !ctx.egui_wants_keyboard_input() {
            let change = ctx.input_mut(|i| {
                if i.consume_key(Modifiers::COMMAND, Key::Plus) || i.consume_key(Modifiers::COMMAND, Key::Equals) {
                    Some(s.ui_scale.saturating_add(1).min(4))
                } else if i.consume_key(Modifiers::COMMAND, Key::Minus) {
                    Some(s.ui_scale.saturating_sub(1))
                } else if i.consume_key(Modifiers::COMMAND, Key::Num0) {
                    Some(1)
                } else {
                    None
                }
            });
            if let Some(ui_scale) = change {
                crate::settings::set(crate::settings::Settings { ui_scale, ..(*s).clone() });
                ctx.request_repaint();
            }
        }
        let changed = self.shown_settings.as_ref().is_none_or(|old| !Arc::ptr_eq(old, &s));
        if self.shown_dark != Some(dark) {
            theme::apply(ctx, dark);
            self.shown_dark = Some(dark);
            self.relayout_all();
        }
        if changed {
            if self.shown_settings.as_ref().is_some_and(|before| before.ui_font != s.ui_font || before.read_font != s.read_font) {
                theme::install_fonts(ctx);
                theme::apply(ctx, dark);
            }
            if self.shown_settings.as_ref().is_none_or(|before| before.ui_scale != s.ui_scale) {
                ctx.options_mut(|o| o.zoom_with_keyboard = false);
                ctx.set_zoom_factor(s.scale());
                ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(vec2(300., 640.)));
            }
            theme::set_reduce_motion(s.reduce_motion);
            if self.shown_settings.as_ref().is_some_and(|old| !old.same_layout(&s)) {
                self.relayout_all();
            }
            self.shown_settings = Some(s);
        }
    }

    fn drain_events(&mut self, ctx: &egui::Context) {
        // Yield to input and painting even if producers never empty the queue.
        let started = std::time::Instant::now();
        for n in 0..96 {
            if n > 0 && started.elapsed() >= std::time::Duration::from_millis(4) {
                ctx.request_repaint();
                break;
            }
            let Ok(ev) = self.rx.try_recv() else { break };
            if n == 95 {
                ctx.request_repaint();
            }
            match ev {
                Event::Workspace(owner) => {
                    if self.workspace.as_ref().is_some_and(|previous| previous.key != owner.key) {
                        self.freeze_drafts();
                        self.rooms.clear();
                        self.restore_draft();
                        self.me = None;
                        self.active = 0;
                    }
                    let mut settings = crate::settings::get().as_ref().clone();
                    if settings.owner_channel != owner.key {
                        settings.switch_owner(&owner.key);
                        crate::settings::set(settings);
                    }
                    self.workspace = Some(owner);
                }
                Event::CommandsChanged => self.bot_commands.invalidate_owner(),
                Event::Checks(checks) => {
                    for p in [Platform::Kick, Platform::Twitch, Platform::YouTube] {
                        let key = format!("connection:{}", p.name());
                        let state = checks.get(p);
                        if let Some(c) = state.filter(|c| !c.off() && c.needs_link()) {
                            self.post_notice(
                                key,
                                format!("{} needs to be reconnected. {}", p.name(), c.detail),
                                notices::Weight::NeedsYou,
                                Some(("Settings", notices::NoticeAction::OpenSettings)),
                            );
                        } else {
                            self.drop_notice(&key);
                        }
                        if p == Platform::Twitch && state.is_none_or(|c| c.off() || c.needs_link()) {
                            self.problem = None;
                            self.allow_url = None;
                            self.drop_notice("account:Twitch");
                        }
                    }
                    self.checks = Some(checks);
                }
                Event::SignedIn(user) => {
                    if !user.login.is_empty() && std::env::var_os("MOOMU_CHAT_DEMO").is_none() {
                        let (b, login) = (self.backend.clone(), user.login.clone());
                        self.spawn(async move { b.load_profile(String::new(), login).await });
                    }
                    self.save_draft();
                    let mut channels = rooms::saved_channels(&user.home);
                    if let Some(previous) = self.me.as_ref().filter(|me| me.home != user.home && !me.home.is_empty()) {
                        if let Some(i) = channels.iter().position(|c| *c == previous.home) {
                            if !user.home.is_empty() && !channels.contains(&user.home) {
                                channels[i] = user.home.clone();
                            } else {
                                channels.remove(i);
                            }
                        }
                    }
                    if self.workspace.is_some() {
                        channels.retain(|channel| match Platform::of(channel) {
                            Platform::Twitch => !user.login.is_empty(),
                            p => self.accounts.get(&p).is_some_and(|a| matches!(a.state, crate::ui_events::AccountState::On { .. })),
                        });
                        if channels.is_empty() && !user.home.is_empty() && !crate::settings::get().channels.as_ref().is_some_and(|list| list.is_empty()) {
                            channels.push(user.home.clone());
                        }
                    }
                    self.me = Some(user);
                    self.me_profile = None;
                    self.screen = Screen::Chat;
                    self.card = None;
                    self.ctx_menu = None;
                    self.sel = None;
                    self.reply = None;
                    let mut previous = std::mem::take(&mut self.rooms);
                    self.rooms = channels
                        .iter()
                        .map(|login| {
                            if let Some(i) = previous.iter().position(|room| room.login == *login) {
                                let mut room = previous.swap_remove(i);
                                room.moderator = false;
                                room.broadcaster = false;
                                room
                            } else {
                                Room::new(login.clone())
                            }
                        })
                        .collect();
                    if let Some(owner) = &self.workspace {
                        self.frozen_drafts.keep(owner, &mut previous);
                        self.frozen_drafts.recover(owner, &mut self.rooms);
                    }
                    let last = crate::settings::get().active_channel.clone();
                    self.active = self.room_index(&last).unwrap_or(0);
                    self.restore_draft();
                    for ch in channels {
                        let b = self.backend.clone();
                        self.spawn(async move { b.join(ch).await });
                    }
                    self.focus_composer = true;
                }
                Event::Joined { channel, id, name } => {
                    if let Some(i) = self.room_index(&channel) {
                        let r = &mut self.rooms[i];
                        r.id = id;
                        if r.name != name {
                            r.name = name;
                        }
                    }
                }
                Event::JoinFailed { channel, why } => {
                    // A tab that never got into its chat goes; one that did keeps its lines.
                    if let Some(i) = self.room_index(&channel).filter(|i| self.rooms[*i].id.is_empty()) {
                        self.leave_channel(i);
                    }
                    self.report(ctx, why, true);
                }
                Event::Role { channel, moderator, broadcaster } => {
                    if let Some(i) = self.room_index(&channel) {
                        let r = &mut self.rooms[i];
                        r.moderator = moderator || broadcaster;
                        r.broadcaster = broadcaster;
                    }
                }
                Event::Problem { kind, text } => {
                    // A lost sign-in outranks a missing permission, which outranks a dropped connection.
                    let rank = |k: Problem| match k {
                        Problem::Rejected => 4,
                        Problem::Allow => 3,
                        Problem::Scopes => 2,
                        Problem::Offline => 1,
                    };
                    self.retrying = false;
                    if self.problem.as_ref().is_none_or(|(k, _)| rank(kind) >= rank(*k)) {
                        self.problem = Some((kind, text));
                    }
                }
                Event::ProblemGone => {
                    self.retrying = false;
                    self.allow_url = None;
                    self.drop_notice("account:Twitch");
                    if self.problem.as_ref().is_some_and(|(k, _)| matches!(k, Problem::Offline | Problem::Allow)) {
                        self.problem = None;
                    }
                }
                Event::Allow { url, text } => {
                    if self.workspace.is_some() && self.me.as_ref().is_none_or(|me| me.login.is_empty()) {
                        self.post_notice(
                            "account:Twitch",
                            "Allow Twitch access to join Twitch chat.",
                            notices::Weight::NeedsYou,
                            Some(("Settings", notices::NoticeAction::OpenSettings)),
                        );
                    }
                    self.allow_url = Some(url.clone());
                    match &mut self.screen {
                        Screen::SignIn { allow, .. } if self.workspace.is_none() => *allow = Some(url),
                        _ => {
                            if self.problem.as_ref().is_none_or(|(k, _)| matches!(k, Problem::Offline | Problem::Scopes | Problem::Allow)) {
                                self.problem = Some((Problem::Allow, text));
                            }
                        }
                    }
                }
                Event::SignedOut { allow } => {
                    self.freeze_drafts();
                    self.accounts.clear();
                    self.workspace = None;
                    self.checks = None;
                    self.recent_names.clear();
                    self.recent_picks.clear();
                    self.avatars.clear();
                    self.avatars_asked.clear();
                    self.settings_open = None;
                    self.settings_query.clear();
                    self.allow_url = None;
                    self.sel = None;
                    self.bot_commands = Default::default();
                    self.notices = Default::default();
                    self.me = None;
                    self.me_profile = None;
                    self.rooms.clear();
                    self.restore_draft();
                    self.active = 0;
                    self.join_box = JoinBox::default();
                    self.tab_menu = None;
                    self.problem = None;
                    self.retrying = false;
                    self.card = None;
                    self.ctx_menu = None;
                    self.picker.open = false;
                    // Signing in again signs out and straight back in through Moomu.
                    let auto = std::mem::take(&mut self.reconnecting) && allow.is_none();
                    if auto {
                        let b = self.backend.clone();
                        self.rt.spawn(async move { b.moomu_sign_in().await });
                    }
                    self.screen = Screen::SignIn { busy: auto, allow };
                }
                Event::YouTubeReader { channel, pause } => {
                    if let Some(i) = self.room_index(&channel) {
                        let now = ctx.input(|i| i.time);
                        self.rooms[i].youtube_pause = pause.map(|(why, wait)| (why, now + wait.as_secs_f64()));
                    }
                }
                Event::ChatReady { channel } => {
                    self.retrying = false;
                    let Some(i) = self.room_index(&channel) else { continue };
                    self.rooms[i].loading = false;
                    let available = self.send_targets_for(&self.rooms[i]);
                    for &platform in &available {
                        self.rooms[i].catalog.changed(platform);
                    }
                    let targets = self.emote_targets(&available, &available);
                    self.load_emotes(ctx, i, &targets, false);
                }
                Event::EmotesChanged { channel, platform } => {
                    if let Some(i) = self.room_index(&channel) {
                        self.rooms[i].catalog.changed(platform);
                    }
                }
                Event::Chat { channel, batch } => {
                    let Some(i) = self.room_index(&channel) else { continue };
                    self.rooms[i].loading = false;
                    let mut ids: Vec<String> = Vec::new();
                    for ev in &batch {
                        if let ChatEvent::Msg { origin: Some(id), .. } = ev {
                            ids.push(id.clone());
                        }
                    }
                    if !ids.is_empty() {
                        ids.push(self.rooms[i].id.clone());
                    }
                    self.ask_avatars(ids);
                    let other = |l: &str| crate::platform::Platform::of(l) != crate::platform::Platform::Twitch;
                    let room = &mut self.rooms[i];
                    if !room.mixed && !other(&room.login) && batch.iter().any(|ev| matches!(ev, ChatEvent::Msg { login, .. } if other(login))) {
                        room.mixed = true;
                        for r in room.rows.iter_mut().chain(room.held.iter_mut()) {
                            r.layout = None;
                        }
                    }
                    for ev in batch {
                        self.apply(i, ev);
                    }
                }
                Event::Avatars(found) => {
                    let mut changed = false;
                    for (id, url) in found {
                        changed |= self.avatars.insert(id, url.clone()).as_ref() != Some(&url);
                    }
                    if changed {
                        self.relayout_all();
                    }
                }
                Event::Account { platform, state, client_id, has_secret } => {
                    if platform == Platform::YouTube && !matches!(state, crate::ui_events::AccountState::On { .. }) {
                        for room in &mut self.rooms {
                            room.youtube_pause = None;
                        }
                    }
                    let waiting = self.accounts.get(&platform).is_some_and(|a| a.state == crate::ui_events::AccountState::Waiting);
                    if let (crate::ui_events::AccountState::Failed(why), true) = (&state, waiting) {
                        self.say(ctx, why.clone(), true);
                    }
                    // A sign-in that ended waits in the bell until it works again or is removed.
                    let key = format!("account:{}", platform.name());
                    match &state {
                        crate::ui_events::AccountState::Failed(why) => self.post_notice(
                            key,
                            format!("{} isn't connected: {why}", platform.name()),
                            notices::Weight::NeedsYou,
                            Some(("Settings", notices::NoticeAction::OpenSettings)),
                        ),
                        crate::ui_events::AccountState::Waiting => {}
                        _ => self.drop_notice(&key),
                    }
                    let a = self.accounts.entry(platform).or_default();
                    if !client_id.is_empty() || state == crate::ui_events::AccountState::Off {
                        a.client_id = client_id;
                        a.has_secret = has_secret;
                    }
                    if platform == crate::platform::Platform::YouTube && !matches!(state, crate::ui_events::AccountState::On { .. }) {
                        for room in &mut self.rooms {
                            room.live.youtube_poll = None;
                        }
                    }
                    if a.state != state {
                        for room in &mut self.rooms {
                            room.catalog.clear(platform);
                        }
                    }
                    let rejoin = a.state != state && matches!(state, crate::ui_events::AccountState::On { .. });
                    a.state = state;
                    if rejoin && self.me.is_some() {
                        for room in self.rooms.iter().filter(|r| Platform::of(&r.login) == platform) {
                            let (b, login) = (self.backend.clone(), room.login.clone());
                            self.spawn(async move { b.join(login).await });
                        }
                    }
                }
                Event::Delivery { room, attempt, result, failed } => self.delivery(ctx, &room, attempt, result, failed),
                Event::Note { text, bad } => self.report(ctx, text, bad),
                Event::Moomu(state) => {
                    use crate::ui_events::MoomuState;
                    if matches!(state, MoomuState::Failed(_) | MoomuState::Off) {
                        if let Screen::SignIn { busy, .. } = &mut self.screen {
                            *busy = false;
                        }
                    }
                    match &state {
                        MoomuState::Failed(why) => {
                            self.post_notice("account:Moomu", why.clone(), notices::Weight::NeedsYou, Some(("Settings", notices::NoticeAction::OpenSettings)));
                        }
                        MoomuState::On { live: true, .. } if !matches!(self.moomu, MoomuState::On { .. }) => {
                            self.drop_notice("account:Moomu");
                        }
                        MoomuState::On { .. } | MoomuState::Off => self.drop_notice("account:Moomu"),
                        MoomuState::Waiting { .. } => {}
                    }
                    if matches!(self.moomu, MoomuState::Waiting { .. }) && matches!(state, MoomuState::On { .. }) {
                        self.say(ctx, "Signed in to Moomu".into(), false);
                    }
                    self.moomu = state;
                }
                Event::InstallFailed(why) => {
                    self.updating = false;
                    self.report(ctx, format!("Update failed. {why}"), true);
                }
                Event::UpdateChecked(ok) => {
                    self.checking = false;
                    self.checked_at = Some(ctx.input(|i| i.time));
                    self.check_failed = !ok;
                }
                Event::UpdateReady(v) => {
                    self.checking = false;
                    self.check_failed = false;
                    self.post_notice(
                        "update",
                        format!("Moomu Chat {v} is ready"),
                        notices::Weight::News,
                        Some(("Restart", notices::NoticeAction::RestartToUpdate)),
                    );
                    self.update = Some(v);
                }
                Event::Live { channel, live } => {
                    if let crate::live::Live::Shared(people) = &live {
                        let mut ids: Vec<String> = people.iter().map(|p| p.id.clone()).collect();
                        if let Some(i) = self.room_index(&channel) {
                            ids.push(self.rooms[i].id.clone());
                        }
                        self.ask_avatars(ids);
                    }
                    if let Some(i) = self.room_index(&channel) {
                        self.live_event(i, live);
                    }
                }
                Event::OnAir { checked, live } => {
                    for r in self.rooms.iter_mut().filter(|r| checked.contains(&r.login)) {
                        r.on_air = Some(live.contains(&r.login));
                    }
                }
                Event::Profile(p) => {
                    if self.me.as_ref().is_some_and(|m| m.login == p.login) {
                        self.me_profile = Some(p.clone());
                    }
                    if let Some(c) = &mut self.card {
                        if c.login == p.login && c.channel == p.channel {
                            c.profile = Some(p);
                        }
                    }
                }
            }
        }
        self.bot_commands.receive();
    }

    /// Adds one change to room `i`'s chat.
    fn apply(&mut self, i: usize, mut ev: ChatEvent) {
        let prefs = crate::settings::get();
        let open = i == self.active;
        let Some(room) = self.rooms.get_mut(i) else { return };
        if matches!(ev, ChatEvent::Deleted { .. } | ChatEvent::UserCleared { .. } | ChatEvent::Cleared) {
            let card = self.card.as_mut().filter(|c| c.channel == room.login).map(|c| &mut c.rows);
            room.remove_content(&ev, card);
            if open {
                self.sel = None;
                self.ctx_menu = None;
                self.link_hover = None;
                self.link_seen = None;
                if self.reply.as_ref().is_some_and(|(id, _)| room.removed.contains(id)) {
                    self.reply = None;
                }
            }
            return;
        }
        if let ChatEvent::Msg { id, reply, .. } = &mut ev {
            if room.removed.contains(id) {
                return;
            }
            if let Some(parent) = reply {
                let (body, drop) = crate::settings::apply_patterns(&prefs, &parent.body);
                if drop || room.removed.contains(&parent.id) || prefs.is_blocked(&parent.login) {
                    *reply = None;
                } else {
                    parent.body = body;
                }
            }
        }
        let mut mark = Mark::None;
        let mut faded = false;
        match &mut ev {
            ChatEvent::StreamStart => {
                room.chatted.clear();
                room.on_air = Some(true);
                return;
            }
            ChatEvent::Suspicious { login, status } => {
                let m = match status.as_str() {
                    "restricted" => Mark::Restricted,
                    "active_monitoring" => Mark::Suspicious,
                    _ => Mark::None,
                };
                if m == Mark::None {
                    room.flagged.remove(login.as_str());
                } else {
                    room.flagged.insert(login.clone(), m);
                }
                // The line this arrives with is already in chat: mark that person's latest.
                {
                    if let Some(r) = room
                        .rows
                        .iter_mut()
                        .chain(room.held.iter_mut())
                        .rev()
                        .find(|r| r.login() == Some(login.as_str()) && matches!(r.ev, ChatEvent::Msg { .. }))
                    {
                        r.mark = m;
                        r.layout = None;
                    }
                }
                return;
            }
            ChatEvent::Msg { login, parts, old, first, color, .. } => {
                let blocked = prefs.is_blocked(login);
                if blocked && !prefs.show_blocked {
                    return;
                }
                faded = blocked;
                // Patterns: drop the line, or swap the matching words.
                if !prefs.patterns.is_empty() {
                    let mut drop = false;
                    for part in parts.iter_mut() {
                        if let Part::Text { v } = part {
                            let (t, d) = crate::settings::apply_patterns(&prefs, v);
                            *v = t;
                            drop |= d;
                        }
                    }
                    if drop || crate::settings::apply_patterns(&prefs, &plain(parts)).1 {
                        return;
                    }
                }
                // Save facts, not preference decisions. Existing rows can be restyled
                // without sending another notification when highlight rules change.
                if *first {
                    mark = Mark::FirstEver;
                } else if !*old && !room.chatted.contains(login.as_str()) {
                    mark = Mark::FirstStream;
                }
                if let Some(m) = room.flagged.get(login.as_str()) {
                    mark = *m;
                }
                room.chatted.insert(login.clone());
                if room.name_colors.len() > 5000 {
                    room.name_colors.clear();
                }
                room.name_colors.insert(login.to_lowercase(), color.clone());
                // Keep each person's messages for their card.
                let limit = prefs.usercard_limit.max(1) as usize;
                let who = login.clone();
                let h = room.history.entry(who.clone()).or_default();
                h.push_back(Row { mark, faded, ..Row::new(0, ev.clone()) });
                while h.len() > limit {
                    h.pop_front();
                }
                if let Some(c) = self.card.as_mut().filter(|c| c.login == who && c.channel == room.login) {
                    self.seq += 1;
                    c.rows.push_back(Row { mark, faded, ..Row::new(self.seq, ev.clone()) });
                    if c.rows.len() > limit {
                        c.rows.pop_front();
                    }
                    c.jump = true;
                }
            }
            _ => {}
        }
        if let ChatEvent::Msg { name, old, .. } = &ev {
            if open {
                if let Some(i) = self.recent_names.iter().position(|n| n == name) {
                    self.recent_names.remove(i);
                }
                self.recent_names.push(name.clone());
                if self.recent_names.len() > 300 {
                    self.recent_names.remove(0);
                }
            } else if !old {
                room.unread += 1;
            }
        }
        self.seq += 1;
        let row = Row { mark, faded, ..Row::new(self.seq, ev) };
        if !open && row_flags(&row, &prefs).iter().any(|f| f.is_about_you()) {
            room.mentioned = true;
        }
        room.held.push_back(row);
        if room.held.len() > MAX_HELD {
            room.held.pop_front();
        }
    }

    /// Moves waiting lines into the lists. The open room waits while the pointer moves over chat;
    /// the others take them at once.
    fn release_held(&mut self, now: f64) {
        let active = self.active;
        let paused_here = now < self.pause_until;
        for (i, r) in self.rooms.iter_mut().enumerate() {
            // Only a view that follows the bottom waits; one scrolled up takes new lines at once.
            r.release_held(i == active && r.at_bottom && paused_here);
        }
    }

    // ---------- Notices ----------

    /// The notice under the channel row when Twitch can't be reached, the sign-in was lost or a
    /// permission is missing. Returns the height it takes.
    fn notice(&mut self, ui: &mut egui::Ui, rect: Rect) -> f32 {
        let c = p();
        // Optional Twitch permissions must not cover a working Kick or YouTube chat.
        if self.me.as_ref().is_some_and(|me| me.login.is_empty()) {
            return 0.0;
        }
        let (icon, ink, title, body, keys): (&str, Color32, &str, String, &[(&str, u8)]) = match (&self.problem, self.retrying) {
            (_, true) => ("refresh", Hue::Grey.text(), "Reconnecting to Twitch", "Chat comes back by itself once Twitch answers.".into(), &[]),
            (Some((Problem::Offline, t)), _) => ("warn", p().danger, "Can't reach Twitch", t.clone(), &[("Reconnect chat", 0), ("Sign out", 1)]),
            (Some((Problem::Rejected, t)), _) => ("alert", c.danger, "Sign in to Moomu again", t.clone(), &[("Sign in again", 2), ("Sign out", 1)]),
            (Some((Problem::Allow, t)), _) => ("info", theme::accent_text(), "Twitch needs permission", t.clone(), &[("Allow on Twitch", 4), ("Dismiss", 3)]),
            (Some((Problem::Scopes, t)), _) => {
                ("info", theme::accent_text(), "Moomu Chat needs more permissions", t.clone(), &[("Sign in again", 2), ("Sign out", 1), ("Dismiss", 3)])
            }
            (None, false) => return 0.0,
        };
        let painter = ui.painter().clone();
        let x = rect.left() + 16.0;
        let tx = x + 24.0;
        let w = rect.right() - 16.0 - tx;
        let mut y = rect.top() + 8.0;
        icons::paint(&painter, icon, pos2(x + 10.0, y + 10.0), 20.0, ink);
        let g = widgets::wrapped(&painter, title, text_m(14.0), c.ink, w, 2);
        painter.galley(pos2(tx, y + (20.0 - g.size().y.min(20.0)) / 2.0), g.clone(), c.ink);
        y += g.size().y.max(20.0) + 4.0;
        let b = widgets::wrapped(&painter, body, theme::text(14.0), c.ink2, w, 4);
        painter.galley(pos2(tx, y), b.clone(), c.ink2);
        y += b.size().y;
        let mut act = None;
        if !keys.is_empty() {
            y += 16.0;
            let mut kx = tx;
            for (label, a) in keys {
                let kw = widgets::key_width(ui, label, None);
                if kx > tx && kx + kw > rect.right() - 16.0 {
                    kx = tx;
                    y += KEY + 8.0;
                }
                let r = Rect::from_min_size(pos2(kx, y), vec2(kw, KEY));
                let tone = if *a == 1 { Tone::QuietDanger } else { Tone::Plain };
                if widgets::key_at(ui, r, Id::unique(("notice-key", *a)), label, None, tone, true).clicked() {
                    act = Some(*a);
                }
                kx += kw + 8.0;
            }
            y += KEY;
        }
        match act {
            Some(0) => self.reconnect_chat(),
            Some(1) => self.sign_out(),
            Some(2) => self.reconnect_account(),
            Some(3) => self.problem = None,
            Some(4) => {
                if let Some(url) = self.allow_url.clone() {
                    let b = self.backend.clone();
                    self.spawn(async move { b.allow_on_twitch(url).await });
                }
            }
            _ => {}
        }
        y + 16.0 - rect.top()
    }

    // ---------- Chat ----------

    fn chat(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let ctx = ui.ctx().clone();
        let now = ctx.input(|i| i.time);
        if self.rooms.is_empty() {
            let notice_h = self.notice(ui, rect);
            let rest = Rect::from_min_max(pos2(rect.left(), rect.top() + notice_h), rect.max);
            self.no_channels(ui, rest);
            return;
        }
        let notice_h = self.notice(ui, rect);
        let rest = Rect::from_min_max(pos2(rect.left(), rect.top() + notice_h), rect.max);
        self.chat_keys(&ctx);
        let find_h = self.find_panel(ui, rest);
        let rest = Rect::from_min_max(pos2(rest.left(), rest.top() + find_h), rest.max);
        let comp_h = self.composer_height(ui, rest.width());
        let composer_top = rect.bottom() - comp_h;
        let comp_h = comp_h + self.reader_status(ui, rect, comp_h, now);
        let band_h = self.band(ui, Rect::from_min_max(rest.min, pos2(rest.right(), rest.bottom() - comp_h - 38.)));
        let list_rect =
            Rect::from_min_max(pos2(rect.left(), rest.top() + band_h), pos2(rect.right(), (rect.bottom() - comp_h - 38.).max(rest.top() + band_h + 1.0)));
        let strip = Rect::from_min_size(list_rect.left_bottom(), vec2(list_rect.width(), 38.));
        let composer_rect = Rect::from_min_max(pos2(strip.left(), composer_top), rect.max);

        // Pause while the pointer moves over chat.
        let pointer = ctx.input(|i| i.pointer.hover_pos());
        if let Some(pt) = pointer {
            if crate::settings::get().pause_on_hover && list_rect.contains(pt) && ctx.input(|i| i.pointer.delta() != egui::Vec2::ZERO) {
                self.pause_until = now + 1.2;
            }
        }
        if pointer.is_none_or(|pt| !list_rect.contains(pt)) && self.ctx_menu.is_none() {
            self.pause_until = self.pause_until.min(now);
        }
        self.release_held(now);
        if now < self.pause_until {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(self.pause_until - now + 0.01));
        }

        // Lay out rows that are new or changed, or all of them when the width changed.
        // Rows keep the width they were laid out at, so a tab laid out at another width redoes its
        // rows when it opens.
        let width = list_rect.width();
        self.width = width;
        let ri = self.active.min(self.rooms.len() - 1);
        {
            let room = &mut self.rooms[ri];
            let cx = LayoutCx {
                colors: &room.name_colors,
                shared: &room.live.shared,
                avatars: &self.avatars,
                room_id: &room.id,
                room_name: &room.name,
                mixed: room.mixed,
            };
            lay_out(&self.images, &mut room.rows, &mut room.text_cache, width, &ui.painter_at(list_rect), &cx);
        }
        let room = &self.rooms[ri];
        let jump = room.jump;
        let showing = room.rows.iter().any(|r| r.layout.as_ref().is_some_and(|l| l.height > 0.0));
        let salt = format!("chat:{}", room.login);
        let out = self.paint_rows(ui, &room.rows, list_rect, &salt, jump, now);
        self.rooms[ri].jump = false;
        self.selection_step(&ctx, &out, list_rect);
        self.rooms[ri].at_bottom = out.at_bottom;
        self.take_row_hits(&ctx, out, now, None);

        // The list's own states: loading and empty.
        if !showing && self.rooms[ri].held.is_empty() {
            if self.rooms[ri].loading {
                self.skeleton(ui, list_rect, now);
            } else {
                empty_state(ui, list_rect);
            }
        }
        let Some(room) = self.rooms.get_mut(ri) else { return };

        if room.at_bottom {
            room.unseen = 0;
        }
        self.reading_strip(ui, strip);
        self.composer(ui, composer_rect);
        self.message_menu(&ctx);
    }

    /// Acts on what a list of rows reported: menus, hover cards, clicks.
    fn take_row_hits(&mut self, ctx: &egui::Context, out: RowsOut, now: f64, card_login: Option<&str>) -> Option<(String, Pos2)> {
        if let Some((seq, at)) = out.opened {
            ctx.memory_mut(|m| m.stop_text_input());
            self.ctx_menu = Some(menu::CtxMenu::new(seq, at));
        }
        if let Some((tip, r, small)) = out.hover_tip {
            self.emote_card(ctx, &tip, r, &small, (now * 1000.0) as u64);
        }
        if out.hover_link.is_some() {
            self.link_seen = out.hover_link;
        }
        if let Some(ms) = out.next_frame {
            ctx.request_repaint_after(std::time::Duration::from_millis(ms.max(16)));
        }
        match out.clicked {
            Some((Hit::Link(url), _)) => {
                let _ = open::that_detached(url);
                None
            }
            Some((Hit::Name(login), at)) => match card_login {
                Some(l) if l == login => None,
                Some(_) => Some((login, at)),
                None => {
                    self.open_card(login);
                    None
                }
            },
            None => None,
        }
    }

    /// Eight pulsing placeholder rows while chat loads.
    fn skeleton(&self, ui: &egui::Ui, rect: Rect, now: f64) {
        let c = p();
        let a = if reduce_motion() { 1.0 } else { 0.55 + 0.45 * ((now * std::f64::consts::PI / 1.1).sin() * 0.5 + 0.5) as f32 };
        let fill = c.bar.gamma_multiply(a);
        let painter = ui.painter_at(rect);
        let mut y = rect.top() + 8.0;
        for pct in [0.64, 0.48, 0.72, 0.36, 0.56, 0.80, 0.44, 0.60] {
            let first = Rect::from_min_size(pos2(rect.left() + 16.0, y + 8.0), vec2(40.0, 12.0));
            let room = rect.right() - 16.0 - (first.right() + 8.0);
            let second = Rect::from_min_size(pos2(first.right() + 8.0, y + 8.0), vec2((room * pct).max(16.0), 12.0));
            painter.rect_filled(first, R_SM, fill);
            painter.rect_filled(second, R_SM, fill);
            y += 28.0;
        }
        if !reduce_motion() {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
        }
    }

    /// Draws a list of rows in a scroll area, and reports what was clicked or hovered. Used by the
    /// main chat and by the list of one person's messages on their card.
    fn paint_rows(&self, ui: &mut egui::Ui, rows: &VecDeque<Row>, list_rect: Rect, salt: &str, jump: bool, now: f64) -> RowsOut {
        let c = p();
        let ctx = ui.ctx().clone();
        let pointer = ctx.input(|i| i.pointer.hover_pos());
        let width = list_rect.width();
        let total: f32 = rows.iter().map(|r| r.layout.as_ref().map_or(0.0, |l| l.height)).sum::<f32>() + 16.0;
        let mut clicked: Option<(Hit, Pos2)> = None;
        let mut opened: Option<(u64, Pos2)> = None;
        let mut next_frame: Option<u64> = None;
        let mut hover_tip: Option<(Arc<Tip>, Rect, String)> = None;
        let mut hover_link: Option<(String, Rect)> = None;
        let mut drag_start: Option<SelPoint> = None;
        let mut head_pt: Option<SelPoint> = None;
        let selectable = salt.starts_with("chat:");
        let sel_range = if selectable { self.sel_range() } else { None };
        let dragging = selectable && self.sel.is_some_and(|s| s.dragging);
        let (mut first_pt, mut last_pt): (Option<SelPoint>, Option<SelPoint>) = (None, None);
        let now_ms = (now * 1000.0) as u64;
        // Where the list is scrolled to is decided here, not by the scroll area: while following,
        // the view sits at the bottom; once the person scrolls up it stays exactly where they left it,
        // new messages arriving below it.
        let mem_id = Id::unique(("scroll-mem", salt));
        let mut mem: ScrollMem = ctx.data(|d| d.get_temp(mem_id)).unwrap_or(ScrollMem { follow: true, off: 0.0 });
        let max_off = (total - list_rect.height()).max(0.0);
        let trimmed = if selectable { self.room().trim_px.take() } else { 0.0 };
        if trimmed > 0.0 && !mem.follow {
            mem.off = (mem.off - trimmed).max(0.0);
        }
        if jump {
            mem.follow = true;
        }
        if selectable {
            let anchor = self.room().seek.take().or_else(|| if mem.follow { None } else { self.room().anchor.get() });
            if let Some(anchor) = anchor {
                mem.follow = false;
                mem.off = anchor.position(rows);
            }
        }
        let mut step = self.scroll_input(&ctx, ui.layer_id(), salt, list_rect, pointer);
        if dragging {
            if let Some(pt) = pointer {
                if pt.y < list_rect.top() + 12.0 {
                    step += 16.0;
                } else if pt.y > list_rect.bottom() - 12.0 {
                    step -= 16.0;
                }
            }
        }
        mem = mem.scrolled(step, max_off);
        if step != 0.0 {
            ctx.request_repaint();
        }
        let area = list_area(salt, mem.off);
        let prefs = crate::settings::get();
        let animate = prefs.media_moves() && (!prefs.animate_focused_only || ctx.input(|i| i.focused));
        let menu_seq = self.ctx_menu.as_ref().map(|m| m.seq);
        let keyboard_menu = selectable && self.ctx_menu.is_none() && ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::F10));
        let mut fallback_action = None;
        ui.scope_builder(UiBuilder::new().max_rect(list_rect), |ui| {
            app_scrolled(ui);
            let out = area.show_viewport(ui, |ui, viewport| {
                ui.set_min_height(total);
                let origin = ui.min_rect().min;
                let mut y = 8.0;
                let mut prev_msg = false;
                for (ri, row) in rows.iter().enumerate() {
                    let Some(l) = &row.layout else { continue };
                    let top = y;
                    y += l.height;
                    let is_msg = matches!(row.ev, ChatEvent::Msg { .. }) && l.height > 0.0;
                    let sep_above = prefs.separators && prev_msg && is_msg;
                    if l.height > 0.0 {
                        prev_msg = is_msg;
                    }
                    if top > viewport.max.y {
                        break;
                    }
                    if y < viewport.min.y || l.height <= 0.0 {
                        continue;
                    }
                    let rrect = Rect::from_min_size(origin + vec2(0.0, top), vec2(width, l.height));
                    let resp = ui.interact(rrect, Id::unique(("row", salt, row.seq)), if selectable { Sense::click_and_drag() } else { Sense::click() });
                    if selectable {
                        let end = l.items.len().checked_sub(1).map(|i| SelPoint { seq: row.seq, item: i, ch: select::item_len(&l.items[i]) });
                        let start = (!l.items.is_empty()).then_some(SelPoint { seq: row.seq, item: 0, ch: 0 });
                        if first_pt.is_none() {
                            first_pt = start;
                        }
                        last_pt = end;
                        if let Some(pt) = pointer {
                            if resp.drag_started() {
                                drag_start = select::point_at(row.seq, l, rrect, pt);
                            }
                            if dragging && pt.y >= rrect.top() && pt.y < rrect.bottom() {
                                head_pt = select::point_at(row.seq, l, rrect, pt);
                            }
                        }
                    }
                    let is_hover = resp.hovered() || menu_seq == Some(row.seq);
                    if let Some(t) = l.tint {
                        // Twitch's highlight: the row washed in the hue, a 2px edge on the left.
                        ui.painter().rect_filled(rrect, 0.0, t.wash(is_hover));
                        ui.painter().rect_filled(Rect::from_min_size(rrect.min, vec2(2.0, rrect.height())), 0.0, t.edge());
                    } else if is_hover && (row.login().is_some() || matches!(row.ev, ChatEvent::Event { .. })) {
                        ui.painter().rect_filled(rrect, 0.0, c.bar);
                    }
                    if sep_above {
                        ui.painter().hline(rrect.x_range(), rrect.top(), Stroke::new(1.0, c.line));
                    }
                    for (ii, it) in l.items.iter().enumerate() {
                        let r = it.rect.translate(rrect.min.to_vec2());
                        if let Some(range) = sel_range {
                            if let Some((lo, hi)) = select::span(range, ri, ii, select::item_len(it)) {
                                match &it.kind {
                                    ItemKind::Galley(g) => {
                                        for b in select::galley_boxes(g, lo, hi) {
                                            ui.painter().rect_filled(b.translate(r.min.to_vec2()).expand2(vec2(0.0, 1.0)), 2.0, c.selection);
                                        }
                                    }
                                    ItemKind::Image { .. } | ItemKind::Gif { .. } | ItemKind::Avatar { .. } => {
                                        ui.painter().rect_filled(r.expand(1.0), 2.0, c.selection);
                                    }
                                    _ => {}
                                }
                            }
                        }
                        let over = pointer.is_some_and(|pt| r.contains(pt)) && resp.hovered();
                        match &it.kind {
                            ItemKind::Galley(g) => {
                                ui.painter().galley(r.min, g.clone(), c.ink);
                                if over && matches!(it.hit, Some(Hit::Name(_))) {
                                    let color = g.job.sections.first().map_or(c.ink, |s| s.format.color);
                                    ui.painter().hline(r.x_range(), r.bottom() - 1.0, Stroke::new(1.0, color));
                                }
                            }
                            ItemKind::Icon(name) => icons::paint(ui.painter(), name, r.center(), r.height(), c.muted),
                            ItemKind::Square { fill, ink, icon } => {
                                ui.painter().rect_filled(r, R_SM, *fill);
                                icons::paint(ui.painter(), icon, r.center(), if icons::is_solid(icon) { 20.0 } else { 17.0 }, *ink);
                            }
                            ItemKind::Mark { fill, ink, icon, title } => {
                                if *fill != Color32::TRANSPARENT {
                                    ui.painter().rect_filled(r, 4.0, *fill);
                                }
                                let icon_size = if icon.starts_with("p-") { 14.0 } else { 12.0 };
                                icons::paint(ui.painter(), icon, r.center(), icon_size, *ink);
                                if over {
                                    resp.clone().on_hover_text_at_pointer(title.as_str());
                                }
                            }
                            ItemKind::Rule => {
                                ui.painter().rect_filled(r, 0.0, c.line);
                            }
                            ItemKind::Preview(card) => {
                                if linkcard::paint_card(ui.painter(), &self.images, r.min, card) {
                                    next_frame = Some(next_frame.map_or(100, |m| m.min(100)));
                                }
                            }
                            ItemKind::Gif { url, tip } => {
                                if let Some(t) = tip {
                                    if over {
                                        hover_tip = Some((t.clone(), r, String::new()));
                                    }
                                }
                                match self.images.gif(url) {
                                    Some(a) => {
                                        let (tex, next) = if animate { a.frame(now_ms) } else { (a.frame(0).0, None) };
                                        egui::Image::new((tex.id(), r.size()))
                                            .corner_radius(R_SM)
                                            .tint(if it.dim { Color32::from_white_alpha(90) } else { Color32::WHITE })
                                            .paint_at(ui, r);
                                        if let Some(n) = next {
                                            next_frame = Some(next_frame.map_or(n, |m| m.min(n)));
                                        }
                                    }
                                    None => {
                                        ui.painter().rect_filled(r, R_SM, c.sunk);
                                        next_frame = Some(next_frame.map_or(100, |m| m.min(100)));
                                    }
                                }
                            }
                            ItemKind::Avatar { url, tip } => {
                                if let Some(t) = tip.as_ref().filter(|_| crate::settings::get().hover_cards) {
                                    if over {
                                        hover_tip = Some((t.clone(), r, url.clone()));
                                    }
                                }
                                match Some(url).filter(|u| !u.is_empty()).and_then(|u| self.images.get(u)) {
                                    Some(a) => {
                                        egui::Image::new((a.frame(0).0.id(), r.size())).corner_radius(r.height() / 2.0).paint_at(ui, r);
                                    }
                                    None => {
                                        ui.painter().circle_filled(r.center(), r.height() / 2.0, c.sunk);
                                    }
                                }
                            }
                            ItemKind::Image { url, emote, layers, tip } => {
                                if let Some(t) = tip {
                                    if over {
                                        hover_tip = Some((t.clone(), r, url.clone()));
                                    }
                                }
                                let tint = if it.dim { Color32::from_white_alpha(90) } else { Color32::WHITE };
                                for u in std::iter::once(url).chain(layers.iter().map(|(u, _)| u)) {
                                    match self.images.get(u) {
                                        Some(a) => {
                                            let (tex, next) = if animate { a.frame(now_ms) } else { (a.frame(0).0, None) };
                                            ui.painter().image(tex.id(), fit_rect(r, a.size), uv(), tint);
                                            if let Some(n) = next {
                                                next_frame = Some(next_frame.map_or(n, |m| m.min(n)));
                                            }
                                        }
                                        None if u == url => {
                                            if *emote && self.images.failed(url) {
                                                row.failed_emote.set(true);
                                                ctx.request_repaint();
                                            }
                                            ui.painter().rect_filled(r.shrink(2.0), R_SM, c.sunk);
                                        }
                                        None => {}
                                    }
                                }
                            }
                        }
                        if let (ItemKind::Galley(_), Some(Hit::Link(u))) = (&it.kind, &it.hit) {
                            if over {
                                hover_link = Some((u.clone(), r));
                            }
                        }
                        if let Some(hit) = it.hit.as_ref().filter(|_| over && !row.gone) {
                            ctx.set_cursor_icon(CursorIcon::PointingHand);
                            if resp.clicked() {
                                clicked = Some((hit.clone(), r.left_bottom()));
                            }
                        }
                    }
                    let current = selectable && self.room().find.current == Some(row.seq);
                    if current {
                        ui.painter().rect_stroke(rrect, 0., Stroke::new(1.5, accent_text()), egui::StrokeKind::Inside);
                    }
                    if selectable && row.login().is_some() && !row.gone {
                        fallback_action = Some((row.seq, rrect.center()));
                        let at = Rect::from_min_size(rrect.right_top() + vec2(-32., 0.), vec2(28., rrect.height().min(28.)));
                        let id = Id::unique(("row-actions", row.seq));
                        let action = ui.interact(at, id, Sense::click());
                        action.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Message actions"));
                        if !dragging && (is_hover || action.hovered() || action.has_focus() || resp.has_focus()) {
                            ui.painter().rect_filled(at, R_SM, c.raised);
                            ui.painter().rect_stroke(at, R_SM, Stroke::new(1., c.line), egui::StrokeKind::Inside);
                            icons::paint(ui.painter(), "more", at.center(), 16., c.ink2);
                            widgets::focus_ring(ui, at, &action, R_SM);
                            widgets::tip(&ctx, &action, "Message actions (Shift+F10)");
                        }
                        if action.clicked() || keyboard_menu && (current || resp.has_focus() || action.has_focus() || resp.hovered()) {
                            opened = Some((row.seq, at.left_bottom()));
                        }
                    }
                    if selectable
                        && !row.gone
                        && resp.secondary_clicked()
                        && matches!(row.ev, ChatEvent::Msg { .. } | ChatEvent::Event { .. } | ChatEvent::Sys { .. })
                    {
                        opened = Some((row.seq, pointer.unwrap_or(rrect.center())));
                    }
                }
            });
            // The scroll bar was dragged: take its position as the new one.
            if step == 0.0 {
                let pressed = ctx.input(|i| i.pointer.primary_down());
                mem = mem.moved_by_bar(out.state.clamped_offset().y, max_off, pressed);
            }
        });
        let at_bottom = mem.follow || total <= list_rect.height();
        if selectable {
            self.room().anchor.set(if at_bottom { None } else { search::Anchor::at(rows, mem.off) });
        }
        ctx.data_mut(|d| d.insert_temp(mem_id, mem));
        if dragging && head_pt.is_none() {
            if let Some(pt) = pointer {
                head_pt = if pt.y < list_rect.center().y { first_pt } else { last_pt };
            }
        }
        if keyboard_menu && opened.is_none() {
            opened = fallback_action;
        }
        RowsOut { clicked, opened, hover_tip, hover_link, drag_start, head: head_pt, next_frame, at_bottom }
    }

    /// The hover card for an emote, emoji or badge: the biggest picture, its name and where it is from.
    fn emote_card(&self, ctx: &egui::Context, tip: &Tip, at: Rect, small: &str, now_ms: u64) {
        const BIG: f32 = 96.0;
        let c = p();
        let screen = ctx.content_rect();
        // No picture (a GIF, which is already big in chat): just the name and where it is from.
        let text_only = tip.big.is_empty() && small.is_empty();
        let pic = if text_only { None } else { self.images.get(&tip.big).or_else(|| self.images.get(small)) };
        let painter = ctx.layer_painter(egui::LayerId::new(Order::Tooltip, Id::unique("emote-card")));
        let size = match &pic {
            _ if text_only => vec2(0.0, -8.0),
            Some(a) if a.size.y > 0.0 => vec2((a.size.x * BIG / a.size.y).min(BIG * 3.0), BIG),
            _ => vec2(BIG, BIG),
        };
        let name = widgets::one_line(&painter, tip.name.clone(), text_m(14.0), c.ink, 288.0);
        let by = widgets::one_line(&painter, tip.by.clone(), theme::text(13.0), c.muted, 288.0);
        let w = size.x.max(name.size().x).max(by.size().x) + 32.0;
        let h = 16.0 + size.y + 8.0 + 20.0 + 20.0 + 16.0;
        let mut pos = pos2(at.center().x - w / 2.0, at.top() - 8.0 - h);
        if pos.y < TITLEBAR + 8.0 {
            pos.y = at.bottom() + 8.0;
        }
        pos.x = pos.x.clamp(screen.left() + 8.0, (screen.right() - w - 8.0).max(screen.left() + 8.0));
        let rect = Rect::from_min_size(pos, vec2(w, h));
        painter.add(widgets::shadow().as_shape(rect, R_MD));
        painter.rect_filled(rect, R_MD, c.raised);
        let slot = Rect::from_min_size(pos2(rect.center().x - size.x / 2.0, rect.top() + 16.0), size);
        match pic {
            _ if text_only => {}
            Some(a) => {
                let (tex, next) = if crate::settings::get().media_moves() { a.frame(now_ms) } else { (a.frame(0).0, None) };
                painter.image(tex.id(), fit_rect(slot, a.size), uv(), Color32::WHITE);
                if let Some(n) = next {
                    ctx.request_repaint_after(std::time::Duration::from_millis(n.max(16)));
                }
            }
            None => {
                painter.rect_filled(slot, R_SM, c.sunk);
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
        }
        let ny = slot.bottom() + 8.0;
        painter.galley(pos2(rect.center().x - name.size().x / 2.0, ny + (20.0 - name.size().y) / 2.0), name, c.ink);
        painter.galley(pos2(rect.center().x - by.size().x / 2.0, ny + 20.0 + (20.0 - by.size().y) / 2.0), by, c.muted);
    }

    /// Resizing from the window edges (the window has no system frame).
    fn edges(&self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
            return;
        }
        let Some(pt) = ctx.input(|i| i.pointer.hover_pos()) else {
            return;
        };
        let r = ctx.content_rect();
        let m = 5.0;
        let (l, rt, t, b) = (pt.x < r.left() + m, pt.x > r.right() - m, pt.y < r.top() + m, pt.y > r.bottom() - m);
        use egui::ResizeDirection as D;
        let dir = match (l, rt, t, b) {
            (true, _, true, _) => Some((D::NorthWest, CursorIcon::ResizeNorthWest)),
            (_, true, true, _) => Some((D::NorthEast, CursorIcon::ResizeNorthEast)),
            (true, _, _, true) => Some((D::SouthWest, CursorIcon::ResizeSouthWest)),
            (_, true, _, true) => Some((D::SouthEast, CursorIcon::ResizeSouthEast)),
            (true, ..) => Some((D::West, CursorIcon::ResizeWest)),
            (_, true, ..) => Some((D::East, CursorIcon::ResizeEast)),
            (_, _, true, _) => Some((D::North, CursorIcon::ResizeNorth)),
            (_, _, _, true) => Some((D::South, CursorIcon::ResizeSouth)),
            _ => None,
        };
        if let Some((d, cursor)) = dir {
            ctx.set_cursor_icon(cursor);
            if ctx.input(|i| i.pointer.primary_pressed()) {
                ctx.send_viewport_cmd(ViewportCommand::BeginResize(d));
            }
        }
    }
}

/// The empty chat: a chat icon on a bar square, a welcome and a hint, centred.
fn empty_state(ui: &egui::Ui, rect: Rect) {
    let c = p();
    let painter = ui.painter_at(rect);
    let title = painter.layout_no_wrap("No messages yet".into(), head_m(16.0), c.ink);
    let mut job = LayoutJob::single_section("New messages will appear here. Send one to start the conversation.".into(), fmt(theme::text(13.0), c.muted));
    job.wrap.max_width = 256.0_f32.min(rect.width() - 32.0).max(1.0);
    job.halign = egui::Align::Center;
    let body = painter.layout_job(job);
    let h = 40.0 + 8.0 + 20.0 + body.size().y;
    let top = rect.center().y - h / 2.0;
    let sq = Rect::from_center_size(pos2(rect.center().x, top + 20.0), vec2(40.0, 40.0));
    painter.rect_filled(sq, R_SM, c.bar);
    icons::paint(&painter, "chat", sq.center(), 24.0, c.ink2);
    painter.galley(pos2(rect.center().x - title.size().x / 2.0, sq.bottom() + 8.0 + (20.0 - title.size().y) / 2.0), title, c.ink);
    // A centred job lays out around x = 0.
    painter.galley(pos2(rect.center().x, sq.bottom() + 8.0 + 20.0), body, c.muted);
}

// ---------- Small pieces ----------

fn uv() -> Rect {
    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0))
}

fn fit_rect(slot: Rect, size: egui::Vec2) -> Rect {
    if size.x <= 0.0 || size.y <= 0.0 {
        return slot;
    }
    let s = (slot.width() / size.x).min(slot.height() / size.y);
    Rect::from_center_size(slot.center(), size * s)
}

fn set_cursor_end(ctx: &egui::Context, id: Id, text: &str) {
    let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
    state.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(text.chars().count()))));
    state.store(ctx, id);
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.sync_settings(&ctx);
        self.drain_events(&ctx);
        if std::env::var_os("MOOMU_CHAT_DEMO").is_none() {
            self.keep_commands(&ctx);
        }
        let c = p();
        let full = ctx.content_rect();
        ui.painter().rect_filled(full, 0.0, c.paper);
        let bar = Rect::from_min_size(full.min, vec2(full.width(), TITLEBAR));
        let below = Rect::from_min_max(pos2(full.left(), bar.bottom()), full.max);
        self.titlebar(ui, bar);
        match self.screen {
            Screen::Starting => {
                self.skeleton(ui, below, ctx.input(|i| i.time));
            }
            Screen::SignIn { .. } => self.sign_in(ui, below),
            Screen::Chat => {
                let row = Rect::from_min_size(below.min, vec2(below.width(), CHANNEL_ROW));
                self.channel_row(ui, row);
                let rest = Rect::from_min_max(pos2(below.left(), row.bottom()), below.max);
                self.chat(ui, rest);
            }
        }
        self.settings_window(&ctx);
        self.card_window(&ctx);
        let now = ctx.input(|i| i.time);
        self.link_hover_tick(&ctx, now);
        self.edges(&ctx);
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        if std::env::var_os("MOOMU_CHAT_DEMO").is_some() {
            return;
        }
        storage.set_string(SETTINGS_KEY, crate::settings::to_json());
        storage.set_string(PINNED_KEY, if self.pinned { "1".into() } else { String::new() });
        storage.set_string(RECENT_KEY, self.recent_picks.join("\n"));
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // Update when Moomu Chat closes: install a waiting update without opening it again.
        if std::env::var_os("MOOMU_CHAT_DEMO").is_none() && self.update.is_some() && !self.updating && crate::settings::get().auto_update {
            self.backend.install_on_close();
        }
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        p().paper.to_normalized_gamma_f32()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emoji_become_twemoji_pictures() {
        assert_eq!(emoji("😀").map(|e| e.0), Some(format!("{TWEMOJI}/1f600.png")));
        // U+FE0F goes unless the emoji joins with U+200D.
        assert_eq!(emoji("❤️").map(|e| e.0), Some(format!("{TWEMOJI}/2764.png")));
        assert_eq!(emoji("👍🏽").map(|e| e.0), Some(format!("{TWEMOJI}/1f44d-1f3fd.png")));
        assert!(emoji("a").is_none());
        assert!(emoji("©").is_none());
    }

    /// Runs one frame of a list `total` points tall in a 480 point view, scrolled the way the chat
    /// list is, and returns where it ended up.
    fn list_frame(ctx: &egui::Context, frame: u32, total: f32, mem: ScrollMem, step: f32) -> ScrollMem {
        let mut mem = mem;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 600.0))),
            time: Some(f64::from(frame) / 60.0),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            let list_rect = Rect::from_min_size(pos2(0.0, 60.0), vec2(400.0, 480.0));
            let max_off = (total - list_rect.height()).max(0.0);
            mem = mem.scrolled(step, max_off);
            ui.scope_builder(UiBuilder::new().max_rect(list_rect), |ui| {
                app_scrolled(ui);
                let out = list_area("test", mem.off).show_viewport(ui, |ui, _| ui.set_min_height(total));
                // As if the mouse button were held (say, selecting text): the scroll area must not
                // have moved by itself, or that would read as a scroll bar drag.
                if step == 0.0 {
                    mem = mem.moved_by_bar(out.state.clamped_offset().y, max_off, true);
                }
            });
        });
        out.textures_delta.clear();
        mem
    }

    #[test]
    fn chat_follows_bursts_of_new_lines() {
        // Lines arrive in batches; a batch of a few emote lines used to stop the list following.
        for batch in [22.0, 66.0, 150.0, 600.0] {
            let ctx = egui::Context::default();
            let mut mem = ScrollMem { follow: true, off: 0.0 };
            let mut total = 1000.0;
            for frame in 0..120 {
                if frame % 3 == 0 {
                    total += batch;
                }
                mem = list_frame(&ctx, frame, total, mem, 0.0);
                assert!(mem.follow, "stopped following at frame {frame} with batches of {batch}");
                assert_eq!(mem.off, total - 480.0);
            }
        }
    }

    #[test]
    fn scrolled_up_chat_stays_put_as_lines_arrive() {
        let ctx = egui::Context::default();
        let mut mem = list_frame(&ctx, 0, 2000.0, ScrollMem { follow: true, off: 0.0 }, 0.0);
        mem = list_frame(&ctx, 1, 2000.0, mem, 300.0);
        assert_eq!(mem, ScrollMem { follow: false, off: 1220.0 });
        let mut total = 2000.0;
        for frame in 2..60 {
            total += 66.0;
            mem = list_frame(&ctx, frame, total, mem, 0.0);
            assert_eq!(mem, ScrollMem { follow: false, off: 1220.0 });
        }
    }

    #[test]
    fn scrolling_back_down_follows_again() {
        let up = ScrollMem { follow: false, off: 500.0 };
        // Down to the very bottom.
        assert_eq!(up.scrolled(-600.0, 1000.0), ScrollMem { follow: true, off: 1000.0 });
        // Down to just short of it, as when lines arrive while the wheel eases.
        assert_eq!(up.scrolled(-490.0, 1000.0), ScrollMem { follow: true, off: 1000.0 });
        // Down, but still well above it.
        assert_eq!(up.scrolled(-100.0, 1000.0), ScrollMem { follow: false, off: 600.0 });
        // A small scroll up from the bottom leaves it, so the slop never pulls the view back down.
        let live = ScrollMem { follow: true, off: 1000.0 };
        assert_eq!(live.scrolled(5.0, 1000.0), ScrollMem { follow: false, off: 995.0 });
        // Following keeps the view on the bottom as the list grows.
        assert_eq!(live.scrolled(0.0, 1300.0), ScrollMem { follow: true, off: 1300.0 });
    }

    #[test]
    fn scroll_bar_moves_only_count_while_pressed() {
        let live = ScrollMem { follow: true, off: 1000.0 };
        assert_eq!(live.moved_by_bar(900.0, 1000.0, false), live);
        assert_eq!(live.moved_by_bar(900.0, 1000.0, true), ScrollMem { follow: false, off: 900.0 });
        assert_eq!(ScrollMem { follow: false, off: 400.0 }.moved_by_bar(1000.0, 1000.0, true), live);
    }

    #[test]
    fn hover_card_uses_the_biggest_picture() {
        assert_eq!(
            big_url("https://x/emoticons/v2/1/default/dark/1.0", "https://x/emoticons/v2/1/default/dark/2.0 2x"),
            "https://x/emoticons/v2/1/default/dark/3.0"
        );
        assert_eq!(big_url("https://cdn/1x.webp", "https://cdn/2x.webp 2x"), "https://cdn/2x.webp");
        assert_eq!(big_url("https://cdn/1x.webp", ""), "https://cdn/1x.webp");
    }

    pub(super) fn msg(text: &str, hl: bool) -> ChatEvent {
        ChatEvent::Msg {
            id: "1".into(),
            login: "ana".into(),
            name: "Ana".into(),
            color: "#0000FF".into(),
            badges: vec![],
            parts: vec![Part::Text { v: text.into() }],
            action: false,
            hl,
            reply_me: false,
            first: true,
            reply: Some(crate::lines::Reply { id: "2".into(), name: "Bo".into(), login: "bo".into(), body: "hello there".into() }),
            ts: 0,
            old: false,
            source: Some("123".into()),
            origin: Some("123".into()),
            paid: Some("$5.00".into()),
        }
    }

    #[test]
    fn a_dpi_change_invalidates_cached_glyphs_before_they_are_painted() {
        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        let mut cache = TextCache::default();
        for (dpi, reuse) in [(1., false), (1., true), (2., false), (2., true), (1., false)] {
            let mut input = egui::RawInput::default();
            input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap().native_pixels_per_point = Some(dpi);
            let mut out = ctx.run_ui(input, |ui| {
                assert_eq!(cache.fresh(ui.painter()), reuse);
            });
            out.textures_delta.clear();
        }
    }

    #[test]
    fn deleting_while_paused_also_clears_pins_quotes_and_evicted_viewer_history() {
        let mut room = Room::new("maple".into());
        let msg = Row::new(5, msg("secret", false));
        room.history.entry("ana".into()).or_default().push_back(msg.snapshot(0));
        room.held.push_back(msg.snapshot(3));
        room.live.pin = Some(band::Pin {
            id: "1".into(),
            login: "ana".into(),
            by: "maple".into(),
            name: "Ana".into(),
            color: Color32::WHITE,
            text: "secret".into(),
            until: None,
        });
        let mut card = VecDeque::from([msg.snapshot(4)]);
        room.rows.push_back(msg);
        room.remove_content(&ChatEvent::Deleted { id: "2".into() }, Some(&mut card));
        assert!(matches!(card[0].ev, ChatEvent::Msg { reply: None, .. }));
        room.remove_content(&ChatEvent::Deleted { id: "1".into() }, Some(&mut card));
        let prefs = crate::settings::Settings { hide_deleted: true, ..Default::default() };
        assert!(room.live.pin.is_none() && room.rows[0].hidden(&prefs) && room.held[0].hidden(&prefs) && card[0].hidden(&prefs));
        room.rows.clear();
        room.held.clear();
        let reopened = room.history["ana"][0].snapshot(10);
        assert!(reopened.hidden(&prefs));
        assert!(!reopened.hidden(&crate::settings::Settings::default()));
        assert!(room.removed.contains(&"1".to_owned()));
    }

    #[test]
    fn clear_targets_the_correct_service_in_a_merged_room() {
        let mut room = Room::new("maple".into());
        let mut yt = msg("hello", false);
        if let ChatEvent::Msg { login, id, .. } = &mut yt {
            *login = "yt:UCAb".into();
            *id = "yt:a".into();
        }
        room.rows = VecDeque::from([Row::new(1, msg("twitch", false)), Row::new(2, yt)]);
        room.remove_content(&ChatEvent::Cleared, None);
        assert!(room.rows[0].gone && !room.rows[1].gone);
        room.remove_content(&ChatEvent::UserCleared { login: "yt:UCab".into() }, None);
        assert!(!room.rows[1].gone);
        room.remove_content(&ChatEvent::UserCleared { login: "yt:UCAb".into() }, None);
        assert!(room.rows[1].gone);
    }

    #[test]
    fn retained_highlights_follow_rule_changes() {
        let mut prefs = crate::settings::Settings::default();
        let mut row = Row::new(1, msg("hi", false));
        row.mark = Mark::FirstEver;
        assert!(row_flags(&row, &prefs).contains(&Flag::FirstEver));
        prefs.hl_first_ever = false;
        assert!(!row_flags(&row, &prefs).contains(&Flag::FirstEver));
        prefs.hl_first_ever = true;
        prefs.no_highlight.insert("ana".into());
        assert!(!row_flags(&row, &prefs).contains(&Flag::FirstEver));
    }

    #[test]
    fn highlights_put_the_most_important_first() {
        let mut prefs = crate::settings::Settings { hl_mention: true, ..Default::default() };
        let mut row = Row::new(1, msg("hey @me", true));
        row.mark = Mark::FirstEver;
        // A mention outranks a Hype Chat and a first message; all three get labels.
        assert_eq!(row_flags(&row, &prefs), vec![Flag::Mention, Flag::HypeChat, Flag::FirstEver]);
        assert_eq!(row_flags(&row, &prefs)[0].tint(), Tint::Accent);
        // Restricted always comes first, and shows even for someone whose highlights are off.
        row.mark = Mark::Restricted;
        prefs.no_highlight.insert("ana".into());
        assert_eq!(row_flags(&row, &prefs), vec![Flag::Restricted, Flag::HypeChat]);
        // A reply to you says so instead of "Mentions you".
        prefs.no_highlight.clear();
        row.mark = Mark::None;
        if let ChatEvent::Msg { reply_me, .. } = &mut row.ev {
            *reply_me = true;
        }
        assert_eq!(row_flags(&row, &prefs)[0], Flag::ReplyMe);
        assert!(Flag::ReplyMe.is_about_you() && Flag::Mention.is_about_you() && !Flag::FirstEver.is_about_you());
        // Turned off, mentions don't highlight.
        prefs.hl_mention = false;
        assert_eq!(row_flags(&row, &prefs), vec![Flag::HypeChat]);
    }

    /// Every kind of row lays out in both themes, at a phone-narrow width and a wide one, with
    /// lines that are always at least 20 tall and nothing past the right padding.
    #[test]
    fn every_row_lays_out_in_both_themes() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime");
        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        let images = Images::new(ctx.clone(), rt.handle().clone());
        let event = ChatEvent::Event {
            id: "2".into(),
            login: "bo".into(),
            head: "Bo subscribed for 3 months".into(),
            name: "Bo".into(),
            color: "#ff0000".into(),
            badges: vec![],
            parts: vec![Part::Text { v: "love the stream".into() }],
            old: false,
            accent: None,
            kind: "sub".into(),
            amount: Some("3 mo".into()),
        };
        let rows = [
            msg("a fairly long message that should wrap across more than one line at narrow widths", true),
            event,
            ChatEvent::Sys { text: "Chat was cleared.".into() },
            ChatEvent::Divider { text: "Live".into() },
        ];
        for dark in [true, false] {
            theme::apply(&ctx, dark);
            for width in [300.0, 420.0, 900.0] {
                let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 800.0))), ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| {
                    let colors = HashMap::new();
                    let cx = LayoutCx { colors: &colors, shared: &[], avatars: &HashMap::new(), room_id: "", room_name: "", mixed: true };
                    for (i, ev) in rows.iter().enumerate() {
                        let mut row = Row::new(i as u64, ev.clone());
                        row.mark = Mark::FirstEver;
                        let l = layout_row(&row, width, ui.painter(), &images, &cx);
                        assert!(l.height >= 20.0, "row {i} at {width} is {} tall", l.height);
                        if i == 0 {
                            assert!(l.tint.is_some(), "the mention row is tinted");
                        }
                        for it in &l.items {
                            assert!(it.rect.right() <= width - PAD_X + 0.5, "row {i} item ends at {} in {width}", it.rect.right());
                        }
                    }
                });
                out.textures_delta.clear();
            }
        }
    }
}
