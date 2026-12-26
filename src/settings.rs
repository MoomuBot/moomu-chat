//! Preferences: what chat shows and how it behaves. Kept in one place, read by every row as it
//! is laid out, and saved with the window's other state.

use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock, RwLock};

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(default)]
pub struct Pattern {
    pub pattern: String,
    pub regex: bool,
    pub case_sensitive: bool,
    /// Drop the whole message. Off means only the matching words are replaced.
    pub block: bool,
    pub replacement: String,
}

impl Default for Pattern {
    fn default() -> Self {
        Self { pattern: String::new(), regex: false, case_sensitive: false, block: true, replacement: "***".into() }
    }
}

impl Pattern {
    pub fn compile(&self) -> Option<Regex> {
        if self.pattern.is_empty() {
            return None;
        }
        let src = if self.regex { self.pattern.clone() } else { regex::escape(&self.pattern) };
        RegexBuilder::new(&src).case_insensitive(!self.case_sensitive).build().ok()
    }
}

/// Local state of a streamer. Device-wide appearance is intentionally separate.
#[derive(Serialize, Deserialize, Clone, PartialEq, Default)]
#[serde(default)]
pub(crate) struct OwnerPrefs {
    notes: HashMap<String, String>,
    blocked: Vec<String>,
    patterns: Vec<Pattern>,
    show_blocked: bool,
    no_highlight: HashSet<String>,
    channels: Option<Vec<String>>,
    active_channel: String,
    send_everywhere: bool,
    merge_own: bool,
}

pub const SCALES: [u8; 5] = [90, 100, 110, 125, 150];

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(default)]
pub struct Settings {
    #[serde(skip_serializing_if = "HashMap::is_empty")]
    pub(crate) owners: HashMap<String, OwnerPrefs>,
    /// 0 follows Moomu's default (Inter + Jakarta), 1 Inter, 2 system sans,
    /// 3 JetBrains Mono. 0.27.0–1 saved 0 even for untouched preferences.
    pub ui_font: u8,
    pub ui_scale: u8,
    /// 0 follows UI, 1 JetBrains Mono, 2 Inter, 3 system sans.
    pub read_font: u8,
    pub read_size: u32,
    pub read_bold: bool,
    pub name_bold: bool,
    pub leading: u8,
    pub motion_override: bool,
    // Window
    /// 0 dark, 1 light, 2 follow the system (dark when the system doesn't say)
    pub theme: u8,
    /// Stops the status line fade and the skeleton pulse.
    pub reduce_motion: bool,
    /// Install a downloaded update when Moomu Chat closes.
    pub auto_update: bool,
    // Messages
    /// 0 compact, 1 regular, 2 spacious.
    pub density: u8,
    pub timestamps: bool,
    /// 0 h:mm, 1 hh:mm, 2 h:mm AM, 3 h:mm:ss
    pub time_format: u8,
    pub separators: bool,
    pub dim_history: bool,
    pub hide_deleted: bool,
    /// Deleted messages are cut to this many characters; 0 keeps them whole.
    pub deleted_len: u32,
    pub reply_context: bool,
    pub shared_badge: bool,
    /// Display Twitch polls above chat. YouTube polls have their own source.
    pub show_twitch_polls: bool,
    // Names
    /// 0 softened viewer colors, 1 original, 2 monochrome.
    pub name_tone: u8,
    pub bold_mentions: bool,
    pub color_mentions: bool,
    pub mention_comma: bool,
    pub name_complete: bool,
    pub emote_complete: bool,
    // Emotes and emoji
    pub emotes: bool,
    pub animate: bool,
    pub animate_focused_only: bool,
    pub emote_gap: bool,
    /// 0 small, 1 default, 2 large
    pub emote_size: u8,
    pub hover_cards: bool,
    pub twemoji: bool,
    /// GIFs from Twitch's GIF keyboard as pictures; off shows their titles.
    pub gifs: bool,
    // Badges
    pub badge_authority: bool,
    pub badge_prediction: bool,
    pub badge_subscriber: bool,
    pub badge_vanity: bool,
    // Chat
    pub pause_on_hover: bool,
    pub show_length: bool,
    /// Index into SCROLL_SPEEDS, and into SCROLL_SMOOTH.
    pub scroll_speed: u8,
    pub scroll_smooth: u8,
    pub load_history: bool,
    pub history_limit: u32,
    pub usercard_limit: u32,
    // Highlights
    /// An accent edge and highlight on messages that mention you.
    pub hl_mention: bool,
    pub hl_first_stream: bool,
    pub hl_first_ever: bool,
    pub hl_suspicious: bool,
    // Link previews
    pub link_previews: bool,
    /// 0 on hover, 1 under the message
    pub link_mode: u8,
    /// 0 small, 1 default, 2 large
    pub link_size: u8,
    pub link_image: bool,
    pub link_description: bool,
    /// The site list below is the only sites that get a preview; off means every site except them.
    pub link_sites_only: bool,
    pub link_sites: Vec<String>,
    // Ignores
    pub blocked: Vec<String>,
    pub patterns: Vec<Pattern>,
    /// Blocked users' messages are never shown, or shown faded.
    pub show_blocked: bool,
    // Per person
    pub notes: HashMap<String, String>,
    pub no_highlight: HashSet<String>,
    // Channels
    /// The chats to be in, by login, in tab order. None until the person first changes them,
    /// which means their own channel.
    pub channels: Option<Vec<String>>,
    /// The tab that was open last.
    pub active_channel: String,
    /// Stable owner key last used with Moomu. Memberships never become sending accounts.
    pub owner_channel: String,
    /// A dot on tabs with messages you haven't seen.
    pub unread_dots: bool,
    // Platforms
    /// Your own chats on every platform show in your own tab.
    pub merge_own: bool,
    /// What you send in your own tab goes to every platform joined into it, not Twitch alone.
    pub send_everywhere: bool,
    /// A small square on each line from Kick or YouTube, and on Twitch lines in a tab that mixes
    /// platforms.
    pub platform_marks: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            owners: HashMap::new(),
            ui_font: 0,
            ui_scale: 1,
            read_font: 0,
            read_size: 14,
            read_bold: false,
            name_bold: true,
            leading: 2,
            motion_override: false,
            channels: None,
            active_channel: String::new(),
            owner_channel: String::new(),
            unread_dots: true,
            merge_own: true,
            send_everywhere: false,
            density: 1,
            platform_marks: true,
            theme: 2,
            reduce_motion: false,
            auto_update: true,
            timestamps: true,
            time_format: 0,
            separators: false,
            dim_history: true,
            hide_deleted: false,
            deleted_len: 50,
            reply_context: true,
            shared_badge: true,
            show_twitch_polls: false,
            name_tone: 0,
            bold_mentions: true,
            color_mentions: true,
            mention_comma: true,
            name_complete: true,
            emote_complete: true,
            emotes: true,
            animate: true,
            animate_focused_only: false,
            emote_gap: true,
            emote_size: 1,
            hover_cards: true,
            twemoji: true,
            gifs: true,
            badge_authority: true,
            badge_prediction: true,
            badge_subscriber: true,
            badge_vanity: true,
            pause_on_hover: true,
            show_length: false,
            scroll_speed: 2,
            scroll_smooth: 2,
            load_history: true,
            history_limit: 800,
            usercard_limit: 1000,
            hl_mention: true,
            hl_first_stream: true,
            hl_first_ever: true,
            hl_suspicious: true,
            link_previews: true,
            link_mode: 1,
            link_size: 1,
            link_image: true,
            link_description: true,
            link_sites_only: false,
            link_sites: Vec::new(),
            blocked: Vec::new(),
            patterns: Vec::new(),
            show_blocked: false,
            notes: HashMap::new(),
            no_highlight: HashSet::new(),
        }
    }
}

/// How far one notch of the mouse wheel scrolls, as a multiple of the usual.
pub const SCROLL_SPEEDS: [f32; 6] = [0.5, 0.75, 1.0, 1.5, 2.0, 3.0];
/// How long scrolling takes to settle, in seconds; 0 moves at once.
pub const SCROLL_SMOOTH: [f32; 4] = [0.0, 0.04, 0.09, 0.18];

impl Settings {
    pub fn switch_owner(&mut self, owner: &str) {
        if owner == self.owner_channel || owner.is_empty() {
            return;
        }
        // Attribute settings from pre-profile installations to the first owner.
        let previous = std::mem::replace(&mut self.owner_channel, owner.to_owned());
        if previous.is_empty() {
            return;
        }
        let mut incoming = self.owners.remove(owner).unwrap_or(OwnerPrefs { merge_own: true, ..Default::default() });
        macro_rules! swap {
            ($($field:ident),+) => { $(std::mem::swap(&mut self.$field, &mut incoming.$field);)+ };
        }
        swap!(notes, blocked, patterns, show_blocked, no_highlight, channels, active_channel, send_everywhere, merge_own);
        self.owners.insert(previous, incoming);
    }

    pub fn reset_type(&mut self) {
        let d = Self::default();
        self.ui_font = d.ui_font;
        self.ui_scale = d.ui_scale;
        self.read_font = d.read_font;
        self.read_size = d.read_size;
        self.read_bold = d.read_bold;
        self.name_bold = d.name_bold;
        self.leading = d.leading;
    }

    pub fn reset_reading(&mut self) {
        let d = Self::default();
        macro_rules! restore {
            ($($field:ident),+) => { $(self.$field = d.$field;)+ };
        }
        restore!(
            read_font,
            read_size,
            read_bold,
            name_bold,
            leading,
            density,
            timestamps,
            time_format,
            separators,
            dim_history,
            hide_deleted,
            deleted_len,
            reply_context,
            shared_badge,
            show_twitch_polls,
            name_tone,
            bold_mentions,
            color_mentions,
            emotes,
            animate,
            animate_focused_only,
            emote_gap,
            emote_size,
            hover_cards,
            twemoji,
            gifs,
            badge_authority,
            badge_prediction,
            badge_subscriber,
            badge_vanity
        );
    }

    pub fn media_moves(&self) -> bool {
        self.animate && (!self.reduce_motion || self.motion_override)
    }

    pub fn scale(&self) -> f32 {
        SCALES.get(self.ui_scale as usize).copied().unwrap_or(100) as f32 / 100.
    }

    /// Body face index. Retain the original reading IDs so an explicitly
    /// selected message font survives changes to the interface default.
    pub fn interface_font(&self) -> u8 {
        match self.ui_font {
            3 => 0,
            2 => 2,
            _ => 1,
        }
    }

    pub fn resolved_font(&self) -> u8 {
        self.read_font.checked_sub(1).unwrap_or_else(|| self.interface_font()).min(2)
    }

    pub fn reading_size(&self) -> f32 {
        self.read_size.clamp(12, 26) as f32
    }

    pub fn line_height(&self) -> f32 {
        (self.reading_size() * (12 + self.leading.min(6)) as f32 / 10.).ceil()
    }

    /// Switching tabs, changing delivery settings or editing a note must keep cached rows.
    pub fn same_layout(&self, other: &Self) -> bool {
        self.ui_font == other.ui_font
            && self.ui_scale == other.ui_scale
            && self.read_font == other.read_font
            && self.read_size == other.read_size
            && self.leading == other.leading
            && self.read_bold == other.read_bold
            && self.name_bold == other.name_bold
            && self.blocked == other.blocked
            && self.show_blocked == other.show_blocked
            && self.hover_cards == other.hover_cards
            && self.name_tone == other.name_tone
            && self.density == other.density
            && self.timestamps == other.timestamps
            && self.time_format == other.time_format
            && self.separators == other.separators
            && self.dim_history == other.dim_history
            && self.hide_deleted == other.hide_deleted
            && self.deleted_len == other.deleted_len
            && self.reply_context == other.reply_context
            && self.shared_badge == other.shared_badge
            && self.bold_mentions == other.bold_mentions
            && self.color_mentions == other.color_mentions
            && self.emotes == other.emotes
            && self.emote_gap == other.emote_gap
            && self.emote_size == other.emote_size
            && self.twemoji == other.twemoji
            && self.gifs == other.gifs
            && self.badge_authority == other.badge_authority
            && self.badge_prediction == other.badge_prediction
            && self.badge_subscriber == other.badge_subscriber
            && self.badge_vanity == other.badge_vanity
            && self.hl_mention == other.hl_mention
            && self.hl_first_stream == other.hl_first_stream
            && self.hl_first_ever == other.hl_first_ever
            && self.hl_suspicious == other.hl_suspicious
            && self.link_previews == other.link_previews
            && self.link_mode == other.link_mode
            && self.link_size == other.link_size
            && self.link_image == other.link_image
            && self.link_description == other.link_description
            && self.link_sites_only == other.link_sites_only
            && self.link_sites == other.link_sites
            && self.no_highlight == other.no_highlight
            && self.platform_marks == other.platform_marks
    }

    pub fn is_blocked(&self, login: &str) -> bool {
        self.blocked.iter().any(|b| Self::matches_login(b, login))
    }

    fn matches_login(saved: &str, login: &str) -> bool {
        if saved.starts_with("yt:") {
            saved == login
        } else {
            saved.eq_ignore_ascii_case(login)
        }
    }

    pub fn block(&mut self, login: &str) {
        let login = login.trim().trim_start_matches('@');
        let l = if login.starts_with("yt:") { login.to_owned() } else { login.to_lowercase() };
        if !l.is_empty() && !self.is_blocked(&l) {
            self.blocked.push(l);
        }
    }

    pub fn unblock(&mut self, login: &str) {
        self.blocked.retain(|b| !Self::matches_login(b, login));
    }

    pub fn time_text(&self, local: chrono::DateTime<chrono::Local>) -> String {
        local
            .format(match self.time_format {
                1 => "%H:%M",
                2 => "%-I:%M %p",
                3 => "%-H:%M:%S",
                _ => "%-H:%M",
            })
            .to_string()
    }

    pub fn emote_scale(&self) -> f32 {
        match self.emote_size {
            0 => 20.0 / 28.0,
            2 => 36.0 / 28.0,
            _ => 1.0,
        }
    }
}

/// Applies the patterns to one piece of text. Returns the new text and whether to drop the line.
pub fn apply_patterns(s: &Settings, text: &str) -> (String, bool) {
    // One current ruleset per consumer. Editing or reordering rules invalidates it immediately.
    #[derive(Default)]
    struct Compiled {
        patterns: Vec<Pattern>,
        matchers: Vec<Option<Regex>>,
    }
    thread_local! {
        static RULES: std::cell::RefCell<Compiled> = std::cell::RefCell::default();
    }
    RULES.with_borrow_mut(|rules| {
        if rules.patterns != s.patterns {
            rules.patterns.clone_from(&s.patterns);
            rules.matchers = s.patterns.iter().map(Pattern::compile).collect();
        }
        let mut out = text.to_string();
        for (p, re) in s.patterns.iter().zip(&rules.matchers) {
            let Some(re) = re else { continue };
            if !re.is_match(&out) {
                continue;
            }
            if p.block {
                return (out, true);
            }
            out = re.replace_all(&out, p.replacement.as_str()).into_owned();
        }
        (out, false)
    })
}

fn cell() -> &'static RwLock<Arc<Settings>> {
    static CELL: OnceLock<RwLock<Arc<Settings>>> = OnceLock::new();
    CELL.get_or_init(|| RwLock::new(Arc::new(Settings::default())))
}

pub fn get() -> Arc<Settings> {
    cell().read().map(|g| g.clone()).unwrap_or_default()
}

pub fn set(s: Settings) {
    if let Ok(mut g) = cell().write() {
        *g = Arc::new(s);
    }
}

pub fn load(json: &str) {
    if let Ok(s) = serde_json::from_str::<Settings>(json) {
        set(s);
    }
}

pub fn to_json() -> String {
    serde_json::to_string(&*get()).unwrap_or_default()
}

/// A Twitch channel's login from what someone typed: "Haruxee", "#haruxee", "@haruxee" or a
/// twitch.tv link. None when it can't be a Twitch login (up to 25 letters, digits or _).
pub fn channel_login(input: &str) -> Option<String> {
    let mut t = input.trim();
    for prefix in ["https://", "http://", "www.", "m.", "twitch.tv/"] {
        t = t.strip_prefix(prefix).unwrap_or(t);
    }
    let t = t.trim_start_matches(['#', '@']).split(['/', '?', '#']).next().unwrap_or("").to_lowercase();
    let ok = (1..=25).contains(&t.len()) && t.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && !t.starts_with('_');
    ok.then_some(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_names_from_what_people_type() {
        assert_eq!(channel_login("  Haruxee "), Some("haruxee".into()));
        assert_eq!(channel_login("#xqc"), Some("xqc".into()));
        assert_eq!(channel_login("@Some_One"), Some("some_one".into()));
        assert_eq!(channel_login("https://www.twitch.tv/Shroud/videos"), Some("shroud".into()));
        assert_eq!(channel_login("twitch.tv/pokimane?x=1"), Some("pokimane".into()));
        assert_eq!(channel_login(""), None);
        assert_eq!(channel_login("two words"), None);
        assert_eq!(channel_login("emoji😀"), None);
        assert_eq!(channel_login(&"a".repeat(26)), None);
    }

    #[test]
    fn older_settings_load_with_no_channel_list() {
        let s: Settings = serde_json::from_str(r#"{"timestamps":false}"#).unwrap_or_default();
        assert!(!s.timestamps);
        assert_eq!(s.channels, None);
        assert!(s.unread_dots);
    }

    #[test]
    fn plain_patterns_ignore_case_and_replace() {
        let mut s = Settings::default();
        s.patterns.push(Pattern { pattern: "spoiler".into(), block: false, replacement: "[hidden]".into(), ..Pattern::default() });
        let (t, drop) = apply_patterns(&s, "no SPOILER please");
        assert_eq!(t, "no [hidden] please");
        assert!(!drop);
    }

    #[test]
    fn block_patterns_drop_the_line() {
        let mut s = Settings::default();
        s.patterns.push(Pattern { pattern: r"^!\w+".into(), regex: true, ..Pattern::default() });
        assert!(apply_patterns(&s, "!lurk now").1);
        assert!(!apply_patterns(&s, "hello !lurk").1);
    }

    #[test]
    fn twitch_polls_are_opt_in_for_new_and_existing_installs() {
        assert!(!Settings::default().show_twitch_polls);
        let mut upgraded: Settings = serde_json::from_str(r#"{"timestamps":false,"owner_channel":"twitch:42"}"#).unwrap();
        assert!(!upgraded.show_twitch_polls);
        assert!(!upgraded.timestamps);
        upgraded.show_twitch_polls = true;
        let mut saved: Settings = serde_json::from_str(&serde_json::to_string(&upgraded).unwrap()).unwrap();
        assert!(saved.show_twitch_polls);
        saved.reset_reading();
        assert!(!saved.show_twitch_polls);
        assert_eq!(saved.owner_channel, "twitch:42");
    }

    #[test]
    fn interface_default_upgrades_to_inter_and_explicit_fonts_survive() {
        for json in ["{}", r#"{"ui_font":0,"read_font":0}"#, r#"{"ui_font":1,"read_font":0}"#] {
            let s: Settings = serde_json::from_str(json).unwrap();
            assert_eq!((s.interface_font(), s.resolved_font()), (1, 1));
        }
        for (ui, read, expected) in [(0, 1, (1, 0)), (2, 0, (2, 2)), (2, 2, (2, 1)), (1, 3, (1, 2)), (3, 0, (0, 0))] {
            let s = Settings { ui_font: ui, read_font: read, ..Default::default() };
            let restored: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
            assert_eq!((restored.interface_font(), restored.resolved_font()), expected);
        }
    }

    #[test]
    fn reading_and_interface_preferences_are_independent_and_bounded() {
        let mut s = Settings { ui_font: 2, read_font: 0, ui_scale: 4, read_size: 80, leading: 90, reduce_motion: true, ..Settings::default() };
        assert_eq!(s.resolved_font(), 2);
        assert_eq!(s.scale(), 1.5);
        assert_eq!(s.reading_size(), 26.);
        assert_eq!(s.line_height(), 47.);
        assert!(!s.media_moves());
        s.motion_override = true;
        assert!(s.media_moves());
        s.read_font = 1;
        s.read_size = 7;
        assert_eq!(s.resolved_font(), 0);
        assert_eq!(s.reading_size(), 12.);
        s.reset_reading();
        assert_eq!(s.resolved_font(), 2);
        s.reset_type();
        assert_eq!(s.resolved_font(), 1);
        assert_eq!(s.scale(), 1.);
        assert!(s.reduce_motion);
    }

    #[test]
    fn owner_state_survives_reset_switch_and_restart() {
        let mut s = Settings::default();
        s.switch_owner("kick:1");
        s.block("yt:UCAb");
        s.notes.insert("sky".into(), "first".into());
        s.channels = Some(vec!["sky".into()]);
        s.send_everywhere = true;
        s.read_size = 25;
        s.reset_reading();
        assert_eq!(s.read_size, 14);
        assert_eq!(s.owner_channel, "kick:1");
        s.switch_owner("youtube:UC2");
        assert!(s.notes.is_empty() && s.blocked.is_empty() && !s.send_everywhere && s.channels.is_none());
        s.notes.insert("sky".into(), "second".into());
        let mut s: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        s.switch_owner("kick:1");
        assert!(s.is_blocked("yt:UCAb") && !s.is_blocked("yt:UCab"));
        assert_eq!(s.notes["sky"], "first");
        assert!(s.send_everywhere);
        s.switch_owner("youtube:UC2");
        assert_eq!(s.notes["sky"], "second");
    }

    #[test]
    fn blocked_users_match_any_case() {
        let mut s = Settings::default();
        s.block("@SpamBot");
        assert!(s.is_blocked("spambot"));
        s.unblock("SPAMBOT");
        assert!(!s.is_blocked("spambot"));
    }

    #[test]
    fn layout_cache_ignores_navigation_and_delivery_defaults() {
        let initial = Settings::default();
        let mut changed = initial.clone();
        changed.channels = Some(vec!["maple".into()]);
        changed.active_channel = "maple".into();
        changed.send_everywhere = !initial.send_everywhere;
        assert!(initial.same_layout(&changed));
        changed.density = 0;
        assert!(!initial.same_layout(&changed));
    }

    #[test]
    fn new_installs_only_broadcast_when_requested() {
        assert!(!Settings::default().send_everywhere);
        let saved: Settings = serde_json::from_str(r#"{"send_everywhere":true}"#).unwrap();
        assert!(saved.send_everywhere);
    }

    #[test]
    fn compiled_rules_follow_edits_and_case_changes() {
        let mut settings = Settings { patterns: vec![Pattern { pattern: "maps".into(), ..Default::default() }], ..Default::default() };
        assert!(apply_patterns(&settings, "Maps").1);
        settings.patterns[0].case_sensitive = true;
        assert!(!apply_patterns(&settings, "Maps").1);
        settings.patterns[0].pattern = "Maps".into();
        assert!(apply_patterns(&settings, "Maps").1);
    }
}
