//! YouTube live chat through the YouTube Data API: finds a channel's live chat, reads it as it
//! arrives (the chat stream, or asking again at the pace YouTube sets), and sends, deletes and
//! bans for the signed-in channel.
//!
//! Every call counts against the Google project's daily quota (10,000 units unless Google
//! raised it): reading costs 5 a call, sending 20, a ban 200.

use crate::lines::{self, ChatEvent, Part};
use crate::oauth::{Account, ApiError, ObjectScanner, Provider};
use crate::platform::{mark, Platform, YT};
use crate::ui_events::{Notify, Ui};
use reqwest::Method;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

pub static PROVIDER: Provider = Provider {
    name: "YouTube",
    auth_url: "https://accounts.google.com/o/oauth2/v2/auth",
    token_url: "https://oauth2.googleapis.com/token",
    revoke_url: Some("https://oauth2.googleapis.com/revoke"),
    scope: "https://www.googleapis.com/auth/youtube.force-ssl",
    extra: &[("access_type", "offline"), ("prompt", "consent")],
    host: "127.0.0.1",
    port: None,
    path: "/",
};

const API: &str = "https://www.googleapis.com/youtube/v3";
const PARTS: &str = "id,snippet,authorDetails";
/// The least time between two reads of the chat, whatever YouTube suggests, to spare quota.
const POLL_FLOOR: Duration = Duration::from_secs(6);
/// YouTube's limit on one chat message.
pub const MAX_LEN: usize = 200;

/// The signed-in channel: its id, handle and name, for the account and for mentions.
pub async fn whoami(acct: &Account) -> Result<(String, String, String, String), ApiError> {
    let v = acct.call(Method::GET, &format!("{API}/channels"), &[("part", "snippet".into()), ("mine", "true".into())], None).await?;
    let ch = &v["items"][0];
    let id = ch["id"].as_str().unwrap_or_default().to_string();
    if id.is_empty() {
        return Err(ApiError {
            status: 404,
            message: "This Google account has no YouTube channel. Make one on YouTube, then sign in again.".into(),
            reason: String::new(),
        });
    }
    let s = &ch["snippet"];
    let handle = s["customUrl"].as_str().unwrap_or_default().trim_start_matches('@').to_lowercase();
    let name = s["title"].as_str().unwrap_or(&id).to_string();
    let avatar = s["thumbnails"]["default"]["url"].as_str().unwrap_or_default().to_string();
    Ok((id, handle, name, avatar))
}

/// A YouTube channel, and its live chat when it is streaming.
#[derive(Debug, Clone, Default)]
pub struct Found {
    pub channel_id: String,
    pub name: String,
    pub chat_id: Option<String>,
}

async fn own_live(acct: &Account) -> Result<Option<String>, ApiError> {
    let q = [("part", "snippet".to_string()), ("broadcastStatus", "active".into()), ("broadcastType", "all".into()), ("maxResults", "5".into())];
    let v = acct.call(Method::GET, &format!("{API}/liveBroadcasts"), &q, None).await?;
    Ok(v["items"].as_array().into_iter().flatten().find_map(|b| b["snippet"]["liveChatId"].as_str().filter(|c| !c.is_empty())).map(str::to_string))
}

async fn video_chat(acct: &Account, video: &str) -> Result<Option<(Found, Option<String>)>, ApiError> {
    let q = [("part", "snippet,liveStreamingDetails".to_string()), ("id", video.to_string())];
    let v = acct.call(Method::GET, &format!("{API}/videos"), &q, None).await?;
    let it = &v["items"][0];
    let Some(channel_id) = it["snippet"]["channelId"].as_str() else {
        return Ok(None);
    };
    let chat = it["liveStreamingDetails"]["activeLiveChatId"].as_str().filter(|c| !c.is_empty()).map(str::to_string);
    let name = it["snippet"]["channelTitle"].as_str().unwrap_or(channel_id).to_string();
    Ok(Some((Found { channel_id: channel_id.into(), name, chat_id: None }, chat)))
}

/// Finds what a `yt:` key names. `me` is the signed-in channel's id: your own chat is found
/// through your broadcasts, which costs far less than a search.
pub async fn find(acct: &Account, key: &str, me: &str) -> Result<Option<Found>, ApiError> {
    let rest = key.strip_prefix(YT).unwrap_or(key);
    if let Some(video) = rest.strip_prefix("v:") {
        return Ok(video_chat(acct, video).await?.map(|(f, chat)| Found { chat_id: chat, ..f }));
    }
    let mut q = vec![("part", "snippet".to_string())];
    if rest.starts_with('@') {
        q.push(("forHandle", rest.to_string()));
    } else {
        q.push(("id", rest.to_string()));
    }
    let v = acct.call(Method::GET, &format!("{API}/channels"), &q, None).await?;
    let ch = &v["items"][0];
    let Some(id) = ch["id"].as_str().filter(|i| !i.is_empty()) else {
        return Ok(None);
    };
    let mut found = Found { channel_id: id.into(), name: ch["snippet"]["title"].as_str().unwrap_or(id).to_string(), chat_id: None };
    found.chat_id = live_chat(acct, &found.channel_id, me).await?;
    Ok(Some(found))
}

/// The live chat of a channel streaming now, if it is.
pub async fn live_chat(acct: &Account, channel_id: &str, me: &str) -> Result<Option<String>, ApiError> {
    if channel_id == me {
        return own_live(acct).await;
    }
    let q =
        [("part", "id".to_string()), ("channelId", channel_id.to_string()), ("eventType", "live".into()), ("type", "video".into()), ("maxResults", "1".into())];
    let v = acct.call(Method::GET, &format!("{API}/search"), &q, None).await?;
    let Some(video) = v["items"][0]["id"]["videoId"].as_str() else {
        return Ok(None);
    };
    Ok(video_chat(acct, video).await?.and_then(|(_, chat)| chat))
}

/// Who the signed-in channel is, for telling when a line mentions or answers them.
#[derive(Debug, Clone, Default)]
pub struct Me {
    pub channel_id: String,
    /// Lowercase, without the @.
    pub handle: String,
    pub name: String,
}

fn ts(s: &str) -> u64 {
    chrono::DateTime::parse_from_rfc3339(s).map(|d| d.timestamp_millis().max(0) as u64).unwrap_or_else(|_| chrono::Utc::now().timestamp_millis() as u64)
}

/// The marks for a chatter's roles in a live chat.
fn roles(a: &Value) -> Vec<crate::emotes::Badge> {
    let mut out = vec![Platform::YouTube.mark()];
    if a["isChatOwner"].as_bool() == Some(true) {
        out.push(mark("video", "Broadcaster", "broadcaster", "accent"));
    }
    if a["isChatModerator"].as_bool() == Some(true) {
        out.push(mark("sword", "Moderator", "moderator", "grey"));
    }
    if a["isChatSponsor"].as_bool() == Some(true) {
        out.push(mark("sstar", "Member", "subscriber", "grey"));
    }
    if a["isVerified"].as_bool() == Some(true) {
        out.push(mark("check", "Verified", "verified", "grey"));
    }
    out
}

fn text_parts(text: &str) -> Vec<Part> {
    lines::parts(text, "", &HashMap::new(), 0)
}

/// One item from YouTube's live chat as the lines it shows as. Unknown kinds show nothing.
pub fn item(v: &Value, me: &Me, old: bool) -> Vec<ChatEvent> {
    let s = &v["snippet"];
    let a = &v["authorDetails"];
    let id = format!("{YT}{}", v["id"].as_str().unwrap_or_default());
    let channel = a["channelId"].as_str().or_else(|| s["authorChannelId"].as_str()).unwrap_or_default();
    let login = format!("{YT}{channel}");
    let name = a["displayName"].as_str().filter(|n| !n.is_empty()).unwrap_or(channel).to_string();
    let color = lines::name_color("", &login);
    let at = ts(s["publishedAt"].as_str().unwrap_or_default());
    let event = |kind: &str, head: String, text: &str, amount: Option<String>| ChatEvent::Event {
        id: id.clone(),
        login: login.clone(),
        head,
        name: name.clone(),
        color: color.clone(),
        badges: Vec::new(),
        parts: text_parts(text),
        old,
        accent: None,
        kind: kind.into(),
        amount,
    };
    match s["type"].as_str().unwrap_or_default() {
        "textMessageEvent" => {
            let text = s["textMessageDetails"]["messageText"].as_str().or_else(|| s["displayMessage"].as_str()).unwrap_or_default();
            if text.is_empty() {
                return Vec::new();
            }
            let mine = !me.channel_id.is_empty() && channel == me.channel_id;
            let hl = !mine
                && ((!me.handle.is_empty() && lines::mentions(text, &me.handle)) || (!me.name.is_empty() && lines::mentions(text, &me.name.to_lowercase())));
            vec![ChatEvent::Msg {
                id,
                login,
                name,
                color,
                badges: roles(a),
                parts: text_parts(text),
                action: false,
                hl,
                reply_me: false,
                first: false,
                reply: None,
                ts: at,
                old,
                source: None,
                origin: None,
                paid: None,
            }]
        }
        "superChatEvent" => {
            let d = &s["superChatDetails"];
            let amount = d["amountDisplayString"].as_str().unwrap_or_default().to_string();
            vec![event("tip", format!("{name} sent a Super Chat"), d["userComment"].as_str().unwrap_or_default(), Some(amount).filter(|a| !a.is_empty()))]
        }
        "superStickerEvent" => {
            let d = &s["superStickerDetails"];
            let amount = d["amountDisplayString"].as_str().unwrap_or_default().to_string();
            let alt = d["superStickerMetadata"]["altText"].as_str().unwrap_or_default();
            vec![event("tip", format!("{name} sent a Super Sticker"), alt, Some(amount).filter(|a| !a.is_empty()))]
        }
        "newSponsorEvent" => {
            let level = s["newSponsorDetails"]["memberLevelName"].as_str().filter(|l| !l.is_empty());
            let head = match level {
                Some(l) => format!("{name} joined as {l}"),
                None => format!("{name} became a member"),
            };
            vec![event("sub", head, "", None)]
        }
        "memberMilestoneChatEvent" => {
            let d = &s["memberMilestoneChatDetails"];
            let months = d["memberMonth"].as_u64().unwrap_or(0);
            let head = if months > 0 { format!("{name} has been a member for {months} months") } else { format!("{name} is still a member") };
            vec![event("sub", head, d["userComment"].as_str().unwrap_or_default(), None)]
        }
        "membershipGiftingEvent" => {
            let n = s["membershipGiftingDetails"]["giftMembershipsCount"].as_u64().unwrap_or(1);
            let head = if n == 1 { format!("{name} gifted a membership") } else { format!("{name} gifted {n} memberships") };
            vec![event("gift", head, "", Some(n.to_string()))]
        }
        "messageDeletedEvent" => match s["messageDeletedDetails"]["deletedMessageId"].as_str() {
            Some(d) if !d.is_empty() => vec![ChatEvent::Deleted { id: format!("{YT}{d}") }],
            _ => Vec::new(),
        },
        "userBannedEvent" => {
            let d = &s["userBannedDetails"];
            let who = d["bannedUserDetails"]["channelId"].as_str().unwrap_or_default();
            if who.is_empty() {
                return Vec::new();
            }
            let them = d["bannedUserDetails"]["displayName"].as_str().unwrap_or(who);
            let text = match (d["banType"].as_str(), d["banDurationSeconds"].as_u64()) {
                (Some("temporary"), Some(secs)) => format!("{them} was timed out for {}.", lines::duration(secs)),
                _ => format!("{them} was banned."),
            };
            if old {
                return Vec::new();
            }
            vec![ChatEvent::UserCleared { login: format!("{YT}{who}") }, ChatEvent::Sys { text }]
        }
        _ => Vec::new(),
    }
}

/// A running YouTube chat.
pub struct Shared {
    pub channel_id: RwLock<String>,
    pub chat_id: RwLock<String>,
    /// The signed-in channel's own chat.
    pub own: bool,
    pub moderator: AtomicBool,
    /// Names and pictures of chatters seen, by login.
    pub users: Mutex<HashMap<String, (String, String)>>,
    /// Bans made from here this session, by login, so they can be lifted.
    pub bans: Mutex<HashMap<String, String>>,
}

impl Shared {
    pub fn chat_id(&self) -> Option<String> {
        Some(self.chat_id.read().unwrap_or_else(|e| e.into_inner()).clone()).filter(|c| !c.is_empty())
    }

    pub fn can_moderate(&self) -> bool {
        self.own || self.moderator.load(Ordering::Relaxed)
    }
}

pub struct Session {
    pub shared: Arc<Shared>,
    cancel: CancellationToken,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// How one chat was started.
pub struct Start {
    /// The `yt:` key it reads.
    pub key: String,
    /// The tab its lines go to: the key itself, or your Twitch chat when it joins your own.
    pub route: String,
    /// Joined into another tab: says nothing about joining, offline or roles.
    pub merged: bool,
}

pub fn start(notify: Notify, acct: Arc<Account>, me: Me, s: Start) -> Session {
    let shared = Arc::new(Shared {
        channel_id: RwLock::new(String::new()),
        chat_id: RwLock::new(String::new()),
        own: s.merged,
        moderator: AtomicBool::new(false),
        users: Mutex::new(HashMap::new()),
        bans: Mutex::new(HashMap::new()),
    });
    let cancel = CancellationToken::new();
    let task = run(notify, acct, me, s, shared.clone());
    let c = cancel.clone();
    tokio::spawn(async move {
        tokio::select! {
            _ = c.cancelled() => {}
            _ = task => {}
        }
    });
    Session { shared, cancel }
}

/// Lines read so far, so a reconnect shows none twice.
#[derive(Default)]
struct Seen {
    order: VecDeque<String>,
    set: HashSet<String>,
}

impl Seen {
    fn first_time(&mut self, id: &str) -> bool {
        if id.is_empty() || !self.set.insert(id.to_string()) {
            return id.is_empty();
        }
        self.order.push_back(id.to_string());
        if self.order.len() > 4000 {
            if let Some(old) = self.order.pop_front() {
                self.set.remove(&old);
            }
        }
        true
    }
}

enum Stop {
    /// The stream ended: look for the next one.
    Ended,
    /// The day's quota is used up.
    Quota,
    /// The sign-in is gone.
    SignedOut,
}

async fn run(notify: Notify, acct: Arc<Account>, me: Me, s: Start, shared: Arc<Shared>) {
    let say = |text: &str| notify(Ui::Chat { channel: s.route.clone(), batch: vec![ChatEvent::Sys { text: text.into() }] });
    let mut announced = false;
    let mut said_offline = false;
    let mut backoff = Duration::from_secs(5);
    loop {
        // Your own broadcasts cost 1 unit to check; another channel's search costs more, so
        // it is checked less often.
        let wait = if s.merged || shared.own_key(&s.key, &me) { Duration::from_secs(90) } else { Duration::from_secs(600) };
        let found = match s.merged {
            true => own_live(&acct).await.map(|c| Some(Found { channel_id: me.channel_id.clone(), name: me.name.clone(), chat_id: c })),
            false => find(&acct, &s.key, &me.channel_id).await,
        };
        let found = match found {
            Ok(Some(f)) => f,
            Ok(None) => {
                if !s.merged {
                    notify(Ui::JoinFailed {
                        channel: s.route.clone(),
                        why: format!("YouTube has no channel or stream for {}.", crate::platform::label(&s.key)),
                    });
                }
                return;
            }
            Err(e) if e.unauthorized() => return,
            Err(e) if e.reason == "quotaExceeded" => {
                say("YouTube's daily limit for this Google project is used up, so YouTube chat pauses until it resets at midnight Pacific.");
                tokio::time::sleep(Duration::from_secs(1800)).await;
                continue;
            }
            Err(e) => {
                if !announced && !s.merged && e.status != 0 {
                    notify(Ui::JoinFailed { channel: s.route.clone(), why: format!("YouTube said: {e}") });
                    return;
                }
                log::warn!("youtube find: {e}");
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(300));
                continue;
            }
        };
        backoff = Duration::from_secs(5);
        *shared.channel_id.write().unwrap_or_else(|e| e.into_inner()) = found.channel_id.clone();
        let own = !me.channel_id.is_empty() && found.channel_id == me.channel_id;
        if !announced && !s.merged {
            announced = true;
            notify(Ui::Joined { channel: s.route.clone(), id: found.channel_id.clone(), name: found.name.clone() });
            notify(Ui::Role { channel: s.route.clone(), moderator: own, broadcaster: own });
            notify(Ui::ChatReady { channel: s.route.clone() });
        }
        if own {
            shared.moderator.store(true, Ordering::Relaxed);
        }
        if !s.merged {
            let live = if found.chat_id.is_some() { vec![s.route.clone()] } else { Vec::new() };
            notify(Ui::OnAir { checked: vec![s.route.clone()], live });
        }
        let Some(chat_id) = found.chat_id else {
            if !s.merged && !said_offline {
                said_offline = true;
                say(&format!("{} isn't live on YouTube. Moomu Chat looks again every few minutes.", found.name));
            }
            tokio::time::sleep(wait).await;
            continue;
        };
        said_offline = false;
        *shared.chat_id.write().unwrap_or_else(|e| e.into_inner()) = chat_id.clone();
        if s.merged {
            say("Your YouTube live chat shows here too.");
        }
        let stop = read(&notify, &acct, &me, &s.route, &chat_id, &shared).await;
        shared.chat_id.write().unwrap_or_else(|e| e.into_inner()).clear();
        match stop {
            Stop::Ended => {
                say("The YouTube stream ended.");
                if !s.merged {
                    notify(Ui::OnAir { checked: vec![s.route.clone()], live: Vec::new() });
                }
                tokio::time::sleep(wait).await;
            }
            Stop::Quota => {
                say("YouTube's daily limit for this Google project is used up, so YouTube chat pauses until it resets at midnight Pacific.");
                tokio::time::sleep(Duration::from_secs(1800)).await;
            }
            Stop::SignedOut => return,
        }
    }
}

impl Shared {
    fn own_key(&self, key: &str, me: &Me) -> bool {
        let id = self.channel_id.read().unwrap_or_else(|e| e.into_inner());
        !me.channel_id.is_empty() && (*id == me.channel_id || key.strip_prefix(YT) == Some(me.channel_id.as_str()))
    }
}

/// What one answer from the chat holds.
struct Page {
    items: Vec<Value>,
    next: Option<String>,
    wait: Option<Duration>,
    ended: bool,
}

fn page(v: &Value) -> Page {
    Page {
        items: v["items"].as_array().cloned().unwrap_or_default(),
        next: v["nextPageToken"].as_str().map(str::to_string),
        wait: v["pollingIntervalMillis"].as_u64().map(Duration::from_millis),
        ended: v["offlineAt"].as_str().is_some(),
    }
}

fn stop_for(e: &ApiError) -> Option<Stop> {
    match e.reason.as_str() {
        "liveChatEnded" | "liveChatNotFound" | "liveChatDisabled" => Some(Stop::Ended),
        "quotaExceeded" => Some(Stop::Quota),
        _ if e.unauthorized() => Some(Stop::SignedOut),
        _ if e.status == 404 => Some(Stop::Ended),
        _ => None,
    }
}

/// Reads one live chat until it ends. Tries YouTube's chat stream first, and asks again at
/// YouTube's pace when the stream isn't offered.
async fn read(notify: &Notify, acct: &Account, me: &Me, route: &str, chat_id: &str, shared: &Shared) -> Stop {
    let mut seen = Seen::default();
    let mut token: Option<String> = None;
    let mut first = true;
    let mut streaming = true;
    let mut backoff = Duration::from_secs(2);
    loop {
        let mut q: Vec<(&str, String)> = vec![("liveChatId", chat_id.to_string()), ("part", PARTS.into()), ("maxResults", "500".into())];
        if let Some(t) = &token {
            q.push(("pageToken", t.clone()));
        }
        let started = tokio::time::Instant::now();
        let result = if streaming {
            stream_once(notify, acct, me, route, &q, &mut seen, &mut token, &mut first, shared).await
        } else {
            poll_once(notify, acct, me, route, &q, &mut seen, &mut token, &mut first, shared).await
        };
        match result {
            Ok(Read::Ended) => return Stop::Ended,
            Ok(Read::NoStream) => {
                log::info!("youtube: chat stream not offered, asking at YouTube's pace");
                streaming = false;
                continue;
            }
            Ok(Read::Again(wait)) => {
                backoff = Duration::from_secs(2);
                // A stream that stayed open goes straight back; one that closed at once waits
                // like a poll would, so quota isn't spent faster than asking would spend it.
                let rest = wait.unwrap_or(POLL_FLOOR).clamp(POLL_FLOOR, Duration::from_secs(30)).saturating_sub(started.elapsed());
                tokio::time::sleep(rest).await;
            }
            Err(e) => {
                if let Some(stop) = stop_for(&e) {
                    return stop;
                }
                log::warn!("youtube chat: {e}");
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(60));
            }
        }
    }
}

enum Read {
    Ended,
    NoStream,
    Again(Option<Duration>),
}

#[allow(clippy::too_many_arguments)]
fn deliver(notify: &Notify, me: &Me, route: &str, p: Page, seen: &mut Seen, token: &mut Option<String>, first: &mut bool, shared: &Shared) -> bool {
    let old = std::mem::replace(first, false);
    let mut batch = Vec::new();
    for it in &p.items {
        if !seen.first_time(it["id"].as_str().unwrap_or_default()) {
            continue;
        }
        if it["snippet"]["type"] == "chatEndedEvent" {
            return true;
        }
        let a = &it["authorDetails"];
        if let Some(ch) = a["channelId"].as_str() {
            let name = a["displayName"].as_str().unwrap_or(ch).to_string();
            let avatar = a["profileImageUrl"].as_str().unwrap_or_default().to_string();
            shared.users.lock().unwrap_or_else(|e| e.into_inner()).insert(format!("{YT}{ch}"), (name, avatar));
            if ch == me.channel_id && a["isChatModerator"].as_bool() == Some(true) && !shared.moderator.swap(true, Ordering::Relaxed) && route.starts_with(YT) {
                notify(Ui::Role { channel: route.to_string(), moderator: true, broadcaster: false });
            }
        }
        batch.extend(item(it, me, old));
    }
    if let Some(n) = p.next {
        *token = Some(n);
    }
    if !batch.is_empty() {
        notify(Ui::Chat { channel: route.to_string(), batch });
    }
    p.ended
}

#[allow(clippy::too_many_arguments)]
async fn poll_once(
    notify: &Notify,
    acct: &Account,
    me: &Me,
    route: &str,
    q: &[(&str, String)],
    seen: &mut Seen,
    token: &mut Option<String>,
    first: &mut bool,
    shared: &Shared,
) -> Result<Read, ApiError> {
    let v = acct.call(Method::GET, &format!("{API}/liveChat/messages"), q, None).await?;
    let p = page(&v);
    let wait = p.wait;
    if deliver(notify, me, route, p, seen, token, first, shared) {
        return Ok(Read::Ended);
    }
    Ok(Read::Again(wait))
}

#[allow(clippy::too_many_arguments)]
async fn stream_once(
    notify: &Notify,
    acct: &Account,
    me: &Me,
    route: &str,
    q: &[(&str, String)],
    seen: &mut Seen,
    token: &mut Option<String>,
    first: &mut bool,
    shared: &Shared,
) -> Result<Read, ApiError> {
    let mut r = match acct.stream(&format!("{API}/liveChat/messages/stream"), q).await {
        Ok(r) => r,
        Err(e) if stop_for(&e).is_some() => return Err(e),
        Err(e) if e.status == 0 => return Err(e),
        Err(e) => {
            log::info!("youtube stream: {e}");
            return Ok(Read::NoStream);
        }
    };
    let mut scan = ObjectScanner::default();
    let mut got = false;
    let mut wait = None;
    loop {
        let chunk = match r.chunk().await {
            Ok(Some(c)) => c,
            Ok(None) => break,
            Err(e) => {
                if got {
                    break;
                }
                return Err(ApiError { status: 0, message: e.to_string(), reason: String::new() });
            }
        };
        for v in scan.push(&chunk) {
            if v.get("error").is_some() {
                let e = ApiError {
                    status: v["error"]["code"].as_u64().unwrap_or(0) as u16,
                    message: v["error"]["message"].as_str().unwrap_or("YouTube stopped the chat.").into(),
                    reason: v["error"]["errors"][0]["reason"].as_str().or_else(|| v["error"]["status"].as_str()).unwrap_or_default().into(),
                };
                return Err(e);
            }
            got = true;
            let p = page(&v);
            wait = p.wait.or(wait);
            if deliver(notify, me, route, p, seen, token, first, shared) {
                return Ok(Read::Ended);
            }
        }
    }
    if !got {
        return Ok(Read::NoStream);
    }
    Ok(Read::Again(wait))
}

fn chat_of(shared: &Shared) -> Result<String, String> {
    shared.chat_id().ok_or_else(|| "This YouTube channel isn't live, so its chat is closed.".to_string())
}

pub async fn send(acct: &Account, shared: &Shared, text: &str) -> Result<(), String> {
    if text.chars().count() > MAX_LEN {
        return Err(format!("YouTube takes messages of up to {MAX_LEN} characters."));
    }
    let body = json!({ "snippet": { "liveChatId": chat_of(shared)?, "type": "textMessageEvent", "textMessageDetails": { "messageText": text } } });
    acct.call(Method::POST, &format!("{API}/liveChat/messages"), &[("part", "snippet".into())], Some(&body)).await.map_err(|e| said(&e))?;
    Ok(())
}

pub async fn delete(acct: &Account, id: &str) -> Result<(), String> {
    let id = id.strip_prefix(YT).unwrap_or(id);
    acct.call(Method::DELETE, &format!("{API}/liveChat/messages"), &[("id", id.into())], None).await.map_err(|e| said(&e))?;
    Ok(())
}

/// Times out for `seconds`, or bans when 0.
pub async fn ban(acct: &Account, shared: &Shared, login: &str, seconds: u64) -> Result<(), String> {
    let who = login.strip_prefix(YT).unwrap_or(login);
    let mut snippet = json!({ "liveChatId": chat_of(shared)?, "type": "permanent", "bannedUserDetails": { "channelId": who } });
    if seconds > 0 {
        snippet["type"] = "temporary".into();
        snippet["banDurationSeconds"] = seconds.into();
    }
    let v = acct
        .call(Method::POST, &format!("{API}/liveChat/bans"), &[("part", "snippet".into())], Some(&json!({ "snippet": snippet })))
        .await
        .map_err(|e| said(&e))?;
    if let Some(id) = v["id"].as_str() {
        shared.bans.lock().unwrap_or_else(|e| e.into_inner()).insert(login.to_string(), id.to_string());
    }
    Ok(())
}

pub async fn unban(acct: &Account, shared: &Shared, login: &str) -> Result<(), String> {
    let id = shared.bans.lock().unwrap_or_else(|e| e.into_inner()).get(login).cloned();
    let Some(id) = id else {
        return Err("YouTube lets Moomu Chat lift only bans it made since it opened. Lift this one in YouTube Studio.".into());
    };
    acct.call(Method::DELETE, &format!("{API}/liveChat/bans"), &[("id", id)], None).await.map_err(|e| said(&e))?;
    shared.bans.lock().unwrap_or_else(|e| e.into_inner()).remove(login);
    Ok(())
}

fn said(e: &ApiError) -> String {
    match e.reason.as_str() {
        "quotaExceeded" => "YouTube's daily limit for this Google project is used up. It resets at midnight Pacific.".into(),
        "forbidden" | "insufficientPermissions" => "YouTube says this account may not do that here.".into(),
        "liveChatEnded" => "That YouTube stream has ended.".into(),
        "rateLimitExceeded" => "YouTube says that's too fast. Wait a moment and try again.".into(),
        _ => format!("YouTube said: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn me() -> Me {
        Me { channel_id: "UCme".into(), handle: "haruxee".into(), name: "Haruxee".into() }
    }

    #[test]
    fn a_message_with_roles() {
        let v = json!({
            "id": "abc",
            "snippet": { "type": "textMessageEvent", "publishedAt": "2026-12-05T04:05:35.123Z",
                         "textMessageDetails": { "messageText": "hi @haruxee check youtube.com" } },
            "authorDetails": { "channelId": "UCx", "displayName": "@Viewer", "isChatModerator": true, "isChatSponsor": true, "isChatOwner": false }
        });
        let out = item(&v, &me(), false);
        let ChatEvent::Msg { id, login, name, badges, hl, ts, parts, .. } = &out[0] else { panic!("not a message") };
        assert_eq!(id, "yt:abc");
        assert_eq!(login, "yt:UCx");
        assert_eq!(name, "@Viewer");
        assert!(*hl);
        assert_eq!(*ts, 1_796_443_535_123);
        let titles: Vec<&str> = badges.iter().map(|b| b.title.as_str()).collect();
        assert_eq!(titles, ["YouTube", "Moderator", "Member"]);
        assert!(parts.iter().any(|p| matches!(p, Part::Link { .. })));
        assert!(parts.iter().any(|p| matches!(p, Part::Mention { login, .. } if login == "haruxee")));
    }

    #[test]
    fn paid_and_member_events() {
        let sc = json!({ "id": "1", "snippet": { "type": "superChatEvent", "superChatDetails": { "amountDisplayString": "$5.00", "userComment": "gg" } }, "authorDetails": { "channelId": "UCa", "displayName": "Fan" } });
        let ChatEvent::Event { kind, amount, head, .. } = &item(&sc, &me(), false)[0] else { panic!() };
        assert_eq!((kind.as_str(), amount.as_deref(), head.as_str()), ("tip", Some("$5.00"), "Fan sent a Super Chat"));
        let gift = json!({ "id": "2", "snippet": { "type": "membershipGiftingEvent", "membershipGiftingDetails": { "giftMembershipsCount": 5 } }, "authorDetails": { "channelId": "UCb", "displayName": "Gifter" } });
        let ChatEvent::Event { kind, amount, .. } = &item(&gift, &me(), false)[0] else { panic!() };
        assert_eq!((kind.as_str(), amount.as_deref()), ("gift", Some("5")));
    }

    #[test]
    fn deletions_and_bans() {
        let del = json!({ "id": "3", "snippet": { "type": "messageDeletedEvent", "messageDeletedDetails": { "deletedMessageId": "abc" } }, "authorDetails": { "channelId": "UCm" } });
        assert!(matches!(&item(&del, &me(), false)[0], ChatEvent::Deleted { id } if id == "yt:abc"));
        let ban = json!({ "id": "4", "snippet": { "type": "userBannedEvent", "userBannedDetails": { "banType": "temporary", "banDurationSeconds": 300, "bannedUserDetails": { "channelId": "UCx", "displayName": "Troll" } } }, "authorDetails": { "channelId": "UCm" } });
        let out = item(&ban, &me(), false);
        assert!(matches!(&out[0], ChatEvent::UserCleared { login } if login == "yt:UCx"));
        assert!(matches!(&out[1], ChatEvent::Sys { text } if text == "Troll was timed out for 5 minutes."));
        let odd = json!({ "id": "5", "snippet": { "type": "pollEvent" } });
        assert!(item(&odd, &me(), false).is_empty());
    }

    #[test]
    fn seen_once() {
        let mut s = Seen::default();
        assert!(s.first_time("a"));
        assert!(!s.first_time("a"));
        assert!(s.first_time("b"));
    }
}
