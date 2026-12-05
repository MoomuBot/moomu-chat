//! The Moomu sign-in and its live feed, which brings your own Kick chat into Moomu Chat: into
//! your Twitch tab when your chats are joined there, and into your own Kick tab when it's open.

use super::Backend;
use crate::moomu::{self, Feed, MeError};
use crate::secrets::{self, MoomuSource};
use crate::ui_events::{MoomuState, Ui};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

impl Backend {
    pub(super) fn tell_moomu(&self, s: MoomuState) {
        (self.notify)(Ui::Moomu(s));
    }

    /// On launch: Moomu Chat's own Moomu sign-in, or Moomu Control's on this computer.
    pub(super) async fn restore_moomu(self: &Arc<Self>) {
        match secrets::load_moomu() {
            Ok(Some((token, source))) => self.start_moomu(token, source).await,
            Ok(None) => self.tell_moomu(MoomuState::Off),
            Err(e) => {
                log::warn!("{e}");
                self.tell_moomu(MoomuState::Off);
            }
        }
    }

    /// Finds the account's channel and starts its live feed.
    async fn start_moomu(self: &Arc<Self>, token: String, source: MoomuSource) {
        let http = match moomu::http_client() {
            Ok(h) => h,
            Err(e) => return self.tell_moomu(MoomuState::Failed(e)),
        };
        let base = moomu::reachable_base(&http).await;
        let me = match moomu::me(&http, base, &token).await {
            Ok(me) => me,
            Err(MeError::SignedOut) => {
                // Moomu Control's sign-in is its own to fix; ours goes.
                if source == MoomuSource::Chat {
                    let _ = secrets::clear_moomu();
                    return self.tell_moomu(MoomuState::Failed("Moomu signed Moomu Chat out. Sign in again.".into()));
                }
                return self.tell_moomu(MoomuState::Off);
            }
            Err(MeError::Other(e)) => return self.tell_moomu(MoomuState::Failed(e)),
        };
        let cancel = CancellationToken::new();
        if let Some(old) = self.moomu_feed.lock().await.replace(cancel.clone()) {
            old.cancel();
        }
        let control = source == MoomuSource::Control;
        let name = me.name.clone();
        self.tell_moomu(MoomuState::On { name: name.clone(), control, live: false });
        let rt = tokio::runtime::Handle::current();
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
                Feed::Live => me_state.tell_moomu(MoomuState::On { name: name.clone(), control, live: true }),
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
    }

    /// One event from Moomu's feed: a Kick chat line goes to the tabs that show your Kick chat.
    async fn relay(&self, ev: serde_json::Value) {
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
                self.start_moomu(token, MoomuSource::Chat).await;
            }
            Err(_) if cancel.is_cancelled() => self.restore_moomu().await,
            Err(e) => self.tell_moomu(MoomuState::Failed(e)),
        }
    }

    pub async fn cancel_moomu_sign_in(&self) {
        if let Some(c) = self.moomu_login.lock().await.take() {
            c.cancel();
        }
    }

    /// Stops the feed and forgets Moomu Chat's sign-in. Moomu Control stays signed in.
    pub async fn moomu_sign_out(&self) {
        if let Some(c) = self.moomu_feed.lock().await.take() {
            c.cancel();
        }
        if let Err(e) = secrets::clear_moomu() {
            self.note(e, true);
        }
        self.tell_moomu(MoomuState::Off);
    }
}
