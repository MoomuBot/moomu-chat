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
pub static PROVIDER: Provider = Provider { name: "Kick", token_url: "https://id.kick.com/oauth/token" };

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
    slug: String,
    catalog: std::sync::RwLock<Catalog>,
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
    catalog_task: tokio::task::JoinHandle<()>,
    pub shared: Arc<Shared>,
}

#[derive(Default)]
struct Catalog {
    visible: HashMap<String, crate::emotes::Emote>,
    // Only verified native codes are serialized. Extension codes stay plain text.
    native: HashMap<String, String>,
}

fn valid_code(name: &str) -> bool {
    !name.is_empty() && name.len() <= 80 && name.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}

impl Catalog {
    fn add_native(&mut self, data: &Value, slug: &str, user_id: &str, own: bool) {
        for set in data.as_array().into_iter().flatten() {
            let global = matches!(set["id"].as_str(), Some("Global" | "Emoji"));
            if !global && (set["slug"] != slug || id_str(&set["user_id"]) != user_id) {
                continue;
            }
            for item in set["emotes"].as_array().into_iter().flatten() {
                let Some(code) = item["name"].as_str().filter(|s| valid_code(s)) else { continue };
                let id = id_str(&item["id"]);
                if id.parse::<u64>().ok().filter(|n| *n > 0).is_none() {
                    continue;
                }
                // The public list describes restrictions, not the viewer's
                // subscriptions. Only offer a locked channel set to its owner.
                if item["subscribers_only"] != false && (!own || global) {
                    continue;
                }
                if global && self.native.contains_key(code) {
                    continue;
                }
                self.native.insert(code.to_string(), format!("[emote:{id}:{code}]"));
                self.visible.insert(code.to_string(), crate::emotes::Emote { global, ..emote(&id) });
            }
        }
    }

    fn encode(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        for token in text.split_inclusive(char::is_whitespace) {
            let word = token.trim_end();
            out.push_str(self.native.get(word).map(String::as_str).unwrap_or(word));
            out.push_str(&token[word.len()..]);
        }
        out
    }
}

// The public chat picker is independent of OAuth. It must never receive a
// bearer token, and a missing or changed catalog must not break chat.
async fn public_catalog(slug: &str) -> Option<Value> {
    if !valid_code(slug) {
        return None;
    }
    let http = crate::oauth::http_client().ok()?;
    let mut response = http.get(format!("https://kick.com/emotes/{slug}")).send().await.ok()?.error_for_status().ok()?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if bytes.len() + chunk.len() > 2_000_000 {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).ok()
}

async fn load_catalog(shared: Arc<Shared>, slug: String, route: String, notify: Notify) {
    let native = async {
        if let Some(native) = public_catalog(&slug).await {
            shared.catalog.write().unwrap_or_else(|e| e.into_inner()).add_native(&native, &slug, &shared.broadcaster_id, shared.own);
            notify(Ui::EmotesChanged { channel: route.clone(), platform: Platform::Kick });
        }
    };
    let extensions = async {
        let extra = crate::emotes::external(Platform::Kick, &shared.broadcaster_id).await;
        if extra.is_empty() {
            return;
        }
        {
            let mut catalog = shared.catalog.write().unwrap_or_else(|e| e.into_inner());
            for (name, emote) in extra {
                catalog.visible.entry(name).or_insert(emote);
            }
        }
        notify(Ui::EmotesChanged { channel: route.clone(), platform: Platform::Kick });
    };
    tokio::join!(native, extensions);
}

impl Shared {
    pub async fn refresh_emotes(&self) {
        let (native, extra) = tokio::join!(public_catalog(&self.slug), crate::emotes::external(Platform::Kick, &self.broadcaster_id));
        let mut catalog = self.catalog.write().unwrap_or_else(|e| e.into_inner());
        if let Some(native) = native.filter(|v| v.is_array()) {
            catalog.visible.retain(|_, e| e.by != "Kick");
            catalog.native.clear();
            catalog.add_native(&native, &self.slug, &self.broadcaster_id, self.own);
        }
        if !extra.is_empty() {
            catalog.visible.retain(|_, e| e.by == "Kick");
            for (name, emote) in extra {
                catalog.visible.entry(name).or_insert(emote);
            }
        }
    }

    pub fn picker_emotes(&self) -> Vec<crate::backend::PickEmote> {
        self.catalog
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .visible
            .iter()
            .map(|(code, e)| crate::backend::PickEmote { code: code.clone(), e: e.clone() })
            .collect()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.catalog_task.abort();
    }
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
    let shared = Arc::new(Shared {
        slug: ch.slug.clone(),
        catalog: Default::default(),
        broadcaster_id: ch.broadcaster_id.clone(),
        own,
        moderator: AtomicBool::new(own),
        users: Mutex::new(HashMap::new()),
    });
    let say = |text: &str| notify(Ui::Chat { channel: route.into(), batch: vec![ChatEvent::Sys { text: text.into() }] });
    if !merged {
        notify(Ui::Joined { channel: route.into(), id: ch.broadcaster_id.clone(), name: ch.slug.clone() });
        notify(Ui::Role { channel: route.into(), moderator: own, broadcaster: own });
        notify(Ui::ChatReady { channel: route.into() });
        notify(Ui::OnAir { checked: vec![route.into()], live: if ch.live { vec![route.into()] } else { Vec::new() } });
        if !own {
            say("Send only. Moomu receives Kick messages for your own channel.");
        }
    }
    let catalog_task = tokio::spawn(load_catalog(shared.clone(), ch.slug, route.into(), notify.clone()));
    Ok(Session { shared, catalog_task })
}

pub async fn send(acct: &Account, shared: &Shared, text: &str, reply_to: Option<&str>) -> Result<(), String> {
    let text = shared.catalog.read().unwrap_or_else(|e| e.into_inner()).encode(text);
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
    message_parts(content, &Value::Null, None)
}

fn message_parts(content: &str, positions: &Value, shared: Option<&Shared>) -> Vec<Part> {
    let mut text = String::with_capacity(content.len());
    let mut found: HashMap<String, crate::emotes::Emote> = HashMap::new();
    // Positions in Kick webhooks are inclusive Unicode character offsets. Resolve
    // them before expanding bracketed codes, which change the string length.
    let chars: Vec<_> = content.chars().collect();
    for item in positions.as_array().into_iter().flatten() {
        let id = id_str(&item["emote_id"]);
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        for p in item["positions"].as_array().into_iter().flatten() {
            let (Some(start), Some(end)) = (p["s"].as_u64(), p["e"].as_u64()) else { continue };
            if start <= end && end < chars.len() as u64 {
                let code: String = chars[start as usize..=end as usize].iter().collect();
                if valid_code(&code) {
                    found.insert(code, emote(&id));
                }
            }
        }
    }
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
    if let Some(shared) = shared {
        let catalog = shared.catalog.read().unwrap_or_else(|e| e.into_inner());
        // Consult only words in this message, rather than cloning the channel's full set.
        for word in text.split_whitespace() {
            if let Some(e) = catalog.visible.get(word) {
                found.entry(word.to_owned()).or_insert_with(|| e.clone());
            }
        }
    }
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

/// A Kicks gift, with any unexpired timer measured from the original event.
pub fn gift(ev: &Value, now: u64) -> Option<(ChatEvent, Option<crate::live::KickGift>)> {
    let v = &ev["raw"];
    let gift = &v["gift"];
    let amount = gift["amount"].as_u64()?;
    let name = v["sender"]["username"].as_str().filter(|s| !s.is_empty()).unwrap_or("Anonymous");
    let text = gift["message"].as_str().unwrap_or_default();
    // Replayed gifts keep their original expiry. Never grant a fresh timer on reconnect.
    let sent = crate::live::ms(v, "created_at");
    let start = if sent == 0 { crate::live::ms(ev, "createdAt") } else { sent };
    let duration = gift["pinned_time_seconds"].as_u64().unwrap_or_default().min(86_400);
    let until = start.saturating_add(duration * 1000);
    let pin = (start > 0 && duration > 0 && until > now && start <= now + 60_000).then(|| crate::live::KickGift {
        name: name.into(),
        amount,
        text: text.into(),
        until,
    });
    let login = format!("{KICK}{}", name.to_lowercase());
    let line = ChatEvent::Event {
        id: ev["id"].as_str()?.into(),
        head: format!("{name} sent Kicks"),
        name: name.into(),
        color: lines::name_color("", &login),
        badges: Vec::new(),
        login,
        parts: parts(text),
        old: start > 0 && now.saturating_sub(start) > 120_000,
        accent: None,
        kind: "bits".into(),
        amount: Some(format!("{amount} Kicks")),
    };
    Some((line, pin))
}

pub fn webhook(kind: &str, v: &Value, me: &str) -> Vec<ChatEvent> {
    channel_event(kind, v, me, None)
}

pub fn channel_event(kind: &str, v: &Value, me: &str, shared: Option<&Shared>) -> Vec<ChatEvent> {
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
                    id: format!("{KICK}{}", v["replies_to"]["message_id"].as_str()?),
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
                parts: message_parts(content, &v["emotes"], shared),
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

    #[test]
    fn reconnect_does_not_restart_a_kicks_timer() {
        let ev = json!({"id":"kick:1","createdAt":"2026-01-01T00:00:00Z","raw":{"sender":{"username":"Sky"},
            "gift":{"amount":250,"message":"Nice!","pinned_time_seconds":60}}});
        let start = crate::live::ms(&ev, "createdAt");
        let (_, pin) = gift(&ev, start + 25_000).unwrap();
        assert_eq!(pin.unwrap().until, start + 60_000);
        assert!(gift(&ev, start + 60_000).unwrap().1.is_none());
    }

    #[test]
    fn native_codes_encode_without_changing_links_or_other_channels() {
        let sets = json!([
            {"id":"Global","emotes":[{"id":10,"name":"Wave","subscribers_only":false}]},
            {"slug":"maple","user_id":2,"emotes":[{"id":12,"name":"mapleHug","subscribers_only":true}]},
            {"slug":"wrong","user_id":9,"emotes":[{"id":3,"name":"other","subscribers_only":false}]}
        ]);
        let mut catalog = Catalog::default();
        catalog.add_native(&sets, "maple", "2", false);
        assert_eq!(catalog.encode("Wave  mapleHug https://x/Wave other"), "[emote:10:Wave]  mapleHug https://x/Wave other");
        catalog.add_native(&sets, "maple", "2", true);
        assert_eq!(catalog.encode("mapleHug Wave"), "[emote:12:mapleHug] [emote:10:Wave]");
        assert_eq!(catalog.encode("[emote:12:mapleHug]"), "[emote:12:mapleHug]");
    }

    #[test]
    fn position_only_codes_survive_unicode_and_ignore_bad_offsets() {
        let out = message_parts(
            "🌲 Wave [emote:123:KEKW]",
            &json!([
                {"emote_id":42, "positions":[{"s":2,"e":5},{"s":5,"e":999}]},
                {"emote_id":"bad/id","positions":[{"s":2,"e":5}]}
            ]),
            None,
        );
        assert!(out.iter().any(|p| matches!(p,Part::Emote{code,e,..} if code=="Wave" && e.src.ends_with("/42/fullsize"))));
        assert!(out.iter().any(|p| matches!(p,Part::Emote{code,..} if code=="KEKW")));
    }

    #[tokio::test]
    #[ignore = "Optional live check against the public Kick chat catalog"]
    async fn real_global_catalog() {
        let mut catalog = Catalog::default();
        catalog.add_native(&public_catalog("kick").await.unwrap(), "kick", "", false);
        assert!(catalog.native.len() > 50);
        assert!(catalog.visible.values().any(|e| e.global));
    }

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
