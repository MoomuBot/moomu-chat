//! The live chat session: Twitch IRC over a websocket, the history loaded on open, and the
//! batches of lines sent to the window.
//!
//! Busy chats: lines are built here and handed to the window at most every 50 ms as one batch,
//! so the window lays out and redraws once per batch however fast chat moves.

use crate::emotes::{self, Badge, Emote};
use crate::irc::{self, Message};
use crate::lines::{self, ChatEvent};
use crate::twitch::TwitchClient;
use crate::ui_events::{Notify, Ui};
use futures_util::{SinkExt, StreamExt};
use reqwest::Method;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_util::sync::CancellationToken;

const IRC_URL: &str = "wss://irc-ws.chat.twitch.tv:443";
/// Twitch pings every few minutes; silence for longer means the socket died quietly.
const SILENCE: Duration = Duration::from_secs(6 * 60);
const BATCH_EVERY: Duration = Duration::from_millis(50);
/// More than this in one batch and only the newest are kept: the window shows 600 at most.
const BATCH_MAX: usize = 600;

/// A Shared Chat channel's badges with the global ones, by "set/version".
pub type RoomBadges = Arc<HashMap<String, Badge>>;

/// What the rest of the app needs from a running chat.
pub struct Shared {
    pub channel_login: String,
    pub channel_id: String,
    pub me_id: String,
    pub me_login: String,
    /// Login to user id and display name, from chat, for moderation and the chatter card.
    pub users: Mutex<HashMap<String, (String, String)>>,
    pub emotes: RwLock<HashMap<String, Emote>>,
    pub badges: RwLock<HashMap<String, Badge>>,
    /// Twitch's global badges alone, for Shared Chat channels whose own badges aren't in.
    pub global_badges: RwLock<HashMap<String, Badge>>,
    /// Shared Chat: each other channel's badges (with the global ones), by channel id. `None`
    /// while they could not be fetched, with when that was last tried.
    pub room_badges: Mutex<HashMap<String, (Option<RoomBadges>, Instant)>>,
    /// Shared Chat channels by id, to say where a message came from.
    pub rooms: RwLock<HashMap<String, String>>,
    /// EventSub delivers channel point redemptions, so chat leaves their messages to it.
    pub redemptions: std::sync::atomic::AtomicBool,
    /// The signed-in person moderates this channel (or owns it), as Twitch last said.
    pub moderator: AtomicBool,
    pub refresh_pin: tokio::sync::Notify,
}

impl Shared {
    /// Their own channel: they can always moderate it.
    pub fn is_own(&self) -> bool {
        !self.me_id.is_empty() && self.channel_id == self.me_id
    }

    pub fn can_moderate(&self) -> bool {
        self.is_own() || self.moderator.load(Ordering::Relaxed)
    }
}

pub struct Session {
    pub shared: Arc<Shared>,
    pub cancel: CancellationToken,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// Who is reading which channel.
pub struct Target {
    pub me_login: String,
    pub me_id: String,
    pub channel_login: String,
    pub channel_id: String,
}

/// Starts chat for one channel. Hype trains, polls, predictions and the rest come over EventSub
/// only for the person's own channel: Twitch shows those to the broadcaster alone, and allows
/// few EventSub connections per account.
pub fn start(notify: Notify, client: Arc<TwitchClient>, t: Target) -> Session {
    let shared = Arc::new(Shared {
        channel_login: t.channel_login,
        channel_id: t.channel_id,
        me_id: t.me_id,
        me_login: t.me_login,
        users: Mutex::new(HashMap::new()),
        emotes: RwLock::new(HashMap::new()),
        badges: RwLock::new(HashMap::new()),
        global_badges: RwLock::new(HashMap::new()),
        room_badges: Mutex::new(HashMap::new()),
        rooms: RwLock::new(HashMap::new()),
        redemptions: AtomicBool::new(false),
        moderator: AtomicBool::new(false),
        refresh_pin: tokio::sync::Notify::new(),
    });
    let cancel = CancellationToken::new();
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(forward(notify.clone(), shared.channel_login.clone(), rx, cancel.clone()));
    if shared.is_own() {
        tokio::spawn(crate::eventsub::run(notify.clone(), client.clone(), shared.clone(), tx.clone(), cancel.clone()));
    }
    tokio::spawn(sync_pins(notify.clone(), client.clone(), shared.clone(), cancel.clone()));
    tokio::spawn(run(notify, client, shared.clone(), tx, cancel.clone()));
    Session { shared, cancel }
}

// The current pin is a channel resource, not IRC history. Start only with a
// moderator role. Refresh immediately on local changes and slow down on failure.
async fn sync_pins(notify: Notify, client: Arc<TwitchClient>, shared: Arc<Shared>, cancel: CancellationToken) {
    let q = [("broadcaster_id", shared.channel_id.clone()), ("moderator_id", shared.me_id.clone())];
    let mut last = None;
    let mut delay = Duration::ZERO;
    loop {
        tokio::select! {
            _ = cancel.cancelled() => break,
            _ = shared.refresh_pin.notified() => {},
            _ = tokio::time::sleep(delay), if shared.can_moderate() => {},
        }
        let current = if shared.can_moderate() {
            let result = tokio::select! {
                _ = cancel.cancelled() => break,
                result = client.helix(Method::GET, "/chat/pins", &q, None) => result,
            };
            match result {
                Ok(value) if shared.can_moderate() => {
                    delay = Duration::from_secs(30);
                    crate::live::twitch_pin(&value, &shared.channel_id)
                }
                Err(error) if !error.is_unauthorized() => {
                    delay = Duration::from_secs(120);
                    continue;
                }
                _ => {
                    delay = Duration::from_secs(600);
                    None
                }
            }
        } else {
            None
        };
        if current != last {
            last.clone_from(&current);
            notify(Ui::Live { channel: shared.channel_login.clone(), live: crate::live::Live::TwitchPin(current) });
        }
    }
}

/// Sends what chat produced to the window in batches.
async fn forward(notify: Notify, channel: String, mut rx: mpsc::UnboundedReceiver<ChatEvent>, cancel: CancellationToken) {
    let mut batch = Vec::new();
    loop {
        tokio::select! {
            _ = cancel.cancelled() => return,
            got = rx.recv() => match got {
                Some(ev) => batch.push(ev),
                None => return,
            },
        }
        tokio::select! {
            _ = cancel.cancelled() => return,
            _ = tokio::time::sleep(BATCH_EVERY) => {}
        }
        // Preserve deletes, bans and dividers even during large history loads.
        while batch.len() < BATCH_MAX {
            let Ok(ev) = rx.try_recv() else { break };
            batch.push(ev);
        }
        notify(Ui::Chat { channel: channel.clone(), batch: std::mem::take(&mut batch) });
    }
}

type Tx = mpsc::UnboundedSender<ChatEvent>;

fn sys(tx: &Tx, text: impl Into<String>) {
    let _ = tx.send(ChatEvent::Sys { text: text.into() });
}

async fn run(notify: Notify, client: Arc<TwitchClient>, shared: Arc<Shared>, tx: Tx, cancel: CancellationToken) {
    let http = match crate::twitch::http_client() {
        Ok(h) => h,
        Err(e) => return sys(&tx, format!("Could not start chat: {e}")),
    };
    let mut sets = emotes::BadgeSets::default();
    let (emotes, _) = tokio::join!(emotes::load_emotes(&http, &shared.channel_id), async {
        // A badge list that fails to load (a token being renewed, a moment offline) is tried
        // again before chat starts, so lines don't come in without their badges.
        for wait in BADGE_RETRIES {
            tokio::time::sleep(wait).await;
            if sets.fill(&client, &shared.channel_id).await {
                break;
            }
        }
    });
    *shared.emotes.write().unwrap_or_else(|e| e.into_inner()) = emotes;
    store_badges(&shared, &sets);
    if !sets.complete() {
        tokio::spawn(keep_loading_badges(client.clone(), shared.clone(), sets, cancel.clone()));
    }
    notify(Ui::ChatReady { channel: shared.channel_login.clone() });

    tokio::select! {
        _ = cancel.cancelled() => return,
        _ = tokio::time::timeout(Duration::from_secs(3), load_history(&http, &client, &shared, &tx)) => {}
    }

    let mut backoff = Duration::from_secs(1);
    let mut auth_fails = 0u32;
    let mut was_joined = false;
    let mut offline_fails = 0u32;
    while !cancel.is_cancelled() {
        let outcome = tokio::select! {
            _ = cancel.cancelled() => return,
            o = connect_once(&notify, &client, &shared, &tx, auth_fails > 0, &mut was_joined) => o,
        };
        match outcome {
            Outcome::Joined => {
                backoff = Duration::from_secs(1);
                auth_fails = 0;
                if offline_fails >= 3 {
                    notify(Ui::ProblemGone);
                }
                offline_fails = 0;
                sys(&tx, "Disconnected from chat. Reconnecting.");
            }
            Outcome::AuthFailed => {
                auth_fails += 1;
                if auth_fails > 2 {
                    sys(&tx, "Twitch did not accept Moomu's sign-in for chat. Sign in to Moomu again to fix it.");
                    notify(Ui::Problem {
                        kind: crate::ui_events::Problem::Rejected,
                        text: "Twitch did not accept Moomu's sign-in for chat. Sign in to Moomu again to fix it.".into(),
                    });
                    return;
                }
            }
            Outcome::Failed(e) => {
                log::warn!("chat connection: {e}");
                offline_fails += 1;
                if offline_fails == 3 {
                    notify(Ui::Problem {
                        kind: crate::ui_events::Problem::Offline,
                        text: "Chat cannot reach Twitch. It keeps trying; reconnect to try again now.".into(),
                    });
                }
            }
            Outcome::Reconnect => backoff = Duration::from_millis(250),
        }
        tokio::select! {
            _ = cancel.cancelled() => return,
            _ = tokio::time::sleep(backoff) => {}
        }
        backoff = (backoff * 2).min(Duration::from_secs(30));
    }
}

/// Waits before each try at loading the badges as chat starts.
const BADGE_RETRIES: [Duration; 3] = [Duration::ZERO, Duration::from_secs(1), Duration::from_secs(3)];
/// A Shared Chat channel's badges that could not be fetched are tried again after this.
const ROOM_BADGES_AGAIN: Duration = Duration::from_secs(60);

fn store_badges(shared: &Shared, sets: &emotes::BadgeSets) {
    *shared.badges.write().unwrap_or_else(|e| e.into_inner()) = sets.merged();
    *shared.global_badges.write().unwrap_or_else(|e| e.into_inner()) = sets.global.clone().unwrap_or_default();
}

/// Keeps fetching the badge lists that still failed when chat started, less often each time,
/// until they're in. Lines from then on carry them.
async fn keep_loading_badges(client: Arc<TwitchClient>, shared: Arc<Shared>, mut sets: emotes::BadgeSets, cancel: CancellationToken) {
    let mut wait = Duration::from_secs(10);
    loop {
        tokio::select! {
            _ = cancel.cancelled() => return,
            _ = tokio::time::sleep(wait) => {}
        }
        let done = sets.fill(&client, &shared.channel_id).await;
        store_badges(&shared, &sets);
        if done {
            log::info!("badges for {} loaded on a later try", shared.channel_login);
            return;
        }
        wait = (wait * 2).min(Duration::from_secs(5 * 60));
    }
}

/// Shared Chat: makes sure the badges of the channel a message was sent in are at hand, so the
/// line shows the badges the chatter has there, as Twitch's own chat does.
fn room_badges(client: &Arc<TwitchClient>, shared: &Arc<Shared>, m: &Message) {
    let room = m.tag("source-room-id");
    if room.is_empty() || room == m.tag("room-id") || room == shared.channel_id || m.tag("source-badges").is_empty() {
        return;
    }
    // A slow badge provider must not hold IRC reads or PONGs. Reserve the
    // lookup before spawning so a burst from one room makes one request.
    let mut rooms = shared.room_badges.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((got, at)) = rooms.get(room) {
        if got.is_some() || at.elapsed() < ROOM_BADGES_AGAIN {
            return;
        }
    } else if rooms.len() >= 32 {
        rooms.retain(|_, (_, at)| at.elapsed() < ROOM_BADGES_AGAIN);
        if rooms.len() >= 32 { return; }
    }
    let room = room.to_owned();
    rooms.insert(room.clone(), (None, Instant::now()));
    drop(rooms);
    let client = client.clone();
    let shared = shared.clone();
    tokio::spawn(async move {
        let got = match tokio::time::timeout(Duration::from_secs(5), emotes::fetch_badges(&client, Some(&room))).await {
            Ok(Ok(own)) => {
                let mut map = shared.global_badges.read().unwrap_or_else(|e| e.into_inner()).clone();
                map.extend(own);
                Some(Arc::new(map))
            }
            Ok(Err(e)) => {
                log::warn!("Shared Chat badges for {room}: {e}");
                None
            }
            Err(_) => None,
        };
        shared.room_badges.lock().unwrap_or_else(|e| e.into_inner()).insert(room, (got, Instant::now()));
    });
}

enum Outcome {
    /// Was in chat, then the connection ended.
    Joined,
    AuthFailed,
    /// Twitch asked us to reconnect.
    Reconnect,
    Failed(String),
}

async fn connect_once(notify: &Notify, client: &Arc<TwitchClient>, shared: &Arc<Shared>, tx: &Tx, fresh: bool, was_joined: &mut bool) -> Outcome {
    if fresh {
        // Any Helix call refreshes an expired token.
        if let Err(e) = client.helix(Method::GET, "/users", &[], None).await {
            return Outcome::Failed(e.to_string());
        }
    }
    let token = client.tokens().await;
    let (mut ws, _) = match tokio::time::timeout(Duration::from_secs(12), tokio_tungstenite::connect_async(IRC_URL)).await {
        Ok(Ok(c)) => c,
        Ok(Err(e)) => return Outcome::Failed(e.to_string()),
        Err(_) => return Outcome::Failed("Twitch connection timed out".into()),
    };
    let hello = [
        "CAP REQ :twitch.tv/tags twitch.tv/commands".to_string(),
        format!("PASS oauth:{}", token.access_token),
        format!("NICK {}", token.login),
        format!("JOIN #{}", shared.channel_login),
    ];
    for line in hello {
        if !matches!(tokio::time::timeout(Duration::from_secs(8), ws.send(WsMessage::Text(line))).await, Ok(Ok(()))) {
            return Outcome::Failed("Twitch chat handshake failed".into());
        }
    }
    let mut joined = false;
    loop {
        let frame = match tokio::time::timeout(if joined { SILENCE } else { Duration::from_secs(15) }, ws.next()).await {
            Err(_) => return if joined { Outcome::Joined } else { Outcome::Failed("no answer from Twitch".into()) },
            Ok(None) => return if joined { Outcome::Joined } else { Outcome::Failed("Twitch closed the connection".into()) },
            Ok(Some(Err(e))) => return if joined { Outcome::Joined } else { Outcome::Failed(e.to_string()) },
            Ok(Some(Ok(f))) => f,
        };
        let WsMessage::Text(text) = frame else {
            continue;
        };
        for line in text.split("\r\n").filter(|l| !l.is_empty()) {
            let Some(m) = irc::parse(line) else { continue };
            match m.command.as_str() {
                "PING" => {
                    let pong = WsMessage::Text(format!("PONG :{}", m.text()));
                    if !matches!(tokio::time::timeout(Duration::from_secs(8), ws.send(pong)).await, Ok(Ok(()))) {
                        return Outcome::Failed("Twitch chat heartbeat failed".into());
                    }
                }
                "RECONNECT" => return Outcome::Reconnect,
                "NOTICE" if is_auth_failure(m.text()) => return Outcome::AuthFailed,
                "USERSTATE" => {
                    let moderator = is_moderator(&m);
                    if shared.moderator.swap(moderator, Ordering::Relaxed) != moderator && !shared.is_own() {
                        shared.refresh_pin.notify_one();
                    }
                    notify(Ui::Role { channel: shared.channel_login.clone(), moderator: moderator || shared.is_own(), broadcaster: shared.is_own() });
                }
                "ROOMSTATE" if !joined => {
                    joined = true;
                    if *was_joined {
                        sys(tx, "Reconnected.");
                    }
                    *was_joined = true;
                }
                _ => {
                    room_badges(client, shared, &m);
                    handle(&m, false, shared, tx)
                }
            }
        }
    }
}

/// Twitch's USERSTATE says whether the signed-in person moderates the channel: a moderator,
/// lead moderator or broadcaster badge, or the mod tag.
fn is_moderator(m: &Message) -> bool {
    m.tag("mod") == "1" || m.tag("badges").split(',').any(|b| matches!(b.split('/').next().unwrap_or(""), "moderator" | "lead_moderator" | "broadcaster"))
}

fn is_auth_failure(text: &str) -> bool {
    let t = text.to_lowercase();
    t.contains("authentication failed") || t.contains("improperly formatted auth")
}

async fn load_history(http: &reqwest::Client, client: &Arc<TwitchClient>, shared: &Arc<Shared>, tx: &Tx) {
    let prefs = crate::settings::get();
    if !prefs.load_history {
        return;
    }
    let url = format!("https://recent-messages.robotty.de/api/v2/recent-messages/{}?limit={}", shared.channel_login, prefs.history_limit.clamp(1, 800));
    let body: Value = match http.get(&url).send().await {
        Ok(r) if r.status().is_success() => r.json().await.unwrap_or(Value::Null),
        _ => return,
    };
    let lines: Vec<&str> = body["messages"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    for line in &lines {
        if let Some(m) = irc::parse(line) {
            if matches!(m.command.as_str(), "PRIVMSG" | "USERNOTICE" | "CLEARCHAT" | "CLEARMSG") {
                room_badges(client, shared, &m);
                handle(&m, true, shared, tx);
            }
        }
    }
    if !lines.is_empty() {
        let _ = tx.send(ChatEvent::Divider { text: "Live".into() });
    }
}

fn remember(shared: &Shared, m: &Message, login: &str) {
    let id = m.tag("user-id");
    if login.is_empty() || id.is_empty() {
        return;
    }
    let name = if m.tag("display-name").is_empty() { login } else { m.tag("display-name") };
    let mut users = shared.users.lock().unwrap_or_else(|e| e.into_inner());
    if users.len() > 20_000 {
        users.clear();
    }
    users.insert(login.to_string(), (id.to_string(), name.to_string()));
}

fn handle(m: &Message, old: bool, shared: &Shared, tx: &Tx) {
    let ev = match m.command.as_str() {
        // A live redemption with text arrives from EventSub too, as a card with the reward's name.
        "PRIVMSG" if !old && !m.tag("custom-reward-id").is_empty() && shared.redemptions.load(std::sync::atomic::Ordering::Relaxed) => {
            remember(shared, m, m.nick());
            return;
        }
        "PRIVMSG" => {
            remember(shared, m, m.nick());
            let mut ev = lines::message(
                m,
                old,
                &shared.me_login,
                &shared.emotes.read().unwrap_or_else(|e| e.into_inner()),
                &shared.badges.read().unwrap_or_else(|e| e.into_inner()),
            );
            // Shared Chat: name the channel a message came from instead of its id, and show the
            // badges the chatter has in that channel.
            if let ChatEvent::Msg { source: Some(src), badges, .. } = &mut ev {
                if !m.tag("source-badges").is_empty() {
                    let room = shared.room_badges.lock().unwrap_or_else(|e| e.into_inner()).get(src.as_str()).and_then(|r| r.0.clone());
                    let tags = m.tag("source-badges");
                    let info = m.tag("source-badge-info");
                    *badges = match room {
                        Some(all) => lines::badges(tags, info, &all),
                        None => lines::badges(tags, info, &shared.global_badges.read().unwrap_or_else(|e| e.into_inner())),
                    };
                }
                *src = shared.rooms.read().unwrap_or_else(|e| e.into_inner()).get(src.as_str()).cloned().unwrap_or_else(|| "Shared Chat".into());
            }
            ev
        }
        "USERNOTICE" => {
            remember(shared, m, m.tag("login"));
            lines::event(m, old, &shared.emotes.read().unwrap_or_else(|e| e.into_inner()), &shared.badges.read().unwrap_or_else(|e| e.into_inner()))
        }
        "CLEARMSG" => ChatEvent::Deleted { id: m.tag("target-msg-id").to_string() },
        "CLEARCHAT" => match m.params.get(1) {
            None => {
                let _ = tx.send(ChatEvent::Cleared);
                ChatEvent::Sys { text: "A moderator cleared chat.".into() }
            }
            Some(login) => {
                let _ = tx.send(ChatEvent::UserCleared { login: login.clone() });
                let who = shared.users.lock().unwrap_or_else(|e| e.into_inner()).get(login).map(|u| u.1.clone()).unwrap_or_else(|| login.clone());
                let text = match m.tag("ban-duration").parse::<u64>() {
                    Ok(s) => format!("{who} was timed out for {}.", lines::duration(s)),
                    Err(_) => format!("{who} was banned."),
                };
                ChatEvent::Sys { text }
            }
        },
        "NOTICE" if !old => ChatEvent::Sys { text: m.text().to_string() },
        _ => return,
    };
    let _ = tx.send(ev);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn burst_preserves_deletes_and_order_across_batches() {
        let (tx, rx) = mpsc::unbounded_channel();
        let (out, mut seen) = mpsc::unbounded_channel();
        let notify: Notify = Arc::new(move |ev| {
            if let Ui::Chat { batch, .. } = ev {
                out.send(batch).unwrap();
            }
        });
        for n in 0..=BATCH_MAX {
            tx.send(ChatEvent::Deleted { id: n.to_string() }).unwrap();
        }
        drop(tx);
        tokio::time::timeout(Duration::from_secs(2), forward(notify, "room".into(), rx, CancellationToken::new())).await.unwrap();
        let first = seen.recv().await.unwrap();
        let second = seen.recv().await.unwrap();
        assert_eq!((first.len(), second.len()), (BATCH_MAX, 1));
        for (n, ev) in first.iter().chain(&second).enumerate() {
            assert!(matches!(ev, ChatEvent::Deleted { id } if id == &n.to_string()));
        }
    }

    #[test]
    fn userstate_says_who_moderates() {
        let st = |tags: &str| irc::parse(&format!("@{tags} :tmi.twitch.tv USERSTATE #chan")).map(|m| is_moderator(&m));
        assert_eq!(st("badges=moderator/1;mod=1"), Some(true));
        assert_eq!(st("badges=broadcaster/1;mod=0"), Some(true));
        assert_eq!(st("badges=lead_moderator/1;mod=0"), Some(true));
        assert_eq!(st("badges=subscriber/12,vip/1;mod=0"), Some(false));
        assert_eq!(st("badges=;mod=0"), Some(false));
    }
}
