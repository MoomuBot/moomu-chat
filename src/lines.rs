//! Turns IRC messages into the lines the window draws: names with readable colors, badges,
//! and message text split into words, emotes (with zero width ones stacked), links and mentions.

use crate::emotes::{twitch_emote, Badge, Emote};
use crate::irc::Message;
use serde::Serialize;
use std::collections::HashMap;

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "t", rename_all = "camelCase")]
pub enum Part {
    Text {
        v: String,
    },
    #[serde(rename_all = "camelCase")]
    Emote {
        code: String,
        e: Emote,
        layers: Vec<Layer>,
    },
    Link {
        v: String,
        url: String,
    },
    Mention {
        v: String,
        login: String,
    },
    /// A GIF from Twitch's GIF keyboard (Tier 2 and 3 subscribers), by the URL Twitch sends.
    /// `title` is the text Twitch puts in the message for it, without the brackets.
    Gif {
        title: String,
        url: String,
    },
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Layer {
    pub code: String,
    pub e: Emote,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Reply {
    pub id: String,
    pub name: String,
    pub body: String,
    /// The login of the person it answers, lowercase.
    pub login: String,
}

/// One change to the chat list, in order.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ChatEvent {
    #[serde(rename_all = "camelCase")]
    Msg {
        id: String,
        login: String,
        name: String,
        color: String,
        badges: Vec<Badge>,
        parts: Vec<Part>,
        action: bool,
        /// Mentions the signed-in person.
        hl: bool,
        /// Answers one of the signed-in person's messages.
        reply_me: bool,
        first: bool,
        reply: Option<Reply>,
        /// Milliseconds since 1970, when Twitch received it.
        ts: u64,
        /// From the history loaded on open.
        old: bool,
        /// Shared Chat: the channel it was sent in, when that is not this one.
        source: Option<String>,
        /// Shared Chat: the id of the channel it was sent in, this one included. None outside
        /// Shared Chat.
        #[serde(skip)]
        origin: Option<String>,
        /// A paid Hype Chat, like "$5.00".
        paid: Option<String>,
    },
    /// Subs, gifts, raids and other channel events, with the viewer's message if any.
    #[serde(rename_all = "camelCase")]
    Event {
        id: String,
        login: String,
        head: String,
        name: String,
        color: String,
        badges: Vec<Badge>,
        parts: Vec<Part>,
        old: bool,
        /// An announcement's hue: "blue", "moss", "sun" or "lilac".
        accent: Option<String>,
        /// What happened, for the row's icon: "sub", "gift", "prime", "raid", "announcement",
        /// "bits", "redemption" or "other".
        #[serde(rename = "eventKind")]
        kind: String,
        /// A number worth showing on the right, like a gift count or raiders.
        amount: Option<String>,
    },
    Sys {
        text: String,
    },
    Divider {
        text: String,
    },
    Deleted {
        id: String,
    },
    UserCleared {
        login: String,
    },
    Cleared,
    /// Twitch's low trust status for a chatter: "active_monitoring", "restricted" or "none".
    Suspicious {
        login: String,
        status: String,
    },
    /// The channel went live: "first message this stream" starts over.
    StreamStart,
}

const DEFAULT_COLORS: &[&str] = &[
    "#ff4a4a", "#5b8cff", "#3fcf5e", "#e05a3a", "#ff7f50", "#9acd32", "#ff6a3d", "#2e8b57", "#daa520", "#d2691e", "#5f9ea0", "#1e90ff", "#ff69b4", "#a879ff",
    "#00ff7f",
];

/// The person's Twitch colour, or a steady default from their login when they have none.
/// The window lifts it for contrast when it paints, since that depends on the theme.
pub fn name_color(hex: &str, login: &str) -> String {
    if hex.len() == 7 && hex.starts_with('#') && u32::from_str_radix(&hex[1..], 16).is_ok() {
        return hex.to_ascii_lowercase();
    }
    let h = login.chars().fold(7u32, |a, c| a.wrapping_mul(31).wrapping_add(c as u32));
    DEFAULT_COLORS[h as usize % DEFAULT_COLORS.len()].to_string()
}

fn is_link(w: &str) -> bool {
    let rest = w.strip_prefix("https://").or_else(|| w.strip_prefix("http://")).unwrap_or(w);
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = host.split_once(':').filter(|(_, port)| !port.is_empty() && port.chars().all(|c| c.is_ascii_digit())).map_or(host, |(h, _)| h);
    let labels: Vec<&str> = host.split('.').collect();
    w.len() > 3
        && labels.len() >= 2
        && labels.iter().all(|l| !l.is_empty() && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
        && labels.last().is_some_and(|t| t.len() >= 2 && t.chars().all(|c| c.is_ascii_alphabetic()))
}

/// True if `text` names `login` as a whole word, with or without @.
pub fn mentions(text: &str, login: &str) -> bool {
    if login.is_empty() {
        return false;
    }
    let lower = text.to_lowercase();
    let word = |c: char| c.is_alphanumeric() || c == '_';
    lower.match_indices(login).any(|(i, _)| {
        let before = lower[..i].chars().next_back();
        let after = lower[i + login.len()..].chars().next();
        !before.is_some_and(word) && !after.is_some_and(word)
    })
}

enum Token {
    Word(String),
    Twitch { code: String, id: String },
    Gif { title: String, url: String },
}

/// Where Twitch's `gifs` tag puts its GIFs: `start-end|id|url`, comma separated, positions in
/// code points like the `emotes` tag. A URL may hold commas of its own, so an entry only starts
/// where a piece opens with `start-end|`. Only https URLs are kept, used exactly as sent.
pub fn gif_ranges(tag: &str) -> Vec<(usize, usize, String)> {
    let mut entries: Vec<String> = Vec::new();
    for piece in tag.split(',') {
        let opens = piece.split_once('|').is_some_and(|(pos, _)| {
            pos.split_once('-').is_some_and(|(a, b)| !a.is_empty() && !b.is_empty() && a.bytes().chain(b.bytes()).all(|c| c.is_ascii_digit()))
        });
        match entries.last_mut() {
            Some(last) if !opens => {
                last.push(',');
                last.push_str(piece);
            }
            _ if opens => entries.push(piece.to_string()),
            _ => {}
        }
    }
    entries
        .iter()
        .filter_map(|e| {
            let mut it = e.splitn(3, '|');
            let (pos, _id, url) = (it.next()?, it.next()?, it.next()?);
            let (a, b) = pos.split_once('-')?;
            let (a, b) = (a.parse::<usize>().ok()?, b.parse::<usize>().ok()?);
            (a <= b && url.starts_with("https://") && !url.chars().any(char::is_whitespace)).then(|| (a, b, url.to_string()))
        })
        .collect()
}

/// The title Twitch writes for a GIF, like "Yes GIF by Someone", from "[Yes GIF by Someone]".
fn gif_title(s: &str) -> String {
    let t = s.trim();
    t.strip_prefix('[').and_then(|t| t.strip_suffix(']')).unwrap_or(t).trim().to_string()
}

/// Message text into parts. Twitch emotes come by position (in code points) from the
/// `emotes` tag; everything else by word. Runs of spaces collapse, as they do on Twitch.
pub fn parts(text: &str, emote_tag: &str, third_party: &HashMap<String, Emote>, skip_words: usize) -> Vec<Part> {
    parts_with_gifs(text, emote_tag, "", third_party, skip_words)
}

/// [`parts`], with the GIFs from Twitch's `gifs` tag in place of their bracketed titles.
pub fn parts_with_gifs(text: &str, emote_tag: &str, gif_tag: &str, third_party: &HashMap<String, Emote>, skip_words: usize) -> Vec<Part> {
    let chars: Vec<char> = text.chars().collect();
    let mut gifs = gif_ranges(gif_tag);
    // Positions past the end: the message is the GIF's title alone, so take all of it.
    if gifs.iter().any(|g| g.1 >= chars.len()) {
        gifs = gifs.into_iter().take(1).map(|(_, _, url)| (0, chars.len().saturating_sub(1), url)).filter(|_| !chars.is_empty()).collect();
    }
    let mut ranges: Vec<(usize, usize, Result<&str, String>)> = gifs.into_iter().map(|(a, b, url)| (a, b, Err(url))).collect();
    for part in emote_tag.split('/').filter(|p| !p.is_empty()) {
        let Some((id, positions)) = part.split_once(':') else {
            continue;
        };
        for r in positions.split(',') {
            if let Some((a, b)) = r.split_once('-') {
                if let (Ok(a), Ok(b)) = (a.parse::<usize>(), b.parse::<usize>()) {
                    if a <= b && b < chars.len() {
                        ranges.push((a, b, Ok(id)));
                    }
                }
            }
        }
    }
    ranges.sort_by_key(|r| r.0);

    let mut tokens = Vec::new();
    let words = |s: String, tokens: &mut Vec<Token>| {
        tokens.extend(s.split(' ').filter(|w| !w.is_empty()).map(|w| Token::Word(w.to_string())));
    };
    let mut i = 0;
    for (a, b, what) in ranges {
        if a < i {
            continue;
        }
        words(chars[i..a].iter().collect(), &mut tokens);
        let code: String = chars[a..=b].iter().collect();
        tokens.push(match what {
            Ok(id) => Token::Twitch { code, id: id.to_string() },
            Err(url) => Token::Gif { title: gif_title(&code), url },
        });
        i = b + 1;
    }
    words(chars[i..].iter().collect(), &mut tokens);

    let mut out: Vec<Part> = Vec::new();
    let mut text_run = String::new();
    let mut first = true;
    let mut last_was_emote = false;
    for tok in tokens.into_iter().skip(skip_words) {
        let (code, emote) = match tok {
            Token::Gif { title, url } => {
                if !text_run.trim().is_empty() {
                    out.push(Part::Text { v: std::mem::take(&mut text_run) });
                }
                text_run.clear();
                out.push(Part::Gif { title, url });
                first = true;
                last_was_emote = false;
                continue;
            }
            Token::Twitch { code, id } => (code, Some(twitch_emote(&id))),
            Token::Word(w) => {
                let e = third_party.get(&w).cloned();
                (w, e)
            }
        };
        if let Some(e) = emote {
            if e.zw && last_was_emote {
                if let Some(Part::Emote { layers, .. }) = out.last_mut() {
                    layers.push(Layer { code, e });
                    continue;
                }
            }
            if !first {
                text_run.push(' ');
            }
            if !text_run.is_empty() {
                out.push(Part::Text { v: std::mem::take(&mut text_run) });
            }
            out.push(Part::Emote { code, e, layers: Vec::new() });
            first = false;
            last_was_emote = true;
            continue;
        }
        if !first {
            text_run.push(' ');
        }
        first = false;
        last_was_emote = false;
        let special = if is_link(&code) {
            let url = if code.starts_with("http://") || code.starts_with("https://") { code.clone() } else { format!("https://{code}") };
            Some(Part::Link { v: code.clone(), url })
        } else if code.len() > 1 && code.starts_with('@') {
            let login: String = code[1..].chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect::<String>().to_lowercase();
            Some(Part::Mention { v: code.clone(), login })
        } else {
            None
        };
        match special {
            Some(p) => {
                if !text_run.is_empty() {
                    out.push(Part::Text { v: std::mem::take(&mut text_run) });
                }
                out.push(p);
            }
            None => text_run.push_str(&code),
        }
    }
    if !text_run.is_empty() {
        out.push(Part::Text { v: text_run });
    }
    out
}

/// The badges in a `badges` tag, with the months from `badge-info` on the subscriber and
/// founder badges.
pub fn badges(tag: &str, info: &str, all: &HashMap<String, Badge>) -> Vec<Badge> {
    let months = info.split(',').find_map(|i| {
        let (set, n) = i.split_once('/')?;
        (set == "subscriber" || set == "founder").then(|| n.parse::<u32>().ok()).flatten()
    });
    tag.split(',')
        .filter_map(|b| find_badge(all, b).cloned())
        .map(|mut b| {
            if b.set == "subscriber" || b.set == "founder" {
                b.months = months;
            }
            b
        })
        .collect()
}

/// The badge for "set/version". Twitch sends a subscriber or Bits badge version the channel may
/// have no picture for (a channel that only made some of its sub badges, or Tier 2 and 3 ones
/// it never made); Twitch's own chat then shows the nearest one below it, and so does this: the
/// same tier first, then Tier 1.
pub fn find_badge<'a>(all: &'a HashMap<String, Badge>, key: &str) -> Option<&'a Badge> {
    if let Some(b) = all.get(key) {
        return Some(b);
    }
    let (set, ver) = key.split_once('/')?;
    if set != "subscriber" && set != "bits" {
        return None;
    }
    let v: u32 = ver.parse().ok()?;
    let below = |band: u32, top: u32| {
        all.values()
            .filter(|b| b.set == set)
            .filter_map(|b| b.version.parse::<u32>().ok().map(|n| (n, b)))
            .filter(|(n, _)| *n <= top && (set == "bits" || n / 1000 == band))
            .max_by_key(|(n, _)| *n)
            .map(|(_, b)| b)
    };
    let tier = v / 1000;
    below(tier, v).or_else(|| (set == "subscriber" && tier > 0).then(|| below(0, v % 1000)).flatten())
}

/// A PRIVMSG as a chat line.
pub fn message(m: &Message, old: bool, me: &str, emotes: &HashMap<String, Emote>, all_badges: &HashMap<String, Badge>) -> ChatEvent {
    let login = m.nick().to_string();
    let mut text = m.text();
    let mut action = false;
    if let Some(inner) = text.strip_prefix("\u{1}ACTION ").and_then(|t| t.strip_suffix('\u{1}')) {
        text = inner;
        action = true;
    }
    let name = if m.tag("display-name").is_empty() { login.clone() } else { m.tag("display-name").to_string() };
    let mut skip = 0;
    let reply = if m.tag("reply-parent-display-name").is_empty() {
        None
    } else {
        // Twitch starts a reply with "@name"; the reply line already says who it answers.
        let parent = m.tag("reply-parent-user-login").to_lowercase();
        if !parent.is_empty() && text.to_lowercase().starts_with(&format!("@{parent} ")) {
            skip = 1;
        }
        Some(Reply {
            id: m.tag("reply-parent-msg-id").to_owned(),
            name: m.tag("reply-parent-display-name").to_string(),
            body: m.tag("reply-parent-msg-body").to_string(),
            login: parent,
        })
    };
    let reply_me = !me.is_empty() && login != me && reply.as_ref().is_some_and(|r| r.login == me);
    ChatEvent::Msg {
        id: m.tag("id").to_string(),
        color: name_color(m.tag("color"), &login),
        badges: badges(m.tag("badges"), m.tag("badge-info"), all_badges),
        parts: parts_with_gifs(text, m.tag("emotes"), m.tag("gifs"), emotes, skip),
        hl: login != me && mentions(text, me),
        reply_me,
        first: m.tag("first-msg") == "1",
        ts: m.tag("tmi-sent-ts").parse().unwrap_or(0),
        login,
        name,
        action,
        reply,
        old,
        source: Some(m.tag("source-room-id")).filter(|s| !s.is_empty() && *s != m.tag("room-id")).map(str::to_string),
        origin: Some(m.tag("source-room-id")).filter(|s| !s.is_empty()).map(str::to_string),
        paid: paid(m),
    }
}

/// Hype Chat amount, written the way people read money.
fn paid(m: &Message) -> Option<String> {
    let amount: u64 = m.tag("pinned-chat-paid-amount").parse().ok()?;
    let exp: u32 = m.tag("pinned-chat-paid-exponent").parse().unwrap_or(2);
    let cur = m.tag("pinned-chat-paid-currency");
    let value = amount as f64 / 10f64.powi(exp as i32);
    let sym = match cur {
        "USD" | "CAD" | "AUD" => "$",
        "EUR" => "€",
        "GBP" => "£",
        _ => "",
    };
    Some(if sym.is_empty() { format!("{value:.*} {cur}", exp as usize) } else { format!("{sym}{value:.*}", exp as usize) })
}

/// Twitch's announcement colours, as Moomu's hues. Primary is the channel's own, so blue.
fn announcement_accent(color: &str) -> String {
    match color {
        "GREEN" => "moss",
        "ORANGE" => "sun",
        "PURPLE" => "lilac",
        _ => "blue",
    }
    .to_string()
}

/// What a USERNOTICE is, for its icon.
fn event_kind(m: &Message) -> &'static str {
    let id = if m.tag("msg-id") == "sharedchatnotice" { m.tag("source-msg-id") } else { m.tag("msg-id") };
    match id {
        "announcement" => "announcement",
        "raid" => "raid",
        "sub" | "resub" if m.tag("msg-param-sub-plan") == "Prime" => "prime",
        "sub" | "resub" | "extendsub" => "sub",
        "subgift"
        | "submysterygift"
        | "anonsubgift"
        | "anonsubmysterygift"
        | "giftpaidupgrade"
        | "anongiftpaidupgrade"
        | "communitypayforward"
        | "standardpayforward" => "gift",
        "primepaidupgrade" => "prime",
        "bitsbadgetier" => "bits",
        _ => "other",
    }
}

/// The number that goes on the right of an activity row, if any.
fn event_amount(m: &Message, kind: &str) -> Option<String> {
    let n = |tag: &str| m.tag(tag).parse::<u64>().ok().filter(|n| *n > 0);
    match kind {
        "raid" => n("msg-param-viewerCount").map(thousands),
        "gift" => n("msg-param-mass-gift-count").map(|c| format!("x{c}")),
        "sub" | "prime" => n("msg-param-cumulative-months").filter(|m| *m > 1).map(|m| format!("{m} mo")),
        "bits" => n("msg-param-threshold").map(thousands),
        _ => None,
    }
}

/// A USERNOTICE (sub, resub, gift, raid, announcement) as an event card.
pub fn event(m: &Message, old: bool, emotes: &HashMap<String, Emote>, all_badges: &HashMap<String, Badge>) -> ChatEvent {
    let login = m.tag("login").to_string();
    let text = if m.params.len() > 1 { m.text() } else { "" };
    let kind = event_kind(m);
    let announcement = kind == "announcement";
    let head = if announcement {
        "Announcement".to_string()
    } else if m.tag("system-msg").is_empty() {
        "Something happened in chat".into()
    } else {
        m.tag("system-msg").to_string()
    };
    ChatEvent::Event {
        id: m.tag("id").to_string(),
        accent: announcement.then(|| announcement_accent(m.tag("msg-param-color"))),
        head,
        name: if m.tag("display-name").is_empty() { login.clone() } else { m.tag("display-name").to_string() },
        color: name_color(m.tag("color"), &login),
        badges: badges(m.tag("badges"), m.tag("badge-info"), all_badges),
        parts: parts_with_gifs(text, m.tag("emotes"), m.tag("gifs"), emotes, 0),
        login,
        old,
        amount: event_amount(m, kind),
        kind: kind.to_string(),
    }
}

/// 12345 as "12,345".
pub fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub fn duration(s: u64) -> String {
    let plural = |n: u64, unit: &str| format!("{n} {unit}{}", if n == 1 { "" } else { "s" });
    match s {
        0..=59 => plural(s, "second"),
        60..=3599 => plural((s + 30) / 60, "minute"),
        3600..=86399 => plural((s + 1800) / 3600, "hour"),
        _ => plural((s + 43200) / 86400, "day"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::irc::parse;

    fn emote(by: &'static str, zw: bool) -> Emote {
        Emote { src: format!("{by}.webp"), srcset: String::new(), w: 28, h: 28, zw, by, global: false }
    }

    #[test]
    fn splits_text_emotes_links_and_mentions() {
        let mut map = HashMap::new();
        map.insert("KEKW".to_string(), emote("BetterTTV", false));
        map.insert("SoSnowy".to_string(), emote("BetterTTV", true));
        let p = parts("hi  Kappa KEKW SoSnowy see twitch.tv/x @Bob ok", "25:4-8", &map, 0);
        let kinds: Vec<String> = p
            .iter()
            .map(|p| match p {
                Part::Text { v } => format!("t:{v}"),
                Part::Emote { code, layers, .. } => format!("e:{code}+{}", layers.len()),
                Part::Link { url, .. } => format!("l:{url}"),
                Part::Mention { login, .. } => format!("m:{login}"),
                Part::Gif { title, .. } => format!("g:{title}"),
            })
            .collect();
        assert_eq!(kinds, vec!["t:hi ", "e:Kappa+0", "t: ", "e:KEKW+1", "t: see ", "l:https://twitch.tv/x", "t: ", "m:bob", "t: ok"]);
    }

    #[test]
    fn gif_tags_give_positions_and_urls() {
        let tag = "0-33|abc123|https://media.giphy.com/media/abc123/giphy.gif";
        assert_eq!(gif_ranges(tag), vec![(0, 33, "https://media.giphy.com/media/abc123/giphy.gif".to_string())]);
        // A comma inside a URL belongs to that URL, not to a new GIF.
        let tag = "0-4|a|https://x.example/a,b.gif,6-9|b|https://x.example/b.gif";
        let r = gif_ranges(tag);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].2, "https://x.example/a,b.gif");
        assert_eq!(r[1], (6, 9, "https://x.example/b.gif".to_string()));
        // Only https addresses are loaded.
        assert!(gif_ranges("0-4|a|http://x.example/a.gif").is_empty());
        assert!(gif_ranges("").is_empty());
    }

    #[test]
    fn a_gif_message_becomes_the_gif() {
        let text = "[Never Forget Beach GIF by Jan Metternich]";
        let n = text.chars().count() - 1;
        let tag = format!("0-{n}|g1|https://media.giphy.com/media/g1/giphy.gif");
        let p = parts_with_gifs(text, "", &tag, &HashMap::new(), 0);
        assert_eq!(p.len(), 1);
        assert!(matches!(&p[0], Part::Gif { title, url } if title == "Never Forget Beach GIF by Jan Metternich" && url.ends_with("giphy.gif")));
        // Positions past the end still give the GIF, not a broken slice.
        let p = parts_with_gifs(text, "", "0-999|g1|https://media.giphy.com/media/g1/giphy.gif", &HashMap::new(), 0);
        assert!(matches!(&p[..], [Part::Gif { .. }]));
        // No tag: plain text, as before.
        assert!(matches!(&parts_with_gifs(text, "", "", &HashMap::new(), 0)[..], [Part::Text { .. }]));
    }

    #[test]
    fn badge_info_gives_subscriber_months() {
        let mut all = HashMap::new();
        for (key, set, version) in [("subscriber/2012", "subscriber", "2012"), ("moderator/1", "moderator", "1")] {
            all.insert(key.to_string(), Badge { set: set.into(), version: version.into(), ..Badge::default() });
        }
        let b = badges("moderator/1,subscriber/2012", "subscriber/14", &all);
        assert_eq!(b.len(), 2);
        assert_eq!(b[0].months, None);
        assert_eq!(b[1].months, Some(14));
        assert_eq!(b[1].tier(), Some(2));
        assert_eq!(b[0].tier(), None);
    }

    #[test]
    fn missing_badge_versions_fall_back() {
        let mut all = HashMap::new();
        for (set, version) in
            [("subscriber", "0"), ("subscriber", "3"), ("subscriber", "12"), ("subscriber", "2006"), ("bits", "1"), ("bits", "1000"), ("vip", "1")]
        {
            all.insert(format!("{set}/{version}"), Badge { set: set.into(), version: version.into(), ..Badge::default() });
        }
        let v = |k: &str| find_badge(&all, k).map(|b| b.version.clone());
        assert_eq!(v("subscriber/12").as_deref(), Some("12"));
        assert_eq!(v("subscriber/9").as_deref(), Some("3"));
        assert_eq!(v("subscriber/2024").as_deref(), Some("2006"));
        assert_eq!(v("subscriber/2003").as_deref(), Some("3"));
        assert_eq!(v("subscriber/3009").as_deref(), Some("3"));
        assert_eq!(v("bits/5000").as_deref(), Some("1000"));
        assert_eq!(v("vip/2"), None);
        assert_eq!(v("moderator/1"), None);
        assert_eq!(v("subscriber/x"), None);
    }

    #[test]
    fn emote_positions_count_code_points() {
        let p = parts("😀 Kappa", "25:2-6", &HashMap::new(), 0);
        assert!(matches!(&p[1], Part::Emote { code, .. } if code == "Kappa"));
    }

    #[test]
    fn replies_drop_the_leading_mention() {
        let m = parse("@display-name=Viewer;reply-parent-display-name=Haruxee;reply-parent-user-login=haruxee;reply-parent-msg-body=yo;id=1 :viewer!v@v PRIVMSG #haruxee :@haruxee nice stream").unwrap();
        let ChatEvent::Msg { parts, reply, hl, reply_me, .. } = message(&m, false, "haruxee", &HashMap::new(), &HashMap::new()) else { panic!() };
        assert_eq!(parts, vec![Part::Text { v: "nice stream".into() }]);
        assert_eq!(reply.unwrap().name, "Haruxee");
        assert!(hl);
        assert!(reply_me);
        // The same reply read by someone else is neither.
        let ChatEvent::Msg { hl, reply_me, .. } = message(&m, false, "lurker", &HashMap::new(), &HashMap::new()) else { panic!() };
        assert!(!hl && !reply_me);
    }

    #[test]
    fn mentions_need_whole_words() {
        assert!(mentions("hey @Haruxee!", "haruxee"));
        assert!(!mentions("haruxeefan", "haruxee"));
    }

    #[test]
    fn dark_names_get_lifted() {
        assert_eq!(name_color("#FF4A4A", "x"), "#ff4a4a");
        assert_eq!(name_color("#0000FF", "x"), "#0000ff");
        assert_eq!(name_color("#zzzzzz", "x").len(), 7);
        assert_eq!(name_color("", "someone").len(), 7);
        assert_eq!(duration(600), "10 minutes");
        assert_eq!(duration(86400), "1 day");
    }
}
