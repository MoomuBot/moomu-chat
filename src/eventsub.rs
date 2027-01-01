//! Live channel events over Twitch's EventSub websocket: hype trains, polls, predictions and
//! Shared Chat. On open, whatever is already running is read from Helix so it shows at once.

use crate::chat::Shared;
use crate::lines::ChatEvent;
use crate::live::{self, Live, Participant};
use crate::twitch::{Error, TwitchClient};
use crate::ui_events::{Notify, Ui};
use futures_util::StreamExt;
use reqwest::Method;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_util::sync::CancellationToken;

const WS_URL: &str = "wss://eventsub.wss.twitch.tv/ws?keepalive_timeout_seconds=30";

/// Type, version, and whether Twitch wants the moderator in the condition too.
const SUBSCRIPTIONS: &[(&str, &str, bool)] = &[
    ("channel.hype_train.begin", "2", false),
    ("channel.hype_train.progress", "2", false),
    ("channel.hype_train.end", "2", false),
    ("channel.poll.begin", "1", false),
    ("channel.poll.progress", "1", false),
    ("channel.poll.end", "1", false),
    ("channel.prediction.begin", "1", false),
    ("channel.prediction.progress", "1", false),
    ("channel.prediction.lock", "1", false),
    ("channel.prediction.end", "1", false),
    ("channel.channel_points_custom_reward_redemption.add", "1", false),
    ("channel.shared_chat.begin", "1", false),
    ("channel.shared_chat.update", "1", false),
    ("channel.shared_chat.end", "1", false),
    ("channel.suspicious_user.message", "1", true),
    ("channel.suspicious_user.update", "1", true),
    ("stream.online", "1", false),
    ("stream.offline", "1", false),
];

type Tx = mpsc::UnboundedSender<ChatEvent>;

enum Next {
    /// Twitch asked us to move to a new URL; subscriptions move with us.
    MoveTo(String),
    /// The connection dropped; start over with fresh subscriptions.
    Retry,
}

pub async fn run(notify: Notify, client: Arc<TwitchClient>, shared: Arc<Shared>, tx: Tx, cancel: CancellationToken) {
    tokio::select! {
        _ = cancel.cancelled() => return,
        _ = current(&notify, &client, &shared) => {}
    }
    let mut url = WS_URL.to_string();
    let mut subscribed = false;
    let mut told_scopes = false;
    let mut backoff = Duration::from_secs(1);
    loop {
        let started = tokio::time::Instant::now();
        let next = tokio::select! {
            _ = cancel.cancelled() => return,
            n = session(&url, subscribed, &notify, &client, &shared, &tx, &mut told_scopes) => n,
        };
        if started.elapsed() >= Duration::from_secs(90) {
            backoff = Duration::from_secs(1);
        }
        match next {
            Next::MoveTo(u) => {
                url = u;
                subscribed = true;
                continue;
            }
            Next::Retry => {
                // Restore IRC redemption text until EventSub subscribes again.
                shared.redemptions.store(false, std::sync::atomic::Ordering::Relaxed);
                url = WS_URL.to_string();
                subscribed = false;
            }
        }
        tokio::select! {
            _ = cancel.cancelled() => return,
            _ = tokio::time::sleep(backoff) => {}
        }
        backoff = (backoff * 2).min(Duration::from_secs(60));
    }
}

/// One websocket connection, until it drops or Twitch moves us.
async fn session(url: &str, mut subscribed: bool, notify: &Notify, client: &TwitchClient, shared: &Shared, tx: &Tx, told_scopes: &mut bool) -> Next {
    let mut ws = match tokio::time::timeout(Duration::from_secs(12), tokio_tungstenite::connect_async(url)).await {
        Ok(Ok((ws, _))) => ws,
        Err(_) => return Next::Retry,
        Ok(Err(e)) => {
            log::warn!("eventsub connect: {e}");
            return Next::Retry;
        }
    };
    let mut keepalive = Duration::from_secs(40);
    loop {
        let frame = match tokio::time::timeout(keepalive, ws.next()).await {
            Ok(Some(Ok(f))) => f,
            _ => return Next::Retry,
        };
        let WsMessage::Text(text) = frame else {
            continue;
        };
        let Ok(v) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        let payload = &v["payload"];
        match v["metadata"]["message_type"].as_str().unwrap_or_default() {
            "session_welcome" => {
                let session = &payload["session"];
                keepalive = Duration::from_secs(session["keepalive_timeout_seconds"].as_u64().unwrap_or(30).clamp(10, 600) + 10);
                if !subscribed {
                    let id = session["id"].as_str().unwrap_or_default();
                    if !subscribe(client, shared, id, tx, notify, told_scopes).await {
                        return Next::Retry;
                    }
                    subscribed = true;
                }
            }
            "session_reconnect" => {
                if let Some(u) = payload["session"]["reconnect_url"].as_str() {
                    return Next::MoveTo(u.to_string());
                }
            }
            "revocation" if payload["subscription"]["type"] == "channel.channel_points_custom_reward_redemption.add" => {
                shared.redemptions.store(false, std::sync::atomic::Ordering::Relaxed);
            }
            "notification" => {
                let kind = payload["subscription"]["type"].as_str().unwrap_or_default();
                if kind == "channel.channel_points_custom_reward_redemption.add" {
                    let _ = tx.send(redemption(&payload["event"], shared));
                    continue;
                }
                match kind {
                    "channel.suspicious_user.message" | "channel.suspicious_user.update" => {
                        let e = &payload["event"];
                        let status = e["low_trust_status"].as_str().unwrap_or_default().to_string();
                        let login = e["user_login"].as_str().unwrap_or_default().to_string();
                        if !login.is_empty() {
                            let _ = tx.send(ChatEvent::Suspicious { login, status });
                        }
                        continue;
                    }
                    "stream.online" => {
                        let _ = tx.send(ChatEvent::StreamStart);
                        continue;
                    }
                    _ => {}
                }
                if let Some(l) = live::from_notification(kind, &payload["event"], &shared.channel_id) {
                    publish(notify, shared, l);
                }
            }
            _ => {}
        }
    }
}

/// A channel point redemption as a card in chat, with what the viewer typed.
fn redemption(e: &Value, shared: &Shared) -> ChatEvent {
    let str_of = |v: &Value| v.as_str().unwrap_or_default().to_string();
    let login = str_of(&e["user_login"]);
    let name = Some(str_of(&e["user_name"])).filter(|n| !n.is_empty()).unwrap_or_else(|| login.clone());
    let cost = e["reward"]["cost"].as_u64().unwrap_or(0);
    let title = str_of(&e["reward"]["title"]);
    let input = str_of(&e["user_input"]);
    ChatEvent::Event {
        id: str_of(&e["id"]),
        head: format!("{name} redeemed {title}"),
        name: name.clone(),
        color: crate::lines::name_color("", &login),
        badges: Vec::new(),
        parts: crate::lines::parts(&input, "", &shared.emotes.read().unwrap_or_else(|e| e.into_inner()), 0),
        login,
        old: false,
        accent: None,
        kind: "redemption".into(),
        amount: (cost > 0).then(|| crate::lines::thousands(cost)),
    }
}

/// Subscribes this session to everything Moomu Chat shows. False when the connection is no use.
async fn subscribe(client: &TwitchClient, shared: &Shared, session_id: &str, tx: &Tx, notify: &Notify, told_scopes: &mut bool) -> bool {
    let mut missing = false;
    for (kind, version, moderator) in SUBSCRIPTIONS {
        let mut condition = json!({ "broadcaster_user_id": shared.channel_id });
        if *moderator {
            condition["moderator_user_id"] = json!(shared.me_id);
        }
        let body = json!({
            "type": kind,
            "version": version,
            "condition": condition,
            "transport": { "method": "websocket", "session_id": session_id },
        });
        match client.helix(Method::POST, "/eventsub/subscriptions", &[], Some(&body)).await {
            Ok(_) => {
                if kind.starts_with("channel.channel_points") {
                    shared.redemptions.store(true, std::sync::atomic::Ordering::Relaxed);
                }
            }
            // Signed in before Moomu Chat asked for these; the rest still work.
            Err(Error::Http { status: 403, .. }) => missing = true,
            Err(e) if e.is_unauthorized() => return false,
            Err(e) => log::warn!("eventsub {kind}: {e}"),
        }
    }
    if missing && !*told_scopes {
        *told_scopes = true;
        let _ = tx.send(ChatEvent::Sys {
            text: "To see hype trains, polls, predictions, redemptions and suspicious users here, sign out and sign in again so Twitch can allow them.".into(),
        });
        notify(Ui::Problem {
            kind: crate::ui_events::Problem::Scopes,
            text: "Some permissions are missing, so hype trains, polls, predictions, redemptions and suspicious users will not show. Sign in again to let Twitch allow them.".into(),
        });
    }
    true
}

/// Shows what is already running when chat opens.
async fn current(notify: &Notify, client: &TwitchClient, shared: &Shared) {
    let q = [("broadcaster_id", shared.channel_id.clone())];
    let first = [("broadcaster_id", shared.channel_id.clone()), ("first", "1".to_string())];
    let (train, poll, pred, chat) = tokio::join!(
        client.helix(Method::GET, "/hypetrain/status", &q, None),
        client.helix(Method::GET, "/polls", &first, None),
        client.helix(Method::GET, "/predictions", &first, None),
        client.helix(Method::GET, "/shared_chat/session", &q, None),
    );
    let found = [
        train.ok().and_then(|v| live::train_from_helix(&v, &shared.channel_id)),
        poll.ok().and_then(|v| live::poll_from_helix(&v)),
        pred.ok().and_then(|v| live::prediction_from_helix(&v)),
    ];
    for l in found.into_iter().flatten() {
        notify(Ui::Live { channel: shared.channel_login.clone(), live: l });
    }
    // Helix lists Shared Chat channels by id only; look up their names.
    let ids: Vec<String> = chat
        .ok()
        .and_then(|v| v["data"][0]["participants"].as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|p| p["broadcaster_id"].as_str().map(str::to_string))
        .collect();
    if ids.len() > 1 {
        let query: Vec<(&str, String)> = ids.iter().map(|id| ("id", id.clone())).collect();
        if let Ok(v) = client.helix(Method::GET, "/users", &query, None).await {
            let people = v["data"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|u| Participant {
                            id: u["id"].as_str().unwrap_or_default().into(),
                            login: u["login"].as_str().unwrap_or_default().into(),
                            name: u["display_name"].as_str().unwrap_or_default().into(),
                        })
                        .collect()
                })
                .unwrap_or_default();
            publish(notify, shared, Live::Shared(people));
        }
    }
}

fn publish(notify: &Notify, shared: &Shared, l: Live) {
    if let Live::Shared(people) = &l {
        let mut rooms = shared.rooms.write().unwrap_or_else(|e| e.into_inner());
        rooms.clear();
        for p in people {
            rooms.insert(p.id.clone(), p.name.clone());
        }
    }
    notify(Ui::Live { channel: shared.channel_login.clone(), live: l });
}
