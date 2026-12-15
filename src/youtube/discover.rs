//! Discovery for another creator's channel. search.list has its own small
//! project-wide allowance, separate from videos.list and chat reads.
//! https://developers.google.com/youtube/data/determine_quota_cost

use super::{Account, ApiError, API};
use reqwest::Method;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::Mutex as AsyncMutex;

const SEARCH_INTERVAL: Duration = Duration::from_secs(3600);
const REUSE: Duration = Duration::from_secs(30);
const BATCH: usize = 50;

#[derive(Default)]
pub(super) struct Cache {
    uploads: Mutex<HashMap<String, Option<String>>>,
    channels: Mutex<HashMap<String, Arc<AsyncMutex<State>>>>,
    // A search-only quota limit applies across channels. Serializing just
    // this last resort prevents a burst of 403s when opening saved tabs.
    search_blocked: AsyncMutex<Option<Instant>>,
}

#[derive(Default)]
struct State {
    last: Option<(Instant, Option<String>)>,
    searched: Option<Instant>,
    // Keep a long-running stream in the next batch even after it falls off
    // the first page of uploads. Always revalidate the chat ID.
    video: Option<String>,
}

impl Cache {
    /// find() already requests this when resolving a handle.
    pub(super) fn remember_uploads(&self, id: &str, channel: &Value) {
        if channel["id"].as_str() != Some(id) || channel.get("contentDetails").is_none() {
            return;
        }
        let list = channel["contentDetails"]["relatedPlaylists"]["uploads"].as_str().filter(|s| !s.is_empty());
        self.uploads.lock().unwrap_or_else(|e| e.into_inner()).insert(id.to_owned(), list.map(str::to_owned));
    }

    async fn playlist(&self, acct: &Account, api: &str, id: &str) -> Result<Option<String>, ApiError> {
        let cached = || self.uploads.lock().unwrap_or_else(|e| e.into_inner()).get(id).cloned();
        if let Some(list) = cached() {
            return Ok(list);
        }
        let q = [("part", "contentDetails".into()), ("id", id.into()), ("fields", "items(id,contentDetails/relatedPlaylists/uploads)".into())];
        let response = acct.call(Method::GET, &format!("{api}/channels"), &q, None).await?;
        self.remember_uploads(id, &response["items"][0]);
        Ok(cached().flatten())
    }

    /// Search is a fallback for active videos missing from recent uploads.
    /// An exhausted search allowance must not take healthy chat readers down.
    async fn search(&self, acct: &Account, api: &str, id: &str, state: &mut State) -> Result<Vec<String>, ApiError> {
        if state.searched.is_some_and(|t| t.elapsed() < SEARCH_INTERVAL) {
            return Ok(vec![]);
        }
        let mut blocked = self.search_blocked.lock().await;
        if blocked.is_some_and(|t| t > Instant::now()) {
            return Ok(vec![]);
        }
        let q = [
            ("part", "snippet".into()),
            ("channelId", id.into()),
            ("type", "video".into()),
            ("eventType", "live".into()),
            ("maxResults", "10".into()),
            ("fields", "items(id/videoId)".into()),
        ];
        // Charge the attempt before awaiting, even if the tab is closed.
        state.searched = Some(Instant::now());
        match acct.call(Method::GET, &format!("{api}/search"), &q, None).await {
            Ok(v) => Ok(ids(&v, "id")),
            Err(e) if e.quota_exceeded() || e.throttled() => {
                let floor = if e.quota_exceeded() { SEARCH_INTERVAL } else { Duration::from_secs(60) };
                *blocked = Some(Instant::now() + floor.max(e.retry_after.unwrap_or_default()));
                log::info!("YouTube search paused ({}). Checking uploads remains available.", e.reason);
                Ok(vec![])
            }
            Err(e) => Err(e),
        }
    }
}

fn ids(v: &Value, parent: &str) -> Vec<String> {
    let mut out = Vec::new();
    for id in v["items"].as_array().into_iter().flatten().filter_map(|it| it[parent]["videoId"].as_str()) {
        if !id.is_empty() && !id.contains(',') && !out.iter().any(|s| s == id) {
            out.push(id.to_owned());
            if out.len() == BATCH {
                break;
            }
        }
    }
    out
}

/// Neither playlist order nor search results prove a stream is still live.
/// Only activeLiveChatId confirms the video currently has an open chat.
async fn check_videos(acct: &Account, api: &str, channel: &str, candidates: &[String]) -> Result<Option<(String, String)>, ApiError> {
    if candidates.is_empty() {
        return Ok(None);
    }
    let q = [
        ("part", "snippet,status,liveStreamingDetails".into()),
        ("id", candidates.join(",")),
        ("fields", "items(id,snippet/channelId,status/privacyStatus,liveStreamingDetails(activeLiveChatId,actualEndTime))".into()),
    ];
    let v = acct.call(Method::GET, &format!("{api}/videos"), &q, None).await?;
    let Some(items) = v["items"].as_array() else { return Ok(None) };
    for id in candidates {
        let Some(video) = items.iter().find(|v| v["id"] == *id) else { continue };
        let live = &video["liveStreamingDetails"];
        if video["snippet"]["channelId"] != channel
            || video["status"]["privacyStatus"] != "public"
            || live["actualEndTime"].as_str().is_some_and(|s| !s.is_empty())
        {
            continue;
        }
        if let Some(chat) = live["activeLiveChatId"].as_str().filter(|s| !s.is_empty()) {
            return Ok(Some((id.clone(), chat.to_owned())));
        }
    }
    Ok(None)
}

pub(super) async fn other_live(acct: &Account, channel_id: &str) -> Result<Option<String>, ApiError> {
    lookup(acct, API, channel_id).await
}

async fn lookup(acct: &Account, api: &str, channel: &str) -> Result<Option<String>, ApiError> {
    let cache = &acct.readers.discovery;
    let entry = cache.channels.lock().unwrap_or_else(|e| e.into_inner()).entry(channel.into()).or_default().clone();
    let mut state = entry.lock().await;
    if let Some((when, chat)) = &state.last {
        if when.elapsed() < REUSE {
            return Ok(chat.clone());
        }
    }
    let mut candidates = Vec::new();
    if let Some(playlist) = cache.playlist(acct, api, channel).await? {
        let q = [
            ("part", "contentDetails".to_owned()),
            ("playlistId", playlist),
            ("maxResults", BATCH.to_string()),
            ("fields", "items(contentDetails/videoId)".into()),
        ];
        match acct.call(Method::GET, &format!("{api}/playlistItems"), &q, None).await {
            Ok(v) => candidates = ids(&v, "contentDetails"),
            Err(e) if !e.quota_exceeded() && !e.throttled() && matches!(e.reason.as_str(), "playlistNotFound" | "playlistItemsNotAccessible") => {}
            Err(e) => return Err(e),
        }
    }
    if let Some(last) = &state.video {
        candidates.retain(|id| id != last);
        candidates.insert(0, last.clone());
        candidates.truncate(BATCH);
    }
    let mut found = check_videos(acct, api, channel, &candidates).await?;
    if found.is_none() {
        let mut extra = cache.search(acct, api, channel, &mut state).await?;
        extra.retain(|id| !candidates.contains(id));
        found = check_videos(acct, api, channel, &extra).await?;
    }
    state.video = found.as_ref().map(|(video, _)| video.clone());
    let chat = found.map(|(_, chat)| chat);
    state.last = Some((Instant::now(), chat.clone()));
    Ok(chat)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::moomu::{tests::canned, Broker};
    use crate::oauth::Tokens;
    use serde_json::json;

    const CHANNEL: &str = r#"{"items":[{"id":"owner","contentDetails":{"relatedPlaylists":{"uploads":"uploads"}}}]}"#;
    const EMPTY: &str = r#"{"items":[]}"#;
    const PLAYLIST: &str = r#"{"items":[{"contentDetails":{"videoId":"new"}}]}"#;
    const LIVE: &str =
        r#"{"items":[{"id":"new","snippet":{"channelId":"owner"},"status":{"privacyStatus":"public"},"liveStreamingDetails":{"activeLiveChatId":"chat"}}]}"#;
    const LIMIT: &str = r#"{"error":{"code":403,"errors":[{"reason":"quotaExceeded"}]}}"#;

    fn account(base: &str) -> Account {
        let broker = Arc::new(Broker::new(base, "test".into(), "channel".into(), Box::new(|_, _, _| {})).unwrap());
        let tokens = Tokens { user_id: "viewer".into(), access: "test".into(), ..Tokens::default() };
        Account::lent(&crate::youtube::PROVIDER, tokens, broker, "youtube", Box::new(|| {})).unwrap()
    }

    fn remember(acct: &Account, channel: &str) {
        acct.readers.discovery.remember_uploads(channel, &json!({"id":channel,"contentDetails":{"relatedPlaylists":{"uploads":"uploads"}}}));
    }

    #[tokio::test]
    async fn aliases_share_one_batch_and_ignore_other_channels_and_closed_or_private_rooms() {
        let playlist = r#"{"items":[
            {"contentDetails":{"videoId":"old"}},{"contentDetails":{"videoId":"member"}},
            {"contentDetails":{"videoId":"wrong"}},{"contentDetails":{"videoId":"new"}},
            {"contentDetails":{"videoId":"new"}}
        ]}"#;
        let videos = r#"{"items":[
            {"id":"old","snippet":{"channelId":"owner"},"status":{"privacyStatus":"public"},"liveStreamingDetails":{"activeLiveChatId":"expired","actualEndTime":"yesterday"}},
            {"id":"wrong","snippet":{"channelId":"other"},"status":{"privacyStatus":"public"},"liveStreamingDetails":{"activeLiveChatId":"wrong"}},
            {"id":"member","snippet":{"channelId":"owner"},"status":{"privacyStatus":"unlisted"},"liveStreamingDetails":{"activeLiveChatId":"private"}},
            {"id":"new","snippet":{"channelId":"owner"},"status":{"privacyStatus":"public"},"liveStreamingDetails":{"activeLiveChatId":"right"}}
        ]}"#;
        let (api, requests) = canned(vec![(200, playlist), (200, videos)]).await;
        let acct = account(&api);
        remember(&acct, "owner");
        let (a, b) = tokio::join!(lookup(&acct, &api, "owner"), lookup(&acct, &api, "owner"));
        assert_eq!(a.unwrap().as_deref(), Some("right"));
        assert_eq!(b.unwrap().as_deref(), Some("right"));
        let calls = requests.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert!(calls[0].starts_with("GET /playlistItems?") && calls[0].contains("playlistId=uploads"));
        assert!(calls[1].starts_with("GET /videos?") && calls[1].contains("id=old%2Cmember%2Cwrong%2Cnew&"));
    }

    #[tokio::test]
    async fn search_finds_long_streams_once_then_revalidates_without_repeating_search() {
        let search = r#"{"items":[{"id":{"videoId":"stale"}},{"id":{"videoId":"new"}}]}"#;
        let (api, requests) =
            canned(vec![(200, CHANNEL), (200, EMPTY), (200, search), (200, LIVE), (200, EMPTY), (200, EMPTY), (200, EMPTY), (200, EMPTY)]).await;
        let acct = account(&api);
        assert_eq!(lookup(&acct, &api, "owner").await.unwrap().as_deref(), Some("chat"));
        let entry = acct.readers.discovery.channels.lock().unwrap().get("owner").unwrap().clone();
        entry.lock().await.last = None;
        assert!(lookup(&acct, &api, "owner").await.unwrap().is_none());
        {
            let calls = requests.lock().unwrap();
            assert_eq!(calls.len(), 6);
            assert!(calls[2].starts_with("GET /search?") && calls[2].contains("eventType=live"));
            assert!(calls[3].contains("id=stale%2Cnew"));
            assert!(calls[5].contains("id=new"));
            assert_eq!(calls.iter().filter(|r| r.starts_with("GET /search?")).count(), 1);
        }
        let mut state = entry.lock().await;
        state.last = None;
        state.searched = Some(Instant::now() - SEARCH_INTERVAL);
        drop(state);
        assert!(lookup(&acct, &api, "owner").await.unwrap().is_none());
        assert!(requests.lock().unwrap()[7].starts_with("GET /search?"));
    }

    #[tokio::test]
    async fn search_quota_only_pauses_search_and_never_suppresses_a_new_upload() {
        let (api, requests) = canned(vec![(200, EMPTY), (403, LIMIT), (200, EMPTY), (200, PLAYLIST), (200, LIVE)]).await;
        let acct = account(&api);
        for id in ["one", "two", "owner"] {
            remember(&acct, id);
        }
        assert!(lookup(&acct, &api, "one").await.unwrap().is_none());
        assert!(lookup(&acct, &api, "two").await.unwrap().is_none());
        assert_eq!(lookup(&acct, &api, "owner").await.unwrap().as_deref(), Some("chat"));
        let requests = requests.lock().unwrap();
        assert_eq!(requests.iter().filter(|r| r.starts_with("GET /search?")).count(), 1);
    }

    #[tokio::test]
    async fn ordinary_api_quota_errors_propagate_without_falling_back_to_search() {
        let (api, requests) = canned(vec![(403, LIMIT)]).await;
        let acct = account(&api);
        remember(&acct, "owner");
        assert!(lookup(&acct, &api, "owner").await.unwrap_err().quota_exceeded());
        assert_eq!(requests.lock().unwrap().len(), 1);
    }

    #[test]
    fn no_batch_can_exceed_the_video_id_limit() {
        let rows: Vec<_> = (0..75).map(|i| json!({"contentDetails":{"videoId":format!("video{i}")}})).collect();
        assert_eq!(ids(&json!({"items":rows}), "contentDetails").len(), 50);
    }
}
