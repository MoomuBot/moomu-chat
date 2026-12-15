//! The Moomu sign-in and its live feed, which brings your own Kick chat into Moomu Chat: into
//! your own tab when your chats are joined there, and into your own Kick tab when it's open.

use super::Backend;
use crate::moomu::{self, Broker, Feed, LendError, MeError};
use crate::secrets::{self, MoomuSource};
use crate::twitch::TwitchClient;
use crate::ui_events::{MoomuState, Notify, Ui};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

enum TwitchStart {
    Ready(Arc<TwitchClient>),
    Unlinked,
    Allow(String),
}

struct Prepared {
    broker: Arc<Broker>,
    name: String,
    twitch: TwitchStart,
}

impl Backend {
    /// Cancellation drops even an in-flight HTTP future. The read guard also
    /// prevents cleanup from racing the final synchronous part of a task.
    pub(super) async fn in_session(&self, work: impl std::future::Future<Output = ()>) {
        let session = self.session.read().await;
        tokio::select! {
            biased;
            _ = session.cancelled() => {}
            _ = work => {}
        }
    }

    /// Readers and token refresh callbacks can outlive their owning session.
    pub(super) async fn session_notify(&self) -> Notify {
        let current = self.session.read().await.clone();
        let notify = self.notify.clone();
        Arc::new(move |event| {
            if !current.is_cancelled() {
                notify(event);
            }
        })
    }

    pub(super) fn tell_moomu(&self, s: MoomuState) {
        (self.notify)(Ui::Moomu(s));
    }

    /// Rebuild each attempt from the saved sign-in. Never hold a broker read
    /// lock over network IO or the write that publishes the new session.
    pub(super) async fn restore_moomu(self: &Arc<Self>) {
        if self.resume_saved().await {
            let b = self.clone();
            let session = self.session.read().await.clone();
            tokio::spawn(async move {
                b.in_session(async {
                    if !session.is_cancelled() {
                        b.retry_saved().await;
                    }
                })
                .await;
            });
        }
    }

    async fn retry_saved(self: &Arc<Self>) {
        let until = tokio::time::Instant::now() + Duration::from_secs(30 * 60);
        while tokio::time::Instant::now() < until {
            tokio::time::sleep(Duration::from_secs(20)).await;
            if !self.resume_saved().await {
                return;
            }
        }
        self.tell_moomu(MoomuState::Failed("Couldn't reach your chats. Check your connection and try again.".into()));
    }

    /// True only for a connection failure that should be retried automatically.
    async fn resume_saved(self: &Arc<Self>) -> bool {
        match secrets::load_moomu() {
            Ok(Some((token, source))) => self.connect_moomu(token, source, false).await,
            Ok(None) => self.show_sign_in(MoomuState::Off),
            Err(e) => self.show_sign_in(MoomuState::Failed(e)),
        }
    }

    fn show_sign_in(&self, state: MoomuState) -> bool {
        (self.notify)(Ui::SignedOut { allow: None });
        self.tell_moomu(state);
        false
    }

    async fn connect_moomu(self: &Arc<Self>, token: String, source: MoomuSource, fresh: bool) -> bool {
        // The time limit covers both account discovery and the first Twitch
        // request. Nothing is installed until both have an answer.
        let prepare = async {
            let http = moomu::http_client().map_err(MeError::Other)?;
            let base = moomu::reachable_base(&http).await;
            self.prepare_moomu(&http, base, &token).await
        };
        let result = tokio::time::timeout(Duration::from_secs(12), prepare).await.unwrap_or_else(|_| Err(MeError::Other("Connection timed out".into())));
        if fresh {
            // Keep Cancel effective while the code is still on screen. A
            // completed authorization is also useful after a network timeout.
            let mut pending = self.moomu_login.lock().await;
            if pending.take().is_none() {
                return false;
            }
            if !matches!(result, Err(MeError::SignedOut)) {
                if let Err(e) = secrets::save_moomu(&token) {
                    return self.show_sign_in(MoomuState::Failed(e));
                }
            }
        }
        self.finish_moomu(result, source, fresh).await
    }

    async fn prepare_moomu(&self, http: &reqwest::Client, base: &str, token: &str) -> Result<Prepared, MeError> {
        let me = moomu::me(http, base, token).await?;
        let notify = self.session_notify().await;
        let broker = Arc::new(
            Broker::new(
                base,
                token.into(),
                me.key,
                Box::new(move |platform: &str, url: &str, message: &str| {
                    if platform == "twitch" {
                        notify(Ui::Allow { url: url.to_string(), text: message.to_string() });
                    }
                }),
            )
            .map_err(MeError::Other)?,
        );
        let twitch = match self.lend_twitch(&broker).await {
            Ok(c) => TwitchStart::Ready(c),
            Err(LendError::Needs { code, .. }) if code == "platform_off" || code == "not_linked" => TwitchStart::Unlinked,
            Err(LendError::Needs { url, .. }) => TwitchStart::Allow(url),
            Err(LendError::SignedOut) => return Err(MeError::SignedOut),
            Err(LendError::Other(e)) => return Err(MeError::Other(e)),
        };
        Ok(Prepared { broker, name: me.name, twitch })
    }

    async fn finish_moomu(self: &Arc<Self>, result: Result<Prepared, MeError>, source: MoomuSource, fresh: bool) -> bool {
        let Prepared { broker, name, twitch } = match result {
            Ok(ready) => ready,
            Err(MeError::SignedOut) => {
                if source == MoomuSource::Chat && !fresh {
                    if let Err(e) = secrets::clear_moomu() {
                        self.note(e, true);
                    }
                }
                return self.show_sign_in(MoomuState::Failed("Your Moomu session ended. Sign in again.".into()));
            }
            Err(MeError::NoChannel) => return self.show_sign_in(MoomuState::Failed("This Moomu account has no channel yet.".into())),
            Err(MeError::Other(e)) => {
                log::warn!("connecting chats: {e}");
                self.show_sign_in(MoomuState::Failed("Couldn't connect your chats. Retrying in the background.".into()));
                return true;
            }
        };
        self.start_feed(broker, name, source).await;
        match twitch {
            TwitchStart::Ready(c) => {
                *self.twitch.write().await = Some(c);
                self.start_chat().await;
                self.lend_platforms().await;
            }
            TwitchStart::Unlinked => self.start_without_twitch().await,
            TwitchStart::Allow(url) => {
                (self.notify)(Ui::SignedOut { allow: Some(url) });
                if fresh {
                    self.wait_for_allow().await;
                }
            }
        }
        false
    }

    async fn start_feed(self: &Arc<Self>, broker: Arc<Broker>, name: String, source: MoomuSource) {
        *self.broker.write().await = Some(Arc::clone(&broker));
        let cancel = CancellationToken::new();
        if let Some(old) = self.moomu_feed.lock().await.replace(cancel.clone()) {
            old.cancel();
        }
        let control = source == MoomuSource::Control;
        self.tell_moomu(MoomuState::On { name: name.clone(), control, live: false });
        let (tx, mut rx) = mpsc::channel(128);
        let (client, stop) = (broker.clone(), cancel.clone());
        tokio::spawn(async move { moomu::run_feed(&client, tx, stop).await });
        let revoked = broker.revoked.clone();
        let b = Arc::clone(self);
        tokio::spawn(async move {
            let consume = async {
                let mut reconnecting = false;
                while let Some(frame) = rx.recv().await {
                    match frame {
                        Feed::Live => {
                            b.tell_moomu(MoomuState::On { name: name.clone(), control, live: true });
                            // Initial sign-in already loads every linked account.
                            if reconnecting {
                                b.recheck_lent().await;
                            }
                        }
                        Feed::Reconnecting => {
                            reconnecting = true;
                            b.tell_moomu(MoomuState::On { name: name.clone(), control, live: false });
                        }
                        Feed::Gap => b.note("Some older events were unavailable after reconnecting. Kick chat may have a gap.", false),
                        Feed::Event(ev) => b.relay(ev).await,
                    }
                }
            };
            b.in_session(async {
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => {}
                    _ = revoked.cancelled() => {}
                    _ = consume => {}
                }
            })
            .await;
            // Release the session read guard before asking for exclusive cleanup.
            if revoked.is_cancelled() {
                b.end_session(Some((cancel, source))).await;
            }
        });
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
        if self.kick_unlent.load(Ordering::Relaxed) {
            return;
        }
        let Some(kick) = self.kick.read().await.clone() else { return };
        let own = self.own_login().await.unwrap_or_default();
        let identity = kick.tokens().await;
        // A re-link may have replaced the broadcaster while the feed was offline.
        if let Some(id) = raw["broadcaster"]["user_id"].as_u64() {
            if !identity.user_id.is_empty() && id.to_string() != identity.user_id {
                return;
            }
        }
        let me = identity.login;
        let (lines, pin) = if kind == "kicks.gifted" {
            let Some((line, pin)) = crate::kick::gift(&ev, chrono::Utc::now().timestamp_millis().max(0) as u64) else { return };
            (vec![line], pin)
        } else {
            let shared = self.kick_chats.lock().await.values().find(|s| s.shared.own).map(|s| s.shared.clone());
            (crate::kick::channel_event(kind, raw, &me, shared.as_deref()), None)
        };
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
            if let Some(pin) = &pin {
                (self.notify)(Ui::Live { channel: channel.clone(), live: crate::live::Live::KickGift(pin.clone()) });
            }
            (self.notify)(Ui::Chat { channel, batch: lines.clone() });
        }
    }

    /// Signs in to Moomu with a code approved in the browser.
    pub async fn moomu_sign_in(self: Arc<Self>) {
        let cancel = {
            let mut pending = self.moomu_login.lock().await;
            let session = self.reset_session().await;
            *pending = Some(session.clone());
            session
        };
        self.in_session(async {
            if !cancel.is_cancelled() {
                self.device_login(cancel).await;
            }
        })
        .await;
    }

    async fn device_login(self: &Arc<Self>, cancel: CancellationToken) {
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
        match result {
            Ok(token) => {
                if self.connect_moomu(token, MoomuSource::Chat, true).await {
                    self.retry_saved().await;
                }
            }
            Err(e) => {
                self.moomu_login.lock().await.take();
                self.tell_moomu(MoomuState::Failed(e));
            }
        }
    }

    pub async fn cancel_moomu_sign_in(&self) {
        let mut pending = self.moomu_login.lock().await;
        if pending.take().is_some() {
            self.reset_session().await;
            self.tell_moomu(MoomuState::Off);
            (self.notify)(Ui::SignedOut { allow: None });
        }
    }

    /// Twitch switched off or on on Moomu's Platforms page: Twitch goes with it and comes back
    /// with it.
    pub(super) async fn twitch_changed(&self, on: bool) {
        let current = self.twitch.read().await.clone();
        if !on {
            if current.as_ref().is_some_and(|c| c.is_lent()) {
                self.start_without_twitch().await;
            }
            return;
        }
        let Some(broker) = self.broker.read().await.clone() else { return };
        match self.lend_twitch(&broker).await {
            Ok(c) => {
                if let Some(old) = current {
                    if old.take_lent(c.tokens().await).await {
                        (self.notify)(Ui::ProblemGone);
                        self.refresh_twitch_emotes().await;
                        return;
                    }
                }
                *self.twitch.write().await = Some(c);
                self.start_chat().await;
                self.lend_platforms().await;
            }
            Err(e) => log::info!("twitch through moomu after switching on: {e}"),
        }
    }

    /// Called with moomu_login held. Never wait on the network while switching.
    async fn reset_session(&self) -> CancellationToken {
        self.session.read().await.cancel();
        let mut session = self.session.write().await;
        if let Some(c) = self.moomu_feed.lock().await.take() {
            c.cancel();
        }
        if let Some(c) = self.allowing.lock().await.take() {
            c.cancel();
        }
        for (_, pending) in self.platform_login.lock().await.drain() {
            pending.cancel();
        }
        self.chats.lock().await.clear();
        self.clear_platform_chats().await;
        self.home.write().await.clear();
        self.twitch.write().await.take();
        self.kick.write().await.take();
        self.youtube.write().await.take();
        self.broker.write().await.take();
        self.kick_unlent.store(false, Ordering::Relaxed);
        self.yt_unlent.store(false, Ordering::Relaxed);
        self.platforms_off();
        *session = CancellationToken::new();
        session.clone()
    }

    /// A delayed refusal from an old feed must never clear the new sign-in.
    async fn end_session(&self, revoked: Option<(CancellationToken, MoomuSource)>) {
        let mut pending = self.moomu_login.lock().await;
        if revoked.as_ref().is_some_and(|(old, _)| old.is_cancelled()) {
            return;
        }
        pending.take();
        self.reset_session().await;
        // Explicit sign-out records a local opt-out even when borrowing Control's token.
        if !matches!(revoked, Some((_, MoomuSource::Control))) && !self.demo.load(Ordering::Relaxed) {
            if let Err(e) = secrets::clear_moomu() {
                self.note(e, true);
            }
        }
        (self.notify)(Ui::SignedOut { allow: None });
        self.tell_moomu(if revoked.is_some() {
            MoomuState::Failed("Your Moomu session ended. Sign in again to reconnect chat.".into())
        } else {
            MoomuState::Off
        });
    }

    pub async fn moomu_sign_out(&self) {
        self.end_session(None).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::Platform;

    const ME: &str = r#"{"channels":[{"key":"maple","name":"Maple"}]}"#;

    #[tokio::test]
    async fn account_relinked_while_offline_moves_home_and_reuses_unchanged_readers() {
        let (base, seen) = moomu::tests::canned(vec![
            (200, r#"{"accessToken":"first","userId":"A"}"#),
            (409, r#"{"error":"not_linked"}"#),
            (409, r#"{"error":"not_linked"}"#),
            (200, r#"{"accessToken":"second","userId":"B"}"#),
            (200, r#"{"accessToken":"renewal","userId":"B"}"#),
        ])
        .await;
        let b = Backend::new(Arc::new(|_| {}));
        let broker = Broker::new(&base, "test".into(), "maple".into(), Box::new(|_, _, _| {})).unwrap();
        *b.broker.write().await = Some(Arc::new(broker));
        b.platform_changed("youtube", true).await;
        let first = b.account(Platform::YouTube).await.unwrap();
        assert_eq!(b.own_login().await.as_deref(), Some("yt:A"));
        tokio::time::timeout(Duration::from_secs(2), b.recheck_lent()).await.unwrap();
        let second = b.account(Platform::YouTube).await.unwrap();
        assert!(!Arc::ptr_eq(&first, &second));
        assert_eq!(b.own_login().await.as_deref(), Some("yt:B"));
        b.platform_changed("youtube", true).await;
        let renewed = b.account(Platform::YouTube).await.unwrap();
        assert!(Arc::ptr_eq(&second, &renewed));
        assert_eq!(renewed.tokens().await.access, "renewal");
        b.platform_changed("youtube", false).await;
        assert!(b.own_login().await.is_none());
        assert_eq!(seen.lock().unwrap().len(), 5);
    }

    #[tokio::test]
    async fn temporary_failure_retries_without_a_live_feed_or_broker_lock() {
        let (base, seen) =
            moomu::tests::canned(vec![(200, ME), (503, "{}"), (200, ME), (409, r#"{"error":"needs_auth","url":"https://moomu.live/link"}"#)]).await;
        let (tx, mut rx) = mpsc::unbounded_channel();
        let b = Backend::new(Arc::new(move |ui| {
            tx.send(ui).unwrap();
        }));
        let http = moomu::http_client().unwrap();
        let attempt = || async {
            let result = b.prepare_moomu(&http, &base, "test").await;
            b.finish_moomu(result, MoomuSource::Control, false).await
        };
        assert!(attempt().await);
        assert!(b.broker.read().await.is_none());
        assert!(b.moomu_feed.lock().await.is_none());
        assert!(matches!(rx.try_recv().unwrap(), Ui::SignedOut { allow: None }));
        assert!(matches!(rx.try_recv().unwrap(), Ui::Moomu(MoomuState::Failed(_))));
        assert!(rx.try_recv().is_err());
        assert!(!tokio::time::timeout(Duration::from_secs(2), attempt()).await.unwrap());
        assert!(b.broker.read().await.is_some());
        assert_eq!(seen.lock().unwrap().len(), 4);
        assert!(std::iter::from_fn(|| rx.try_recv().ok()).any(|e| matches!(e, Ui::SignedOut { allow: Some(url) } if url == "https://moomu.live/link")));
        b.moomu_feed.lock().await.take().unwrap().cancel();
    }

    #[tokio::test]
    async fn revoked_and_unconfigured_accounts_do_not_retry() {
        let (base, _) = moomu::tests::canned(vec![(401, "{}"), (200, ME), (403, "{}"), (200, r#"{"channels":[]}"#)]).await;
        let b = Backend::new(Arc::new(|_| {}));
        let http = moomu::http_client().unwrap();
        for _ in 0..3 {
            let result = b.prepare_moomu(&http, &base, "test").await;
            assert!(matches!(result, Err(MeError::SignedOut | MeError::NoChannel)));
            assert!(!b.finish_moomu(result, MoomuSource::Control, false).await);
            assert!(b.broker.read().await.is_none());
            assert!(b.moomu_feed.lock().await.is_none());
        }
    }

    #[tokio::test]
    async fn cancelling_during_account_lookup_discards_the_pending_result() {
        let b = Backend::new(Arc::new(|_| {}));
        let session = b.session.read().await.clone();
        *b.moomu_login.lock().await = Some(session.clone());
        let (tx, rx) = tokio::sync::oneshot::channel();
        let waiting = b.clone();
        let task = tokio::spawn(async move {
            waiting
                .in_session(async {
                    tx.send(()).unwrap();
                    std::future::pending::<()>().await;
                    panic!("cancelled account lookup finished");
                })
                .await;
        });
        rx.await.unwrap();
        tokio::time::timeout(Duration::from_secs(2), b.cancel_moomu_sign_in()).await.unwrap();
        task.await.unwrap();
        assert!(session.is_cancelled());
        assert!(b.moomu_login.lock().await.is_none());
        assert!(b.broker.read().await.is_none());
    }

    #[tokio::test]
    async fn revocation_cancels_pending_tasks_even_without_twitch() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let backend = Backend::new(Arc::new(move |ui| {
            tx.send(ui).unwrap();
        }));
        *backend.home.write().await = "kick:maple".into();
        let old_notify = backend.session_notify().await;
        let pending = CancellationToken::new();
        backend.platform_login.lock().await.insert(Platform::Kick, pending.clone());
        let feed = CancellationToken::new();
        *backend.moomu_feed.lock().await = Some(feed.clone());
        let b = backend.clone();
        let (started, ready) = tokio::sync::oneshot::channel();
        let request = tokio::spawn(async move {
            b.in_session(async {
                started.send(()).unwrap();
                std::future::pending::<()>().await;
                panic!("stale request continued");
            })
            .await;
        });
        ready.await.unwrap();
        // A borrowed sign-in must never write the operating system's keyring.
        tokio::time::timeout(Duration::from_secs(2), backend.end_session(Some((feed.clone(), MoomuSource::Control)))).await.unwrap();
        request.await.unwrap();
        assert!(pending.is_cancelled() && feed.is_cancelled());
        assert!(backend.home.read().await.is_empty());
        let events: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        assert_eq!(events.iter().filter(|e| matches!(e, Ui::SignedOut { .. })).count(), 1);
        assert!(events.iter().any(|e| matches!(e, Ui::Moomu(MoomuState::Failed(_)))));

        *backend.home.write().await = "youtube:other".into();
        old_notify(Ui::ProblemGone);
        backend.end_session(Some((feed, MoomuSource::Control))).await;
        assert!(rx.try_recv().is_err());
        assert_eq!(*backend.home.read().await, "youtube:other");
        backend.session_notify().await(Ui::ProblemGone);
        assert!(matches!(rx.try_recv().unwrap(), Ui::ProblemGone));
    }
}
