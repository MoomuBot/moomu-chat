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

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(default)]
pub struct Settings {
    // Window
    /// 0 dark, 1 light, 2 follow the system (dark when the system doesn't say)
    pub theme: u8,
    /// Stops the status line fade and the skeleton pulse.
    pub reduce_motion: bool,
    /// Install a downloaded update when Moomu Chat closes.
    pub auto_update: bool,
    // Messages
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
    // Names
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
    /// A blue edge and tint on messages that mention you.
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
    /// A dot on tabs with messages you haven't seen.
    pub unread_dots: bool,
    // Platforms
    /// Your own Kick and YouTube chats show in your Twitch tab.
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
            channels: None,
            active_channel: String::new(),
            unread_dots: true,
            merge_own: true,
            send_everywhere: true,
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
    pub fn is_blocked(&self, login: &str) -> bool {
        let l = login.to_lowercase();
        self.blocked.iter().any(|b| b.eq_ignore_ascii_case(&l))
    }

    pub fn block(&mut self, login: &str) {
        let l = login.trim().trim_start_matches('@').to_lowercase();
        if !l.is_empty() && !self.is_blocked(&l) {
            self.blocked.push(l);
        }
    }

    pub fn unblock(&mut self, login: &str) {
        self.blocked.retain(|b| !b.eq_ignore_ascii_case(login));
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
    let mut out = text.to_string();
    for p in &s.patterns {
        let Some(re) = p.compile() else { continue };
        if !re.is_match(&out) {
            continue;
        }
        if p.block {
            return (out, true);
        }
        out = re.replace_all(&out, p.replacement.as_str()).into_owned();
    }
    (out, false)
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
    fn blocked_users_match_any_case() {
        let mut s = Settings::default();
        s.block("@SpamBot");
        assert!(s.is_blocked("spambot"));
        s.unblock("SPAMBOT");
        assert!(!s.is_blocked("spambot"));
    }
}
