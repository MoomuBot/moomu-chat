//! Moomu, the streamer's own server at moomu.live. Kick hands chat only to web servers, so
//! Moomu Chat reads your own Kick chat from Moomu's live feed: sign in to Moomu here, or let
//! Moomu Chat use Moomu Control's sign-in on this computer. API: docs/api.md in
//! MoomuBot/moomu-app.

use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;
use tokio_util::sync::CancellationToken;

/// Moomu's address.
pub const BASE: &str = "https://moomu.live";
/// The same server at its first address. Used only when moomu.live can't be reached at all,
/// such as on a network that hasn't learned the new name yet. Sign-ins work on both.
pub const OLD_BASE: &str = "https://sylva-edge.haruxe.workers.dev";
/// The server's keepalive; its runtime answers without waking the channel.
const PING: &str = r#"{"type":"ping"}"#;
const PING_EVERY: Duration = Duration::from_secs(10);
/// A socket that says nothing for this long is dead, even if it never closed.
const QUIET_LIMIT: Duration = Duration::from_secs(25);
const MAX_BACKOFF: Duration = Duration::from_secs(30);

pub fn http_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder().user_agent(concat!("MoomuChat/", env!("CARGO_PKG_VERSION"))).timeout(Duration::from_secs(20)).build().map_err(|e| e.to_string())
}

/// moomu.live, or the old address when moomu.live can't be reached and the old one can. Any
/// answer from the server, even "signed out", counts as reachable.
pub async fn reachable_base(http: &reqwest::Client) -> &'static str {
    let probe = |base: &str| http.get(format!("{base}/v1/me")).timeout(Duration::from_secs(8)).send();
    match probe(BASE).await {
        Err(e) if e.is_connect() || e.is_timeout() => match probe(OLD_BASE).await {
            Ok(_) => {
                log::warn!("moomu.live unreachable ({e}); using {OLD_BASE}");
                OLD_BASE
            }
            Err(_) => BASE,
        },
        _ => BASE,
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct DeviceCode {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri_complete: String,
    pub expires_in: u64,
    pub interval: u64,
}

async fn said(resp: reqwest::Response) -> String {
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    let msg = body["error_description"].as_str().or(body["error"].as_str()).or(body["message"].as_str()).unwrap_or_default().to_string();
    if msg.is_empty() {
        format!("Moomu answered {status}")
    } else {
        format!("Moomu said: {msg}")
    }
}

/// Step 1 of signing in: a code to approve in the browser.
pub async fn start_sign_in(http: &reqwest::Client, base: &str) -> Result<DeviceCode, String> {
    let resp = http
        .post(format!("{base}/v1/device/code"))
        .json(&json!({ "clientName": "Moomu Chat" }))
        .send()
        .await
        .map_err(|e| format!("Could not reach Moomu: {e}"))?;
    if !resp.status().is_success() {
        return Err(said(resp).await);
    }
    resp.json().await.map_err(|e| e.to_string())
}

/// Step 2: waits for the answer in the browser. Returns the token.
pub async fn finish_sign_in(http: &reqwest::Client, base: &str, code: &DeviceCode, cancel: &CancellationToken) -> Result<String, String> {
    let mut wait = Duration::from_secs(code.interval.max(2));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(code.expires_in.max(60));
    loop {
        tokio::select! {
            _ = cancel.cancelled() => return Err("Canceled.".into()),
            _ = tokio::time::sleep(wait) => {}
        }
        if tokio::time::Instant::now() > deadline {
            return Err("The code ran out. Try again.".into());
        }
        let Ok(resp) = http.post(format!("{base}/v1/device/token")).json(&json!({ "deviceCode": code.device_code })).send().await else {
            continue;
        };
        let ok = resp.status().is_success();
        let body: Value = resp.json().await.unwrap_or(Value::Null);
        if ok {
            return body["access_token"].as_str().map(str::to_string).ok_or_else(|| "Moomu sent no token.".to_string());
        }
        match body["error"].as_str().unwrap_or_default() {
            "authorization_pending" => {}
            "slow_down" => wait += Duration::from_secs(5),
            "access_denied" => return Err("Deny was pressed in the browser.".into()),
            "expired_token" => return Err("The code ran out. Try again.".into()),
            other => return Err(format!("Moomu said: {other}")),
        }
    }
}

/// The signed-in account's own channel.
pub struct Me {
    pub key: String,
    pub name: String,
}

pub enum MeError {
    /// Moomu no longer takes this token.
    SignedOut,
    NoChannel,
    Other(String),
}

pub async fn me(http: &reqwest::Client, base: &str, token: &str) -> Result<Me, MeError> {
    let resp = http.get(format!("{base}/v1/me")).bearer_auth(token).send().await.map_err(|e| MeError::Other(format!("Could not reach Moomu: {e}")))?;
    if matches!(resp.status().as_u16(), 401 | 403) {
        return Err(MeError::SignedOut);
    }
    if !resp.status().is_success() {
        return Err(MeError::Other(said(resp).await));
    }
    let v: Value = resp.json().await.map_err(|e| MeError::Other(e.to_string()))?;
    let ch = &v["channels"][0];
    let key = ch["key"].as_str().unwrap_or_default().to_string();
    if key.is_empty() {
        return Err(MeError::NoChannel);
    }
    let name = ch["name"].as_str().or(ch["login"].as_str()).unwrap_or(&key).to_string();
    Ok(Me { key, name })
}

/// A Twitch or Kick sign-in that Moomu keeps and renews for the apps.
#[derive(Debug, Clone, Default)]
pub struct Lent {
    pub access: String,
    pub client_id: String,
    pub user_id: String,
    pub login: String,
    pub name: String,
    pub avatar: String,
    /// Seconds since 1970, a minute early.
    pub expires_at: i64,
}

#[derive(Debug, Clone)]
pub enum LendError {
    /// Something to do once in the browser: allow Moomu on Twitch, or link a platform.
    /// `code` is Moomu's reason: `not_linked` when the channel has no such platform at all,
    /// `platform_off` when it is switched off on Moomu's Platforms page.
    Needs { url: String, message: String, code: String },
    /// Moomu no longer takes this computer's sign-in.
    SignedOut,
    /// Moomu, Twitch or Kick couldn't be reached. Keep what you have and try later.
    Other(String),
}

impl std::fmt::Display for LendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LendError::Needs { message, .. } => write!(f, "{message}"),
            LendError::SignedOut => write!(f, "Moomu signed Moomu Chat out. Sign in to Moomu again."),
            LendError::Other(e) => write!(f, "{e}"),
        }
    }
}

type NeedsHook = Box<dyn Fn(&str, &str, &str) + Send + Sync>;

/// Moomu's sign-in on this computer, which lends Moomu Chat its Twitch and Kick sign-ins so
/// they never run out here. API: "Twitch and Kick tokens" in docs/api.md of moomu-app.
pub struct Broker {
    http: reqwest::Client,
    base: String,
    token: String,
    key: String,
    /// Told `(platform, url, message)` when Moomu needs the streamer in the browser once.
    needs: NeedsHook,
    /// A refusal on any token refresh also ends this account's live session.
    pub revoked: CancellationToken,
}

impl Broker {
    /// The owner's app-only chat feed. Never send the Google credential to this endpoint.
    pub(crate) fn youtube_feed(&self) -> reqwest::RequestBuilder {
        self.http.get(format!("{}/v1/channels/{}/platforms/youtube/chat", self.base, self.key)).bearer_auth(&self.token)
    }

    pub fn new(base: &str, token: String, key: String, needs: NeedsHook) -> Result<Self, String> {
        Ok(Self { http: http_client()?, base: base.to_string(), token, key, needs, revoked: CancellationToken::new() })
    }

    /// A working access token for `platform` (`twitch` or `kick`). `fresh` says the last one
    /// was refused, so Moomu checks it and renews it.
    pub async fn lend(&self, platform: &str, fresh: bool) -> Result<Lent, LendError> {
        let url = format!("{}/v1/channels/{}/platforms/{platform}/token{}", self.base, self.key, if fresh { "?fresh=1" } else { "" });
        let resp = self.http.get(url).bearer_auth(&self.token).send().await.map_err(|e| LendError::Other(format!("Could not reach Moomu: {e}")))?;
        let status = resp.status().as_u16();
        let v: Value = resp.json().await.unwrap_or(Value::Null);
        let text = |k: &str| v[k].as_str().unwrap_or_default().to_string();
        match status {
            200 => {
                let lent = Lent {
                    access: text("accessToken"),
                    client_id: text("clientId"),
                    user_id: text("userId"),
                    login: text("login"),
                    name: text("name"),
                    avatar: text("avatar"),
                    expires_at: v["expiresAt"].as_i64().unwrap_or(0),
                };
                if lent.access.is_empty() {
                    return Err(LendError::Other("Moomu sent no token.".into()));
                }
                Ok(lent)
            }
            401 | 403 => {
                self.revoked.cancel();
                Err(LendError::SignedOut)
            }
            409 => {
                let (url, message, code) = (text("url"), text("message"), text("error"));
                // A platform the channel never linked, or switched off, is a choice, not a step
                // left to do.
                if code != "not_linked" && code != "platform_off" {
                    (self.needs)(platform, &url, &message);
                }
                Err(LendError::Needs { url, message, code })
            }
            _ => Err(LendError::Other(match v["message"].as_str().or(v.as_str()) {
                Some(m) if !m.is_empty() => format!("Moomu said: {m}"),
                _ => format!("Moomu answered {status}"),
            })),
        }
    }
}

/// Where the live feed stands.
pub enum Feed {
    Live,
    Reconnecting,
    Gap,
    Event(Value),
}

/// A single bounded queue keeps chat and link changes in their original order.
pub async fn run_feed(broker: &Broker, tx: mpsc::Sender<Feed>, cancel: CancellationToken) {
    let mut last_seq: Option<u64> = None;
    let mut backoff = Duration::from_secs(1);
    loop {
        let r = tokio::select! {
            _ = cancel.cancelled() => return,
            _ = tx.closed() => return,
            r = session(broker, &mut last_seq, &tx, &mut backoff) => r,
        };
        match r {
            Err(Some(401 | 403)) => return broker.revoked.cancel(),
            Err(_) | Ok(()) => {
                if tx.send(Feed::Reconnecting).await.is_err() {
                    return;
                }
            }
        }
        tokio::select! {
            _ = cancel.cancelled() => return,
            _ = tokio::time::sleep(backoff) => {}
        }
        backoff = (backoff * 2).min(MAX_BACKOFF);
    }
}

/// Both the socket and GET events return the same flattened StoredEvent. Only Kick
/// lines need the UI, but the cursor counts all providers, including ignored events.
async fn deliver(frame: Value, last: &mut Option<u64>, tx: &mpsc::Sender<Feed>) -> Result<(), Option<u16>> {
    let seq = frame["seq"].as_u64().ok_or(None)?;
    if last.is_some_and(|s| s >= seq) {
        return Ok(());
    }
    if kick_chat(&frame).is_some() {
        tx.send(Feed::Event(frame)).await.map_err(|_| None)?;
    }
    *last = Some(seq);
    Ok(())
}

/// A truncated replay contains the oldest missed events. Page through the remainder
/// up to the ready frame's head. Newer messages stay buffered on the socket. If a
/// request fails, the next hello resumes at the last event actually delivered.
async fn catch_up(broker: &Broker, key_enc: &str, last: &mut Option<u64>, head: u64, tx: &mpsc::Sender<Feed>) -> Result<(), Option<u16>> {
    let mut gap = false;
    while let Some(after) = last.filter(|s| *s < head) {
        let resp = broker
            .http
            .get(format!("{}/v1/channels/{key_enc}/events", broker.base))
            .query(&[("after", after), ("limit", (head - after).min(250))])
            .bearer_auth(&broker.token)
            .send()
            .await
            .map_err(|_| None)?;
        if !resp.status().is_success() {
            return Err(Some(resp.status().as_u16()));
        }
        let page: Vec<Value> = resp.json().await.map_err(|_| None)?;
        for frame in page {
            let seq = frame["seq"].as_u64().ok_or(None)?;
            if seq > head {
                break;
            }
            if seq > last.unwrap_or(0).saturating_add(1) {
                gap = true;
            }
            deliver(frame, last, tx).await?;
        }
        if *last == Some(after) {
            // The server no longer retains that part of the log.
            gap = true;
            break;
        }
    }
    if gap {
        tx.send(Feed::Gap).await.map_err(|_| None)?;
    }
    Ok(())
}

/// One connection. `Err(Some(status))` for an HTTP refusal, `Err(None)` for anything else.
async fn session(broker: &Broker, last_seq: &mut Option<u64>, tx: &mpsc::Sender<Feed>, backoff: &mut Duration) -> Result<(), Option<u16>> {
    let Broker { base, token, key, .. } = broker;
    let key_enc: String =
        key.bytes().map(|b| if b.is_ascii_alphanumeric() || b == b'_' || b == b'-' { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    let url = format!("{}/v1/channels/{key_enc}/ws", base.replacen("http", "ws", 1));
    let mut req = url.into_client_request().map_err(|_| None)?;
    req.headers_mut().insert("Authorization", format!("Bearer {token}").parse().map_err(|_| None)?);
    let (ws, _) = match tokio::time::timeout(QUIET_LIMIT, tokio_tungstenite::connect_async(req)).await.map_err(|_| None)? {
        Ok(x) => x,
        Err(tokio_tungstenite::tungstenite::Error::Http(r)) => return Err(Some(r.status().as_u16())),
        Err(e) => {
            log::warn!("moomu feed: {e}");
            return Err(None);
        }
    };
    let (mut sink, mut stream) = ws.split();
    let mut hello = json!({ "type": "hello", "role": "feed" });
    if let Some(s) = *last_seq {
        hello["lastSeq"] = s.into();
    }
    sink.send(Message::Text(hello.to_string())).await.map_err(|_| None)?;
    let mut ping = tokio::time::interval(PING_EVERY);
    ping.tick().await;
    let mut heard = tokio::time::Instant::now();
    loop {
        tokio::select! {
            _ = ping.tick() => {
                if heard.elapsed() > QUIET_LIMIT {
                    return Err(None);
                }
                sink.send(Message::Text(PING.into())).await.map_err(|_| None)?;
            }
            msg = stream.next() => {
                let Some(Ok(msg)) = msg else { return Ok(()) };
                heard = tokio::time::Instant::now();
                let Message::Text(text) = msg else {
                    if let Message::Close(_) = msg { return Ok(()); }
                    continue;
                };
                let Ok(frame) = serde_json::from_str::<Value>(&text) else { continue };
                match frame["type"].as_str() {
                    Some("ready") => {
                        if let Some(h) = frame["headSeq"].as_u64() {
                            if frame["replayTruncated"].as_bool() == Some(true) {
                                catch_up(broker, &key_enc, last_seq, h, tx).await?;
                            }
                            *last_seq = Some(last_seq.unwrap_or(0).max(h));
                        }
                        *backoff = Duration::from_secs(1);
                        tx.send(Feed::Live).await.map_err(|_| None)?;
                    }
                    Some("event") => deliver(frame, last_seq, tx).await?,
                    // A platform was linked or unlinked on moomu.live.
                    Some("platforms") => tx.send(Feed::Event(frame)).await.map_err(|_| None)?,
                    _ => {}
                }
            }
        }
    }
}

/// The chat lines in a Moomu event: Kick chat only, since Moomu Chat reads Twitch and YouTube
/// by itself. Returns Kick's own event name and its payload.
pub fn kick_chat(ev: &Value) -> Option<(&str, &Value)> {
    if ev["platform"].as_str() != Some("kick") {
        return None;
    }
    let kind = ev["rawType"].as_str()?.strip_prefix("kick.")?;
    matches!(kind, "chat.message.sent" | "kicks.gifted" | "moderation.banned").then_some((kind, &ev["raw"]))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn picks_kick_chat_only() {
        let chat = json!({"type": "event", "seq": 4, "platform": "kick", "kind": "chat", "rawType": "kick.chat.message.sent", "raw": {"content": "hi"}});
        let (kind, raw) = kick_chat(&chat).unwrap();
        assert_eq!(kind, "chat.message.sent");
        assert_eq!(raw["content"], "hi");
        let follow = json!({"platform": "kick", "rawType": "kick.channel.followed", "raw": {}});
        assert!(kick_chat(&follow).is_none());
        let yt = json!({"platform": "youtube", "rawType": "youtube.chat", "raw": {}});
        assert!(kick_chat(&yt).is_none());
    }

    #[test]
    fn a_relayed_kick_line_becomes_a_chat_line() {
        let ev = json!({"platform": "kick", "rawType": "kick.chat.message.sent", "raw": {
            "message_id": "abc", "content": "hello from kick", "created_at": "2026-12-05T08:00:00Z",
            "sender": {"user_id": 7, "username": "Viewer", "identity": {"username_color": "#53FC18", "badges": []}}}});
        let (kind, raw) = kick_chat(&ev).unwrap();
        let lines = crate::kick::webhook(kind, raw, "");
        assert_eq!(lines.len(), 1);
    }

    /// Answers each request with the next canned reply, and keeps what was asked.
    pub(crate) async fn canned(replies: Vec<(u16, &'static str)>) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = seen.clone();
        tokio::spawn(async move {
            for (status, body) in replies {
                let (mut s, _) = l.accept().await.unwrap();
                let mut buf = vec![0u8; 4096];
                let n = s.read(&mut buf).await.unwrap();
                log.lock().unwrap().push(String::from_utf8_lossy(&buf[..n]).to_string());
                let reply =
                    format!("HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                s.write_all(reply.as_bytes()).await.unwrap();
            }
        });
        (base, seen)
    }

    #[tokio::test]
    async fn truncated_replay_delivers_only_missed_kick_chat_in_order() {
        let (base, seen) = canned(vec![
            (200, r#"[{"seq":11,"platform":"kick","rawType":"kick.chat.message.sent"},{"seq":12,"platform":"youtube"}]"#),
            (200, r#"[{"seq":13,"platform":"kick","rawType":"kick.chat.message.sent"},{"seq":14,"platform":"kick","rawType":"kick.chat.message.sent"}]"#),
        ])
        .await;
        let broker = Broker::new(&base, "test".into(), "kick:4".into(), Box::new(|_, _, _| {})).unwrap();
        let (tx, mut rx) = mpsc::channel(8);
        let mut last = Some(10);
        catch_up(&broker, "kick%3A4", &mut last, 13, &tx).await.unwrap();
        assert_eq!(last, Some(13));
        for expected in [11, 13] {
            let Feed::Event(ev) = rx.try_recv().unwrap() else { panic!("expected chat") };
            assert_eq!(ev["seq"], expected);
        }
        deliver(json!({"seq":13, "platform":"kick", "rawType":"kick.chat.message.sent"}), &mut last, &tx).await.unwrap();
        assert!(rx.try_recv().is_err());
        let requests = seen.lock().unwrap();
        assert!(requests[0].contains("/events?after=10&limit=3"));
        assert!(requests[1].contains("/events?after=12&limit=1"));
    }

    #[tokio::test]
    async fn replay_retries_at_last_delivered_event_and_reports_expired_history() {
        let (base, _) = canned(vec![(200, r#"[{"seq":8}]"#), (503, "{}"), (200, "[]")]).await;
        let broker = Broker::new(&base, "test".into(), "kick:4".into(), Box::new(|_, _, _| {})).unwrap();
        let (tx, mut rx) = mpsc::channel(4);
        let mut last = Some(7);
        assert_eq!(catch_up(&broker, "kick%3A4", &mut last, 10, &tx).await, Err(Some(503)));
        assert_eq!(last, Some(8));
        assert!(rx.try_recv().is_err());
        catch_up(&broker, "kick%3A4", &mut last, 10, &tx).await.unwrap();
        assert!(matches!(rx.try_recv().unwrap(), Feed::Gap));
    }

    #[tokio::test]
    async fn moomu_lends_twitch_and_says_what_it_needs() {
        let (base, seen) = canned(vec![
            (200, r#"{"platform":"twitch","accessToken":"abc","clientId":"cid","userId":"42","expiresAt":99}"#),
            (409, r#"{"error":"needs_permission","url":"https://moomu.live/app/reconnect?for=apps","message":"Allow it"}"#),
            (401, r#"{}"#),
        ])
        .await;
        let told = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let t = told.clone();
        let b =
            Broker::new(&base, "moomu_x.y".into(), "twitch:42".into(), Box::new(move |p: &str, u: &str, _: &str| t.lock().unwrap().push(format!("{p} {u}"))))
                .unwrap();
        let lent = b.lend("twitch", false).await.unwrap();
        assert_eq!((lent.access.as_str(), lent.client_id.as_str(), lent.user_id.as_str(), lent.expires_at), ("abc", "cid", "42", 99));
        assert!(matches!(b.lend("twitch", true).await, Err(LendError::Needs { .. })));
        assert_eq!(told.lock().unwrap().as_slice(), ["twitch https://moomu.live/app/reconnect?for=apps"]);
        assert!(matches!(b.lend("kick", false).await, Err(LendError::SignedOut)));
        assert!(b.revoked.is_cancelled());
        let seen = seen.lock().unwrap();
        assert!(seen[0].starts_with("GET /v1/channels/twitch:42/platforms/twitch/token HTTP"));
        assert!(seen[0].to_lowercase().contains("authorization: bearer moomu_x.y"));
        assert!(seen[1].starts_with("GET /v1/channels/twitch:42/platforms/twitch/token?fresh=1 HTTP"));
        assert!(seen[2].starts_with("GET /v1/channels/twitch:42/platforms/kick/token HTTP"));
    }
}
