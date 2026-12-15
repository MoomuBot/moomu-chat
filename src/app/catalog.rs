//! Every emote shown in the composer (picker, Tab, :search and inline pictures)
//! comes from the same destination-specific index. Only typed text crosses a
//! destination change. A dropped room or account cancels its outstanding work.

use super::*;
use crate::backend::PickerStatus;
use crate::platform::Platform;
use crate::ui_events::AccountState;
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

const REFRESH: Duration = Duration::from_secs(600);
const RETRY: Duration = Duration::from_secs(45);

/// Accept the service's visible shortcode or a plain search. Only the search
/// key is relaxed; what gets inserted, sent or recognized inline is exact.
pub(super) fn key(s: &str) -> String {
    s.trim().trim_matches(':').to_lowercase().replace(['-', '_', ' '], "")
}

#[derive(Default)]
pub(super) struct Names {
    pub items: Vec<PickEmote>,
    keys: Vec<String>,
    index: HashMap<String, usize>,
}

impl Names {
    fn new(mut items: Vec<PickEmote>) -> Self {
        // A native code wins a collision, matching the service's own parser.
        items.sort_by_cached_key(|e| (e.code.to_lowercase(), !matches!(e.e.by, "Twitch" | "Kick" | "YouTube")));
        let mut index = HashMap::new();
        items.retain(|e| {
            if e.code.is_empty() || e.code.contains(char::is_whitespace) || e.e.src.is_empty() || index.contains_key(&e.code) {
                return false;
            }
            index.insert(e.code.clone(), index.len());
            true
        });
        let keys = items.iter().map(|e| key(&e.code)).collect();
        Self { items, keys, index }
    }

    pub fn get(&self, code: &str) -> Option<&PickEmote> {
        self.index.get(code).and_then(|i| self.items.get(*i))
    }

    pub fn search<'a>(&'a self, query: &'a str) -> impl Iterator<Item = &'a PickEmote> {
        self.items.iter().zip(&self.keys).filter(move |(_, k)| k.contains(query)).map(|(e, _)| e)
    }

    pub fn best(&self, query: &str, prefix: bool, limit: usize) -> Vec<&PickEmote> {
        let q = key(query);
        if q.is_empty() {
            return vec![];
        }
        let mut hits = self
            .items
            .iter()
            .zip(&self.keys)
            .filter_map(|(e, k)| {
                let pos = k.find(&q)?;
                if prefix && pos > 0 {
                    return None;
                }
                Some(((pos != 0, k.len(), e.e.global), e))
            })
            .collect::<Vec<_>>();
        hits.sort_by_key(|(rank, _)| *rank);
        hits.into_iter().take(limit).map(|(_, e)| e).collect()
    }
}

#[derive(Default)]
struct Source {
    list: Arc<Names>,
    pending: Option<oneshot::Receiver<(Arc<Names>, PickerStatus)>>,
    status: PickerStatus,
    next: Option<Instant>,
    changed: bool,
}

#[derive(Default)]
pub(super) struct Catalog {
    sources: HashMap<Platform, Source>,
    targets: Vec<Platform>,
    pub view: Arc<Names>,
    dirty: bool,
}

impl Catalog {
    pub fn status(&self, p: Platform) -> PickerStatus {
        self.sources.get(&p).map_or(PickerStatus::Ready, |s| s.status)
    }

    pub fn loading(&self) -> bool {
        self.targets.iter().any(|p| self.sources.get(p).is_some_and(|s| s.pending.is_some()))
    }

    pub fn clear(&mut self, platform: Platform) {
        self.sources.remove(&platform);
        self.dirty |= self.targets.contains(&platform);
    }

    /// Several sources can finish during the first fetch. Coalesce those
    /// notifications and take one fresh snapshot after that fetch finishes.
    pub fn changed(&mut self, platform: Platform) {
        if let Some(source) = self.sources.get_mut(&platform) {
            source.changed = true;
        }
    }

    fn receive(&mut self) {
        for (platform, src) in &mut self.sources {
            let Some(pending) = &mut src.pending else { continue };
            match pending.try_recv() {
                Ok((list, status)) => {
                    // A transient network error can't turn an in-use emote
                    // into a blank rectangle. Never keep revoked grants.
                    if status != PickerStatus::Unavailable || src.list.items.is_empty() {
                        src.list = list;
                    }
                    src.status = status;
                }
                Err(oneshot::error::TryRecvError::Empty) => continue,
                Err(oneshot::error::TryRecvError::Closed) => src.status = PickerStatus::Unavailable,
            }
            src.pending = None;
            src.next = Some(Instant::now() + if src.status == PickerStatus::Unavailable { RETRY } else { REFRESH });
            self.dirty |= self.targets.contains(platform);
        }
    }

    /// Publish a new view only when destinations or their sources changed.
    /// A message sent to multiple chats can contain a platform emote only
    /// when all those chats know the exact same code and artwork.
    fn bind(&mut self, targets: &[Platform]) -> bool {
        if !self.dirty && self.targets == targets {
            return false;
        }
        self.dirty = false;
        self.targets.clear();
        self.targets.extend_from_slice(targets);
        self.view = match targets.split_first().and_then(|(p, rest)| Some((&self.sources.get(p)?.list, rest))) {
            None => Arc::default(),
            Some((only, [])) => only.clone(),
            Some((first, rest)) => {
                let items = first
                    .items
                    .iter()
                    .filter(|item| rest.iter().all(|p| self.sources.get(p).and_then(|s| s.list.get(&item.code)).is_some_and(|e| e.e.src == item.e.src)))
                    .cloned()
                    .collect();
                Arc::new(Names::new(items))
            }
        };
        true
    }
}

impl App {
    /// Refresh on readiness, a new permission, an account switch, and while
    /// using the active chat. Inactive rooms never start periodic requests.
    pub(super) fn load_emotes(&mut self, ctx: &egui::Context, room: usize, targets: &[Platform], manual: bool) {
        let Some(r) = self.rooms.get_mut(room) else { return };
        if r.loading || r.login.is_empty() {
            return;
        }
        for &platform in targets {
            let src = r.catalog.sources.entry(platform).or_default();
            if src.pending.is_some() {
                continue;
            }
            if let Some(next) = src.next.filter(|_| !manual && !src.changed) {
                if let Some(delay) = next.checked_duration_since(Instant::now()) {
                    ctx.request_repaint_after(delay);
                    continue;
                }
            }
            let (mut tx, rx) = oneshot::channel();
            src.pending = Some(rx);
            src.changed = false;
            let (b, c, channel) = (self.backend.clone(), ctx.clone(), r.login.clone());
            self.rt.spawn(async move {
                tokio::select! {
                    biased;
                    _ = tx.closed() => {}
                    (items, status) = b.picker_emotes(&channel, platform, manual) => {
                        if tx.send((Arc::new(Names::new(items)), status)).is_ok() {
                            c.request_repaint();
                        }
                    }
                }
            });
        }
    }

    pub(super) fn emote_targets(&self, available: &[Platform], selected: &[Platform]) -> Vec<Platform> {
        if selected
            .iter()
            .all(|p| available.contains(p) && (*p == Platform::Twitch || self.accounts.get(p).is_some_and(|a| matches!(a.state, AccountState::On { .. }))))
        {
            selected.to_vec()
        } else {
            vec![]
        }
    }

    pub(super) fn prepare_emotes(&mut self, ctx: &egui::Context, targets: &[Platform]) {
        let changed = self.room().catalog.targets != targets;
        self.room_mut().catalog.receive();
        self.load_emotes(ctx, self.active, targets, false);
        if self.room_mut().catalog.bind(targets) {
            self.completion = None;
            self.suggest = Default::default();
            self.picker.invalidate(changed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Platform::*;

    fn item(code: &str, by: &'static str, id: &str) -> PickEmote {
        PickEmote { code: code.into(), e: crate::emotes::Emote { by, ..crate::emotes::twitch_emote(id) } }
    }

    fn source(items: Vec<PickEmote>) -> Source {
        Source { list: Arc::new(Names::new(items)), ..Default::default() }
    }

    #[test]
    fn merged_rooms_follow_the_actual_destination_and_drop_a_disconnected_account() {
        let mut catalog = Catalog::default();
        let all = item("Wave", "7TV", "7");
        catalog.sources.insert(Kick, source(vec![all.clone(), item("Hi", "Kick", "1")]));
        catalog.sources.insert(Twitch, source(vec![all, item("Hi", "Twitch", "2"), item("OnlyMe", "Twitch", "3")]));
        assert!(catalog.bind(&[Twitch]));
        assert_eq!(catalog.view.get("Hi").unwrap().e.by, "Twitch");
        assert!(catalog.bind(&[Kick]));
        assert!(catalog.view.get("OnlyMe").is_none());
        assert_eq!(catalog.view.get("Hi").unwrap().e.by, "Kick");
        assert!(catalog.bind(&[Kick, Twitch]));
        assert_eq!(catalog.view.items.len(), 1);
        assert!(catalog.view.get("Wave").is_some());
        catalog.clear(Twitch);
        assert!(catalog.bind(&[Kick, Twitch]));
        assert!(catalog.view.items.is_empty());
    }

    #[test]
    fn search_is_flexible_while_what_we_send_remains_exact() {
        let code = ":face-red-droopy-eyes:";
        let list = Names::new(vec![item(code, "YouTube", "a"), item("Hello", "7TV", "b"), item("Hello", "Kick", "c")]);
        for query in ["face-red", ":Face_RED", "facered", "face red", code] {
            assert_eq!(list.best(query, true, 10)[0].code, code);
        }
        assert_eq!(list.best("droopy", false, 1)[0].code, code);
        assert!(list.best("droopy", true, 1).is_empty());
        assert!(list.get("facereddroopyeyes").is_none());
        assert_eq!(list.items.len(), 2);
        assert_eq!(list.get("Hello").unwrap().e.by, "Kick");
    }

    #[test]
    fn outstanding_fetches_cannot_write_to_a_reconnected_account() {
        let mut catalog = Catalog::default();
        let (tx, rx) = oneshot::channel();
        catalog.sources.entry(Kick).or_default().pending = Some(rx);
        catalog.clear(Kick);
        catalog.sources.insert(Kick, source(vec![item("New", "Kick", "2")]));
        assert!(tx.send((Arc::default(), PickerStatus::Ready)).is_err());
        catalog.receive();
        catalog.bind(&[Kick]);
        assert!(catalog.view.get("New").is_some());
    }
}
