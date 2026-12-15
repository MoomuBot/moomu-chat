//! Kick and YouTube: their sign-ins, their chats in tabs of their own, your own ones joined into
//! your own tab (your Twitch chat, or your Kick chat when the channel has no Twitch), and
//! sending and moderating there.

use super::{Backend, CmdResult};
use crate::lines::ChatEvent;
use crate::moomu::LendError;
use crate::oauth::{self, Account, Tokens};
use crate::platform::{Platform, KICK, YT};
use crate::ui_events::{AccountState, Profile, Ui};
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

    /// On launch: Kick and YouTube are off until Moomu lends them.
    pub(super) fn platforms_off(&self) {
        for p in [Platform::Kick, Platform::YouTube] {
            self.tell_account(p, AccountState::Off, &Tokens::default());
        }
    }

    pub async fn cancel_platform_sign_in(&self, p: Platform) {
        if let Some(c) = self.platform_login.lock().await.remove(&p) {
            c.cancel();
            if self.account_slot(p).read().await.is_none() {
                self.tell_account(p, AccountState::Off, &Tokens::default());
            }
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
            if let Err(e) = self.lend_platform(p, false).await {
                log::info!("{} through moomu: {e}", service(p));
            }
        }
    }

    /// Uses the sign-in Moomu keeps for `p`: Moomu renews it, so nothing here runs out. It
    /// takes the place of a sign-in made on this computer.
    async fn lend_platform(&self, p: Platform, update_home: bool) -> Result<(), LendError> {
        let Some(broker) = self.broker.read().await.clone() else {
            return Err(LendError::SignedOut);
        };
        let lent = broker.lend(service(p), false).await?;
        self.install_platform(p, broker, lent, update_home).await
    }

    async fn install_platform(&self, p: Platform, broker: Arc<crate::moomu::Broker>, lent: crate::moomu::Lent, update_home: bool) -> Result<(), LendError> {
        if lent.user_id.is_empty() {
            return Err(LendError::Other(format!("Moomu returned no {} account ID.", p.name())));
        }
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
        let notify = self.session_notify().await;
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
        let mut slot = self.account_slot(p).write().await;
        if self.unlent(p).load(Ordering::Relaxed) {
            return Err(LendError::Other(format!("{} was disconnected here.", p.name())));
        }
        // A repeated link notification or permission approval for the same
        // identity must keep the open readers, including YouTube's shared chat.
        let renewed = match slot.as_ref() {
            Some(old) if old.is_lent() => old.take_lent(&tokens).await,
            _ => false,
        };
        let replaced = !renewed && slot.replace(acct).is_some();
        drop(slot);
        if replaced {
            self.close_platform_chats(p).await;
        }
        (self.notify)(Ui::Account {
            platform: p,
            state: AccountState::On { name: tokens.name.clone(), avatar: tokens.avatar.clone(), moomu: true },
            client_id: String::new(),
            has_secret: false,
        });
        if update_home && !renewed {
            self.platform_home_changed(p, true).await;
        } else {
            self.sync_merged().await;
        }
        Ok(())
    }

    /// Rebuild the home tab only if its own platform changed or the first
    /// account was linked. An unrelated change keeps the current chats open.
    async fn platform_home_changed(&self, p: Platform, linked: bool) {
        let home = self.home.read().await.clone();
        if self.twitch.read().await.is_none() && ((home.is_empty() && linked) || (!home.is_empty() && Platform::of(&home) == p)) {
            self.set_platform_home().await;
        } else {
            self.sync_merged().await;
        }
    }

    /// Settings' Sign in key for Kick or YouTube: uses the account linked on Moomu, or opens
    /// Moomu's page for linking it and waits, for ten minutes, until it is linked.
    pub async fn platform_sign_in(&self, p: Platform) {
        self.in_session(async {
            let cancel = CancellationToken::new();
            if let Some(old) = self.platform_login.lock().await.insert(p, cancel.clone()) {
                old.cancel();
            }
            tokio::select! {
                biased;
                _ = cancel.cancelled() => return,
                _ = self.link_platform(p) => {}
            }
            let mut pending = self.platform_login.lock().await;
            if !cancel.is_cancelled() {
                pending.remove(&p);
            }
        })
        .await;
    }

    async fn link_platform(&self, p: Platform) {
        self.unlent(p).store(false, Ordering::Relaxed);
        let off = Tokens::default();
        let first = match self.lend_platform(p, true).await {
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
        if open::that_detached(&url).is_err() {
            return self.tell_account(p, AccountState::Failed("Couldn't open your browser. Link the account on moomu.live, then try again.".into()), &off);
        }
        self.tell_account(p, AccountState::Waiting, &off);
        let until = tokio::time::Instant::now() + std::time::Duration::from_secs(600);
        let result = loop {
            tokio::time::sleep(std::time::Duration::from_secs(4)).await;
            if tokio::time::Instant::now() > until {
                break Some(AccountState::Failed(format!("Linking {} took too long. Try again.", p.name())));
            }
            match self.lend_platform(p, true).await {
                Ok(()) => break None,
                Err(LendError::SignedOut) => break Some(AccountState::Failed("Sign in to Moomu first, under Moomu above.".into())),
                Err(_) => {}
            }
        };
        if let Some(state) = result {
            self.tell_account(p, state, &off);
        }
    }

    async fn close_platform_chats(&self, p: Platform) {
        match p {
            Platform::Kick => self.kick_chats.lock().await.clear(),
            _ => self.yt_chats.lock().await.clear(),
        }
    }

    /// Stops using the sign-in Moomu lends for `p`, if it is in use, and closes its chats.
    async fn drop_lent(&self, p: Platform) {
        let lent = self.account_slot(p).read().await.as_ref().is_some_and(|a| a.is_lent());
        if !lent {
            return;
        }
        self.account_slot(p).write().await.take();
        self.close_platform_chats(p).await;
        self.tell_account(p, AccountState::Off, &Tokens::default());
        self.platform_home_changed(p, false).await;
    }

    /// Moomu says `key` (kick, youtube, twitch) was linked, unlinked or switched on or off on
    /// moomu.live: Settings and the chats follow at once. A platform signed out here stays signed
    /// out until the next launch.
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
        match self.lend_platform(p, true).await {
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
        let twitch = self.twitch.read().await.clone();
        match broker.lend("twitch", false).await {
            Ok(lent) => {
                let changed = match twitch {
                    Some(c) => c.tokens().await.user_id != lent.user_id,
                    None => true,
                };
                if changed {
                    self.twitch_changed(true).await;
                }
            }
            Err(LendError::Needs { code, .. }) if code == "platform_off" || code == "not_linked" => self.twitch_changed(false).await,
            _ => {}
        }
        for p in [Platform::Kick, Platform::YouTube] {
            if self.unlent(p).load(Ordering::Relaxed) {
                continue;
            }
            let current = self.account_slot(p).read().await.clone();
            match broker.lend(service(p), false).await {
                Ok(lent) => {
                    let changed = match current {
                        Some(c) => c.tokens().await.user_id != lent.user_id,
                        None => true,
                    };
                    if changed {
                        match self.install_platform(p, broker.clone(), lent, true).await {
                            Ok(()) => {
                                if let Some(c) = self.platform_login.lock().await.remove(&p) {
                                    c.cancel();
                                }
                            }
                            Err(e) => log::info!("{} through moomu after reconnect: {e}", service(p)),
                        }
                    }
                }
                Err(LendError::Needs { .. }) if current.is_some() => self.platform_changed(service(p), false).await,
                _ => {}
            }
        }
    }

    /// Signs out of Kick or YouTube and closes its chats.
    pub async fn platform_sign_out(&self, p: Platform) {
        self.in_session(async {
            self.unlent(p).store(true, Ordering::Relaxed);
            self.cancel_platform_sign_in(p).await;
            let before = self.account_slot(p).write().await.take();
            self.close_platform_chats(p).await;
            self.tell_account(p, AccountState::Off, &Tokens::default());
            if before.is_some() {
                self.platform_home_changed(p, false).await;
                self.note(format!("{} stays linked on Moomu. To unlink it, use the Platforms page on moomu.live.", p.name()), false);
            }
        })
        .await;
    }

    pub(super) async fn clear_platform_chats(&self) {
        self.yt_chats.lock().await.clear();
        self.kick_chats.lock().await.clear();
    }

    /// Your own tab: your Twitch login when Twitch is signed in, or else your Kick or YouTube
    /// chat's key.
    pub(super) async fn own_login(&self) -> Option<String> {
        if self.demo.load(Ordering::Relaxed) {
            return Some("maple".into());
        }
        if let Some(c) = self.twitch.read().await.clone() {
            return Some(c.tokens().await.login);
        }
        Some(self.home.read().await.clone()).filter(|h| !h.is_empty())
    }

    /// Joins your own YouTube and Kick chats into your own tab, or takes them out, as the
    /// setting and your sign-ins say. The tab's own platform isn't joined into it twice.
    pub async fn sync_merged(&self) {
        self.in_session(self.merge_chats()).await;
    }

    async fn merge_chats(&self) {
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
                if self.is_current(Platform::YouTube, &acct).await {
                    chats.insert(key.clone(), youtube::start(self.session_notify().await, acct, me, start));
                }
            }
        }
        if let Some(acct) = self.account(Platform::Kick).await.ok().filter(|_| home != Platform::Kick) {
            if !self.kick_chats.lock().await.contains_key(&key) {
                let me = acct.tokens().await.user_id;
                match kick::open(&self.session_notify().await, &acct, KICK, &own, true, &me).await {
                    Ok(s) => {
                        let mut chats = self.kick_chats.lock().await;
                        if self.is_current(Platform::Kick, &acct).await && crate::settings::get().merge_own {
                            chats.insert(key, s);
                        }
                    }
                    Err(e) => log::warn!("kick: {e}"),
                }
            }
        }
    }

    async fn is_current(&self, p: Platform, account: &Arc<Account>) -> bool {
        self.account_slot(p).read().await.as_ref().is_some_and(|a| Arc::ptr_eq(a, account))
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
                if self.is_current(p, &acct).await {
                    chats.insert(key, youtube::start(self.session_notify().await, acct, me, start));
                }
            }
            _ => {
                if self.kick_chats.lock().await.contains_key(&key) {
                    return;
                }
                let me = acct.tokens().await.user_id;
                match kick::open(&self.session_notify().await, &acct, &key, &key, false, &me).await {
                    Ok(s) => {
                        let mut chats = self.kick_chats.lock().await;
                        if self.is_current(p, &acct).await {
                            chats.insert(key, s);
                        }
                    }
                    Err(e) => fail(e),
                }
            }
        }
    }

    pub(super) async fn platform_picker_emotes(&self, p: Platform, channel: &str, manual: bool) -> Vec<super::PickEmote> {
        if self.demo.load(Ordering::Relaxed) {
            return match p {
                Platform::YouTube => youtube::global_emotes(),
                Platform::Kick => [("asmonSmash", "3753119"), ("emojiAngel", "1730752"), ("KEKW", "37226"), ("HYPERCLAP", "4148074")]
                    .into_iter()
                    .map(|(code, id)| super::PickEmote { code: code.into(), e: crate::emotes::Emote { global: true, ..kick::emote(id) } })
                    .collect(),
                Platform::Twitch => Vec::new(),
            };
        }
        let key = if Platform::of(channel) == p { channel.to_owned() } else { format!("+{channel}") };
        let mut out = match p {
            Platform::Kick => {
                let shared = self.kick_chats.lock().await.get(&key).map(|s| s.shared.clone());
                if let Some(shared) = shared {
                    if manual {
                        shared.refresh_emotes().await;
                    }
                    shared.picker_emotes()
                } else {
                    Vec::new()
                }
            }
            Platform::YouTube => {
                let shared = self.yt_chats.lock().await.get(&key).map(|s| s.shared.clone());
                if let Some(shared) = shared {
                    youtube::picker_emotes(&shared, manual).await
                } else {
                    Vec::new()
                }
            }
            Platform::Twitch => Vec::new(),
        };
        out.sort_by_cached_key(|item| (item.e.global, item.code.to_ascii_lowercase()));
        out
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
                    Some((_, name)) if !name.is_empty() => format!("@{} {text}", name.trim_start_matches('@')),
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
            let me = youtube::Me { channel_id: "UCdemo".into(), handle: "maple".into(), name: "Maple".into() };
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
            batch.extend(kick::webhook("chat.message.sent", &v, "maple"));
            // A few of Kick's other badges, as kick.com draws them.
            let more = [
                (
                    "k2",
                    10,
                    "KickMod",
                    "#4FC3F7",
                    "chat rules are in the about panel",
                    serde_json::json!([{"type": "moderator", "text": "Moderator"}, {"type": "og", "text": "OG"}, {"type": "sub_gifter", "text": "Sub Gifter", "count": 120}]),
                ),
                (
                    "k3",
                    11,
                    "KickVip",
                    "#FFC900",
                    "gg that round was clean",
                    serde_json::json!([{"type": "vip", "text": "VIP"}, {"type": "founder", "text": "Founder", "count": 14}, {"type": "verified", "text": "Verified"}]),
                ),
            ];
            for (id, uid, name, color, text, badges) in more {
                let v = serde_json::json!({"message_id": id, "content": text, "created_at": chrono::Utc::now().to_rfc3339(),
                    "sender": {"user_id": uid, "username": name, "identity": {"username_color": color, "badges": badges}}});
                batch.extend(kick::webhook("chat.message.sent", &v, "maple"));
            }
        }
        say(batch);
    }
}
