//! The Moomu sign-in and its live feed, which brings your own Kick chat into Moomu Chat: into
//! your own tab when your chats are joined there, and into your own Kick tab when it's open.

use super::Backend;
use crate::moomu::{self, Broker, Checks, Feed, LendError, Me, MeError};
use crate::platform::Platform;
use crate::secrets::{self, MoomuSource};
use crate::ui_events::{MoomuState, Notify, Ui};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

struct Prepared {
    broker: Arc<Broker>,
    me: Me,
}

fn interval(seconds: u64) -> tokio::time::Interval {
    let period = Duration::from_secs(seconds);
    let mut poll = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
    poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    poll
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

    /// Retry only this saved identity. A different sign-in from Control should
    /// never change the sender while Chat is waiting for the network.
    pub(super) async fn restore_moomu(self: &Arc<Self>) {
        match secrets::load_moomu() {
            Ok(Some((token, source))) => {
                if self.connect_moomu(&token, source, false).await {
                    self.retry_saved(&token, source).await;
                }
            }
            Ok(None) => {
                self.show_sign_in(MoomuState::Off);
            }
            Err(e) => {
                self.show_sign_in(MoomuState::Failed(e));
            }
        }
    }

    async fn retry_saved(self: &Arc<Self>, token: &str, source: MoomuSource) {
        let until = tokio::time::Instant::now() + Duration::from_secs(30 * 60);
        while tokio::time::Instant::now() < until {
            tokio::time::sleep(Duration::from_secs(20)).await;
            let saved = tokio::task::spawn_blocking(secrets::load_moomu).await;
            if !matches!(saved, Ok(Ok(Some((value,current)))) if value==token && current==source) {
                self.show_sign_in(MoomuState::Failed("Your saved sign-in changed. Sign in again to reconnect chat.".into()));
                return;
            }
            if !self.connect_moomu(token, source, false).await {
                return;
            }
        }
        self.tell_moomu(MoomuState::Failed("Couldn't reach your chats. Check your connection and try again.".into()));
    }

    fn show_sign_in(&self, state: MoomuState) -> bool {
        (self.notify)(Ui::SignedOut { allow: None });
        self.tell_moomu(state);
        false
    }

    async fn connect_moomu(self: &Arc<Self>, token: &str, source: MoomuSource, fresh: bool) -> bool {
        // Provider requests are deliberately outside the account discovery deadline.
        let prepare = async {
            let http = moomu::http_client().map_err(MeError::Other)?;
            let base = moomu::reachable_base(&http).await;
            self.prepare_moomu(&http, base, token).await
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
                if let Err(e) = secrets::save_moomu(token) {
                    return self.show_sign_in(MoomuState::Failed(e));
                }
            }
        }
        self.finish_moomu(result, source, fresh).await
    }

    async fn prepare_moomu(&self, http: &reqwest::Client, base: &str, token: &str) -> Result<Prepared, MeError> {
        let me = moomu::me(http, base, token, &crate::settings::get().owner_channel).await?;
        let notify = self.session_notify().await;
        let broker = Arc::new(
            Broker::new(
                base,
                token.into(),
                me.key.clone(),
                Box::new(move |platform: &str, url: &str, message: &str| {
                    if platform == "twitch" {
                        notify(Ui::Allow { url: url.to_string(), text: message.to_string() });
                    }
                }),
            )
            .map_err(MeError::Other)?,
        );
        Ok(Prepared { broker, me })
    }

    pub async fn own_commands(&self, key: &str) -> Result<Vec<crate::commands::Command>, String> {
        let broker = self.broker.read().await.clone().filter(|b| b.key() == key).ok_or("Channel changed")?;
        broker.commands().await
    }

    async fn initial_connections(&self, broker: &Arc<Broker>, checks: Option<&Checks>) {
        let twitch = async {
            if !Checks::should_try(checks, Platform::Twitch) {
                return None;
            }
            match tokio::time::timeout(Duration::from_secs(4), self.lend_twitch(broker)).await {
                Ok(Ok(c)) => Some(c),
                Ok(Err(LendError::Needs { .. } | LendError::SignedOut)) => None,
                result => {
                    if let Ok(Err(e)) = result {
                        log::info!("Twitch sign-in: {e}");
                    }
                    (self.notify)(Ui::Problem {
                        kind: crate::ui_events::Problem::Offline,
                        text: "Couldn’t reach Twitch. Chat will retry automatically.".into(),
                    });
                    None
                }
            }
        };
        let (twitch, (), ()) = tokio::join!(twitch, self.initial_platform(Platform::Kick, checks), self.initial_platform(Platform::YouTube, checks));
        if broker.revoked.is_cancelled() {
            return;
        }
        if let Some(client) = twitch {
            *self.twitch.write().await = Some(client);
            self.start_chat().await;
        } else {
            self.set_platform_home().await;
        }
    }

    async fn finish_moomu(self: &Arc<Self>, result: Result<Prepared, MeError>, source: MoomuSource, fresh: bool) -> bool {
        let Prepared { broker, me } = match result {
            Ok(ready) => ready,
            Err(MeError::SignedOut) => {
                if source == MoomuSource::Chat && !fresh {
                    if let Err(e) = secrets::clear_moomu() {
                        self.note(e, true);
                    }
                }
                return self.show_sign_in(MoomuState::Failed("Your Moomu session ended. Sign in again.".into()));
            }
            Err(MeError::NoChannel) => return self.show_sign_in(MoomuState::Failed("Chat needs a channel you own. Sign in with its owner account.".into())),
            Err(MeError::Other(e)) => {
                log::warn!("connecting chats: {e}");
                self.show_sign_in(MoomuState::Failed("Couldn't connect your chats. Retrying in the background.".into()));
                return true;
            }
        };
        *self.broker.write().await = Some(Arc::clone(&broker));
        let checks = match broker.checks().await {
            Ok(checks) => Some(checks),
            Err(MeError::Other(e)) => {
                log::warn!("Checking channels: {e}");
                None
            }
            Err(e) => {
                self.broker.write().await.take();
                if matches!(e, MeError::SignedOut) && source == MoomuSource::Chat {
                    if let Err(e) = secrets::clear_moomu() {
                        self.note(e, true);
                    }
                }
                return self.show_sign_in(MoomuState::Failed("Channel access ended. Sign in with the owner account.".into()));
            }
        };
        (self.notify)(Ui::Workspace(me.clone()));
        if let Some(current) = &checks {
            (self.notify)(Ui::Checks(current.clone()));
        }
        self.tell_moomu(MoomuState::On { name: me.name.clone(), control: source == MoomuSource::Control, live: false });
        self.initial_connections(&broker, checks.as_ref()).await;
        self.start_feed(broker, me, checks, source).await;
        false
    }

    /// Only the original borrowed credential may keep this session alive. An
    /// account switch in Control requires an explicit sign-in here.
    async fn watch_control(broker: &Broker) {
        let mut timer = interval(10);
        loop {
            let saved = tokio::task::spawn_blocking(secrets::load_moomu).await;
            if !matches!(saved, Ok(Ok(Some((token,MoomuSource::Control)))) if broker.uses(&token)) {
                return;
            }
            timer.tick().await;
        }
    }

    /// Network requests run apart from feed delivery so a slow provider cannot
    /// hold Kick messages, moderation or command updates behind an HTTP request.
    async fn monitor(&self, broker: &Broker, mut last: Option<Checks>, mut updates: mpsc::Receiver<()>) {
        let mut poll = interval(45);
        let mut refresh_profile = tokio::time::Instant::now() + Duration::from_secs(300);
        loop {
            let refresh = tokio::select! {
                Some(())=updates.recv()=>true,
                _=poll.tick()=>tokio::time::Instant::now()>=refresh_profile
            };
            if refresh {
                match broker.identity().await {
                    Ok(me) => {
                        (self.notify)(Ui::Workspace(me));
                        refresh_profile = tokio::time::Instant::now() + Duration::from_secs(300);
                    }
                    Err(MeError::SignedOut) => return broker.revoked.cancel(),
                    Err(MeError::NoChannel) => return,
                    Err(MeError::Other(e)) => log::info!("Checking channel owner: {e}"),
                }
            }
            match broker.checks().await {
                Ok(checks) => {
                    if last.as_ref() != Some(&checks) {
                        (self.notify)(Ui::Checks(checks.clone()));
                    }
                    self.reconcile(last.as_ref(), &checks).await;
                    last = Some(checks);
                }
                Err(MeError::SignedOut) => return broker.revoked.cancel(),
                Err(MeError::NoChannel) => return,
                Err(MeError::Other(e)) => log::info!("Checking connections: {e}"),
            }
        }
    }

    async fn start_feed(self: &Arc<Self>, broker: Arc<Broker>, me: Me, checks: Option<Checks>, source: MoomuSource) {
        let name = me.name;
        let cancel = CancellationToken::new();
        if let Some(old) = self.moomu_feed.lock().await.replace(cancel.clone()) {
            old.cancel();
        }
        let control = source == MoomuSource::Control;
        let (tx, mut rx) = mpsc::channel(128);
        let (client, stop) = (broker.clone(), cancel.clone());
        tokio::spawn(async move { moomu::run_feed(&client, tx, stop).await });
        let revoked = broker.revoked.clone();
        let b = Arc::clone(self);
        tokio::spawn(async move {
            let (refresh, updates) = mpsc::channel(1);
            let consume = async {
                let mut reconnecting = false;
                while let Some(frame) = rx.recv().await {
                    match frame {
                        Feed::Live => {
                            b.tell_moomu(MoomuState::On { name: name.clone(), control, live: true });
                            // Initial sign-in already loads every linked account.
                            if reconnecting {
                                reconnecting = false;
                                (b.notify)(Ui::CommandsChanged);
                                let _ = refresh.try_send(());
                            }
                        }
                        Feed::Reconnecting => {
                            if !reconnecting {
                                let _ = refresh.try_send(());
                            }
                            reconnecting = true;
                            b.tell_moomu(MoomuState::On { name: name.clone(), control, live: false });
                        }
                        Feed::Gap => b.note("Some older events were unavailable after reconnecting. Kick chat may have a gap.", false),
                        Feed::Event(ev) => match ev["type"].as_str() {
                            Some("profile" | "platforms") => {
                                if ev["type"] == "platforms" {
                                    (b.notify)(Ui::CommandsChanged);
                                    if let Some(p) = ev["platform"].as_str().filter(|_| ev["linked"] == false) {
                                        b.platform_changed(p, false).await;
                                    }
                                }
                                let _ = refresh.try_send(());
                            }
                            Some("settings") if ev["section"] == "commands" => (b.notify)(Ui::CommandsChanged),
                            _ => b.relay(ev).await,
                        },
                    }
                }
            };
            b.in_session(async {
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => {}
                    _ = revoked.cancelled() => {}
                    _ = Self::watch_control(&broker), if control => {}
                    _ = b.monitor(&broker,checks,updates)=>{}
                    _ = consume => {}
                }
            })
            .await;
            // Release the session read guard before asking for exclusive cleanup.
            if !cancel.is_cancelled() {
                // A removed owner role or a changed Control account does not revoke
                // Chat's saved sign-in. Only an explicit refusal may erase it.
                let clear = revoked.is_cancelled() && source == MoomuSource::Chat;
                b.end_session(Some((cancel, clear))).await;
            }
        });
    }

    /// One event from Moomu's feed: a Kick chat line goes to the tabs that show your Kick chat.
    async fn relay(&self, ev: serde_json::Value) {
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
                if self.connect_moomu(&token, MoomuSource::Chat, true).await {
                    self.retry_saved(&token, MoomuSource::Chat).await;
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
                self.twitch.write().await.take();
                self.set_platform_home().await;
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
                (self.notify)(Ui::ProblemGone);
                self.start_chat().await;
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
    async fn end_session(&self, revoked: Option<(CancellationToken, bool)>) {
        let mut pending = self.moomu_login.lock().await;
        if revoked.as_ref().is_some_and(|(old, _)| old.is_cancelled()) {
            return;
        }
        pending.take();
        self.reset_session().await;
        // Explicit sign-out records a local opt-out even when borrowing Control's token.
        if !matches!(revoked, Some((_, false))) && !self.demo.load(Ordering::Relaxed) {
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

    const ME: &str = r#"{"channels":[{"key":"kick:42","role":"owner","name":"Maple"}]}"#;

    fn youtube_snapshot(id: &str, state: &str, linked: u64) -> Checks {
        serde_json::from_value(serde_json::json!({"connections":[{
            "platform":"youtube","enabled":state!="off","state":state,"id":id,"detail":"YouTube", "linkedAt":linked
        }]}))
        .unwrap()
    }

    #[tokio::test]
    async fn account_relinked_while_offline_moves_home_and_reuses_unchanged_readers() {
        let (base, seen) = moomu::tests::canned(vec![
            (200, r#"{"accessToken":"first","userId":"A"}"#),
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
        let old = youtube_snapshot("A", "connected", 1);
        let changed = youtube_snapshot("B", "connected", 2);
        tokio::time::timeout(Duration::from_secs(2), b.reconcile(Some(&old), &changed)).await.unwrap();
        let second = b.account(Platform::YouTube).await.unwrap();
        assert!(!Arc::ptr_eq(&first, &second));
        assert_eq!(b.own_login().await.as_deref(), Some("yt:B"));
        b.reconcile(Some(&changed), &changed).await;
        assert_eq!(seen.lock().unwrap().len(), 2);
        b.reconcile(Some(&changed), &youtube_snapshot("B", "connected", 3)).await;
        let renewed = b.account(Platform::YouTube).await.unwrap();
        assert!(Arc::ptr_eq(&second, &renewed));
        assert_eq!(renewed.tokens().await.access, "renewal");
        b.reconcile(Some(&changed), &youtube_snapshot("B", "off", 3)).await;
        assert!(b.own_login().await.is_none());
        assert_eq!(seen.lock().unwrap().len(), 3);
    }

    #[tokio::test]
    async fn temporary_failure_retries_without_a_live_feed_or_broker_lock() {
        let (base, seen) = moomu::tests::canned(vec![(503, "{}"), (200, ME)]).await;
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
        assert!(tokio::time::timeout(Duration::from_secs(2), b.prepare_moomu(&http, &base, "test")).await.unwrap().is_ok());
        assert_eq!(seen.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn twitch_permission_or_failure_never_signs_youtube_out() {
        for status in [409, 503] {
            let (base, seen) = moomu::tests::routed(vec![
                ("/v1/me ", 200, ME),
                ("/youtube/token ", 200, r#"{"userId":"UCabc","accessToken":"working","name":"Maple"}"#),
                ("/twitch/token ", status, r#"{"error":"needs_permission","url":"https://other.invalid","message":"Allow access"}"#),
            ])
            .await;
            let (tx, mut rx) = mpsc::unbounded_channel();
            let b = Backend::new(Arc::new(move |ui| {
                tx.send(ui).unwrap();
            }));
            let prepared = b.prepare_moomu(&moomu::http_client().unwrap(), &base, "test").await.unwrap();
            *b.broker.write().await = Some(prepared.broker.clone());
            let checks: Checks = serde_json::from_value(serde_json::json!({"connections":[
                {"platform":"youtube","state":"connected","enabled":true,"detail":"Ready"},
                {"platform":"twitch","state":"connected","enabled":true,"detail":"Ready"},
                {"platform":"kick","state":"off","enabled":false,"detail":"Off"}
            ]}))
            .unwrap();
            b.initial_connections(&prepared.broker, Some(&checks)).await;
            assert_eq!(b.own_login().await.as_deref(), Some("yt:UCabc"));
            let events: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
            assert!(events.iter().any(|e| matches!(e, Ui::SignedIn(user) if user.home=="yt:UCabc")));
            assert!(!events.iter().any(|e| matches!(e, Ui::SignedOut { .. })));
            if status == 409 {
                assert!(events.iter().any(|e| matches!(e,Ui::Allow{url,..} if url=="https://moomu.live/app/reconnect?for=apps&channel=kick%3A42")));
            }
            assert_eq!(seen.lock().unwrap().len(), 3);
        }
    }

    #[tokio::test]
    async fn revoked_and_unconfigured_accounts_do_not_retry() {
        let (base, _) = moomu::tests::canned(vec![(401, "{}"), (403, "{}"), (200, r#"{"channels":[]}"#)]).await;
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
        tokio::time::timeout(Duration::from_secs(2), backend.end_session(Some((feed.clone(), false)))).await.unwrap();
        request.await.unwrap();
        assert!(pending.is_cancelled() && feed.is_cancelled());
        assert!(backend.home.read().await.is_empty());
        let events: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
        assert_eq!(events.iter().filter(|e| matches!(e, Ui::SignedOut { .. })).count(), 1);
        assert!(events.iter().any(|e| matches!(e, Ui::Moomu(MoomuState::Failed(_)))));

        *backend.home.write().await = "youtube:other".into();
        old_notify(Ui::ProblemGone);
        backend.end_session(Some((feed, false))).await;
        assert!(rx.try_recv().is_err());
        assert_eq!(*backend.home.read().await, "youtube:other");
        backend.session_notify().await(Ui::ProblemGone);
        assert!(matches!(rx.try_recv().unwrap(), Ui::ProblemGone));
    }
}
