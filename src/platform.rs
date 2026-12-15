//! Which service a chat, a chatter or a message comes from. Twitch names stay as they always
//! were; Kick and YouTube ones carry a prefix, so one string says both where and who:
//!
//! - a Kick channel is `kick:<slug>` and a Kick chatter `kick:<username>`, lowercase
//! - a YouTube channel is `yt:@<handle>`, `yt:<channel id>` or `yt:v:<video id>`, and a YouTube
//!   chatter `yt:<channel id>`, its case kept since YouTube's ids are case sensitive
//!
//! Message ids carry the same prefix, so a reply or a delete finds its way back.

use crate::emotes::Badge;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Platform {
    Twitch,
    Kick,
    YouTube,
}

pub const KICK: &str = "kick:";
pub const YT: &str = "yt:";

impl Platform {
    /// The service a chat, chatter or message id belongs to, by its prefix.
    pub fn of(key: &str) -> Platform {
        if key.starts_with(KICK) {
            Platform::Kick
        } else if key.starts_with(YT) {
            Platform::YouTube
        } else {
            Platform::Twitch
        }
    }

    pub fn service(self) -> &'static str {
        match self {
            Self::Kick => "kick",
            Self::Twitch => "twitch",
            Self::YouTube => "youtube",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Platform::Twitch => "Twitch",
            Platform::Kick => "Kick",
            Platform::YouTube => "YouTube",
        }
    }

    /// The small square that marks a line, tab or card with its service.
    pub fn mark(self) -> Badge {
        let (icon, title) = match self {
            Platform::Twitch => ("p-twitch", "Twitch"),
            Platform::Kick => ("p-kick", "Kick"),
            Platform::YouTube => ("p-yt", "YouTube"),
        };
        mark(icon, title, "platform", self.hue())
    }

    /// The service's own colour for its mark.
    pub fn hue(self) -> &'static str {
        match self {
            Platform::Twitch => "twitch",
            Platform::Kick => "kick",
            Platform::YouTube => "youtube",
        }
    }
}

/// A badge drawn from the app's own icons instead of a picture: `mark:<icon>:<hue>`.
pub fn mark(icon: &str, title: &str, set: &str, hue: &str) -> Badge {
    Badge { set: set.into(), src: format!("mark:{icon}:{hue}"), srcset: String::new(), title: title.into(), version: String::new(), months: None }
}

/// The icon and hue of a mark badge, when `src` is one.
pub fn parse_mark(src: &str) -> Option<(&str, &str)> {
    src.strip_prefix("mark:")?.split_once(':')
}

/// The part after the prefix: a Kick slug, a YouTube handle or id, or a Twitch login as is.
pub fn bare(key: &str) -> &str {
    key.strip_prefix(KICK).or_else(|| key.strip_prefix(YT)).unwrap_or(key)
}

fn kick_slug(s: &str) -> Option<String> {
    let s = s.trim().trim_start_matches('@').to_lowercase();
    let ok = (1..=40).contains(&s.len()) && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    ok.then_some(s)
}

fn yt_handle(s: &str) -> Option<String> {
    let s = s.trim().trim_start_matches('@');
    let ok = (3..=30).contains(&s.len()) && s.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'));
    ok.then(|| format!("@{}", s.to_lowercase()))
}

fn yt_channel_id(s: &str) -> Option<String> {
    let ok = s.len() == 24 && s.starts_with("UC") && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    ok.then(|| s.to_string())
}

fn yt_video_id(s: &str) -> Option<String> {
    let ok = s.len() == 11 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    ok.then(|| format!("v:{s}"))
}

/// A YouTube chat from what follows `yt:`: `@handle`, a channel id or `v:<video id>`.
fn yt_key(rest: &str) -> Option<String> {
    let rest = rest.trim();
    let inner = if let Some(v) = rest.strip_prefix("v:") {
        yt_video_id(v)
    } else if rest.starts_with('@') {
        yt_handle(rest)
    } else {
        yt_channel_id(rest).or_else(|| yt_handle(rest))
    }?;
    Some(format!("{YT}{inner}"))
}

/// The chat someone means by what they typed: a Twitch name or link, a Kick link, a YouTube
/// link, handle or video, or a saved `kick:` or `yt:` key. None when it is none of those.
pub fn room_key(input: &str) -> Option<String> {
    let t = input.trim();
    if let Some(rest) = t.strip_prefix(KICK) {
        return kick_slug(rest).map(|s| format!("{KICK}{s}"));
    }
    if let Some(rest) = t.strip_prefix(YT) {
        return yt_key(rest);
    }
    let mut url = t;
    for prefix in ["https://", "http://", "www.", "m."] {
        url = url.strip_prefix(prefix).unwrap_or(url);
    }
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("kick.com/") {
        let slug = url["kick.com/".len()..].split(['/', '?', '#']).next().unwrap_or("");
        return kick_slug(slug).map(|s| format!("{KICK}{s}"));
    }
    if lower.starts_with("youtu.be/") {
        let id = url["youtu.be/".len()..].split(['/', '?', '#']).next().unwrap_or("");
        return yt_video_id(id).map(|v| format!("{YT}{v}"));
    }
    if lower.starts_with("youtube.com/") || lower.starts_with("music.youtube.com/") {
        let path = &url[url.find('/').map_or(url.len(), |i| i + 1)..];
        let (path, query) = path.split_once('?').unwrap_or((path, ""));
        let mut segs = path.split('/').filter(|s| !s.is_empty());
        return match segs.next() {
            Some("watch") => {
                query.split('&').find_map(|kv| kv.strip_prefix("v=")).and_then(|v| yt_video_id(v.split('#').next().unwrap_or(""))).map(|v| format!("{YT}{v}"))
            }
            Some("live") => segs.next().and_then(yt_video_id).map(|v| format!("{YT}{v}")),
            Some("channel") => segs.next().and_then(yt_channel_id).map(|c| format!("{YT}{c}")),
            Some(h) if h.starts_with('@') => yt_handle(h).map(|h| format!("{YT}{h}")),
            _ => None,
        };
    }
    crate::settings::channel_login(t)
}

/// The chat's own page, for "Open on ...".
pub fn chat_url(key: &str) -> String {
    match Platform::of(key) {
        Platform::Twitch => format!("https://www.twitch.tv/{key}"),
        Platform::Kick => format!("https://kick.com/{}", bare(key)),
        Platform::YouTube => {
            let b = bare(key);
            match b.strip_prefix("v:") {
                Some(v) => format!("https://www.youtube.com/watch?v={v}"),
                None if b.starts_with('@') => format!("https://www.youtube.com/{b}"),
                None => format!("https://www.youtube.com/channel/{b}"),
            }
        }
    }
}

/// A chatter's own page, from their login.
pub fn user_url(login: &str) -> String {
    match Platform::of(login) {
        Platform::Twitch => format!("https://www.twitch.tv/{login}"),
        Platform::Kick => format!("https://kick.com/{}", bare(login)),
        Platform::YouTube => format!("https://www.youtube.com/channel/{}", bare(login)),
    }
}

/// A short name for a chat before it has its own: the slug or handle without the prefix.
pub fn label(key: &str) -> String {
    match Platform::of(key) {
        Platform::Twitch => key.to_string(),
        Platform::Kick => bare(key).to_string(),
        Platform::YouTube => {
            let b = bare(key);
            if b.starts_with("v:") {
                "YouTube stream".into()
            } else {
                b.to_string()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_from_what_people_type() {
        assert_eq!(room_key("Haruxee"), Some("haruxee".into()));
        assert_eq!(room_key("https://www.twitch.tv/Shroud"), Some("shroud".into()));
        assert_eq!(room_key("https://kick.com/Some-One"), Some("kick:some-one".into()));
        assert_eq!(room_key("kick.com/xqc?x=1"), Some("kick:xqc".into()));
        assert_eq!(room_key("kick:Trainwreck"), Some("kick:trainwreck".into()));
        assert_eq!(room_key("https://www.youtube.com/@LofiGirl/live"), Some("yt:@lofigirl".into()));
        assert_eq!(room_key("youtube.com/channel/UCSJ4gkVC6NrvII8umztf0Ow"), Some("yt:UCSJ4gkVC6NrvII8umztf0Ow".into()));
        assert_eq!(room_key("https://www.youtube.com/watch?v=jfKfPfyJRdk&t=3"), Some("yt:v:jfKfPfyJRdk".into()));
        assert_eq!(room_key("https://youtu.be/jfKfPfyJRdk"), Some("yt:v:jfKfPfyJRdk".into()));
        assert_eq!(room_key("youtube.com/live/jfKfPfyJRdk?si=x"), Some("yt:v:jfKfPfyJRdk".into()));
        assert_eq!(room_key("yt:@Someone"), Some("yt:@someone".into()));
        assert_eq!(room_key("yt:v:jfKfPfyJRdk"), Some("yt:v:jfKfPfyJRdk".into()));
        assert_eq!(room_key("yt:v:short"), None);
        assert_eq!(room_key("youtube.com/feed/trending"), None);
        assert_eq!(room_key("kick.com/"), None);
        assert_eq!(room_key("two words"), None);
    }

    #[test]
    fn prefixes_say_where() {
        assert_eq!(Platform::of("haruxee"), Platform::Twitch);
        assert_eq!(Platform::of("kick:xqc"), Platform::Kick);
        assert_eq!(Platform::of("yt:UCabc"), Platform::YouTube);
        assert_eq!(bare("yt:@x"), "@x");
        assert_eq!(chat_url("kick:xqc"), "https://kick.com/xqc");
        assert_eq!(chat_url("yt:v:jfKfPfyJRdk"), "https://www.youtube.com/watch?v=jfKfPfyJRdk");
        assert_eq!(chat_url("yt:@lofigirl"), "https://www.youtube.com/@lofigirl");
        assert_eq!(user_url("yt:UCSJ4gkVC6NrvII8umztf0Ow"), "https://www.youtube.com/channel/UCSJ4gkVC6NrvII8umztf0Ow");
        assert_eq!(parse_mark("mark:p-kick:kick"), Some(("p-kick", "kick")));
        assert_eq!(parse_mark("https://x"), None);
    }
}
