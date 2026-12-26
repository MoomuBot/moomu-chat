//! Moomu already reads the linked broadcast for commands, moderation and alerts.
//! Consume that same owner's pages instead of charging Google for every device.
use super::*;
use crate::moomu::Broker;
use std::time::Instant;

/// Google replenishes the project's allowance at midnight in California.
/// Look at the UTC date's midnight in Pacific time and, if it already
/// passed, tomorrow's. US daylight saving transitions happen at 02:00, so
/// midnight on each transition Sunday still uses the previous offset.
fn next_quota_reset_ms(now_ms: i64) -> i64 {
    use chrono::{DateTime, Datelike, NaiveDate, Weekday};

    fn midnight(date: NaiveDate) -> Option<i64> {
        let start = NaiveDate::from_weekday_of_month_opt(date.year(), 3, Weekday::Sun, 2)?;
        let end = NaiveDate::from_weekday_of_month_opt(date.year(), 11, Weekday::Sun, 1)?;
        let hour = if date > start && date <= end { 7 } else { 8 };
        Some(date.and_hms_opt(hour, 0, 0)?.and_utc().timestamp_millis())
    }

    DateTime::from_timestamp_millis(now_ms)
        .and_then(|now| {
            let today = now.date_naive();
            midnight(today).filter(|at| *at > now_ms).or_else(|| midnight(today.succ_opt()?))
        })
        .unwrap_or_else(|| now_ms.saturating_add(86_400_000))
}

impl Readers {
    pub(crate) fn quota_wait(&self) -> Option<Duration> {
        let ms = self.quota_until.load(Ordering::Relaxed).saturating_sub(chrono::Utc::now().timestamp_millis());
        (ms > 0).then(|| Duration::from_millis(ms as u64))
    }

    pub(crate) fn pause_quota(&self, requested: Option<Duration>) -> Duration {
        let now = chrono::Utc::now().timestamp_millis();
        let delay = i64::try_from(requested.unwrap_or_default().as_millis()).unwrap_or(i64::MAX);
        let until = next_quota_reset_ms(now).max(now.saturating_add(delay));
        self.quota_until.fetch_max(until, Ordering::Relaxed);
        self.quota_wait().unwrap_or(POLL_FLOOR)
    }
}

pub(super) fn is_home(s: &Start, me: &Me) -> bool {
    let key = s.key.strip_prefix(YT).unwrap_or(&s.key);
    !me.channel_id.is_empty()
        && (s.merged
            || key == me.channel_id
            || (!me.handle.is_empty() && key.strip_prefix('@').is_some_and(|h| h.eq_ignore_ascii_case(me.handle.trim_start_matches('@')))))
}

#[derive(Default)]
pub(super) struct Cache(tokio::sync::Mutex<Option<Cached>>);
struct Cached {
    cursor: String,
    when: Instant,
    page: Arc<Value>,
}

#[derive(Debug, PartialEq)]
enum Failure {
    OldServer,
    Revoked,
    Unlinked,
    Retry(Duration),
}

fn validate(page: &Value, owner: &str) -> Result<(), Failure> {
    let invalid = Failure::Retry(Duration::ZERO);
    let Some(actual) = page["ownerId"].as_str().filter(|s| !s.is_empty()) else { return Err(invalid) };
    if actual != owner {
        return Err(Failure::Unlinked);
    }
    let Some(items) = page["items"].as_array() else { return Err(invalid) };
    match page["state"].as_str() {
        Some("live") => {
            let Some(chat) = page["chatId"].as_str().filter(|s| !s.trim().is_empty()) else { return Err(invalid) };
            // A bad response must not advance the cursor, reopen a stale send
            // target, or deliver a different simultaneous broadcast's chat.
            if !page["cursor"].is_string()
                || !page["snapshot"].is_boolean()
                || !page["activePollItem"].is_null() && !page["activePollItem"].is_object()
                || items.iter().chain(page.get("activePollItem").filter(|v| !v.is_null())).any(|item| {
                    item["id"].as_str().is_none_or(str::is_empty)
                        || !item["snippet"].is_object()
                        || item["snippet"]["liveChatId"].as_str().is_some_and(|id| !id.is_empty() && id != chat)
                })
            {
                return Err(invalid);
            }
        }
        Some("offline" | "daily" | "rate" | "disabled" | "waiting" | "unavailable") => {}
        _ => return Err(invalid),
    }
    Ok(())
}

impl Cache {
    async fn get(&self, broker: &Broker, owner: &str, cursor: &str) -> Result<Arc<Value>, Failure> {
        // Multiple open views normally ask for the same cursor together.
        let mut guard = self.0.lock().await;
        if let Some(cached) = guard.as_ref().filter(|c| c.cursor == cursor && c.when.elapsed() < Duration::from_millis(900) && c.page["ownerId"] == owner) {
            return Ok(cached.page.clone());
        }
        *guard = None;
        let res = broker.youtube_feed().query(&[("after", cursor)]).send().await.map_err(|_| Failure::Retry(Duration::ZERO))?;
        let wait = crate::oauth::server_delay(&res).unwrap_or_default();
        match res.status().as_u16() {
            404 => return Err(Failure::OldServer),
            401 => {
                broker.revoked.cancel();
                return Err(Failure::Revoked);
            }
            403 | 409 => return Err(Failure::Unlinked),
            429 => return Err(Failure::Retry(wait.max(Duration::from_secs(30)))),
            200 => {}
            _ => return Err(Failure::Retry(wait)),
        }
        let page: Value = res.json().await.map_err(|_| Failure::Retry(wait))?;
        validate(&page, owner)?;
        let page = Arc::new(page);
        *guard = Some(Cached { cursor: cursor.into(), when: Instant::now(), page: page.clone() });
        Ok(page)
    }
}

/// The session can be dropped during a request, or during a very long
/// quota wait. Never leave a held Shared pointing at a writable chat.
struct Target<'a>(&'a Arc<Shared>);

impl Target<'_> {
    fn set(&self, chat: &str) {
        chat.clone_into(&mut self.0.chat_id.write().unwrap_or_else(|e| e.into_inner()));
    }

    fn suspend(&self) {
        self.set("");
        self.0.moderator.store(false, Ordering::Relaxed);
    }
}

impl Drop for Target<'_> {
    fn drop(&mut self) {
        self.suspend();
    }
}

/// Return false only when a different source really is needed. A transient
/// Moomu outage or a rate response must never start another Google reader.
pub(super) async fn follow(notify: &Notify, acct: &Account, me: &Me, s: &Start, shared: &Arc<Shared>, exact_chat: Option<&str>) -> bool {
    let Some(broker) = acct.youtube_broker() else { return false };
    let target = Target(shared);
    tokio::select! {
        biased;
        _ = broker.revoked.cancelled() => true,
        result = linked(notify, acct, me, s, exact_chat, broker, &target) => result,
    }
}

async fn linked(notify: &Notify, acct: &Account, me: &Me, s: &Start, exact_chat: Option<&str>, broker: &Broker, target: &Target<'_>) -> bool {
    let shared = target.0;
    let route = &s.route;
    let say = |text: &str| notify(Ui::Chat { channel: route.clone(), batch: vec![ChatEvent::Sys { text: text.into() }] });
    let denied = |joined: bool| {
        let why = "Check the YouTube connection in Moomu’s platform settings.";
        if joined || s.merged {
            say(why);
        } else {
            notify(Ui::JoinFailed { channel: route.clone(), why: why.into() });
        }
    };
    if me.channel_id.is_empty() || acct.tokens().await.user_id != me.channel_id {
        denied(false);
        return true;
    }
    let clear_poll = || notify(Ui::Live { channel: route.clone(), live: Live::YoutubePoll(None, false) });
    let mut lookup = tokio::task::JoinSet::new();
    let mut seen = Seen::default();
    let mut cursor = String::new();
    let mut current = String::new();
    let mut previous = String::new();
    let mut failures = 0u8;
    let mut joined = false;
    loop {
        let page = match acct.readers.relay.get(broker, &me.channel_id, &cursor).await {
            Ok(p) => p,
            Err(Failure::OldServer) if !joined && acct.readers.quota_wait().is_none() => return false,
            Err(Failure::Revoked) => return true,
            Err(Failure::Unlinked) => {
                target.suspend();
                if previous != "unlinked" {
                    if seen.poll.is_some() {
                        clear_poll();
                    }
                    if joined && !s.merged {
                        notify(Ui::Role { channel: route.clone(), moderator: false, broadcaster: false });
                        notify(Ui::OnAir { checked: vec![route.clone()], live: vec![] });
                    }
                    denied(joined);
                    if !joined && !s.merged {
                        return true;
                    }
                    seen = Seen::default();
                    current.clear();
                    cursor.clear();
                    previous = "unlinked".into();
                }
                // Moomu can renew this same account's grant without replacing
                // the session. Keep its relay resumable, never fall back.
                reader(notify, route, Some(("Check connection", Duration::from_secs(30))));
                tokio::time::sleep(Duration::from_secs(30)).await;
                continue;
            }
            Err(failure) => {
                target.set("");
                let retry = if let Failure::Retry(wait) = failure { wait } else { POLL_FLOOR };
                failures = failures.saturating_add(1);
                if failures == 3 {
                    target.suspend();
                    if seen.poll.take().is_some() {
                        clear_poll();
                    }
                    say("YouTube chat disconnected. Reconnecting to Moomu…");
                }
                let delay = retry.max(Duration::from_secs(1 << failures.min(5)));
                reader(notify, route, Some(("Disconnected", delay)));
                tokio::time::sleep(delay).await;
                continue;
            }
        };
        let state = page["state"].as_str().unwrap_or("waiting");
        let chat = page["chatId"].as_str().unwrap_or_default();
        let mut delay = Duration::from_millis(page["retryAfterMs"].as_u64().unwrap_or(5000).max(1000));
        if exact_chat.is_some_and(|id| id != chat) && !matches!(state, "daily" | "rate" | "waiting" | "unavailable") {
            if current.is_empty() && acct.readers.quota_wait().is_none() {
                return false;
            }
            target.suspend();
            clear_poll();
            notify(Ui::OnAir { checked: vec![route.clone()], live: Vec::new() });
            say("That YouTube chat closed.");
            return true;
        }
        if !joined || previous == "unlinked" {
            emotes::set_channel(&mut lookup, shared, notify, route, &me.channel_id);
            if !s.merged {
                if !joined {
                    notify(Ui::Joined { channel: route.clone(), id: me.channel_id.clone(), name: me.name.clone() });
                }
                notify(Ui::Role { channel: route.clone(), moderator: true, broadcaster: true });
                notify(Ui::ChatReady { channel: route.clone() });
            }
            joined = true;
        }
        shared.moderator.store(true, Ordering::Relaxed);
        if state == "daily" {
            delay = acct.readers.pause_quota(Some(delay));
        }
        let reason = match state {
            "daily" => Some("Daily limit"),
            "rate" => Some("Rate limited"),
            "disabled" => Some("Chat disabled"),
            "offline" | "waiting" => Some("Waiting for live chat"),
            "live" => None,
            _ => Some("Disconnected"),
        };
        if previous != state || failures > 0 || reason.is_some() {
            reader(notify, route, reason.map(|why| (why, delay)));
        }
        if previous != state {
            match state {
                "daily" => say(DAILY_NOTICE),
                "rate" => say("YouTube paused requests briefly. Moomu will resume automatically."),
                "disabled" => say("Chat is turned off for this YouTube broadcast."),
                "unavailable" => say("Moomu couldn’t read this YouTube chat. Retrying automatically."),
                "offline" if !current.is_empty() => say("YouTube chat closed. Moomu will reconnect when chat opens again."),
                "offline" | "waiting" if !s.merged => say("Waiting for YouTube chat to open."),
                _ => {}
            }
            if !s.merged && matches!(state, "live" | "offline" | "disabled") {
                notify(Ui::OnAir { checked: vec![route.clone()], live: if state == "offline" { vec![] } else { vec![route.clone()] } });
            }
            state.clone_into(&mut previous);
        }
        if failures >= 3 && state == "live" {
            say("YouTube chat reconnected.");
        }
        failures = 0;
        if matches!(state, "live" | "disabled" | "offline") {
            let next = if state == "live" { chat } else { "" };
            if next != current {
                if seen.poll.take().is_some() {
                    clear_poll();
                }
                seen = Seen::default();
                shared.bans.lock().unwrap_or_else(|e| e.into_inner()).clear();
                next.clone_into(&mut current);
            }
            target.set(next);
            if !current.is_empty() {
                if let Some(live) = seen.poll_update(&page, true) {
                    notify(Ui::Live { channel: route.clone(), live });
                }
                deliver(notify, me, route, &page, &mut seen, page["snapshot"] == true, shared);
            }
            page["cursor"].as_str().unwrap_or_default().clone_into(&mut cursor);
        } else {
            // Preserve the last good cursor across pauses. Replies must not
            // reach an earlier broadcast if the owner switched in the interim.
            target.set("");
            if seen.poll.take().is_some() {
                clear_poll();
            }
        }
        tokio::time::sleep(delay).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::moomu::tests::canned;
    use crate::oauth::Tokens;
    use tokio::sync::mpsc;

    const LIVE: &str = r#"{
        "state":"live","ownerId":"UCme","chatId":"live","cursor":"42.1","snapshot":true,"retryAfterMs":1000,
        "items":[{"id":"one","snippet":{"liveChatId":"live","type":"textMessageEvent","displayMessage":"Hello"},"authorDetails":{"displayName":"Maple","channelId":"UC1"}}],
        "activePollItem":{"id":"p","snippet":{"liveChatId":"live","pollDetails":{"status":"active","metadata":{"questionText":"Which?","options":[{"optionText":"One","tally":"1"},{"optionText":"Two","tally":"2"}]}}}}
    }"#;
    const NEXT: &str = r#"{
        "state":"live","ownerId":"UCme","chatId":"live","cursor":"42.2","snapshot":false,"activePollItem":null,"retryAfterMs":60000,
        "items":[{"id":"one","snippet":{"type":"textMessageEvent","displayMessage":"Hello"}},
                 {"id":"two","snippet":{"type":"textMessageEvent","displayMessage":"Next"}}]
    }"#;
    const OTHER: &str = r#"{"state":"live","ownerId":"UCme","chatId":"other","cursor":"43.1","snapshot":true,"items":[],"activePollItem":null}"#;
    const RATE: &str =
        r#"{"state":"rate","ownerId":"UCme","chatId":"","cursor":"42.2","snapshot":false,"items":[],"activePollItem":null,"retryAfterMs":60000}"#;
    const DAILY: &str =
        r#"{"state":"daily","ownerId":"UCme","chatId":"","cursor":"42.2","snapshot":false,"items":[],"activePollItem":null,"retryAfterMs":60000}"#;

    struct Probe {
        broker: Arc<Broker>,
        shared: Arc<Shared>,
        account: Arc<Account>,
        task: tokio::task::JoinHandle<bool>,
        rx: mpsc::UnboundedReceiver<Ui>,
        events: Vec<Ui>,
    }

    fn broker(base: &str) -> Arc<Broker> {
        Arc::new(Broker::new(base, "app-test".into(), "channel".into(), Box::new(|_, _, _| {})).unwrap())
    }

    impl Probe {
        fn start(base: &str, merged: bool, exact: Option<&'static str>) -> Self {
            let broker = broker(base);
            let tokens = Tokens { user_id: "UCme".into(), access: "provider-test".into(), ..Default::default() };
            let account = Arc::new(Account::lent(&PROVIDER, tokens, broker.clone(), "youtube", Box::new(|| {})).unwrap());
            let shared = Arc::new(Shared {
                emotes: RwLock::new(emotes::GLOBALS.clone()),
                // A resolved identity also keeps these loopback tests from fetching third-party assets.
                channel_id: RwLock::new("UCme".into()),
                chat_id: RwLock::new(String::new()),
                own: merged,
                moderator: AtomicBool::new(false),
                users: Mutex::new(HashMap::new()),
                bans: Mutex::new(HashMap::new()),
            });
            let (tx, rx) = mpsc::unbounded_channel();
            let notify: Notify = Arc::new(move |ev| {
                let _ = tx.send(ev);
            });
            let me = Me { channel_id: "UCme".into(), handle: "Maple".into(), name: "Maple".into() };
            let route = if merged {
                "maple"
            } else if exact.is_some() {
                "yt:v:video"
            } else {
                "yt:UCme"
            };
            let source = Start { key: if merged { "yt:UCme".into() } else { route.into() }, route: route.into(), merged };
            let (acct, room) = (account.clone(), shared.clone());
            let task = tokio::spawn(async move { follow(&notify, &acct, &me, &source, &room, exact).await });
            Self { broker, shared, account, task, rx, events: vec![] }
        }

        async fn until(&mut self, condition: impl Fn(&Ui) -> bool) {
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    let event = self.rx.recv().await.expect("relay ended before expected update");
                    let done = condition(&event);
                    self.events.push(event);
                    if done {
                        break;
                    }
                }
            })
            .await
            .expect("no relay update");
        }

        async fn end(&mut self) -> bool {
            let handled = tokio::time::timeout(Duration::from_secs(3), &mut self.task).await.expect("relay did not stop").unwrap();
            while let Ok(event) = self.rx.try_recv() {
                self.events.push(event);
            }
            handled
        }
    }

    #[tokio::test]
    async fn owner_requests_are_coalesced_and_use_only_the_app_token() {
        let (base, requests) = canned(vec![(200, LIVE)]).await;
        let cache = Cache::default();
        let b = broker(&base);
        let (one, two) = tokio::join!(cache.get(&b, "UCme", "1+2"), cache.get(&b, "UCme", "1+2"));
        assert!(Arc::ptr_eq(&one.unwrap(), &two.unwrap()));
        let calls = requests.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert!(calls[0].starts_with("GET /v1/channels/channel/platforms/youtube/chat?after=1%2B2 "));
        assert!(calls[0].to_lowercase().contains("authorization: bearer app-test"));
        assert!(!calls[0].contains("provider-test"));
    }

    #[tokio::test]
    async fn delivery_resumes_once_without_duplicate_messages_and_clears_polls() {
        let (base, calls) = canned(vec![(200, LIVE), (200, NEXT)]).await;
        let mut view = Probe::start(&base, true, None);
        view.until(|e| matches!(e, Ui::Chat { batch, .. } if matches!(batch.as_slice(), [ChatEvent::Msg { id, old:false, .. }] if id=="yt:two"))).await;
        assert_eq!(view.shared.chat_id().as_deref(), Some("live"));
        assert!(view.events.iter().any(|e| matches!(e, Ui::Chat { channel, batch } if channel == "maple" && matches!(batch.as_slice(), [ChatEvent::Msg { id, old:true, .. }] if id=="yt:one"))));
        assert!(view.events.iter().any(|e| matches!(e, Ui::Live { live: Live::YoutubePoll(Some(_), _), .. })));
        assert!(view.events.iter().any(|e| matches!(e, Ui::Live { live: Live::YoutubePoll(None, _), .. })));
        assert!(view.events.iter().all(|e| !matches!(e, Ui::Joined { .. } | Ui::ChatReady { .. } | Ui::Role { .. })));
        assert!(calls.lock().unwrap()[1].contains("after=42.1"));
        view.task.abort();
        assert!(view.task.await.unwrap_err().is_cancelled());
        assert_eq!(view.shared.chat_id(), None);
    }

    #[tokio::test]
    async fn quota_and_rate_responses_never_fall_through_to_another_reader() {
        for (page, daily) in [(DAILY, true), (RATE, false)] {
            let (base, calls) = canned(vec![(200, page)]).await;
            let mut view = Probe::start(&base, false, Some("live"));
            view.until(|e| matches!(e, Ui::Chat { batch, .. } if matches!(batch.as_slice(), [ChatEvent::Sys { .. }]))).await;
            assert_eq!(view.account.readers.quota_wait().is_some(), daily);
            if daily {
                let result = view.account.call(Method::GET, &format!("{base}/videos"), &[], None).await;
                assert!(result.unwrap_err().quota_exceeded());
            }
            assert!(!view.task.is_finished());
            view.broker.revoked.cancel();
            assert!(view.end().await);
            assert!(view.shared.chat_id().is_none());
            assert_eq!(calls.lock().unwrap().len(), 1);
        }
    }

    #[tokio::test]
    async fn wrong_owner_and_missing_grants_cannot_switch_accounts_or_start_google() {
        for (status, body) in [
            (200, r#"{"ownerId":"other","state":"live","chatId":"wrong","items":[]}"#),
            (409, "relink"),
            (403, "private"),
            (401, "signed out"),
            (404, "legacy"),
        ] {
            let (base, _) = canned(vec![(status, body)]).await;
            let mut view = Probe::start(&base, false, None);
            assert_eq!(view.end().await, status != 404);
            assert_eq!(view.broker.revoked.is_cancelled(), status == 401);
            assert!(view.shared.chat_id().is_none());
            assert!(view.events.iter().all(|e| matches!(e, Ui::JoinFailed { .. })));
        }
    }

    #[tokio::test]
    async fn a_damaged_or_cross_broadcast_page_never_poisons_the_cursor_cache() {
        let wrong = r#"{"ownerId":"UCme","state":"live","chatId":"x","cursor":"next","snapshot":false,"items":[{"id":"wrong","snippet":{"liveChatId":"y"}}]}"#;
        let (base, calls) = canned(vec![(200, "{"), (200, wrong), (200, LIVE)]).await;
        let b = broker(&base);
        let cache = Cache::default();
        for _ in 0..2 {
            assert!(matches!(cache.get(&b, "UCme", "safe").await, Err(Failure::Retry(_))));
        }
        assert_eq!(cache.get(&b, "UCme", "safe").await.unwrap()["cursor"], "42.1");
        assert_eq!(calls.lock().unwrap().len(), 3);
    }

    #[tokio::test]
    async fn explicit_video_never_moves_to_another_broadcast() {
        let (base, _) = canned(vec![(200, LIVE), (200, OTHER)]).await;
        let mut view = Probe::start(&base, false, Some("live"));
        assert!(view.end().await);
        assert!(view.shared.chat_id().is_none());
        assert!(view
            .events
            .iter()
            .any(|e| matches!(e,Ui::Chat {batch, ..} if matches!(batch.as_slice(),[ChatEvent::Sys{text}] if text.contains("chat closed")))));
    }

    #[tokio::test]
    async fn lost_grant_suspends_the_owner_feed_and_clears_moderation_and_poll() {
        let (base, _) = canned(vec![(200, LIVE), (409, "relink")]).await;
        let mut view = Probe::start(&base, false, None);
        view.until(|e| matches!(e,Ui::Chat { batch, .. } if matches!(batch.as_slice(),[ChatEvent::Sys { text }] if text.contains("platform settings")))).await;
        assert!(view.shared.chat_id().is_none());
        assert!(!view.shared.can_moderate());
        assert!(view.events.iter().any(|e| matches!(e, Ui::Live { live: Live::YoutubePoll(None, _), .. })));
        assert!(!view.task.is_finished());
        view.broker.revoked.cancel();
        assert!(view.end().await);
    }

    #[test]
    fn daylight_savings_and_midnight() {
        let stamp = |s: &str| chrono::DateTime::parse_from_rfc3339(s).unwrap().timestamp_millis();
        for (now, reset) in [
            ("2026-03-08T08:00:00Z", "2026-03-09T07:00:00Z"),
            ("2026-11-01T07:00:00Z", "2026-11-02T08:00:00Z"),
            ("2026-12-15T07:59:50Z", "2026-12-15T08:00:00Z"),
        ] {
            assert_eq!(next_quota_reset_ms(stamp(now)), stamp(reset));
        }
    }
    #[test]
    fn exact_channel_identity() {
        let me = Me { channel_id: "UCme".into(), handle: "Maple".into(), name: String::new() };
        let own = |k: &str| is_home(&Start { key: k.into(), route: k.into(), merged: false }, &me);
        assert!(own("yt:UCme") && own("yt:@maple"));
        assert!(!own("yt:UCME") && !own("yt:v:myvideo") && !own("yt:@other"));
    }
}
