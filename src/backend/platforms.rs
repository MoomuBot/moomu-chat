//! Kick and YouTube: their sign-ins, their chats in tabs of their own, your own ones joined into
//! your Twitch tab, and sending and moderating there.

use super::{Backend, CmdResult};
use crate::lines::ChatEvent;
use crate::oauth::{self, Account, Tokens};
use crate::platform::{Platform, KICK, YT};
use crate::secrets;
use crate::ui_events::{AccountState, Problem, Profile, Ui};
use crate::{kick, youtube};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

fn service(p: Platform) -> &'static str {
    match p {
        Platform::Kick => "kick",
        _ => "youtube",
    }
}

fn provider(p: Platform) -> &'static oauth::Provider {
    match p {
        Platform::Kick => &kick::PROVIDER,
        _ => &youtube::PROVIDER,
    }
}

fn yt_me(t: &Tokens) -> youtube::Me {
    youtube::Me { channel_id: t.user_id.clone(), handle: t.login.clone(), name: t.name.clone() }
}

impl Backend {
    fn account_slot(&self, p: Platform) -> &tokio::sync::RwLock<Option<Arc<Account>>> {
        match p {
            Platform::Kick => &self.kick,
            _ => &self.youtube,
        }
    }

    async fn account(&self, p: Platform) -> CmdResult<Arc<Account>> {
        self.account_slot(p).read().await.clone().ok_or_else(|| format!("Sign in to {} in Settings first.", p.name()))
    }

    fn tell_account(&self, p: Platform, state: AccountState, t: &Tokens) {
        (self.notify)(Ui::Account { platform: p, state, client_id: t.client_id.clone(), has_secret: !t.client_secret.is_empty() });
    }

    fn account_for(&self, p: Platform, tokens: Tokens) -> CmdResult<Arc<Account>> {
        let svc = service(p);
        let notify = self.notify.clone();
        let acct = Account::new(
            provider(p),
            tokens,
            Box::new(move |t: &Tokens| {
                if let Err(e) = secrets::save_platform(svc, t) {
                    log::warn!("{e}");
                }
            }),
            Box::new(move || {
                notify(Ui::Problem { kind: Problem::Rejected, text: format!("{} no longer accepts this sign-in. Sign in again in Settings.", p.name()) });
                notify(Ui::Account {
                    platform: p,
                    state: AccountState::Failed("The sign-in ran out. Sign in again.".into()),
                    client_id: String::new(),
                    has_secret: false,
                });
            }),
        )?;
        Ok(Arc::new(acct))
    }

    /// On launch: picks up saved Kick and YouTube sign-ins and tells the window where each stands.
    pub(super) async fn restore_platforms(&self) {
        for p in [Platform::Kick, Platform::YouTube] {
            let saved = match secrets::load_platform(service(p)) {
                Ok(t) => t.unwrap_or_default(),
                Err(e) => {
                    log::warn!("{e}");
                    Tokens::default()
                }
            };
            if saved.access.is_empty() && saved.refresh.is_empty() {
                self.tell_account(p, AccountState::Off, &saved);
                continue;
            }
            match self.account_for(p, saved.clone()) {
                Ok(a) => {
                    *self.account_slot(p).write().await = Some(a);
                    self.tell_account(p, AccountState::On { name: saved.name.clone(), avatar: saved.avatar.clone(), moomu: false }, &saved);
                }
                Err(e) => self.tell_account(p, AccountState::Failed(e), &saved),
            }
        }
    }

    /// Signs in to Kick or YouTube in the browser with the app the person registered there. An
    /// empty secret keeps the one saved before.
    pub async fn platform_sign_in(&self, p: Platform, client_id: String, client_secret: String) {
        let saved = secrets::load_platform(service(p)).ok().flatten().unwrap_or_default();
        let client_id = client_id.trim().to_string();
        let mut client_secret = client_secret.trim().to_string();
        if client_secret.is_empty() && client_id == saved.client_id {
            client_secret = saved.client_secret.clone();
        }
        let app = Tokens { client_id: client_id.clone(), client_secret: client_secret.clone(), ..Default::default() };
        if client_id.is_empty() {
            return self.tell_account(p, AccountState::Failed(format!("Paste the Client ID of your {} app first.", p.name())), &app);
        }
        if client_secret.is_empty() {
            return self.tell_account(p, AccountState::Failed(format!("Paste the Client secret of your {} app too.", p.name())), &app);
        }
        let cancel = CancellationToken::new();
        if let Some(old) = self.platform_login.lock().await.insert(p, cancel.clone()) {
            old.cancel();
        }
        self.tell_account(p, AccountState::Waiting, &app);
        let result = async {
            let http = oauth::http_client()?;
            let tokens = oauth::authorize(&http, provider(p), &client_id, &client_secret, &cancel).await?;
            let acct = self.account_for(p, tokens)?;
            match p {
                Platform::Kick => {
                    let (id, name, avatar) = kick::whoami(&acct).await.map_err(|e| format!("Kick said: {e}"))?;
                    acct.update(|t| {
                        t.user_id = id;
                        t.login = name.to_lowercase();
                        t.name = name;
                        t.avatar = avatar;
                    })
                    .await;
                }
                _ => {
                    let (id, handle, name, avatar) = youtube::whoami(&acct).await.map_err(|e| e.message.clone())?;
                    acct.update(|t| {
                        t.user_id = id;
                        t.login = handle;
                        t.name = name;
                        t.avatar = avatar;
                    })
                    .await;
                }
            }
            Ok::<_, String>(acct)
        }
        .await;
        self.platform_login.lock().await.remove(&p);
        match result {
            Ok(acct) => {
                let t = acct.tokens().await;
                *self.account_slot(p).write().await = Some(acct);
                self.tell_account(p, AccountState::On { name: t.name.clone(), avatar: t.avatar.clone(), moomu: false }, &t);
                self.sync_merged().await;
            }
            Err(_) if cancel.is_cancelled() => self.tell_account(p, AccountState::Off, &app),
            Err(e) => self.tell_account(p, AccountState::Failed(e), &app),
        }
    }

    pub async fn cancel_platform_sign_in(&self, p: Platform) {
        if let Some(c) = self.platform_login.lock().await.remove(&p) {
            c.cancel();
        }
    }

    /// Signs out of Kick or YouTube and closes its chats. The app's Client ID and secret stay, so
    /// signing in again needs nothing typed.
    /// Kick through Moomu, when Kick is linked there: Moomu keeps it signed in, so nothing
    /// here runs out. It takes the place of a Kick sign-in made on this computer.
    pub(super) async fn lend_kick(&self) {
        if self.kick_unlent.load(Ordering::Relaxed) {
            return;
        }
        let Some(broker) = self.broker.read().await.clone() else { return };
        let lent = match broker.lend("kick", false).await {
            Ok(l) => l,
            Err(e) => return log::info!("kick through moomu: {e}"),
        };
        let p = Platform::Kick;
        let tokens = Tokens {
            client_id: lent.client_id,
            access: lent.access,
            expires_at: lent.expires_at,
            user_id: lent.user_id,
            login: lent.login.to_lowercase(),
            name: if lent.name.is_empty() { lent.login.clone() } else { lent.name },
            avatar: lent.avatar,
            ..Default::default()
        };
        let notify = self.notify.clone();
        let acct = match Account::lent(
            provider(p),
            tokens.clone(),
            broker,
            "kick",
            Box::new(move || {
                notify(Ui::Account {
                    platform: p,
                    state: AccountState::Failed("Kick stopped accepting Moomu's sign-in. Link Kick again on moomu.live, on the Platforms page.".into()),
                    client_id: String::new(),
                    has_secret: false,
                });
            }),
        ) {
            Ok(a) => Arc::new(a),
            Err(e) => return log::warn!("{e}"),
        };
        let before = self.account_slot(p).write().await.replace(acct);
        if before.as_ref().is_some_and(|a| !a.is_lent()) {
            self.kick_chats.lock().await.clear();
        }
        let saved = secrets::load_platform(service(p)).ok().flatten().unwrap_or_default();
        (self.notify)(Ui::Account {
            platform: p,
            state: AccountState::On { name: tokens.name.clone(), avatar: tokens.avatar.clone(), moomu: true },
            client_id: saved.client_id.clone(),
            has_secret: !saved.client_secret.is_empty(),
        });
        self.sync_merged().await;
    }

    /// Moomu signed out here: Kick through Moomu goes with it.
    pub(super) async fn drop_lent_kick(&self) {
        let p = Platform::Kick;
        let lent = self.account_slot(p).read().await.as_ref().is_some_and(|a| a.is_lent());
        if !lent {
            return;
        }
        self.kick_chats.lock().await.clear();
        self.account_slot(p).write().await.take();
        let saved = secrets::load_platform(service(p)).ok().flatten().unwrap_or_default();
        self.tell_account(p, AccountState::Off, &saved);
    }

    pub async fn platform_sign_out(&self, p: Platform) {
        if self.account_slot(p).read().await.as_ref().is_some_and(|a| a.is_lent()) {
            // Moomu's own link stays; this computer stops using it until the next launch.
            self.kick_unlent.store(true, Ordering::Relaxed);
            self.drop_lent_kick().await;
            return self.note("Kick stays linked on Moomu. To unlink it, use the Platforms page on moomu.live.", false);
        }
        match p {
            Platform::Kick => self.kick_chats.lock().await.clear(),
            _ => self.yt_chats.lock().await.clear(),
        }
        let acct = self.account_slot(p).write().await.take();
        let t = match &acct {
            Some(a) => a.tokens().await,
            None => secrets::load_platform(service(p)).ok().flatten().unwrap_or_default(),
        };
        if let Some(a) = acct {
            oauth::revoke(a.http(), provider(p), &t).await;
        }
        if let Err(e) = secrets::clear_platform(service(p), Some(&t)) {
            self.note(e, true);
        }
        self.tell_account(p, AccountState::Off, &t);
    }

    pub(super) async fn clear_platform_chats(&self) {
        self.yt_chats.lock().await.clear();
        self.kick_chats.lock().await.clear();
    }

    /// Your own Twitch login, when signed in.
    pub(super) async fn own_login(&self) -> Option<String> {
        if self.demo.load(Ordering::Relaxed) {
            return Some("haruxee".into());
        }
        Some(self.twitch.read().await.clone()?.tokens().await.login)
    }

    /// Joins your own YouTube and Kick chats into your Twitch tab, or takes them out, as the
    /// setting and your sign-ins say.
    pub async fn sync_merged(&self) {
        if self.demo.load(Ordering::Relaxed) {
            return;
        }
        let Some(own) = self.own_login().await.filter(|l| !l.is_empty()) else {
            return;
        };
        let key = format!("+{own}");
        let on = crate::settings::get().merge_own;
        // Leftovers from another Twitch sign-in go first.
        self.yt_chats.lock().await.retain(|k, _| !k.starts_with('+') || (on && *k == key));
        self.kick_chats.lock().await.retain(|k, _| !k.starts_with('+') || (on && *k == key));
        if !on {
            return;
        }
        if let Ok(acct) = self.account(Platform::YouTube).await {
            let mut chats = self.yt_chats.lock().await;
            if !chats.contains_key(&key) {
                let me = yt_me(&acct.tokens().await);
                let start = youtube::Start { key: format!("{YT}{}", me.channel_id), route: own.clone(), merged: true };
                chats.insert(key.clone(), youtube::start(self.notify.clone(), acct, me, start));
            }
        }
        if let Ok(acct) = self.account(Platform::Kick).await {
            if !self.kick_chats.lock().await.contains_key(&key) {
                let me = acct.tokens().await.user_id;
                match kick::open(&self.notify, &acct, KICK, &own, true, &me).await {
                    Ok(s) => {
                        self.kick_chats.lock().await.insert(key, s);
                    }
                    Err(e) => log::warn!("kick: {e}"),
                }
            }
        }
    }

    /// Opens a Kick or YouTube chat in a tab of its own.
    pub(super) async fn join_platform(&self, channel: String) {
        let p = Platform::of(&channel);
        let fail = |why: String| (self.notify)(Ui::JoinFailed { channel: channel.clone(), why });
        let Some(key) = crate::platform::room_key(&channel).filter(|k| *k == channel) else {
            return fail(format!("That isn't a {} channel.", p.name()));
        };
        let acct = match self.account(p).await {
            Ok(a) => a,
            Err(e) => return fail(e),
        };
        match p {
            Platform::YouTube => {
                let mut chats = self.yt_chats.lock().await;
                if chats.contains_key(&key) {
                    return;
                }
                let me = yt_me(&acct.tokens().await);
                let start = youtube::Start { key: key.clone(), route: key.clone(), merged: false };
                chats.insert(key, youtube::start(self.notify.clone(), acct, me, start));
            }
            _ => {
                if self.kick_chats.lock().await.contains_key(&key) {
                    return;
                }
                let me = acct.tokens().await.user_id;
                match kick::open(&self.notify, &acct, &key, &key, false, &me).await {
                    Ok(s) => {
                        self.kick_chats.lock().await.insert(key, s);
                    }
                    Err(e) => fail(e),
                }
            }
        }
    }

    /// Sends to a Kick or YouTube chat, found by `key`: the tab's own key, or "+" and your Twitch
    /// login for one joined into your Twitch tab. A reply goes to the line's platform.
    pub(super) async fn platform_send(&self, key: &str, tab: &str, text: &str, reply: Option<(String, String)>) -> CmdResult<Option<String>> {
        if text.is_empty() {
            return Ok(None);
        }
        if text.starts_with('/') && !text.starts_with("//") {
            return Err("Commands work in Twitch chat. Use the menu on a line or a name here.".into());
        }
        let text = text.strip_prefix('/').unwrap_or(text);
        let p = match &reply {
            Some((id, _)) if key.starts_with('+') => Platform::of(id),
            _ => Platform::of(key),
        };
        match p {
            Platform::YouTube => {
                let acct = self.account(p).await?;
                let shared = self.yt_chats.lock().await.get(key).map(|s| s.shared.clone());
                let shared = shared.ok_or_else(|| "Your YouTube chat isn't open here.".to_string())?;
                let body = match &reply {
                    Some((_, name)) if !name.is_empty() => format!("@{name} {text}"),
                    _ => text.to_string(),
                };
                youtube::send(&acct, &shared, &body).await?;
            }
            Platform::Kick => {
                let acct = self.account(p).await?;
                let shared = self.kick_chats.lock().await.get(key).map(|s| s.shared.clone());
                let shared = shared.ok_or_else(|| "Your Kick chat isn't open here.".to_string())?;
                let reply_to = reply.as_ref().map(|(id, _)| id.strip_prefix(KICK).unwrap_or(id).to_string());
                kick::send(&acct, &shared, text, reply_to.as_deref()).await?;
            }
            Platform::Twitch => return self.send_twitch(tab, text, reply.map(|r| r.0)).await,
        }
        Ok(None)
    }

    /// Sends what you wrote in your own Twitch tab to the Kick and YouTube chats joined into it.
    /// Returns where it didn't go, with why.
    pub(super) async fn send_merged(&self, tab: &str, text: &str) -> Vec<String> {
        let key = format!("+{tab}");
        let mut missed = Vec::new();
        let yt = self.yt_chats.lock().await.get(&key).map(|s| s.shared.clone());
        if let (Some(shared), Ok(acct)) = (yt, self.account(Platform::YouTube).await) {
            // Not live means nobody is there to read it, which is no failure.
            if shared.chat_id().is_some() {
                if let Err(e) = youtube::send(&acct, &shared, text).await {
                    missed.push(format!("YouTube ({e})"));
                }
            }
        }
        let kick_chat = self.kick_chats.lock().await.get(&key).map(|s| s.shared.clone());
        if let (Some(shared), Ok(acct)) = (kick_chat, self.account(Platform::Kick).await) {
            if let Err(e) = kick::send(&acct, &shared, text, None).await {
                missed.push(format!("Kick ({e})"));
            }
        }
        missed
    }

    /// Moderation on a Kick or YouTube line: delete, timeout, ban and unban, as each allows.
    pub(super) async fn platform_moderate(
        &self,
        channel: &str,
        action: &str,
        login: String,
        message_id: Option<String>,
        seconds: Option<u64>,
    ) -> CmdResult<Option<String>> {
        if self.demo.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let p = message_id.as_deref().map(Platform::of).filter(|p| *p != Platform::Twitch).unwrap_or_else(|| Platform::of(&login));
        let key = if Platform::of(channel) == p { channel.to_string() } else { format!("+{channel}") };
        let acct = self.account(p).await?;
        let mut who = crate::platform::bare(&login).to_string();
        match p {
            Platform::YouTube => {
                let shared = self.yt_chats.lock().await.get(&key).map(|s| s.shared.clone()).ok_or_else(|| "That YouTube chat isn't open.".to_string())?;
                if !shared.can_moderate() {
                    return Err("You aren't a moderator in this YouTube chat.".into());
                }
                if let Some((name, _)) = shared.users.lock().unwrap_or_else(|e| e.into_inner()).get(&login) {
                    who = name.clone();
                }
                match action {
                    "delete" => youtube::delete(&acct, message_id.as_deref().ok_or("No message to delete.")?).await?,
                    "timeout" => youtube::ban(&acct, &shared, &login, seconds.unwrap_or(600).max(1)).await?,
                    "ban" => youtube::ban(&acct, &shared, &login, 0).await?,
                    "unban" => youtube::unban(&acct, &shared, &login).await?,
                    _ => return Err("YouTube doesn't offer that.".into()),
                }
            }
            _ => {
                let shared = self.kick_chats.lock().await.get(&key).map(|s| s.shared.clone()).ok_or_else(|| "That Kick chat isn't open.".to_string())?;
                if !shared.can_moderate() {
                    return Err("You aren't a moderator in this Kick chat.".into());
                }
                if let Some((_, name)) = shared.users.lock().unwrap_or_else(|e| e.into_inner()).get(&login) {
                    who = name.clone();
                }
                match action {
                    "delete" => kick::delete(&acct, message_id.as_deref().ok_or("No message to delete.")?).await?,
                    "timeout" => kick::ban(&acct, &shared, &login, seconds.unwrap_or(600).max(60), "").await?,
                    "ban" => kick::ban(&acct, &shared, &login, 0, "").await?,
                    "unban" => kick::unban(&acct, &shared, &login).await?,
                    _ => return Err("Kick doesn't offer that.".into()),
                }
            }
        }
        Ok(match action {
            "timeout" => Some(format!("{who} timed out for {}.", crate::lines::duration(seconds.unwrap_or(600).max(1)))),
            "ban" => Some(format!("{who} is banned.")),
            "unban" => Some(format!("{who} can chat again.")),
            _ => None,
        })
    }

    /// A Kick or YouTube chatter's card: what their lines told us.
    pub(super) async fn platform_profile(&self, channel: String, login: String) {
        let p = Platform::of(&login);
        let keys = [channel.clone(), format!("+{channel}")];
        let mut found = None;
        match p {
            Platform::YouTube => {
                let chats = self.yt_chats.lock().await;
                for k in &keys {
                    if let Some(s) = chats.get(k) {
                        found = found.or_else(|| s.shared.users.lock().unwrap_or_else(|e| e.into_inner()).get(&login).cloned());
                    }
                }
            }
            _ => {
                let chats = self.kick_chats.lock().await;
                for k in &keys {
                    if let Some(s) = chats.get(k) {
                        found = found
                            .or_else(|| s.shared.users.lock().unwrap_or_else(|e| e.into_inner()).get(&login).map(|(_, name)| (name.clone(), String::new())));
                    }
                }
            }
        }
        let (name, avatar) = found.unwrap_or_else(|| (crate::platform::bare(&login).to_string(), String::new()));
        (self.notify)(Ui::Profile(Profile { login, name, avatar, channel, ..Profile::default() }));
    }

    /// Sample lines for a Kick or YouTube tab in the demo, and for your own ones in your tab.
    pub(super) fn demo_platform(&self, channel: &str, merged: bool) {
        let say = |batch: Vec<ChatEvent>| (self.notify)(Ui::Chat { channel: channel.to_string(), batch });
        if !merged {
            (self.notify)(Ui::Joined { channel: channel.into(), id: format!("demo-{channel}"), name: crate::platform::label(channel) });
            (self.notify)(Ui::Role { channel: channel.into(), moderator: false, broadcaster: false });
            (self.notify)(Ui::ChatReady { channel: channel.into() });
            (self.notify)(Ui::OnAir { checked: vec![channel.into()], live: vec![channel.into()] });
        }
        let p = Platform::of(channel);
        let mut batch = Vec::new();
        if merged || p == Platform::YouTube {
            let me = youtube::Me { channel_id: "UCdemo".into(), handle: "haruxee".into(), name: "Haruxee".into() };
            let now = chrono::Utc::now().to_rfc3339();
            let samples = [
                serde_json::json!({"id": "d1", "snippet": {"type": "textMessageEvent", "publishedAt": now, "displayMessage": "watching from YouTube today",
                    "textMessageDetails": {"messageText": "watching from YouTube today"}},
                    "authorDetails": {"channelId": "UCviewer00000000000000001", "displayName": "TubeFan", "isChatSponsor": true}}),
                serde_json::json!({"id": "d2", "snippet": {"type": "superChatEvent", "publishedAt": now, "displayMessage": "$5.00 from Patron: love the stream",
                    "superChatDetails": {"amountDisplayString": "$5.00", "userComment": "love the stream", "tier": 2}},
                    "authorDetails": {"channelId": "UCviewer00000000000000002", "displayName": "Patron"}}),
            ];
            for s in &samples {
                batch.extend(youtube::item(s, &me, false));
            }
        }
        if merged || p == Platform::Kick {
            let v = serde_json::json!({"message_id": "k1", "content": "hey from Kick [emote:37226:KEKW]", "created_at": chrono::Utc::now().to_rfc3339(),
                "sender": {"user_id": 9, "username": "KickViewer", "identity": {"username_color": "#53FC18", "badges": [{"type": "subscriber", "text": "Subscriber", "count": 3}]}}});
            batch.extend(kick::webhook("chat.message.sent", &v, "haruxee"));
        }
        say(batch);
    }
}
