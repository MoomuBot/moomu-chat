//! Sign-in, chat start and stop, sending and moderation. The window calls these on the tokio
//! runtime and gets results back as [`Ui`] events.

mod moomu;
mod platforms;

use crate::chat::{self, Session as ChatSession};
use crate::lines::duration;
use crate::oauth::Account;
use crate::platform::Platform;
use crate::secrets;
use crate::twitch::{self, Error, TwitchClient, TwitchTokens};
use crate::ui_events::{Notify, Problem, Profile, SubCheck, Ui, User};
use reqwest::Method;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::sync::{Mutex, RwLock};
use tokio_util::sync::CancellationToken;

type CmdResult<T> = Result<T, String>;

pub struct Backend {
    notify: Notify,
    twitch: RwLock<Option<Arc<TwitchClient>>>,
    /// One chat per channel, by login.
    chats: Mutex<HashMap<String, ChatSession>>,
    demo: AtomicBool,
    kick: RwLock<Option<Arc<Account>>>,
    youtube: RwLock<Option<Arc<Account>>>,
    /// A Kick or YouTube sign-in waiting on the browser.
    platform_login: Mutex<HashMap<Platform, CancellationToken>>,
    /// YouTube chats by tab, and your own one joined into your own tab by "+" and that tab.
    yt_chats: Mutex<HashMap<String, crate::youtube::Session>>,
    /// Kick chats, keyed the same way.
    kick_chats: Mutex<HashMap<String, crate::kick::Session>>,
    /// Moomu's live feed while it runs, and a Moomu sign-in waiting on the browser.
    moomu_feed: Mutex<Option<CancellationToken>>,
    moomu_login: Mutex<Option<CancellationToken>>,
    /// Moomu's sign-in on this computer, which keeps Twitch and Kick signed in here.
    broker: RwLock<Option<Arc<crate::moomu::Broker>>>,
    /// Waiting for Twitch to allow Moomu in the browser.
    allowing: Mutex<Option<CancellationToken>>,
    /// Kick through Moomu was signed out here; leave it until the next launch.
    kick_unlent: AtomicBool,
    yt_unlent: AtomicBool,
    /// Your own tab when the Moomu channel has no Twitch: your Kick or YouTube chat's key.
    home: RwLock<String>,
}

/// One row of Twitch's subscriber list, or nothing when they don't subscribe.
fn sub_check(row: &serde_json::Value) -> SubCheck {
    let Some(tier) = row["tier"].as_str() else {
        return SubCheck::No;
    };
    let tier = match tier {
        "3000" => 3,
        "2000" => 2,
        _ => 1,
    };
    let gift_from = row["is_gift"].as_bool().unwrap_or(false).then(|| row["gifter_name"].as_str().unwrap_or_default().to_string());
    SubCheck::Yes { tier, gift_from }
}

fn twitch_err(e: Error) -> String {
    if e.to_string().to_lowercase().contains("missing scope") {
        "Moomu Chat needs one more permission for this. Sign out and sign in again to allow it.".into()
    } else if e.is_unauthorized() {
        format!("Twitch said no ({e}). If this keeps happening, sign out and sign in again.")
    } else {
        e.to_string()
    }
}

impl Backend {
    pub fn new(notify: Notify) -> Arc<Self> {
        Arc::new(Self {
            notify,
            twitch: RwLock::new(None),
            chats: Mutex::new(HashMap::new()),
            demo: AtomicBool::new(false),
            kick: RwLock::new(None),
            youtube: RwLock::new(None),
            platform_login: Mutex::new(HashMap::new()),
            yt_chats: Mutex::new(HashMap::new()),
            kick_chats: Mutex::new(HashMap::new()),
            moomu_feed: Mutex::new(None),
            moomu_login: Mutex::new(None),
            broker: RwLock::new(None),
            allowing: Mutex::new(None),
            kick_unlent: AtomicBool::new(false),
            yt_unlent: AtomicBool::new(false),
            home: RwLock::new(String::new()),
        })
    }

    pub fn note(&self, text: impl Into<String>, bad: bool) {
        (self.notify)(Ui::Note { text: text.into(), bad });
    }

    async fn client(&self) -> CmdResult<Arc<TwitchClient>> {
        self.twitch.read().await.clone().ok_or_else(|| "Sign in to Twitch first.".to_string())
    }

    async fn running(&self, channel: &str) -> CmdResult<Arc<chat::Shared>> {
        self.chats.lock().await.get(channel).map(|s| s.shared.clone()).ok_or_else(|| "Join a channel first.".to_string())
    }

    /// Joins a channel's chat: finds its id, then reads it. The window hears Joined, or
    /// JoinFailed with the reason. Joining one already open does nothing.
    pub async fn join(&self, channel: String) {
        if Platform::of(&channel) != Platform::Twitch {
            if self.demo.load(Ordering::Relaxed) {
                return self.demo_platform(&channel, false);
            }
            return self.join_platform(channel).await;
        }
        let Some(login) = crate::settings::channel_login(&channel) else {
            return (self.notify)(Ui::JoinFailed { channel, why: "That isn't a Twitch channel name.".into() });
        };
        if self.demo.load(Ordering::Relaxed) {
            return self.demo_join(&login);
        }
        if self.chats.lock().await.contains_key(&login) {
            return;
        }
        let client = match self.client().await {
            Ok(c) => c,
            Err(why) => return (self.notify)(Ui::JoinFailed { channel: login, why }),
        };
        let found = client.helix(Method::GET, "/users", &[("login", login.clone())], None).await;
        let (id, name) = match found {
            Ok(v) => match (v["data"][0]["id"].as_str(), v["data"][0]["display_name"].as_str()) {
                (Some(id), name) if !id.is_empty() => (id.to_string(), name.filter(|n| !n.is_empty()).unwrap_or(&login).to_string()),
                _ => return (self.notify)(Ui::JoinFailed { channel: login.clone(), why: format!("There's no Twitch channel called {login}.") }),
            },
            Err(e) => return (self.notify)(Ui::JoinFailed { channel: login, why: twitch_err(e) }),
        };
        let t = client.tokens().await;
        let mut chats = self.chats.lock().await;
        if chats.contains_key(&login) {
            return;
        }
        let own = id == t.user_id;
        let target = chat::Target { me_login: t.login, me_id: t.user_id, channel_login: login.clone(), channel_id: id.clone() };
        chats.insert(login.clone(), chat::start(self.notify.clone(), client, target));
        drop(chats);
        (self.notify)(Ui::Joined { channel: login.clone(), id, name });
        if own {
            (self.notify)(Ui::Role { channel: login.clone(), moderator: true, broadcaster: true });
        }
        self.check_on_air(Some(login)).await;
    }

    /// Asks Twitch which chats are streaming: just `only`, or every chat that is open.
    /// The window hears OnAir. A failed ask says nothing, so the tabs keep what they showed.
    pub async fn check_on_air(&self, only: Option<String>) {
        if self.demo.load(Ordering::Relaxed) {
            return;
        }
        let logins: Vec<String> = match only {
            Some(l) => vec![l],
            None => self.chats.lock().await.keys().cloned().collect(),
        };
        // Kick and YouTube chats say when they are live as they find out.
        let logins: Vec<String> = logins.into_iter().filter(|l| Platform::of(l) == Platform::Twitch).collect();
        if logins.is_empty() {
            return;
        }
        let Ok(client) = self.client().await else {
            return;
        };
        let mut live = Vec::new();
        for chunk in logins.chunks(100) {
            let mut q: Vec<(&str, String)> = chunk.iter().map(|l| ("user_login", l.clone())).collect();
            q.push(("first", "100".to_string()));
            match client.helix(Method::GET, "/streams", &q, None).await {
                Ok(v) => live.extend(v["data"].as_array().into_iter().flatten().filter_map(|s| s["user_login"].as_str()).map(str::to_lowercase)),
                Err(e) => {
                    log::warn!("stream check: {e}");
                    return;
                }
            }
        }
        (self.notify)(Ui::OnAir { checked: logins, live });
    }

    /// Leaves a channel's chat.
    pub async fn leave(&self, channel: &str) {
        self.chats.lock().await.remove(channel);
        self.yt_chats.lock().await.remove(channel);
        self.kick_chats.lock().await.remove(channel);
    }

    /// On launch: Kick, Twitch and YouTube come only through Moomu, when this computer is
    /// signed in to it (here or in Moomu Control). Otherwise the sign-in screen.
    pub async fn restore(self: &Arc<Self>) {
        // Sign-ins older versions made on this computer are dropped unread: Moomu keeps them now,
        // and when a platform ended one it only ever brought a "signed out" warning.
        secrets::forget_old_sign_ins();
        self.platforms_off();
        if std::env::var_os("MOOMU_CHAT_DEMO").is_some() {
            self.tell_moomu(crate::ui_events::MoomuState::On { name: "haruxee".into(), control: false, live: true });
            return self.demo();
        }
        // Moomu can be slow to answer, or down; the window waits for it only so long.
        let b = Arc::clone(self);
        let moomu = tokio::spawn(async move { b.restore_moomu().await });
        let broker = tokio::time::timeout(std::time::Duration::from_secs(12), moomu).await.ok().and_then(Result::ok).flatten();
        let Err(allow) = self.start_through(broker).await else { return };
        let unreachable = allow.is_none() && matches!(secrets::load_moomu(), Ok(Some(_)));
        (self.notify)(Ui::SignedOut { allow });
        if unreachable {
            let b = Arc::clone(self);
            tokio::spawn(async move { b.reach_moomu_later().await });
        }
    }

    /// Starts chat with what Moomu lends: Twitch, or Kick and YouTube when the channel has no
    /// Twitch or it is switched off. Otherwise the page where Twitch needs its OK, if that is
    /// what stands in the way.
    async fn start_through(&self, broker: Option<Arc<crate::moomu::Broker>>) -> Result<(), Option<String>> {
        use crate::moomu::LendError;
        let Some(broker) = broker else { return Err(None) };
        match self.lend_twitch(&broker).await {
            Ok(c) => {
                *self.twitch.write().await = Some(c);
                self.start_chat().await;
                self.lend_platforms().await;
                Ok(())
            }
            // Twitch switched off on Moomu, or a channel made with Kick or YouTube: chat goes on
            // without it.
            Err(LendError::Needs { code, .. }) if code == "platform_off" || code == "not_linked" => {
                self.start_without_twitch().await;
                Ok(())
            }
            Err(LendError::Needs { url, .. }) => Err(Some(url)),
            Err(e) => {
                log::warn!("twitch through moomu: {e}");
                Err(None)
            }
        }
    }

    /// Signed in to Moomu, but Moomu couldn't be reached at launch: try again every little
    /// while, for half an hour, and start chat once it answers. Signing in or out meanwhile
    /// stops it.
    async fn reach_moomu_later(self: Arc<Self>) {
        const EVERY: std::time::Duration = std::time::Duration::from_secs(20);
        let until = tokio::time::Instant::now() + std::time::Duration::from_secs(30 * 60);
        while tokio::time::Instant::now() < until {
            tokio::time::sleep(EVERY).await;
            let started = self.twitch.read().await.is_some() || !self.home.read().await.is_empty();
            if started || !matches!(secrets::load_moomu(), Ok(Some(_))) {
                return;
            }
            let broker = match self.broker.read().await.clone() {
                Some(b) => Some(b),
                None => self.restore_moomu().await,
            };
            match self.start_through(broker).await {
                Ok(()) => return,
                Err(Some(url)) => return self.ask_allow(url),
                Err(None) => {}
            }
        }
    }

    /// Twitch through Moomu: a token Moomu keeps renewed, and who it belongs to.
    async fn lend_twitch(&self, broker: &Arc<crate::moomu::Broker>) -> Result<Arc<TwitchClient>, crate::moomu::LendError> {
        use crate::moomu::LendError;
        let lent = broker.lend("twitch", false).await?;
        let http = twitch::http_client().map_err(|e| LendError::Other(e.to_string()))?;
        let lent = match twitch::validate(&http, &lent.access).await {
            Ok(_) => lent,
            // Twitch forgot it before it ran out: Moomu checks and renews.
            Err(e) if e.is_unauthorized() => broker.lend("twitch", true).await?,
            Err(e) => return Err(LendError::Other(e.to_string())),
        };
        let (user_id, login) = twitch::validate(&http, &lent.access).await.map_err(|e| LendError::Other(e.to_string()))?;
        let tokens = TwitchTokens { client_id: lent.client_id, access_token: lent.access, refresh_token: None, user_id, login };
        let notify = self.notify.clone();
        TwitchClient::lent(
            tokens,
            Arc::clone(broker),
            Some(Box::new(move || {
                notify(Ui::Problem {
                    kind: Problem::Rejected,
                    text: "Moomu signed Moomu Chat out on this computer. Sign in to Moomu again to keep chatting.".into(),
                });
            })),
        )
        .map_err(|e| LendError::Other(e.to_string()))
    }

    /// Moomu needs Twitch's OK once, in the browser.
    fn ask_allow(&self, url: String) {
        (self.notify)(Ui::Allow { url, text: "Allow Moomu on Twitch once, and Moomu Chat and Moomu Control stay signed in for good.".into() });
    }

    /// Opens Twitch's page to allow Moomu, then waits for it and switches to Moomu's sign-in.
    pub async fn allow_on_twitch(self: Arc<Self>, url: String) {
        if !url.starts_with(crate::moomu::BASE) && !url.starts_with(crate::moomu::OLD_BASE) {
            return;
        }
        let _ = open::that_detached(&url);
        self.wait_for_allow().await;
    }

    /// Settings' Link key for Twitch on a channel made with Kick or YouTube: opens Moomu's page
    /// for linking Twitch, then waits for it as for allowing Moomu on Twitch.
    pub async fn link_twitch(self: Arc<Self>) {
        let Some(broker) = self.broker.read().await.clone() else {
            return self.note("Sign in to Moomu first, under Moomu above.", true);
        };
        match broker.lend("twitch", false).await {
            Ok(_) => self.wait_for_allow().await,
            Err(crate::moomu::LendError::Needs { url, .. }) => self.allow_on_twitch(url).await,
            Err(e) => self.note(e.to_string(), true),
        }
    }

    /// Asks Moomu every few seconds, for ten minutes, until Twitch allowed it.
    async fn wait_for_allow(self: &Arc<Self>) {
        let cancel = CancellationToken::new();
        if let Some(old) = self.allowing.lock().await.replace(cancel.clone()) {
            old.cancel();
        }
        let until = tokio::time::Instant::now() + std::time::Duration::from_secs(600);
        while tokio::time::Instant::now() < until {
            tokio::select! {
                _ = cancel.cancelled() => return,
                _ = tokio::time::sleep(std::time::Duration::from_secs(4)) => {}
            }
            let Some(broker) = self.broker.read().await.clone() else { continue };
            match self.lend_twitch(&broker).await {
                Ok(c) => {
                    self.allowing.lock().await.take();
                    let same = match self.twitch.read().await.clone() {
                        Some(old) if old.is_lent() => {
                            old.take_lent(c.tokens().await.access_token).await;
                            true
                        }
                        _ => false,
                    };
                    if same {
                        (self.notify)(Ui::ProblemGone);
                    } else {
                        *self.twitch.write().await = Some(c);
                        self.start_chat().await;
                    }
                    self.lend_platforms().await;
                    return;
                }
                Err(crate::moomu::LendError::SignedOut) => return,
                Err(_) => {}
            }
        }
        self.allowing.lock().await.take();
    }

    /// Sample chat for checking the look without signing in (MOOMU_CHAT_DEMO=1).
    fn demo(&self) {
        self.demo.store(true, Ordering::Relaxed);
        for platform in [Platform::Kick, Platform::YouTube] {
            let state = crate::ui_events::AccountState::On { name: "haruxee".into(), avatar: String::new(), moomu: true };
            (self.notify)(Ui::Account { platform, state, client_id: String::new(), has_secret: false });
        }
        (self.notify)(Ui::SignedIn(User { login: "haruxee".into(), user_id: "1".into(), moomu: false, home: "haruxee".into() }));
    }

    /// Sample chat for a demo channel: the full set in the person's own, a few lines elsewhere.
    fn demo_join(&self, channel: &str) {
        use crate::{irc, lines};
        let own = channel == "haruxee";
        let chat = |batch: Vec<lines::ChatEvent>| (self.notify)(Ui::Chat { channel: channel.to_string(), batch });
        (self.notify)(Ui::Joined { channel: channel.into(), id: if own { "1".into() } else { format!("demo-{channel}") }, name: channel.into() });
        (self.notify)(Ui::Role { channel: channel.into(), moderator: own, broadcaster: own });
        (self.notify)(Ui::ChatReady { channel: channel.into() });
        (self.notify)(Ui::OnAir { checked: vec![channel.into()], live: if own { Vec::new() } else { vec![channel.into()] } });
        if !own {
            let lines = [
                format!("@badges=;color=#5B8CFF;display-name=Regular;id={channel}-1 :regular!r@r PRIVMSG #{channel} :good morning chat"),
                format!("@badges=;color=#FF7F50;display-name=Fan;id={channel}-2 :fan!f@f PRIVMSG #{channel} :@haruxee you're here too"),
                format!(
                    "@badges=;color=#9ACD32;display-name=NewFace;first-msg=1;id={channel}-3 :newface!n@n PRIVMSG #{channel} :first time catching a stream live"
                ),
            ];
            chat(lines.iter().filter_map(|l| irc::parse(l)).map(|m| lines::message(&m, false, "haruxee", &HashMap::new(), &HashMap::new())).collect());
            return;
        }
        // MOOMU_CHAT_DEMO_SHOWCASE=1: a calmer sample for pictures of the app, with Twitch,
        // YouTube and Kick lines side by side and one poll.
        if own && std::env::var_os("MOOMU_CHAT_DEMO_SHOWCASE").is_some() {
            return self.demo_showcase(channel);
        }
        let samples = [
            "@badges=broadcaster/1;color=#0000FF;display-name=Haruxee;emotes=25:6-10;id=a1;tmi-sent-ts=1700000000000 :haruxee!h@h PRIVMSG #haruxee :hello Kappa welcome in",
            "@badges=;color=;display-name=viewer1;first-msg=1;id=a2;reply-parent-display-name=Haruxee;reply-parent-user-login=haruxee;reply-parent-msg-body=hello\\sKappa :viewer1!v@v PRIVMSG #haruxee :@haruxee nice stream, check twitch.tv/haruxee",
            "@badges=;color=#123456;display-name=Lurker;id=a3 :lurker!l@l PRIVMSG #haruxee :\u{1}ACTION waves 👋🏽 love this ❤️\u{1}",
            "@badges=;color=#FF7F50;display-name=LongTalker;id=a4 :longtalker!l@l PRIVMSG #haruxee :this is a much longer message that should wrap onto a second line so we can see how wrapping looks in a narrow window",
            "@badges=;color=#9ACD32;display-name=FriendViewer;id=a6;room-id=1;source-room-id=2 :friendviewer!f@f PRIVMSG #haruxee :hi from the other side",
            "@badges=;color=#FF4A4A;display-name=Hypeman;id=a8 :hypeman!h@h PRIVMSG #haruxee :@haruxee that clip was insane",
            "@badges=;color=#DAA520;display-name=Supporter;id=a10;pinned-chat-paid-amount=500;pinned-chat-paid-exponent=2;pinned-chat-paid-currency=USD :supporter!s@s PRIVMSG #haruxee :keep it up!",
            "@display-name=Haruxee;login=haruxee;msg-id=announcement;msg-param-color=BLUE;id=a7;color=#0000FF :tmi.twitch.tv USERNOTICE #haruxee :Giveaway at 100 followers",
            "@display-name=Gifter;login=gifter;system-msg=Gifter\\ssubscribed\\sfor\\s3\\smonths!;id=a5;color=#FF0000 :tmi.twitch.tv USERNOTICE #haruxee :love it here",
        ];
        let mut batch = Vec::new();
        let mut samples: Vec<String> = samples.iter().map(|s| s.to_string()).collect();
        if let Ok(u) = std::env::var("MOOMU_CHAT_DEMO_LINK") {
            samples.push(format!(
                "@badges=;color=#FF69B4;display-name=Linker;id=a9 :linker!l@l PRIVMSG #haruxee :look at this {u} and this https://example.invalid/x"
            ));
        }
        for line in samples {
            let line = line.replace("\\u{1}", "\u{1}");
            if let Some(m) = irc::parse(&line) {
                batch.push(match m.command.as_str() {
                    "USERNOTICE" => lines::event(&m, false, &HashMap::new(), &HashMap::new()),
                    _ => lines::message(&m, false, "haruxee", &HashMap::new(), &HashMap::new()),
                });
            }
        }
        batch.push(lines::ChatEvent::Sys { text: "Lurker was timed out for 10 minutes.".into() });
        for ev in &mut batch {
            if let lines::ChatEvent::Msg { source: Some(s), .. } = ev {
                *s = "FriendStreamer".into();
            }
        }
        if std::env::var_os("MOOMU_CHAT_DEMO_PROBLEM").is_some() {
            (self.notify)(Ui::Problem { kind: Problem::Scopes, text: "Some permissions are missing, so hype trains, polls, predictions, redemptions and suspicious users will not show. Sign in again to let Twitch allow them.".into() });
        }
        chat(batch);
        self.demo_platform(channel, true);
        // MOOMU_CHAT_DEMO_NOTICES=1 fills the bell and the status line; =open also opens the list.
        if own && std::env::var_os("MOOMU_CHAT_DEMO_NOTICES").is_some() {
            (self.notify)(Ui::UpdateReady("0.16.0".into()));
            (self.notify)(Ui::Account {
                platform: crate::platform::Platform::Kick,
                state: crate::ui_events::AccountState::Failed("Kick ended the sign-in. Sign in again.".into()),
                client_id: String::new(),
                has_secret: false,
            });
            (self.notify)(Ui::Note { text: "Timed out spammer for 10 minutes".into(), bad: false });
        }
        if std::env::var_os("MOOMU_CHAT_DEMO_FLOOD").is_some() {
            let notify = self.notify.clone();
            let channel = channel.to_string();
            std::thread::spawn(move || {
                let mut n: u64 = 0;
                loop {
                    std::thread::sleep(std::time::Duration::from_millis(250));
                    let line =
                        format!("@badges=;color=#FF7F50;display-name=Flood;id=f{n} :flood!f@f PRIVMSG #haruxee :message number {n} in a steady stream of chat");
                    if let Some(m) = crate::irc::parse(&line) {
                        notify(Ui::Chat {
                            channel: channel.clone(),
                            batch: vec![crate::lines::message(&m, false, "haruxee", &HashMap::new(), &HashMap::new())],
                        });
                    }
                    n += 1;
                }
            });
        }
        use crate::live::*;
        use serde_json::json;
        let soon = |s: i64| (chrono::Utc::now() + chrono::Duration::seconds(s)).to_rfc3339();
        let demo = [
            (
                "channel.shared_chat.begin",
                json!({"participants": [
                {"broadcaster_user_id": "1", "broadcaster_user_name": "Haruxee"},
                {"broadcaster_user_id": "2", "broadcaster_user_name": "FriendStreamer"}]}),
            ),
            (
                "channel.hype_train.progress",
                json!({"id": "t", "type": "golden_kappa", "level": 3, "progress": 1200, "goal": 1800,
                "expires_at": soon(214), "all_time_high_level": 2,
                "top_contributions": [{"user_name": "Gifter", "type": "subscription", "total": 2500}, {"user_name": "BitsFan", "type": "bits", "total": 800}],
                "shared_train_participants": [{"broadcaster_user_id": "1", "broadcaster_user_name": "Haruxee"}, {"broadcaster_user_id": "2", "broadcaster_user_name": "FriendStreamer"}]}),
            ),
            (
                "channel.prediction.progress",
                json!({"id": "pr", "title": "Do we beat the boss first try?", "locks_at": soon(95),
                "outcomes": [{"id": "a", "title": "Yes", "color": "blue", "users": 41, "channel_points": 52000},
                             {"id": "b", "title": "No way", "color": "pink", "users": 63, "channel_points": 81000}]}),
            ),
            (
                "channel.poll.progress",
                json!({"id": "po", "title": "Next game?", "ends_at": soon(42),
                "choices": [{"title": "Hollow Knight", "votes": 18}, {"title": "Celeste", "votes": 27}, {"title": "Outer Wilds", "votes": 9}]}),
            ),
        ];
        for (kind, e) in demo {
            if let Some(l) = from_notification(kind, &e, "1") {
                (self.notify)(Ui::Live { channel: channel.to_string(), live: l });
            }
        }
    }

    fn demo_showcase(&self, channel: &str) {
        use crate::{irc, kick, lines, youtube};
        // Every sample chatter is new this stream; flagging them all would bury the picture.
        let mut prefs = (*crate::settings::get()).clone();
        prefs.hl_first_stream = false;
        crate::settings::set(prefs);
        let mut batch = Vec::new();
        let tw = |name: &str, color: &str, tags: &str, text: &str, n: usize| {
            let line = format!("@badges={tags};color={color};display-name={name};id=s{n} :{l}!x@x PRIVMSG #haruxee :{text}", l = name.to_lowercase());
            irc::parse(&line).map(|m| lines::message(&m, false, "haruxee", &HashMap::new(), &HashMap::new()))
        };
        let me = youtube::Me { channel_id: "UCdemo".into(), handle: "haruxee".into(), name: "Haruxee".into() };
        let now = chrono::Utc::now().to_rfc3339();
        let yt = |id: &str, name: &str, text: &str| {
            let v = serde_json::json!({"id": id, "snippet": {"type": "textMessageEvent", "publishedAt": now, "displayMessage": text,
                "textMessageDetails": {"messageText": text}}, "authorDetails": {"channelId": format!("UCsample{id}"), "displayName": name}});
            youtube::item(&v, &me, false)
        };
        let kk = |id: &str, uid: u64, name: &str, color: &str, text: &str| {
            let v = serde_json::json!({"message_id": id, "content": text, "created_at": now,
                "sender": {"user_id": uid, "username": name, "identity": {"username_color": color, "badges": []}}});
            kick::webhook("chat.message.sent", &v, "haruxee")
        };
        batch.extend(tw("Haruxee", "#8B7CF6", "broadcaster/1", "welcome in everyone, ranked grind tonight", 1));
        batch.extend(yt("y1", "MapleRun", "just got here, what rank are we at?"));
        batch.extend(kk("k1", 11, "fernlight", "#53FC18", "that last round was so clean"));
        batch.extend(tw("pixelbloom", "#FF7F50", "", "first time catching you live, love the new overlays", 2).map(|mut e| {
            if let lines::ChatEvent::Msg { first, .. } = &mut e {
                *first = true;
            }
            e
        }));
        if let Some(m) = irc::parse("@display-name=Juniper;login=juniper;system-msg=Juniper\\ssubscribed\\sfor\\s6\\smonths!;id=s3;color=#2E8B57 :tmi.twitch.tv USERNOTICE #haruxee :here every week") {
            batch.push(lines::event(&m, false, &HashMap::new(), &HashMap::new()));
        }
        batch.extend(tw("Hypeman", "#FF4A4A", "", "@haruxee that clutch was unreal", 4));
        let sc = serde_json::json!({"id": "y2", "snippet": {"type": "superChatEvent", "publishedAt": now, "displayMessage": "$10.00 from Sunny: for the next energy drink",
            "superChatDetails": {"amountDisplayString": "$10.00", "userComment": "for the next energy drink", "tier": 3}},
            "authorDetails": {"channelId": "UCsampley2", "displayName": "Sunny"}});
        batch.extend(youtube::item(&sc, &me, false));
        batch.extend(kk("k2", 12, "stormcrow", "#4FC3F7", "gg chat, see you next round"));
        batch.extend(tw("quietfox", "#9ACD32", "", "lurking from work, have a good stream", 5));
        batch.extend(yt("y3", "MapleRun", "the poll is so close haha"));
        (self.notify)(Ui::Chat { channel: channel.to_string(), batch });
        let poll = serde_json::json!({"id": "po", "title": "Next game?", "ends_at": (chrono::Utc::now() + chrono::Duration::seconds(84)).to_rfc3339(),
            "choices": [{"title": "Hollow Knight", "votes": 18}, {"title": "Celeste", "votes": 27}, {"title": "Outer Wilds", "votes": 9}]});
        if let Some(l) = crate::live::from_notification("channel.poll.progress", &poll, "1") {
            (self.notify)(Ui::Live { channel: channel.to_string(), live: l });
        }
    }

    /// Signed in: the window then joins the channels it keeps.
    async fn start_chat(&self) {
        let Ok(c) = self.client().await else { return };
        let t = c.tokens().await;
        self.home.write().await.clear();
        self.chats.lock().await.clear();
        self.clear_platform_chats().await;
        (self.notify)(Ui::SignedIn(User { home: t.login.clone(), login: t.login, user_id: t.user_id, moomu: c.is_lent() }));
        self.sync_merged().await;
    }

    /// Signed in to Moomu with a channel that has no Twitch: chat on Kick and YouTube, with your
    /// own Kick chat as your own tab, or your YouTube chat when there is no Kick.
    async fn start_without_twitch(&self) {
        self.twitch.write().await.take();
        self.lend_platforms().await;
        let mut home = String::new();
        if let Ok(acct) = self.account(Platform::Kick).await {
            match crate::kick::channel(&acct, None).await {
                Ok(Some(ch)) if !ch.slug.is_empty() => home = format!("{}{}", crate::platform::KICK, ch.slug.to_lowercase()),
                Ok(_) => {}
                Err(e) => log::warn!("own kick channel: {e}"),
            }
        }
        if home.is_empty() {
            if let Ok(acct) = self.account(Platform::YouTube).await {
                let id = acct.tokens().await.user_id;
                if !id.is_empty() {
                    home = format!("{}{id}", crate::platform::YT);
                }
            }
        }
        *self.home.write().await = home.clone();
        self.chats.lock().await.clear();
        self.clear_platform_chats().await;
        (self.notify)(Ui::SignedIn(User { login: String::new(), user_id: String::new(), moomu: true, home }));
        self.sync_merged().await;
    }

    /// Starts every chat again with the same sign-in, after a dropped connection.
    pub async fn reconnect_chat(&self, channels: Vec<String>) {
        if self.demo.load(Ordering::Relaxed) {
            return;
        }
        self.chats.lock().await.clear();
        self.clear_platform_chats().await;
        for ch in channels {
            self.join(ch).await;
        }
        self.sync_merged().await;
    }

    pub async fn sign_out(&self) {
        self.chats.lock().await.clear();
        self.clear_platform_chats().await;
        // Kept by Moomu: signing out here signs this computer out of Moomu too, or the next
        // launch would sign straight back in.
        let lent = self.twitch.write().await.take().is_some_and(|c| c.is_lent());
        let homed = !std::mem::take(&mut *self.home.write().await).is_empty();
        if lent || homed {
            self.moomu_sign_out().await;
        }
        (self.notify)(Ui::SignedOut { allow: None });
    }

    /// Emote codes for Tab completion, shortest first.
    /// Reads a chatter's profile for their card: who they are, how many follow them, and since
    /// when they have followed this channel.
    pub async fn load_profile(self: Arc<Self>, channel: String, login: String) {
        if Platform::of(&login) != Platform::Twitch {
            return self.platform_profile(channel, login).await;
        }
        let Ok(client) = self.client().await else {
            return;
        };
        let shared = self.running(&channel).await.ok();
        let login = login.trim_start_matches('@').to_lowercase();
        let Ok(r) = client.helix(Method::GET, "/users", &[("login", login.clone())], None).await else {
            return;
        };
        let u = &r["data"][0];
        let id = u["id"].as_str().unwrap_or_default().to_string();
        if id.is_empty() {
            return;
        }
        let day = |v: &serde_json::Value| v.as_str().map(|s| s.chars().take(10).collect::<String>()).filter(|s| !s.is_empty());
        let mut p = Profile {
            login: login.clone(),
            name: u["display_name"].as_str().unwrap_or(&login).to_string(),
            avatar: u["profile_image_url"].as_str().unwrap_or_default().to_string(),
            created: day(&u["created_at"]).unwrap_or_default(),
            ..Profile::default()
        };
        (self.notify)(Ui::Profile(p.clone()));
        p.channel = channel;
        let q_total = [("broadcaster_id", id.clone()), ("first", "1".to_string())];
        let total = client.helix(Method::GET, "/channels/followers", &q_total, None).await;
        p.followers = total.ok().and_then(|v| v["total"].as_u64());
        // Who follows a channel is for its broadcaster and moderators to see.
        if let Some(shared) = shared.filter(|s| s.can_moderate()) {
            let q_since = [("broadcaster_id", shared.channel_id.clone()), ("user_id", id.clone())];
            let since = client.helix(Method::GET, "/channels/followers", &q_since, None).await;
            p.following_since = Some(since.ok().and_then(|v| day(&v["data"][0]["followed_at"])).unwrap_or_default());
        }
        // Who subscribes is for the broadcaster alone to see.
        if let Some(shared) = self.running(&p.channel).await.ok().filter(|s| s.is_own()) {
            let q = [("broadcaster_id", shared.channel_id.clone()), ("user_id", id.clone())];
            p.sub = match client.helix(Method::GET, "/subscriptions", &q, None).await {
                Ok(v) => sub_check(&v["data"][0]),
                Err(e) if e.to_string().to_lowercase().contains("missing scope") => SubCheck::NoScope,
                Err(_) => SubCheck::Unknown,
            };
        }
        (self.notify)(Ui::Profile(p));
    }

    /// The profile pictures of channels by id, for Shared Chat, a hundred to a request as Twitch
    /// allows.
    pub async fn channel_avatars(&self, ids: Vec<String>) {
        let Ok(client) = self.client().await else {
            return;
        };
        for chunk in ids.chunks(100) {
            let query: Vec<(&str, String)> = chunk.iter().map(|id| ("id", id.clone())).collect();
            let Ok(v) = client.helix(Method::GET, "/users", &query, None).await else {
                continue;
            };
            let found: Vec<(String, String)> = v["data"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|u| Some((u["id"].as_str()?.to_string(), u["profile_image_url"].as_str()?.to_string())))
                .filter(|(_, url)| url.starts_with("https://"))
                .collect();
            if !found.is_empty() {
                (self.notify)(Ui::Avatars(found));
            }
        }
    }

    /// Every emote the picker offers: the channel's and Twitch's global emotes, then 7TV, BTTV
    /// and FFZ. Twitch emotes that can't be fetched are left out; the rest still show.
    pub async fn picker_emotes(&self, channel: &str) -> Vec<PickEmote> {
        if Platform::of(channel) != Platform::Twitch {
            return Vec::new();
        }
        if self.demo.load(Ordering::Relaxed) {
            let mut out: Vec<PickEmote> = [("Kappa", "25"), ("LUL", "425618"), ("PogChamp", "305954156"), ("SeemsGood", "64138")]
                .into_iter()
                .map(|(code, id)| PickEmote { code: code.into(), e: crate::emotes::Emote { global: true, ..crate::emotes::twitch_emote(id) } })
                .collect();
            out.sort_by_cached_key(|a| a.code.to_lowercase());
            return out;
        }
        let Ok(shared) = self.running(channel).await else {
            return Vec::new();
        };
        let mut out: Vec<PickEmote> = Vec::new();
        if let Ok(client) = self.client().await {
            let q = [("broadcaster_id", shared.channel_id.clone())];
            let (channel, global) =
                tokio::join!(client.helix(Method::GET, "/chat/emotes", &q, None), client.helix(Method::GET, "/chat/emotes/global", &[], None),);
            for (r, global) in [(channel, false), (global, true)] {
                let v = match r {
                    Ok(v) => v,
                    Err(e) => {
                        log::warn!("picker emotes: {e}");
                        continue;
                    }
                };
                for e in v["data"].as_array().into_iter().flatten() {
                    let (Some(id), Some(name)) = (e["id"].as_str(), e["name"].as_str()) else {
                        continue;
                    };
                    let mut em = crate::emotes::twitch_emote(id);
                    em.global = global;
                    out.push(PickEmote { code: name.to_string(), e: em });
                }
            }
        }
        let third: Vec<PickEmote> = {
            let map = shared.emotes.read().unwrap_or_else(|e| e.into_inner());
            map.iter().filter(|(_, e)| !e.zw).map(|(c, e)| PickEmote { code: c.clone(), e: e.clone() }).collect()
        };
        out.extend(third);
        out.sort_by_cached_key(|a| a.code.to_lowercase());
        out.dedup_by(|a, b| a.code == b.code && a.e.by == b.e.by);
        out
    }
}

/// One emote in the picker.
#[derive(Clone, Debug)]
pub struct PickEmote {
    pub code: String,
    pub e: crate::emotes::Emote,
}

async fn user_id(client: &TwitchClient, shared: &chat::Shared, login: &str) -> CmdResult<String> {
    let login = login.trim_start_matches('@').to_lowercase();
    if let Some((id, _)) = shared.users.lock().unwrap_or_else(|e| e.into_inner()).get(&login) {
        return Ok(id.clone());
    }
    let r = client.helix(Method::GET, "/users", &[("login", login.clone())], None).await.map_err(twitch_err)?;
    r["data"][0]["id"].as_str().map(str::to_string).ok_or_else(|| format!("No Twitch user called {login}."))
}

fn mod_query(shared: &chat::Shared) -> Vec<(&'static str, String)> {
    vec![("broadcaster_id", shared.channel_id.clone()), ("moderator_id", shared.me_id.clone())]
}

/// Time out (`seconds` > 0) or ban (`seconds` 0).
async fn ban(client: &TwitchClient, shared: &chat::Shared, login: &str, seconds: u64, reason: &str) -> CmdResult<()> {
    let mut data = serde_json::json!({ "user_id": user_id(client, shared, login).await? });
    if seconds > 0 {
        data["duration"] = seconds.into();
    }
    if !reason.is_empty() {
        data["reason"] = reason.into();
    }
    client.helix(Method::POST, "/moderation/bans", &mod_query(shared), Some(&serde_json::json!({ "data": data }))).await.map_err(twitch_err)?;
    Ok(())
}

async fn unban(client: &TwitchClient, shared: &chat::Shared, login: &str) -> CmdResult<()> {
    let mut q = mod_query(shared);
    q.push(("user_id", user_id(client, shared, login).await?));
    client.helix(Method::DELETE, "/moderation/bans", &q, None).await.map_err(twitch_err)?;
    Ok(())
}

impl Backend {
    /// Delete a message, time out, ban or unban. Returns text to show when it worked.
    pub async fn moderate(&self, channel: &str, action: &str, login: String, message_id: Option<String>, seconds: Option<u64>) -> CmdResult<Option<String>> {
        if Platform::of(&login) != Platform::Twitch || message_id.as_deref().is_some_and(|m| Platform::of(m) != Platform::Twitch) {
            return self.platform_moderate(channel, action, login, message_id, seconds).await;
        }
        let client = self.client().await?;
        let shared = self.running(channel).await?;
        let broadcaster_only = matches!(action, "vip" | "unvip" | "mod" | "unmod");
        if broadcaster_only && !shared.is_own() {
            return Err("Only the broadcaster can change moderators and VIPs.".into());
        }
        if !shared.can_moderate() {
            return Err(format!("You aren't a moderator in {}'s chat.", shared.channel_login));
        }
        let name = shared.users.lock().unwrap_or_else(|e| e.into_inner()).get(&login).map(|u| u.1.clone()).unwrap_or_else(|| login.clone());
        match action {
            "delete" => {
                let mut q = mod_query(&shared);
                q.push(("message_id", message_id.ok_or("Which message?")?));
                client.helix(Method::DELETE, "/moderation/chat", &q, None).await.map_err(twitch_err)?;
                Ok(None)
            }
            "timeout" => {
                let s = seconds.unwrap_or(600).max(1);
                ban(&client, &shared, &login, s, "").await?;
                Ok(Some(format!("{name} timed out for {}.", duration(s))))
            }
            "ban" => {
                ban(&client, &shared, &login, 0, "").await?;
                Ok(Some(format!("{name} is banned.")))
            }
            "unban" => {
                unban(&client, &shared, &login).await?;
                Ok(Some(format!("{name} can chat again.")))
            }
            "vip" | "unvip" | "mod" | "unmod" => {
                let q = vec![("broadcaster_id", shared.channel_id.clone()), ("user_id", user_id(&client, &shared, &login).await?)];
                let (path, method) = match action {
                    "vip" => ("/channels/vips", Method::POST),
                    "unvip" => ("/channels/vips", Method::DELETE),
                    "mod" => ("/moderation/moderators", Method::POST),
                    _ => ("/moderation/moderators", Method::DELETE),
                };
                client.helix(method, path, &q, None).await.map_err(twitch_err)?;
                Ok(Some(match action {
                    "vip" => format!("{name} is a VIP now."),
                    "unvip" => format!("{name} is no longer a VIP."),
                    "mod" => format!("{name} is a moderator now."),
                    _ => format!("{name} is no longer a moderator."),
                }))
            }
            "shoutout" => {
                let q = vec![
                    ("from_broadcaster_id", shared.channel_id.clone()),
                    ("to_broadcaster_id", user_id(&client, &shared, &login).await?),
                    ("moderator_id", shared.me_id.clone()),
                ];
                client.helix(Method::POST, "/chat/shoutouts", &q, None).await.map_err(twitch_err)?;
                Ok(Some(format!("Shoutout sent for {name}.")))
            }
            _ => Err(format!("unknown action {action}")),
        }
    }
}

const HELP: &str =
    "Commands: /ban name [reason], /unban name, /timeout name [10m] [reason], /untimeout name, /clear. Start with // to send a message that begins with /.";

/// "90", "90s", "10m", "1h", "1d" in seconds.
fn parse_duration(s: &str) -> Option<u64> {
    let (n, unit) = match s.char_indices().last()? {
        (i, c) if c.is_ascii_alphabetic() => (&s[..i], c.to_ascii_lowercase()),
        _ => (s, 's'),
    };
    let n: u64 = n.parse().ok()?;
    Some(
        n * match unit {
            's' => 1,
            'm' => 60,
            'h' => 3600,
            'd' => 86400,
            _ => return None,
        },
    )
}

/// Sends a message as the streamer, or runs a /command. Returns text to show, if any.
impl Backend {
    /// Sends what was typed in a tab. `reply` is the line answered: its id and who wrote it.
    /// In your own tab, a plain message also goes to the Kick and YouTube chats joined into it,
    /// unless `to` names the one platform the chat box picked. A reply goes only where the line
    /// it answers came from.
    pub async fn send_chat(&self, channel: String, text: String, reply: Option<(String, String)>, to: Option<Platform>) -> CmdResult<Option<String>> {
        if self.demo.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let own = Platform::of(&channel);
        let joined = format!("+{channel}");
        if let Some(p) = reply.as_ref().map(|(id, _)| Platform::of(id)) {
            let key = if p == own { channel.as_str() } else { joined.as_str() };
            return self.platform_send(p, key, &channel, &text, reply).await;
        }
        match to {
            Some(p) if p != own => return self.platform_send(p, &joined, &channel, &text, None).await,
            Some(_) => return self.platform_send(own, &channel, &channel, &text, None).await,
            None => {}
        }
        let command = text.trim().starts_with('/') && !text.trim().starts_with("//");
        let sent = self.platform_send(own, &channel, &channel, &text, None).await;
        if command || sent.is_err() {
            return sent;
        }
        let body = text.trim();
        let body = body.strip_prefix('/').unwrap_or(body);
        let missed = self.send_merged(&channel, body).await;
        if missed.is_empty() {
            sent
        } else {
            Err(format!("Sent on {}, but not {}", own.name(), missed.join(" ")))
        }
    }

    async fn send_twitch(&self, channel: &str, text: &str, reply_to: Option<String>) -> CmdResult<Option<String>> {
        let channel = channel.to_string();
        let client = self.client().await?;
        let shared = self.running(&channel).await?;
        let text = text.trim();
        if text.is_empty() {
            return Ok(None);
        }
        if let Some(cmd) = text.strip_prefix('/').filter(|c| !c.starts_with('/')) {
            let mut words = cmd.split_whitespace();
            let name = words.next().unwrap_or("").to_lowercase();
            if matches!(name.as_str(), "ban" | "unban" | "untimeout" | "timeout" | "clear") && !shared.can_moderate() {
                return Err(format!("You aren't a moderator in {}'s chat.", shared.channel_login));
            }
            let who = words.next();
            let need = || who.map(|w| w.trim_start_matches('@').to_lowercase()).ok_or_else(|| format!("Add a name: /{name} name"));
            let rest: Vec<&str> = words.collect();
            return match name.as_str() {
                "ban" => {
                    ban(&client, &shared, &need()?, 0, &rest.join(" ")).await?;
                    Ok(Some(format!("{} is banned.", who.unwrap_or_default())))
                }
                "unban" | "untimeout" => {
                    unban(&client, &shared, &need()?).await?;
                    Ok(Some(format!("{} can chat again.", who.unwrap_or_default())))
                }
                "timeout" => {
                    let login = need()?;
                    let (secs, reason) = match rest.first().and_then(|r| parse_duration(r)) {
                        Some(s) => (s, rest[1..].join(" ")),
                        None => (600, rest.join(" ")),
                    };
                    ban(&client, &shared, &login, secs, &reason).await?;
                    Ok(Some(format!("{} timed out for {}.", who.unwrap_or_default(), duration(secs))))
                }
                "clear" => {
                    client.helix(Method::DELETE, "/moderation/chat", &mod_query(&shared), None).await.map_err(twitch_err)?;
                    Ok(None)
                }
                "help" => Ok(Some(HELP.into())),
                _ => Err(format!("Moomu Chat does not know /{name}. {HELP}")),
            };
        }
        let message = text.strip_prefix('/').unwrap_or(text);
        let mut body = serde_json::json!({ "broadcaster_id": shared.channel_id, "sender_id": shared.me_id, "message": message });
        if let Some(id) = reply_to.filter(|r| !r.is_empty()) {
            body["reply_parent_message_id"] = id.into();
        }
        let r = client.helix(Method::POST, "/chat/messages", &[], Some(&body)).await.map_err(twitch_err)?;
        let sent = &r["data"][0];
        if sent["is_sent"] == false {
            return Err(sent["drop_reason"]["message"].as_str().unwrap_or("Twitch did not send that message.").to_string());
        }
        Ok(None)
    }
}

/// Signs the update files; the private half is the repository secret TAURI_SIGNING_PRIVATE_KEY.
const UPDATE_PUBKEY: &str =
    "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDgwMjM3OURFNEE0MUM0MEMKUldRTXhFRkszbmtqZ09MZUdHS3V6VlRHd1Ivamhod0FpVUFUdVdya2FjNlFrUjRncFhtbWpLODUK";
/// Where releases are published, tried in order. The repository was sylva-chat before the app
/// became Moomu Chat; GitHub sends the old address on to the new one, and it is kept second so
/// updates still arrive if the new name ever doesn't answer.
const UPDATE_URLS: [&str; 2] = [
    "https://github.com/MoomuBot/moomu-chat/releases/latest/download/latest.json",
    "https://github.com/SylvaBot/sylva-chat/releases/latest/download/latest.json",
];

fn updater_config() -> cargo_packager_updater::Config {
    cargo_packager_updater::Config {
        endpoints: UPDATE_URLS.iter().map(|u| u.parse().expect("valid update URL")).collect(),
        pubkey: UPDATE_PUBKEY.into(),
        windows: Some(cargo_packager_updater::WindowsConfig {
            install_mode: Some(cargo_packager_updater::WindowsUpdateInstallMode::Passive),
            ..Default::default()
        }),
    }
}

fn current_version() -> semver::Version {
    env!("CARGO_PKG_VERSION").parse().expect("valid version")
}

impl Backend {
    /// Tells the window when a newer version is out.
    pub async fn check_for_update(&self) {
        let found = tokio::task::spawn_blocking(|| cargo_packager_updater::check_update(current_version(), updater_config())).await;
        match found {
            Ok(Ok(Some(u))) => (self.notify)(Ui::UpdateReady(u.version)),
            Ok(Ok(None)) => {}
            Ok(Err(e)) => log::warn!("update check: {e}"),
            Err(e) => log::warn!("update check: {e}"),
        }
    }

    /// Installs a waiting update as Moomu Chat closes, without opening it again. Runs on the
    /// closing thread, so it blocks until the installer is done or fails.
    pub fn install_on_close(&self) {
        match cargo_packager_updater::check_update(current_version(), updater_config()) {
            Ok(Some(update)) => {
                if let Err(e) = crate::update_install::download_and_install(&update) {
                    log::warn!("update on close: {e}");
                }
            }
            Ok(None) => {}
            Err(e) => log::warn!("update on close: {e}"),
        }
    }

    /// Downloads and installs the newest version. On Windows the installer closes Moomu Chat
    /// and opens the new one.
    pub async fn install_update(&self) {
        self.note("Downloading the update. Moomu Chat restarts by itself.", false);
        let result = tokio::task::spawn_blocking(|| -> Result<(), String> {
            let update = cargo_packager_updater::check_update(current_version(), updater_config())
                .map_err(|e| e.to_string())?
                .ok_or("Moomu Chat is already up to date.")?;
            crate::update_install::download_and_install(&update)
        })
        .await;
        match result {
            Ok(Ok(())) => {
                // macOS and Linux replace the app in place; start the new one.
                if let Ok(exe) = std::env::current_exe() {
                    let _ = std::process::Command::new(exe).spawn();
                }
                std::process::exit(0);
            }
            Ok(Err(e)) => self.note(format!("The update did not install: {e}"), true),
            Err(e) => self.note(format!("The update did not install: {e}"), true),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn durations() {
        assert_eq!(super::parse_duration("90"), Some(90));
        assert_eq!(super::parse_duration("10m"), Some(600));
        assert_eq!(super::parse_duration("1D"), Some(86400));
        assert_eq!(super::parse_duration("soon"), None);
    }
}
