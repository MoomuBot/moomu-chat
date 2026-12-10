//! Kick through its public API (api.kick.com/public/v1): sign-in, finding a channel, sending,
//! deleting and bans.
//!
//! Kick delivers chat only as webhooks to a web server (`chat.message.sent`), so Moomu Chat
//! can't read Kick chat by itself. Moomu (moomu.live) takes those webhooks and relays your own
//! channel's to the app; [`webhook`] turns them into chat lines.

use crate::lines::{self, ChatEvent, Part};
use crate::oauth::{Account, ApiError, Provider};
use crate::platform::{Platform, KICK};
use crate::ui_events::{Notify, Ui};
use reqwest::Method;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Kick's token service, for a sign-in saved here before Moomu kept Kick.
pub static PROVIDER: Provider = Provider {
    name: "Kick",
    token_url: "https://id.kick.com/oauth/token",
    revoke_url: Some("https://id.kick.com/oauth/revoke"),
};

const API: &str = "https://api.kick.com/public/v1";
/// Kick's limit on one chat message.
pub const MAX_LEN: usize = 500;

fn id_str(v: &Value) -> String {
    match v {
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        _ => String::new(),
    }
}

/// A Kick channel: its broadcaster's id, slug and whether it is live.
#[derive(Debug, Clone, Default)]
pub struct Channel {
    pub broadcaster_id: String,
    pub slug: String,
    pub live: bool,
}

fn channel_of(c: &Value) -> Option<Channel> {
    let id = id_str(&c["broadcaster_user_id"]);
    (!id.is_empty()).then(|| Channel {
        broadcaster_id: id,
        slug: c["slug"].as_str().unwrap_or_default().to_string(),
        live: c["stream"]["is_live"].as_bool().unwrap_or(false),
    })
}

/// A channel by slug, or the signed-in user's own with none.
pub async fn channel(acct: &Account, slug: Option<&str>) -> Result<Option<Channel>, ApiError> {
    let q: Vec<(&str, String)> = slug.map(|s| vec![("slug", s.to_string())]).unwrap_or_default();
    let v = acct.call(Method::GET, &format!("{API}/channels"), &q, None).await?;
    Ok(channel_of(&v["data"][0]))
}

/// A running Kick chat: where it sends and who it has seen.
pub struct Shared {
    pub broadcaster_id: String,
    pub own: bool,
    pub moderator: AtomicBool,
    /// Kick user ids and names by login, from lines Moomu relayed.
    pub users: Mutex<HashMap<String, (String, String)>>,
}

impl Shared {
    pub fn can_moderate(&self) -> bool {
        self.own || self.moderator.load(Ordering::Relaxed)
    }
}

pub struct Session {
    pub shared: Arc<Shared>,
}

/// Opens a Kick chat. Finds the channel, tells the window, and says why lines don't show yet.
/// `merged` joins your own Kick chat into another tab, for sending from there.
pub async fn open(notify: &Notify, acct: &Account, key: &str, route: &str, merged: bool, me_id: &str) -> Result<Session, String> {
    let slug = key.strip_prefix(KICK);
    let ch = channel(acct, slug.filter(|s| !s.is_empty())).await.map_err(|e| format!("Kick said: {e}"))?;
    let Some(ch) = ch else {
        return Err(format!("There's no Kick channel called {}.", slug.unwrap_or_default()));
    };
    let own = ch.broadcaster_id == me_id;
    let shared = Arc::new(Shared { broadcaster_id: ch.broadcaster_id.clone(), own, moderator: AtomicBool::new(own), users: Mutex::new(HashMap::new()) });
    let say = |text: &str| notify(Ui::Chat { channel: route.into(), batch: vec![ChatEvent::Sys { text: text.into() }] });
    if merged {
        say("Your Kick chat is in this tab, and messages you send here also go there. Kick lines come in through Moomu: sign in under Settings, Account, Moomu if they don't show.");
    } else {
        notify(Ui::Joined { channel: route.into(), id: ch.broadcaster_id.clone(), name: ch.slug.clone() });
        notify(Ui::Role { channel: route.into(), moderator: own, broadcaster: own });
        notify(Ui::ChatReady { channel: route.into() });
        notify(Ui::OnAir { checked: vec![route.into()], live: if ch.live { vec![route.into()] } else { Vec::new() } });
        say(if own {
            "You can send and moderate here. Kick lines come in through Moomu: sign in under Settings, Account, Moomu if they don't show."
        } else {
            "You can send here. Kick only hands chat to web servers, so Moomu Chat shows lines from your own Kick channel only."
        });
    }
    Ok(Session { shared })
}

pub async fn send(acct: &Account, shared: &Shared, text: &str, reply_to: Option<&str>) -> Result<(), String> {
    if text.chars().count() > MAX_LEN {
        return Err(format!("Kick takes messages of up to {MAX_LEN} characters."));
    }
    let id: u64 = shared.broadcaster_id.parse().map_err(|_| "Kick gave this channel an odd id.".to_string())?;
    let mut body = json!({ "type": "user", "content": text, "broadcaster_user_id": id });
    if let Some(r) = reply_to.map(|r| r.strip_prefix(KICK).unwrap_or(r)).filter(|r| !r.is_empty()) {
        body["reply_to_message_id"] = r.into();
    }
    let v = acct.call(Method::POST, &format!("{API}/chat"), &[], Some(&body)).await.map_err(|e| said(&e))?;
    if v["data"]["is_sent"] == false {
        return Err("Kick didn't send that message.".into());
    }
    Ok(())
}

pub async fn delete(acct: &Account, id: &str) -> Result<(), String> {
    let id = id.strip_prefix(KICK).unwrap_or(id);
    acct.call(Method::DELETE, &format!("{API}/chat/{id}"), &[], None).await.map_err(|e| said(&e))?;
    Ok(())
}

fn user_id(shared: &Shared, login: &str) -> Result<u64, String> {
    let users = shared.users.lock().unwrap_or_else(|e| e.into_inner());
    users
        .get(login)
        .and_then(|(id, _)| id.parse().ok())
        .ok_or_else(|| format!("Moomu Chat hasn't seen {} in this Kick chat yet, so it can't tell Kick who they are.", crate::platform::bare(login)))
}

/// Times out for `seconds` (Kick counts whole minutes, a week at most), or bans when 0.
pub async fn ban(acct: &Account, shared: &Shared, login: &str, seconds: u64, reason: &str) -> Result<(), String> {
    let broadcaster: u64 = shared.broadcaster_id.parse().map_err(|_| "Kick gave this channel an odd id.".to_string())?;
    let mut body = json!({ "broadcaster_user_id": broadcaster, "user_id": user_id(shared, login)? });
    if seconds > 0 {
        body["duration"] = seconds.div_ceil(60).clamp(1, 10080).into();
    }
    if !reason.is_empty() {
        body["reason"] = reason.into();
    }
    acct.call(Method::POST, &format!("{API}/moderation/bans"), &[], Some(&body)).await.map_err(|e| said(&e))?;
    Ok(())
}

pub async fn unban(acct: &Account, shared: &Shared, login: &str) -> Result<(), String> {
    let broadcaster: u64 = shared.broadcaster_id.parse().map_err(|_| "Kick gave this channel an odd id.".to_string())?;
    let body = json!({ "broadcaster_user_id": broadcaster, "user_id": user_id(shared, login)? });
    acct.call(Method::DELETE, &format!("{API}/moderation/bans"), &[], Some(&body)).await.map_err(|e| said(&e))?;
    Ok(())
}

fn said(e: &ApiError) -> String {
    match e.status {
        403 => "Kick says this account may not do that here.".into(),
        429 => "Kick says that's too fast. Wait a moment and try again.".into(),
        _ => format!("Kick said: {e}"),
    }
}

/// A Kick emote's picture.
pub fn emote(id: &str) -> crate::emotes::Emote {
    crate::emotes::Emote {
        src: format!("https://files.kick.com/emotes/{id}/fullsize"),
        srcset: String::new(),
        w: 28,
        h: 28,
        zw: false,
        by: "Kick",
        global: false,
    }
}

/// Message text with Kick's `[emote:ID:NAME]` codes as emotes. A code that isn't one stays text.
pub fn parts(content: &str) -> Vec<Part> {
    let mut text = String::with_capacity(content.len());
    let mut found: HashMap<String, crate::emotes::Emote> = HashMap::new();
    let mut rest = content;
    while let Some(i) = rest.find("[emote:") {
        let Some(end) = rest[i..].find(']').map(|e| i + e) else { break };
        text.push_str(&rest[..i]);
        let inner = &rest[i + "[emote:".len()..end];
        match inner.split_once(':').filter(|(id, name)| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) && !name.is_empty() && !name.contains(' ')) {
            Some((id, name)) => {
                found.insert(name.to_string(), emote(id));
                text.push(' ');
                text.push_str(name);
                text.push(' ');
            }
            None => text.push_str(&rest[i..=end]),
        }
        rest = &rest[end + 1..];
    }
    text.push_str(rest);
    lines::parts(&text, "", &found, 0)
}

/// Kick's badges on a line, drawn with Kick's own icons, after the Kick mark. Types Moomu Chat
/// has no icon for are left out.
fn badges(identity: &Value) -> Vec<crate::emotes::Badge> {
    let mut out = vec![Platform::Kick.mark()];
    for b in identity["badges"].as_array().into_iter().flatten() {
        let kind = b["type"].as_str().unwrap_or_default();
        let count = b["count"].as_u64();
        let Some(src) = crate::kick_badges::key(kind, count) else { continue };
        let text = b["text"].as_str().filter(|t| !t.is_empty());
        let title = match kind {
            "broadcaster" => "Broadcaster".to_string(),
            "moderator" => "Moderator".to_string(),
            "vip" => "VIP".to_string(),
            "og" => "OG".to_string(),
            "founder" => "Founder".to_string(),
            "verified" => "Verified".to_string(),
            "staff" => "Staff".to_string(),
            "subscriber" => match count {
                Some(1) => "Subscriber, 1 month".to_string(),
                Some(n) if n > 1 => format!("Subscriber, {n} months"),
                _ => "Subscriber".to_string(),
            },
            "sub_gifter" => match count {
                Some(1) => "Sub Gifter, 1 gift".to_string(),
                Some(n) if n > 1 => format!("Sub Gifter, {n} gifts"),
                _ => "Sub Gifter".to_string(),
            },
            _ => text.unwrap_or(kind).to_string(),
        };
        let months = matches!(kind, "subscriber" | "founder").then(|| count.map(|n| n as u32)).flatten();
        out.push(crate::emotes::Badge { set: kind.to_string(), src, srcset: String::new(), title, version: String::new(), months });
    }
    out
}

/// One of Kick's webhook payloads as chat lines, with who it names. `me` is the signed-in
/// username, lowercase, for mentions.
pub fn webhook(kind: &str, v: &Value, me: &str) -> Vec<ChatEvent> {
    match kind {
        "chat.message.sent" => {
            let s = &v["sender"];
            let name = s["username"].as_str().unwrap_or_default().to_string();
            if name.is_empty() {
                return Vec::new();
            }
            let login = format!("{KICK}{}", name.to_lowercase());
            let content = v["content"].as_str().unwrap_or_default();
            let mine = !me.is_empty() && name.eq_ignore_ascii_case(me);
            let reply = v["replies_to"].get("message_id").and_then(|_| {
                let who = v["replies_to"]["sender"]["username"].as_str()?;
                Some(lines::Reply {
                    name: who.to_string(),
                    body: v["replies_to"]["content"].as_str().unwrap_or_default().to_string(),
                    login: format!("{KICK}{}", who.to_lowercase()),
                })
            });
            let reply_me = reply.as_ref().is_some_and(|r| !me.is_empty() && r.login == format!("{KICK}{me}"));
            let ts = v["created_at"]
                .as_str()
                .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
                .map_or_else(|| chrono::Utc::now().timestamp_millis(), |d| d.timestamp_millis());
            vec![ChatEvent::Msg {
                id: format!("{KICK}{}", v["message_id"].as_str().unwrap_or_default()),
                color: lines::name_color(s["identity"]["username_color"].as_str().unwrap_or_default(), &login),
                badges: badges(&s["identity"]),
                parts: parts(content),
                action: false,
                hl: !mine && !me.is_empty() && lines::mentions(content, me),
                reply_me,
                first: false,
                reply,
                ts: ts.max(0) as u64,
                old: false,
                source: None,
                origin: None,
                paid: None,
                login,
                name,
            }]
        }
        "moderation.banned" => {
            let u = &v["banned_user"];
            let Some(name) = u["username"].as_str() else { return Vec::new() };
            let text = match v["metadata"]["expires_at"].as_str() {
                Some(_) => format!("{name} was timed out."),
                None => format!("{name} was banned."),
            };
            vec![ChatEvent::UserCleared { login: format!("{KICK}{}", name.to_lowercase()) }, ChatEvent::Sys { text }]
        }
        _ => Vec::new(),
    }
}

/// Keeps who a relayed line came from, so moderation can name them to Kick.
pub fn remember(shared: &Shared, v: &Value) {
    let s = &v["sender"];
    if let (Some(name), id) = (s["username"].as_str(), id_str(&s["user_id"])) {
        if !id.is_empty() {
            shared.users.lock().unwrap_or_else(|e| e.into_inner()).insert(format!("{KICK}{}", name.to_lowercase()), (id, name.to_string()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Value {
        json!({
            "message_id": "m1",
            "replies_to": { "message_id": "m0", "content": "first!", "sender": { "user_id": 5, "username": "Haruxee" } },
            "sender": { "user_id": 987654321, "username": "Sender_Name", "identity": { "username_color": "#FF5733",
                "badges": [ { "text": "Moderator", "type": "moderator" }, { "text": "Subscriber", "type": "subscriber", "count": 3 } ] } },
            "content": "Hello [emote:4148074:HYPERCLAP] [emote:37226:KEKW] @haruxee",
            "created_at": "2025-01-14T16:08:05Z"
        })
    }

    #[test]
    fn a_relayed_message() {
        let out = webhook("chat.message.sent", &sample(), "haruxee");
        let ChatEvent::Msg { id, login, name, color, badges, parts, hl, reply_me, reply, ts, .. } = &out[0] else { panic!("not a message") };
        assert_eq!((id.as_str(), login.as_str(), name.as_str(), color.as_str()), ("kick:m1", "kick:sender_name", "Sender_Name", "#ff5733"));
        assert!(*hl && *reply_me);
        assert_eq!(reply.as_ref().map(|r| r.login.as_str()), Some("kick:haruxee"));
        assert_eq!(*ts, 1_736_870_885_000);
        let titles: Vec<&str> = badges.iter().map(|b| b.title.as_str()).collect();
        assert_eq!(titles, ["Kick", "Moderator", "Subscriber, 3 months"]);
        let srcs: Vec<&str> = badges.iter().skip(1).map(|b| b.src.as_str()).collect();
        assert_eq!(srcs, ["kick-badge:moderator", "kick-badge:subscriber"]);
        assert_eq!(badges[2].months, Some(3));
        let emotes: Vec<&str> = parts.iter().filter_map(|p| if let Part::Emote { code, .. } = p { Some(code.as_str()) } else { None }).collect();
        assert_eq!(emotes, ["HYPERCLAP", "KEKW"]);
        assert!(matches!(parts.first(), Some(Part::Text { v }) if v.trim() == "Hello"));
        assert!(matches!(parts.last(), Some(Part::Mention { login, .. }) if login == "haruxee"));
    }

    #[test]
    fn kick_badges_use_kick_icons() {
        let id = json!({ "badges": [
            { "text": "Sub Gifter", "type": "sub_gifter", "count": 60 },
            { "text": "OG", "type": "og" },
            { "text": "Level 12", "type": "level", "count": 12 },
            { "text": "Broadcaster", "type": "broadcaster" } ] });
        let b = badges(&id);
        let got: Vec<(&str, &str)> = b.iter().skip(1).map(|b| (b.src.as_str(), b.title.as_str())).collect();
        assert_eq!(got, [("kick-badge:sub_gifter-50", "Sub Gifter, 60 gifts"), ("kick-badge:og", "OG"), ("kick-badge:broadcaster", "Broadcaster")]);
        assert_eq!(b[0].set, "platform");
    }

    #[test]
    fn odd_codes_stay_text() {
        let p = parts("look [emote:abc:X] here");
        assert!(p.iter().all(|p| !matches!(p, Part::Emote { .. })));
        assert!(parts("").is_empty());
        assert!(matches!(parts("[emote:1:A]").as_slice(), [Part::Emote { .. }]));
    }

    #[test]
    fn bans_clear_the_chatter() {
        let v = json!({ "banned_user": { "username": "Troll" }, "metadata": { "expires_at": null } });
        let out = webhook("moderation.banned", &v, "");
        assert!(matches!(&out[0], ChatEvent::UserCleared { login } if login == "kick:troll"));
        assert!(matches!(&out[1], ChatEvent::Sys { text } if text == "Troll was banned."));
    }
}
