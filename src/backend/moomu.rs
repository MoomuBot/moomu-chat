//! The Moomu sign-in and its live feed, which brings your own Kick chat into Moomu Chat: into
//! your own tab when your chats are joined there, and into your own Kick tab when it's open.

use super::Backend;
use crate::moomu::{self, Broker, Feed, LendError, MeError};
use crate::secrets::{self, MoomuSource};
use crate::ui_events::{MoomuState, Ui};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

impl Backend {
    pub(super) fn tell_moomu(&self, s: MoomuState) {
        (self.notify)(Ui::Moomu(s));
    }

    /// On launch: Moomu Chat's own Moomu sign-in, or Moomu Control's on this computer. Returns
    /// what keeps Twitch and Kick signed in through Moomu, when signed in.
    pub(super) async fn restore_moomu(self: &Arc<Self>) -> Option<Arc<Broker>> {
        match secrets::load_moomu() {
            Ok(Some((token, source))) => self.start_moomu(token, source).await,
            Ok(None) => {
                self.tell_moomu(MoomuState::Off);
                None
            }
            Err(e) => {
                log::warn!("{e}");
                self.tell_moomu(MoomuState::Off);
                None
            }
        }
    }

    /// Finds the account's channel and starts its live feed.
    async fn start_moomu(self: &Arc<Self>, token: String, source: MoomuSource) -> Option<Arc<Broker>> {
        let http = match moomu::http_client() {
            Ok(h) => h,
            Err(e) => {
                self.tell_moomu(MoomuState::Failed(e));
                return None;
            }
        };
        let base = moomu::reachable_base(&http).await;
        let me = match moomu::me(&http, base, &token).await {
            Ok(me) => me,
            Err(MeError::SignedOut) => {
                // Moomu Control's sign-in is its own to fix; ours goes.
                if source == MoomuSource::Chat {
                    let _ = secrets::clear_moomu();
                    self.tell_moomu(MoomuState::Failed("Moomu signed Moomu Chat out. Sign in again.".into()));
                    return None;
                }
                self.tell_moomu(MoomuState::Off);
                return None;
            }
            Err(MeError::Other(e)) => {
                self.tell_moomu(MoomuState::Failed(e));
                return None;
            }
        };
        let notify = self.notify.clone();
        let broker = match Broker::new(
            base,
            token.clone(),
            me.key.clone(),
            Box::new(move |platform: &str, url: &str, message: &str| {
                if platform == "twitch" {
                    notify(Ui::Allow { url: url.to_string(), text: message.to_string() });
                }
            }),
        ) {
            Ok(b) => Arc::new(b),
            Err(e) => {
                self.tell_moomu(MoomuState::Failed(e));
                return None;
            }
        };
        *self.broker.write().await = Some(Arc::clone(&broker));
        let cancel = CancellationToken::new();
        if let Some(old) = self.moomu_feed.lock().await.replace(cancel.clone()) {
            old.cancel();
        }
        let control = source == MoomuSource::Control;
        let name = me.name.clone();
        self.tell_moomu(MoomuState::On { name: name.clone(), control, live: false });
        let rt = tokio::runtime::Handle::current();
        let rt_state = rt.clone();
        let me_events = Arc::clone(self);
        let me_state = Arc::clone(self);
        tokio::spawn(moomu::run_feed(
            base.to_string(),
            token,
            me.key,
            move |ev| {
                let b = Arc::clone(&me_events);
                rt.spawn(async move { b.relay(ev).await });
            },
            move |state| match state {
                Feed::Live => {
                    me_state.tell_moomu(MoomuState::On { name: name.clone(), control, live: true });
                    // A link or unlink while the feed was away has no frame to replay.
                    let b = Arc::clone(&me_state);
                    rt_state.spawn(async move { b.recheck_lent().await });
                }
                Feed::Reconnecting => me_state.tell_moomu(MoomuState::On { name: name.clone(), control, live: false }),
                Feed::SignedOut => {
                    if !control {
                        let _ = secrets::clear_moomu();
                    }
                    me_state.tell_moomu(MoomuState::Failed("Moomu signed Moomu Chat out. Sign in again.".into()));
                }
            },
            cancel,
        ));
        Some(broker)
    }

    /// One event from Moomu's feed: a Kick chat line goes to the tabs that show your Kick chat.
    async fn relay(&self, ev: serde_json::Value) {
        if ev["type"].as_str() == Some("platforms") {
            let platform = ev["platform"].as_str().unwrap_or_default();
            return self.platform_changed(platform, ev["linked"].as_bool().unwrap_or(false)).await;
        }
        let Some((kind, raw)) = moomu::kick_chat(&ev) else {
            return;
        };
        let own = self.own_login().await.unwrap_or_default();
        let me = match self.kick.read().await.clone() {
            Some(a) => a.tokens().await.login,
            None => own.clone(),
        };
        let lines = crate::kick::webhook(kind, raw, &me);
        if lines.is_empty() {
            return;
        }
        let mut routes: Vec<String> = Vec::new();
        for (key, s) in self.kick_chats.lock().await.iter() {
            if s.shared.own {
                crate::kick::remember(&s.shared, raw);
                routes.push(key.strip_prefix('+').unwrap_or(key).to_string());
            }
        }
        if crate::settings::get().merge_own && !own.is_empty() {
            routes.push(own);
        }
        routes.sort();
        routes.dedup();
        for channel in routes {
            (self.notify)(Ui::Chat { channel, batch: lines.clone() });
        }
    }

    /// Signs in to Moomu with a code approved in the browser.
    pub async fn moomu_sign_in(self: Arc<Self>) {
        let cancel = CancellationToken::new();
        if let Some(old) = self.moomu_login.lock().await.replace(cancel.clone()) {
            old.cancel();
        }
        let result = async {
            let http = moomu::http_client()?;
            let base = moomu::reachable_base(&http).await;
            let code = moomu::start_sign_in(&http, base).await?;
            self.tell_moomu(MoomuState::Waiting { code: code.user_code.clone() });
            if let Err(e) = open::that_detached(&code.verification_uri_complete) {
                log::warn!("could not open the browser: {e}");
            }
            moomu::finish_sign_in(&http, base, &code, &cancel).await
        }
        .await;
        self.moomu_login.lock().await.take();
        match result {
            Ok(token) => {
                if let Err(e) = secrets::save_moomu(&token) {
                    return self.tell_moomu(MoomuState::Failed(e));
                }
                if let Some(broker) = self.start_moomu(token, MoomuSource::Chat).await {
                    self.use_moomu(broker).await;
                }
            }
            Err(_) if cancel.is_cancelled() => {
                self.restore_moomu().await;
            }
            Err(e) => self.tell_moomu(MoomuState::Failed(e)),
        }
    }

    pub async fn cancel_moomu_sign_in(&self) {
        if let Some(c) = self.moomu_login.lock().await.take() {
            c.cancel();
        }
    }

    /// Just signed in to Moomu: Twitch and Kick go through it from now on. Twitch may need an
    /// OK in the browser first; the page for it opened with the sign-in, so wait for it.
    async fn use_moomu(self: &Arc<Self>, broker: Arc<Broker>) {
        let lent = self.twitch.read().await.as_ref().is_some_and(|c| c.is_lent());
        if !lent {
            match self.lend_twitch(&broker).await {
                Ok(c) => {
                    *self.twitch.write().await = Some(c);
                    self.start_chat().await;
                }
                Err(LendError::Needs { code, .. }) if code == "not_linked" || code == "platform_off" => {
                    return self.start_without_twitch().await
                }
                Err(LendError::Needs { .. }) => {
                    let b = Arc::clone(self);
                    tokio::spawn(async move { b.wait_for_allow().await });
                    return;
                }
                Err(e) => return self.note(format!("Moomu couldn't hand over Twitch yet: {e}"), true),
            }
        }
        self.lend_platforms().await;
    }

    /// Twitch switched off or on on Moomu's Platforms page: a Twitch kept by Moomu goes with it
    /// and comes back with it. A Twitch signed in on this computer stays as it is.
    pub(super) async fn twitch_changed(&self, on: bool) {
        let lent = self.twitch.read().await.as_ref().map(|c| c.is_lent());
        if !on {
            if lent == Some(true) {
                self.start_without_twitch().await;
            }
            return;
        }
        if lent.is_some() {
            return;
        }
        let Some(broker) = self.broker.read().await.clone() else { return };
        match self.lend_twitch(&broker).await {
            Ok(c) => {
                *self.twitch.write().await = Some(c);
                self.start_chat().await;
                self.lend_platforms().await;
            }
            Err(e) => log::info!("twitch through moomu after switching on: {e}"),
        }
    }

    /// Stops the feed and forgets Moomu Chat's sign-in. Moomu Control stays signed in. Twitch
    /// and Kick kept by Moomu sign out here with it.
    pub async fn moomu_sign_out(&self) {
        if let Some(c) = self.moomu_feed.lock().await.take() {
            c.cancel();
        }
        if let Some(c) = self.allowing.lock().await.take() {
            c.cancel();
        }
        if let Err(e) = secrets::clear_moomu() {
            self.note(e, true);
        }
        *self.broker.write().await = None;
        self.drop_lent_platforms().await;
        let lent = self.twitch.read().await.as_ref().is_some_and(|c| c.is_lent());
        if lent {
            self.chats.lock().await.clear();
            self.clear_platform_chats().await;
            *self.twitch.write().await = None;
            let _ = secrets::clear_twitch();
            (self.notify)(Ui::SignedOut { allow: None });
        }
        self.tell_moomu(MoomuState::Off);
    }
}
