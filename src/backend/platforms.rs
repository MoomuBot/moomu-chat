//! Kick and YouTube: their sign-ins, their chats in tabs of their own, your own ones joined into
//! your own tab (your Twitch chat, or your Kick chat when the channel has no Twitch), and
//! sending and moderating there.

use super::{Backend, CmdResult};
use crate::lines::ChatEvent;
use crate::oauth::{self, Account, Tokens};
use crate::platform::{Platform, KICK, YT};
use crate::moomu::LendError;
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

    pub(super) async fn account(&self, p: Platform) -> CmdResult<Arc<Account>> {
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

    pub async fn cancel_platform_sign_in(&self, p: Platform) {
        if let Some(c) = self.platform_login.lock().await.remove(&p) {
            c.cancel();
        }
    }

    /// Whether this computer stopped using `p` from Moomu until the next launch.
    fn unlent(&self, p: Platform) -> &std::sync::atomic::AtomicBool {
        match p {
            Platform::Kick => &self.kick_unlent,
            _ => &self.yt_unlent,
        }
    }

    /// Kick and YouTube through Moomu, where they are linked there.
    pub(super) async fn lend_platforms(&self) {
        for p in [Platform::Kick, Platform::YouTube] {
            if self.unlent(p).load(Ordering::Relaxed) {
                continue;
            }
            if let Err(e) = self.lend_platform(p).await {
                log::info!("{} through moomu: {e}", service(p));
            }
        }
    }

    /// Uses the sign-in Moomu keeps for `p`: Moomu renews it, so nothing here runs out. It
    /// takes the place of a sign-in made on this computer.
    async fn lend_platform(&self, p: Platform) -> Result<(), LendError> {
        let Some(broker) = self.broker.read().await.clone() else {
            return Err(LendError::SignedOut);
        };
        let lent = broker.lend(service(p), false).await?;
        let tokens = Tokens {
            client_id: lent.client_id,
            access: lent.access,
            expires_at: lent.expires_at,
            user_id: lent.user_id,
            login: if p == Platform::Kick { lent.login.to_lowercase() } else { lent.login.clone() },
            name: if lent.name.is_empty() { lent.login.clone() } else { lent.name },
            avatar: lent.avatar,
            ..Default::default()
        };
        let notify = self.notify.clone();
        let acct = Account::lent(
            provider(p),
            tokens.clone(),
            broker,
            service(p),
            Box::new(move || {
                notify(Ui::Account {
                    platform: p,
                    state: AccountState::Failed(format!("{} stopped accepting Moomu's sign-in. Sign in again.", p.name())),
                    client_id: String::new(),
                    has_secret: false,
                });
            }),
        )
        .map(Arc::new)
        .map_err(LendError::Other)?;
        let before = self.account_slot(p).write().await.replace(acct);
        if before.as_ref().is_some_and(|a| !a.is_lent()) {
            match p {
                Platform::Kick => self.kick_chats.lock().await.clear(),
                _ => self.yt_chats.lock().await.clear(),
            }
        }
        (self.notify)(Ui::Account {
            platform: p,
            state: AccountState::On { name: tokens.name.clone(), avatar: tokens.avatar.clone(), moomu: true },
            client_id: String::new(),
            has_secret: false,
        });
        self.sync_merged().await;
        Ok(())
    }

    /// Settings' Sign in key for Kick or YouTube: uses the account linked on Moomu, or opens
    /// Moomu's page for linking it and waits, for ten minutes, until it is linked.
    pub async fn platform_sign_in(&self, p: Platform) {
        self.unlent(p).store(false, Ordering::Relaxed);
        let off = Tokens::default();
        let first = match self.lend_platform(p).await {
            Ok(()) => return,
            Err(e) => e,
        };
        let url = match first {
            LendError::Needs { url, .. } => url,
            LendError::SignedOut => return self.tell_account(p, AccountState::Failed("Sign in to Moomu first, under Moomu above.".into()), &off),
            LendError::Other(m) => return self.tell_account(p, AccountState::Failed(m), &off),
        };
        // Only Moomu's own pages are opened.
        if !url.starts_with(&format!("{}/", crate::moomu::BASE)) && !url.starts_with(&format!("{}/", crate::moomu::OLD_BASE)) {
            return self.tell_account(p, AccountState::Failed(format!("Moomu couldn't open {} yet. Try again soon.", p.name())), &off);
        }
        let cancel = CancellationToken::new();
        if let Some(old) = self.platform_login.lock().await.insert(p, cancel.clone()) {
            old.cancel();
        }
        let _ = open::that_detached(&url);
        self.tell_account(p, AccountState::Waiting, &off);
        let until = tokio::time::Instant::now() + std::time::Duration::from_secs(600);
        let result = loop {
            tokio::select! {
                _ = cancel.cancelled() => break None,
                _ = tokio::time::sleep(std::time::Duration::from_secs(4)) => {}
            }
            if tokio::time::Instant::now() > until {
                break Some(AccountState::Failed(format!("Linking {} took too long. Try again.", p.name())));
            }
            match self.lend_platform(p).await {
                Ok(()) => break None,
                Err(LendError::SignedOut) => break Some(AccountState::Failed("Sign in to Moomu first, under Moomu above.".into())),
                Err(_) => {}
            }
        };
        self.platform_login.lock().await.remove(&p);
        match result {
            Some(state) => self.tell_account(p, state, &off),
            // Cancelled from Settings, unless the link arrived from Moomu's feed meanwhile.
            None if cancel.is_cancelled() && self.account_slot(p).read().await.is_none() => {
                self.tell_account(p, AccountState::Off, &off)
            }
            None => {}
        }
    }

    /// Moomu signed out here: Kick and YouTube through Moomu go with it.
    pub(super) async fn drop_lent_platforms(&self) {
        for p in [Platform::Kick, Platform::YouTube] {
            self.drop_lent(p).await;
        }
    }

    /// Stops using the sign-in Moomu lends for `p`, if it is in use, and closes its chats.
    async fn drop_lent(&self, p: Platform) {
        let lent = self.account_slot(p).read().await.as_ref().is_some_and(|a| a.is_lent());
        if !lent {
            return;
        }
        match p {
            Platform::Kick => self.kick_chats.lock().await.clear(),
            _ => self.yt_chats.lock().await.clear(),
        }
        self.account_slot(p).write().await.take();
        self.tell_account(p, AccountState::Off, &Tokens::default());
        self.sync_merged().await;
    }

    /// Moomu says `key` (kick, youtube, twitch) was linked, unlinked or switched on or off on
    /// moomu.live: Settings and the chats follow at once. A sign-in made on this computer stays, and a platform signed out
    /// here stays signed out until the next launch.
    pub(super) async fn platform_changed(&self, key: &str, linked: bool) {
        if key == "twitch" {
            return self.twitch_changed(linked).await;
        }
        let Some(p) = [Platform::Kick, Platform::YouTube].into_iter().find(|p| service(*p) == key) else {
            return;
        };
        if !linked {
            return self.drop_lent(p).await;
        }
        if self.unlent(p).load(Ordering::Relaxed) {
            return;
        }
        let own = self.account_slot(p).read().await.as_ref().is_some_and(|a| !a.is_lent());
        if own {
            return;
        }
        match self.lend_platform(p).await {
            Ok(()) => {
                // Settings may be waiting for this link: it is here now.
                if let Some(c) = self.platform_login.lock().await.remove(&p) {
                    c.cancel();
                }
            }
            Err(e) => log::info!("{} through moomu after linking: {e}", service(p)),
        }
    }

    /// After Moomu's feed comes back: picks up a platform linked meanwhile, and lets go of one
    /// that was unlinked.
    pub(super) async fn recheck_lent(&self) {
        let Some(broker) = self.broker.read().await.clone() else { return };
        // Twitch switched off or on meanwhile.
        let twitch = self.twitch.read().await.as_ref().map(|c| c.is_lent());
        let without = twitch.is_none() && !self.home.read().await.is_empty();
        if twitch == Some(true) || without {
            match broker.lend("twitch", false).await {
                Ok(_) if without => self.twitch_changed(true).await,
                Err(LendError::Needs { code, .. }) if code == "platform_off" && !without => self.twitch_changed(false).await,
                _ => {}
            }
        }
        for p in [Platform::Kick, Platform::YouTube] {
            let lent = self.account_slot(p).read().await.as_ref().is_some_and(|a| a.is_lent());
            match broker.lend(service(p), false).await {
                Ok(_) if !lent => self.platform_changed(service(p), true).await,
                Err(LendError::Needs { .. }) if lent => self.platform_changed(service(p), false).await,
                _ => {}
            }
        }
    }

    /// Signs out of Kick or YouTube and closes its chats.
    pub async fn platform_sign_out(&self, p: Platform) {
        if self.account_slot(p).read().await.as_ref().is_some_and(|a| a.is_lent()) {
            // Moomu's own link stays; this computer stops using it until the next launch.
            self.unlent(p).store(true, Ordering::Relaxed);
            match p {
                Platform::Kick => self.kick_chats.lock().await.clear(),
                _ => self.yt_chats.lock().await.clear(),
            }
            self.account_slot(p).write().await.take();
            self.tell_account(p, AccountState::Off, &Tokens::default());
            return self.note(format!("{} stays linked on Moomu. To unlink it, use the Platforms page on moomu.live.", p.name()), false);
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

    /// Your own tab: your Twitch login when Twitch is signed in, or else your Kick or YouTube
    /// chat's key.
    pub(super) async fn own_login(&self) -> Option<String> {
        if self.demo.load(Ordering::Relaxed) {
            return Some("haruxee".into());
        }
        if let Some(c) = self.twitch.read().await.clone() {
            return Some(c.tokens().await.login);
        }
        Some(self.home.read().await.clone()).filter(|h| !h.is_empty())
    }

    /// Joins your own YouTube and Kick chats into your own tab, or takes them out, as the
    /// setting and your sign-ins say. The tab's own platform isn't joined into it twice.
    pub async fn sync_merged(&self) {
        if self.demo.load(Ordering::Relaxed) {
            return;
        }
        let Some(own) = self.own_login().await.filter(|l| !l.is_empty()) else {
            return;
        };
        let home = Platform::of(&own);
        let key = format!("+{own}");
        let on = crate::settings::get().merge_own;
        // Leftovers from another Twitch sign-in go first.
        self.yt_chats.lock().await.retain(|k, _| !k.starts_with('+') || (on && *k == key));
        self.kick_chats.lock().await.retain(|k, _| !k.starts_with('+') || (on && *k == key));
        if !on {
            return;
        }
        if let Some(acct) = self.account(Platform::YouTube).await.ok().filter(|_| home != Platform::YouTube) {
            let mut chats = self.yt_chats.lock().await;
            if !chats.contains_key(&key) {
                let me = yt_me(&acct.tokens().await);
                let start = youtube::Start { key: format!("{YT}{}", me.channel_id), route: own.clone(), merged: true };
                chats.insert(key.clone(), youtube::start(self.notify.clone(), acct, me, start));
            }
        }
        if let Some(acct) = self.account(Platform::Kick).await.ok().filter(|_| home != Platform::Kick) {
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

    /// Sends to `p`'s chat in a tab, found by `key`: the tab's own key, or "+" and your own tab's
    /// key for one joined into your own tab.
    pub(super) async fn platform_send(&self, p: Platform, key: &str, tab: &str, text: &str, reply: Option<(String, String)>) -> CmdResult<Option<String>> {
        let text = if p == Platform::Twitch { text } else { text.trim() };
        if text.is_empty() {
            return Ok(None);
        }
        if p != Platform::Twitch && text.starts_with('/') && !text.starts_with("//") {
            return Err("Commands work in Twitch chat. Use the menu on a line or a name here.".into());
        }
        let text = if p == Platform::Twitch { text } else { text.strip_prefix('/').unwrap_or(text) };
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

    /// Sends what you wrote in your own tab to the Kick and YouTube chats joined into it.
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
            // A few of Kick's other badges, as kick.com draws them.
            let more = [
                ("k2", 10, "KickMod", "#4FC3F7", "chat rules are in the about panel", serde_json::json!([{"type": "moderator", "text": "Moderator"}, {"type": "og", "text": "OG"}, {"type": "sub_gifter", "text": "Sub Gifter", "count": 120}])),
                ("k3", 11, "KickVip", "#FFC900", "gg that round was clean", serde_json::json!([{"type": "vip", "text": "VIP"}, {"type": "founder", "text": "Founder", "count": 14}, {"type": "verified", "text": "Verified"}])),
            ];
            for (id, uid, name, color, text, badges) in more {
                let v = serde_json::json!({"message_id": id, "content": text, "created_at": chrono::Utc::now().to_rfc3339(),
                    "sender": {"user_id": uid, "username": name, "identity": {"username_color": color, "badges": badges}}});
                batch.extend(kick::webhook("chat.message.sent", &v, "haruxee"));
            }
        }
        say(batch);
    }
}
