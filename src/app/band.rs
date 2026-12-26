//! The live band above chat: hype train, prediction, poll, the pinned message and Shared Chat,
//! in one panel that takes at most 48% of the window and scrolls inside.

use super::widgets::{self, Tone};
use super::*;
use crate::live::{Contributor, HypeTrain, Live, Participant, Poll, Prediction};

/// Hype train, poll, prediction, Shared Chat and the pinned message.
#[derive(Default)]
pub struct LiveState {
    /// Each with the time (ms since 1970) it stops showing.
    pub train: Option<(HypeTrain, u64)>,
    pub poll: Option<(Poll, u64)>,
    pub youtube_poll: Option<(Poll, bool, u64)>,
    pub prediction: Option<(Prediction, u64)>,
    pub shared: Vec<Participant>,
    pub pin: Option<Pin>,
    pub twitch_pin: Option<crate::live::TwitchPin>,
    pub kick_gifts: Vec<crate::live::KickGift>,
    pub dismissed: HashSet<String>,
    /// Folded by hand, and items the person folded or opened by hand.
    pub collapsed: HashSet<String>,
    pub touched: HashSet<String>,
}

pub struct Pin {
    pub id: String,
    pub login: String,
    pub by: String,
    pub name: String,
    pub color: Color32,
    pub text: String,
    /// Ms since 1970 when it comes down by itself; None stays until unpinned.
    pub until: Option<u64>,
}

pub fn wall_ms() -> u64 {
    chrono::Utc::now().timestamp_millis().max(0) as u64
}

/// "4:05" for time left; "0:00" once it has passed.
pub fn left(until_ms: u64, now_ms: u64) -> String {
    let s = until_ms.saturating_sub(now_ms).div_ceil(1000);
    format!("{}:{:02}", s / 60, s % 60)
}

/// 12345 as "12,345".
fn n(v: u64) -> String {
    crate::lines::thousands(v)
}

fn plural(v: u64, one: &str, many: &str) -> String {
    format!("{} {}", n(v), if v == 1 { one } else { many })
}

pub fn join_names(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [a] => a.to_string(),
        [a, b] => format!("{a} and {b}"),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

fn pct(part: u64, total: u64) -> u32 {
    if total == 0 {
        0
    } else {
        ((part as f64 / total as f64) * 100.0).round() as u32
    }
}

/// Shapes for one item, relative to its top left, and where its keys are.
struct Built {
    height: f32,
    shapes: Vec<egui::Shape>,
    /// The kind line and title, which fold the item when it has a body.
    head: Rect,
    x_key: Rect,
    unpin: Option<Rect>,
}

/// One item in the band, before layout.
struct Item {
    key: String,
    icon: &'static str,
    hue: Option<Hue>,
    kind: String,
    title: Option<String>,
    /// Instead of a title: a message, laid out (the pin).
    message: Option<LayoutJob>,
    time_left: Option<String>,
    dismiss: &'static str,
    body: Vec<Block>,
    summary: String,
}

enum Block {
    /// Label and value on one row, then a bar.
    Bar {
        label: String,
        bold: bool,
        check: bool,
        value: String,
        count: Option<String>,
        detail: Option<String>,
        frac: f32,
        fill: Color32,
    },
    /// Two columns of a small label over a value.
    Columns(Vec<(String, LayoutJob)>),
    OptionLabel(String),
    Unpin,
    Note(String),
}

fn results(po: &Poll, now: u64, youtube: bool, hidden: bool) -> Item {
    let total: u64 = po.choices.iter().map(|x| x.votes).fold(0, u64::saturating_add);
    let best = po.choices.iter().map(|x| x.votes).max().unwrap_or(0);
    let tied = best > 0 && po.choices.iter().filter(|x| x.votes == best).count() > 1;
    let votes = plural(total, "vote", "votes");
    let (kind, time) = if po.terminated {
        ("Poll stopped", None)
    } else if po.ended {
        (if tied { "Poll tied" } else { "Poll ended" }, None)
    } else if po.ends_ms > 0 && po.ends_ms <= now {
        ("Voting closed", None)
    } else {
        ("Poll", (po.ends_ms > 0).then(|| left(po.ends_ms, now)))
    };
    let body = po
        .choices
        .iter()
        .map(|ch| {
            if hidden {
                return Block::OptionLabel(ch.title.clone());
            }
            let leader = best > 0 && ch.votes == best && !po.terminated;
            Block::Bar {
                label: ch.title.clone(),
                bold: leader,
                check: leader && po.ended && !tied,
                count: Some(n(ch.votes)),
                detail: None,
                value: format!("{}%", pct(ch.votes, total)),
                frac: ch.votes as f32 / total.max(1) as f32,
                fill: result_ink(leader, po.terminated),
            }
        })
        .collect();
    Item {
        key: format!("{}:{}", if youtube { "ytpoll" } else { "poll" }, po.id),
        icon: if youtube { "p-yt" } else { "p-twitch" },
        hue: Some(if youtube { Hue::YouTube } else { Hue::Twitch }),
        kind: if hidden && po.ended { "Poll ended".into() } else { kind.into() },
        title: Some(po.title.clone()),
        message: None,
        time_left: time,
        dismiss: "Hide poll",
        body,
        summary: if hidden { "Votes hidden".into() } else { votes },
    }
}

fn result_ink(highlight: bool, inactive: bool) -> Color32 {
    if inactive {
        p().edge
    } else if highlight {
        mix(theme::accent(), theme::accent_text(), 0.45)
    } else {
        mix(p().edge, theme::accent_text(), 0.3)
    }
}

fn predictions(pr: &Prediction, now: u64) -> Item {
    let locked = pr.locked || (pr.locks_ms > 0 && pr.locks_ms <= now);
    let kind = if pr.canceled {
        "Prediction canceled"
    } else if pr.ended || pr.winner.is_some() {
        "Prediction ended"
    } else if locked {
        "Prediction locked"
    } else {
        "Prediction"
    };
    let total: u64 = pr.outcomes.iter().map(|o| o.points).fold(0, u64::saturating_add);
    let users: u64 = pr.outcomes.iter().map(|o| o.users).fold(0, u64::saturating_add);
    let body = pr
        .outcomes
        .iter()
        .map(|o| {
            let won = !pr.canceled && pr.winner.as_deref() == Some(o.id.as_str());
            let inactive = pr.canceled || pr.winner.is_some() && !won;
            let mut detail = format!("{}    {} ", plural(o.points, "point", "points"), plural(o.users, "person", "people"));
            if o.points > 0 && !inactive {
                detail.push_str(&format!("   {:.2}× return", total as f64 / o.points as f64));
            }
            Block::Bar {
                label: o.title.clone(),
                bold: won,
                check: won,
                count: None,
                detail: Some(detail),
                value: format!("{}%", pct(o.points, total)),
                frac: o.points as f32 / total.max(1) as f32,
                fill: result_ink(won || o.blue, inactive),
            }
        })
        .collect();
    Item {
        key: format!("pred:{}", pr.id),
        icon: "trend",
        hue: Some(Hue::Accent),
        kind: kind.into(),
        title: Some(pr.title.clone()),
        message: None,
        time_left: (!locked && !pr.ended && !pr.canceled && pr.winner.is_none() && pr.locks_ms > 0).then(|| left(pr.locks_ms, now)),
        dismiss: "Hide prediction",
        body,
        summary: if pr.canceled { "Points refunded".into() } else { format!("{}    {}", plural(total, "point", "points"), plural(users, "person", "people")) },
    }
}

fn job(parts: &[(&str, egui::FontId, Color32)]) -> LayoutJob {
    let mut j = LayoutJob::default();
    for (t, f, c) in parts {
        j.append(t, 0.0, TextFormat { font_id: f.clone(), color: *c, ..Default::default() });
    }
    j
}

fn top_value(top: &[Contributor], kind: &str) -> LayoutJob {
    let c = p();
    match top.iter().find(|x| x.kind == kind) {
        Some(x) => {
            let amount = if kind == "bits" { plural(x.total, "bit", "bits") } else { plural((x.total / 500).max(1), "gift", "gifts") };
            job(&[(&x.name, text_m(14.0), c.ink), (" ", theme::text(14.0), c.ink), (&amount, theme::text(14.0), c.ink)])
        }
        None => job(&[("No one yet", theme::text(14.0), c.muted)]),
    }
}

impl App {
    pub(super) fn live_event(&mut self, i: usize, l: Live) {
        let now = wall_ms();
        let me = self.me.as_ref().map(|m| m.user_id.clone()).unwrap_or_default();
        let Some(room) = self.rooms.get_mut(i) else { return };
        match l {
            Live::Train(t) => {
                let until = if t.ended { now + 30_000 } else { t.expires_ms.max(now).saturating_add(10_000) };
                room.live.train = Some((t, until));
            }
            Live::Poll(p) => {
                let until = if p.ended {
                    now + 30_000
                } else if p.ends_ms > 0 {
                    p.ends_ms.saturating_add(60_000)
                } else {
                    u64::MAX
                };
                room.live.poll = Some((p, until));
            }
            Live::KickGift(gift) => {
                room.live.kick_gifts.retain(|g| g.until > now);
                if gift.until > now && !room.live.kick_gifts.contains(&gift) {
                    room.live.kick_gifts.push(gift);
                }
            }
            Live::TwitchPin(pin) => {
                if room.live.twitch_pin.as_ref().map(|p| &p.id) != pin.as_ref().map(|p| &p.id) {
                    room.live.dismissed.retain(|k| !k.starts_with("twitch-pin:"));
                    room.live.collapsed.retain(|k| !k.starts_with("twitch-pin:"));
                    room.live.touched.retain(|k| !k.starts_with("twitch-pin:"));
                }
                room.live.twitch_pin = pin.filter(|p| !room.removed.contains(&p.id));
            }
            Live::YoutubePoll(poll, hidden) => {
                room.live.youtube_poll = poll.map(|p| {
                    let until = if p.ended { now + 30_000 } else { u64::MAX };
                    (p, hidden, until)
                });
            }
            Live::Prediction(p) => {
                let until = if p.ended { now + 60_000 } else { u64::MAX };
                room.live.prediction = Some((p, until));
            }
            Live::Shared(people) => {
                room.live.shared = people.into_iter().filter(|p| p.id != me).collect();
            }
        }
    }

    fn band_items(&mut self, now: u64, show_twitch_polls: bool) -> (Vec<Item>, bool) {
        let c = p();
        let can_unpin = self.room().moderator;
        let l = &mut self.room_mut().live;
        if l.train.as_ref().is_some_and(|t| now > t.1) {
            l.train = None;
        }
        if l.poll.as_ref().is_some_and(|t| now > t.1) {
            l.poll = None;
        }
        if l.youtube_poll.as_ref().is_some_and(|t| now > t.2) {
            l.youtube_poll = None;
        }
        if l.prediction.as_ref().is_some_and(|t| now > t.1) {
            l.prediction = None;
        }
        if l.pin.as_ref().is_some_and(|p| p.until.is_some_and(|u| now > u)) {
            l.pin = None;
        }
        let mut items = Vec::new();
        let mut timed = false;
        if let Some((t, _)) = &l.train {
            timed = true;
            let kind = t.kind.title(!t.shared_with.is_empty()).to_string();
            let mut body = Vec::new();
            let (title, summary, time_left);
            if t.ended {
                title = format!("Ended at level {}", t.level);
                summary = String::new();
                time_left = None;
                if t.cooldown_ms > now {
                    let mins = (t.cooldown_ms - now).div_ceil(60_000);
                    body.push(Block::Note(format!("The next one can start in {}.", plural(mins, "minute", "minutes"))));
                }
            } else {
                let frac = if t.goal > 0 { (t.progress as f32 / t.goal as f32).clamp(0.0, 1.0) } else { 0.0 };
                let p100 = pct(t.progress, t.goal);
                title = format!("Level {}", t.level);
                summary = String::new();
                time_left = (t.expires_ms > now).then(|| left(t.expires_ms, now));
                body.push(Block::Bar {
                    label: format!("{} of {} to level {}", n(t.progress), n(t.goal), t.level + 1),
                    bold: false,
                    check: false,
                    count: None,
                    detail: None,
                    value: format!("{p100}%"),
                    frac,
                    fill: Hue::Accent.text(),
                });
                body.push(Block::Columns(vec![("Top bits".into(), top_value(&t.top, "bits")), ("Top gifts".into(), top_value(&t.top, "subscription"))]));
                if t.record.is_some_and(|r| t.level > r) {
                    body.push(Block::Note("A new record for this channel.".into()));
                }
            }
            if !t.shared_with.is_empty() {
                let names: Vec<&str> = t.shared_with.iter().map(String::as_str).collect();
                body.push(Block::Note(format!("Shared with {}.", join_names(&names))));
            }
            items.push(Item {
                key: format!("train:{}", t.id),
                icon: "hype",
                hue: Some(Hue::Accent),
                kind,
                title: Some(title),
                message: None,
                time_left,
                dismiss: "Hide",
                body,
                summary,
            });
        }
        if let Some((pr, until)) = &l.prediction {
            let item = predictions(pr, now);
            timed |= *until != u64::MAX || item.time_left.is_some();
            items.push(item);
        }
        // Continue receiving and expiring hidden polls so opting in needs no reconnect.
        if let Some((po, until)) = l.poll.as_ref().filter(|_| show_twitch_polls) {
            timed |= *until != u64::MAX;
            items.push(results(po, now, false, false));
        }
        if let Some((po, hidden, until)) = &l.youtube_poll {
            timed |= *until != u64::MAX;
            items.push(results(po, now, true, *hidden));
        }
        l.kick_gifts.retain(|g| g.until > now);
        for gift in l.kick_gifts.iter().rev() {
            timed = true;
            let mut message = job(&[(&gift.name, text_sb(14.0), c.ink)]);
            if !gift.text.trim().is_empty() {
                message.append(": ", 0.0, fmt(theme::text(14.0), c.muted));
                message.append(&gift.text, 0.0, fmt(theme::text(14.0), c.ink2));
            }
            items.push(Item {
                key: format!("kick-gift:{}:{}:{}", gift.until, gift.name, gift.amount),
                icon: "p-kick",
                hue: Some(Hue::Kick),
                kind: "Gift pin".into(),
                title: None,
                message: Some(message),
                time_left: Some(left(gift.until, now)),
                dismiss: "Hide gift here",
                body: Vec::new(),
                summary: plural(gift.amount, "Kick", "Kicks"),
            });
        }
        if l.twitch_pin.as_ref().is_some_and(|pin| pin.until.is_some_and(|until| now >= until)) {
            l.twitch_pin = None;
        }
        if let Some(pin) = &l.twitch_pin {
            let message = job(&[(&pin.name, text_sb(14.0), c.ink), (": ", theme::text(14.0), c.muted), (&pin.text, theme::text(14.0), c.ink2)]);
            timed |= pin.until.is_some();
            items.push(Item {
                key: format!("twitch-pin:{}", pin.id),
                icon: "p-twitch",
                hue: Some(Hue::Twitch),
                kind: if pin.by.is_empty() { "Pinned on Twitch".into() } else { format!("Pinned by {}", pin.by) },
                title: None,
                message: Some(message),
                time_left: pin.until.map(|u| left(u, now)),
                dismiss: "Hide here only",
                body: if can_unpin { vec![Block::Unpin] } else { Vec::new() },
                summary: String::new(),
            });
        }
        if let Some(pin) = &l.pin {
            let mut m = job(&[(&pin.name, text_sb(14.0), theme::readable(pin.color)), (": ", theme::text(14.0), c.ink), (&pin.text, theme::text(14.0), c.ink)]);
            m.wrap.max_rows = 4;
            let time_left = pin.until.map(|u| left(u, now));
            timed |= pin.until.is_some();
            items.push(Item {
                key: "pin".into(),
                icon: "pin",
                hue: None,
                kind: format!("Local pin by {}", pin.by),
                title: None,
                message: Some(m),
                time_left,
                dismiss: "Remove local pin",
                body: Vec::new(),
                summary: String::new(),
            });
        }
        if !l.shared.is_empty() {
            let names: Vec<&str> = l.shared.iter().map(|p| p.name.as_str()).collect();
            items.push(Item {
                key: "shared".into(),
                icon: "users",
                hue: None,
                kind: "Shared Chat".into(),
                title: Some(format!("With {}", join_names(&names))),
                message: None,
                time_left: None,
                dismiss: "Hide",
                body: Vec::new(),
                summary: String::new(),
            });
        }
        let dismissed = &self.room().live.dismissed;
        (items.into_iter().filter(|i| !dismissed.contains(&i.key)).collect(), timed)
    }

    /// The whole header toggles. Trailing controls never take space from the question.
    fn build_item(painter: &egui::Painter, it: &Item, width: f32, folded: bool) -> Built {
        let c = p();
        let mut unpin = None;
        let mut shapes = Vec::with_capacity(10 + 5 * it.body.len());
        let (l, r) = (PAD_X, width - PAD_X);
        let w = (r - l).max(1.0);
        let cy = 19.0;
        let foldable = !it.body.is_empty() || it.message.is_some();
        let x_key = Rect::from_center_size(pos2(width - 23.0, cy), vec2(28.0, 28.0));
        let mut right = x_key.left();
        if foldable {
            shapes.push(icon_shape(painter, if folded { "caret" } else { "up" }, pos2(right - 14.0, cy), 15.0, c.muted));
            right -= 30.0;
        }
        if let Some(t) = &it.time_left {
            let g = painter.layout_no_wrap(t.clone(), mono_m(12.0), c.ink2);
            right -= g.size().x;
            shapes.push(egui::Shape::galley(pos2(right, cy - g.size().y / 2.0), g, c.ink2));
            shapes.push(icon_shape(painter, "clock", pos2(right - 12.0, cy), 14.0, c.muted));
            right -= 28.0;
        }
        let hue = it.hue.map_or(c.ink2, |h| h.text());
        let label_ink = if matches!(it.hue, Some(Hue::YouTube | Hue::Twitch | Hue::Kick)) { c.ink2 } else { hue };
        shapes.push(icon_shape(painter, it.icon, pos2(l + 7.5, cy), 15.0, hue));
        let tx = l + 22.0;
        let mut extra_line = false;
        if folded {
            let title = it.title.as_deref().or_else(|| it.message.as_ref().map(|m| m.text.as_str())).unwrap_or(&it.kind);
            let g = widgets::one_line(painter, title, text_sb(13.0), c.ink, right - tx);
            shapes.push(egui::Shape::galley(pos2(tx, cy - g.size().y / 2.0), g, c.ink));
        } else {
            let kind = widgets::one_line(painter, it.kind.clone(), text_sb(12.0), label_ink, right - tx);
            let sx = tx + kind.size().x + 12.0;
            shapes.push(egui::Shape::galley(pos2(tx, cy - kind.size().y / 2.0), kind, label_ink));
            if !it.summary.is_empty() {
                let meta = painter.layout_no_wrap(it.summary.clone(), theme::text(12.0), c.muted);
                extra_line = sx + meta.size().x > right;
                if !extra_line {
                    shapes.push(egui::Shape::galley(pos2(sx, cy - meta.size().y / 2.0), meta, c.muted));
                }
            }
        }
        let mut y = cy * 2.0;
        if folded {
            return Built { height: y, shapes, head: Rect::from_min_max(Pos2::ZERO, pos2(x_key.left(), y)), x_key, unpin };
        }
        if let Some(m) = &it.message {
            let mut m = m.clone();
            m.wrap.max_width = w;
            let g = painter.layout_job(m);
            shapes.push(egui::Shape::galley(pos2(l, y), g.clone(), c.ink));
            y += g.size().y;
        } else if let Some(t) = &it.title {
            let g = widgets::wrapped(painter, t.clone(), text_sb(15.0), c.ink, w, 5);
            shapes.push(egui::Shape::galley(pos2(l, y - 1.0), g.clone(), c.ink));
            y += g.size().y + 2.0;
        }
        let head = Rect::from_min_max(Pos2::ZERO, pos2(x_key.left(), y));
        for block in &it.body {
            y += 9.0;
            match block {
                Block::Bar { label, bold, check, count, detail, value, frac, fill } => {
                    let v = painter.layout_no_wrap(value.clone(), text_sb(13.0), if *bold { theme::accent_text() } else { c.ink2 });
                    let vx = r - v.size().x;
                    let mut limit = vx;
                    if let Some(raw) = count {
                        let raw = painter.layout_no_wrap(raw.clone(), theme::text(12.0), c.muted);
                        limit = r - 48.0 - raw.size().x;
                        shapes.push(egui::Shape::galley(pos2(limit, y + 8.0 - raw.size().y / 2.0), raw, c.muted));
                    }
                    shapes.push(egui::Shape::galley(pos2(vx, y + 8.0 - v.size().y / 2.0), v, c.ink));
                    let mut lx = l;
                    if *check {
                        shapes.push(icon_shape(painter, "check", pos2(l + 7.0, y + 8.0), 14.0, theme::accent_text()));
                        lx += 18.0;
                    }
                    let font = if *bold { text_sb(13.0) } else { text_m(13.0) };
                    let name = widgets::wrapped(painter, label.clone(), font, c.ink, limit - 10.0 - lx, 5);
                    shapes.push(egui::Shape::galley(pos2(lx, y), name.clone(), c.ink));
                    y += name.size().y.max(16.0) + 5.0;
                    bar(&mut shapes, Rect::from_min_size(pos2(l, y), vec2(w, 4.0)), *frac, *fill);
                    y += 4.0;
                    if let Some(detail) = detail {
                        let g = widgets::wrapped(painter, detail, theme::text(12.0), c.muted, w, 2);
                        shapes.push(egui::Shape::galley(pos2(l, y + 4.0), g.clone(), c.muted));
                        y += g.size().y + 4.0;
                    }
                }
                Block::Columns(cols) => {
                    let col_w = (w - 16.0) / cols.len().max(1) as f32;
                    let mut height: f32 = 0.0;
                    for (i, (label, value)) in cols.iter().enumerate() {
                        let x = l + i as f32 * (col_w + 16.0);
                        let g = painter.layout_no_wrap(label.clone(), theme::text(12.0), c.muted);
                        let top = g.size().y + 2.0;
                        shapes.push(egui::Shape::galley(pos2(x, y), g, c.muted));
                        let mut v = value.clone();
                        v.wrap.max_width = col_w;
                        v.wrap.max_rows = 2;
                        let g = painter.layout_job(v);
                        height = height.max(top + g.size().y);
                        shapes.push(egui::Shape::galley(pos2(x, y + top), g, c.ink));
                    }
                    y += height;
                }
                Block::Unpin => {
                    unpin = Some(Rect::from_min_size(pos2(l, y), vec2(142.0, 30.0)));
                    y += 30.0;
                }
                Block::OptionLabel(t) => {
                    let g = widgets::wrapped(painter, t, text_m(13.0), c.ink2, w, 5);
                    shapes.push(egui::Shape::galley(pos2(l, y), g.clone(), c.ink2));
                    y += g.size().y;
                }
                Block::Note(t) => {
                    let g = widgets::wrapped(painter, t, theme::text(13.0), c.ink2, w, 3);
                    shapes.push(egui::Shape::galley(pos2(l, y), g.clone(), c.ink2));
                    y += g.size().y;
                }
            }
        }
        if extra_line {
            let g = widgets::wrapped(painter, &it.summary, theme::text(12.0), c.muted, w, 2);
            shapes.push(egui::Shape::galley(pos2(l, y + 8.0), g.clone(), c.muted));
            y += g.size().y + 8.0;
        }
        Built { height: y + 14.0, shapes, head, x_key, unpin }
    }

    /// Draws the band and returns the height it takes.
    pub(super) fn band(&mut self, ui: &mut egui::Ui, rect: Rect) -> f32 {
        let now = wall_ms();
        let (items, timed) = self.band_items(now, crate::settings::get().show_twitch_polls);
        if items.is_empty() {
            return 0.0;
        }
        if timed {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(1000 - now % 1000 + 5));
        }
        let c = p();
        let width = rect.width();
        let painter = ui.painter().clone();
        // Fold items nobody opened by hand, from the top, until the band fits in 48%.
        let budget = (rect.height() * 0.48).max(KEY + 16.0);
        let mut folded: Vec<bool> = items.iter().map(|i| self.room().live.collapsed.contains(&i.key)).collect();
        let mut built: Vec<Built> = items.iter().zip(&folded).map(|(i, f)| Self::build_item(&painter, i, width, *f)).collect();
        let total = |b: &[Built]| b.iter().map(|x| x.height).sum::<f32>();
        for i in 0..items.len() {
            if total(&built) <= budget {
                break;
            }
            let foldable = !items[i].body.is_empty() || items[i].message.is_some();
            if !folded[i] && foldable && !self.room().live.touched.contains(&items[i].key) {
                folded[i] = true;
                built[i] = Self::build_item(&painter, &items[i], width, true);
            }
        }
        let content_h = total(&built);
        let h = content_h.min(budget);
        let band = Rect::from_min_size(rect.min, vec2(width, h));
        painter.rect_filled(band, 0.0, c.panel);
        let mut toggle: Option<String> = None;
        let mut dismiss: Option<String> = None;
        let mut unpin_twitch = false;
        ui.scope_builder(UiBuilder::new().max_rect(band), |ui| {
            ui.set_clip_rect(band);
            egui::ScrollArea::vertical().id_salt("band").max_height(h).auto_shrink([false, false]).show(ui, |ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing.y = 0.0;
                for (i, (it, b)) in items.iter().zip(&built).enumerate() {
                    let (r, _) = ui.allocate_exact_size(vec2(width, b.height), Sense::hover());
                    let off = r.min.to_vec2();
                    if i > 0 {
                        ui.painter().hline(r.x_range(), r.top(), Stroke::new(1.0, c.line));
                    }
                    ui.painter().extend(b.shapes.iter().cloned().map(|mut s| {
                        s.translate(off);
                        s
                    }));
                    if let Some(button) = b.unpin {
                        unpin_twitch |= widgets::small_key_with(
                            ui,
                            button.translate(off),
                            Id::unique(("unpin-twitch", &it.key)),
                            "Unpin on Twitch",
                            Some("pin"),
                            Tone::Plain,
                            true,
                        )
                        .clicked();
                    }
                    let foldable = !it.body.is_empty() || it.message.is_some();
                    if foldable {
                        let hid = Id::unique(("band-head", &it.key));
                        let hr = ui.interact(b.head.translate(off), hid, Sense::click());
                        if hr.hovered() || hr.has_focus() {
                            ui.painter().rect_filled(b.head.translate(off), R_SM, c.ink.gamma_multiply(0.035));
                            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                        }
                        widgets::tip(ui.ctx(), &hr, if folded[i] { it.title.as_deref().unwrap_or("Expand") } else { "Collapse" });
                        if hr.clicked() {
                            toggle = Some(it.key.clone());
                        }
                    }
                    if widgets::icon_key(ui, b.x_key.translate(off), Id::unique(("band-x", &it.key)), "x", 15.0, it.dismiss, Tone::Quiet).clicked() {
                        dismiss = Some(it.key.clone());
                    }
                }
            });
        });
        // A hairline where the band meets chat, so a band that scrolls never runs into the rows.
        painter.hline(band.x_range(), band.bottom() - 0.5, Stroke::new(1.0, c.line));
        if unpin_twitch {
            if let Some(pin) = &self.room().live.twitch_pin {
                let (b, ch, id) = (self.backend.clone(), self.room().login.clone(), pin.id.clone());
                self.act(async move { b.moderate(&ch, "unpin", String::new(), Some(id), None).await });
            }
        }
        if let Some(k) = toggle {
            self.room_mut().live.touched.insert(k.clone());
            let now_folded = items.iter().position(|i| i.key == k).is_some_and(|i| folded[i]);
            if now_folded {
                self.room_mut().live.collapsed.remove(&k);
            } else {
                self.room_mut().live.collapsed.insert(k);
            }
        }
        if let Some(k) = dismiss {
            if k == "pin" {
                self.room_mut().live.pin = None;
            } else {
                self.room_mut().live.dismissed.insert(k);
            }
        }
        h
    }
}

/// Independent linear rails share an origin. Empty outcomes stay empty.
fn bar(shapes: &mut Vec<egui::Shape>, track: Rect, frac: f32, fill: Color32) {
    shapes.push(egui::Shape::rect_filled(track, 2.0, p().barh));
    if frac > 0.0 {
        let active = Rect::from_min_size(track.min, vec2(track.width() * frac.min(1.0), track.height()));
        shapes.push(egui::Shape::rect_filled(active, 2.0, fill));
    }
}

/// An icon as a shape, so it can be laid out before it is drawn.
fn icon_shape(painter: &egui::Painter, name: &str, center: Pos2, size: f32, color: Color32) -> egui::Shape {
    match icons::texture(painter.ctx(), name, vec2(size, size)) {
        Some(tex) => {
            egui::Shape::image(tex.id(), icons::pixel_rect(painter, center, vec2(size, size)), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), color)
        }
        None => egui::Shape::Noop,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::{Choice, Outcome};

    fn poll() -> Poll {
        Poll {
            id: "1".into(),
            title: "Which route should we take through the mountains?".into(),
            choices: vec![Choice { title: "By train through the valley".into(), votes: 42 }, Choice { title: "Walk up to the lookout".into(), votes: 42 }],
            ends_ms: 100_000,
            ended: false,
            terminated: false,
        }
    }

    #[test]
    fn twitch_poll_visibility_preserves_current_events_and_other_sources() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let cc = eframe::CreationContext::_new_kittest(egui::Context::default());
        let mut app = App::new(&cc, rt.handle().clone());
        app.rooms.push(Room::new("maple".into()));
        app.live_event(0, Live::Poll(poll()));
        let (items, timed) = app.band_items(500, false);
        assert!(items.is_empty() && !timed);
        app.live_event(0, Live::YoutubePoll(Some(poll()), true));
        app.live_event(
            0,
            Live::Prediction(Prediction {
                id: "p".into(),
                title: "Next round".into(),
                outcomes: vec![],
                locks_ms: 7000,
                locked: false,
                ended: false,
                canceled: false,
                winner: None,
            }),
        );
        let keys = |app: &mut App, now, show| app.band_items(now, show).0.into_iter().map(|item| item.key).collect::<Vec<_>>();
        assert_eq!(keys(&mut app, 500, false), ["pred:p", "ytpoll:1"]);
        assert_eq!(keys(&mut app, 500, true), ["pred:p", "poll:1", "ytpoll:1"]);
        assert_eq!(keys(&mut app, 500, false), ["pred:p", "ytpoll:1"]);
        assert_eq!(keys(&mut app, 161_000, true), ["pred:p", "ytpoll:1"]);
    }

    #[test]
    fn no_winner_on_tied_stopped_or_empty_polls() {
        let mut sample = poll();
        assert_eq!(results(&sample, 101_000, false, false).kind, "Voting closed");
        sample.ended = true;
        let result = results(&sample, 101_000, false, false);
        assert_eq!(result.kind, "Poll tied");
        assert!(result.body.iter().all(|b| matches!(b, Block::Bar { check: false, .. })));
        sample.choices[0].votes = 100;
        assert!(matches!(results(&sample, 0, false, false).body[0], Block::Bar { check: true, .. }));
        sample.terminated = true;
        assert!(matches!(results(&sample, 0, false, false).body[0], Block::Bar { check: false, .. }));
        sample.terminated = false;
        for choice in &mut sample.choices {
            choice.votes = 0;
        }
        assert!(results(&sample, 0, false, false).body.iter().all(|b| matches!(b,Block::Bar{check:false,frac,..} if *frac==0.0)));
    }

    #[test]
    fn hidden_youtube_tally_never_invents_results_or_a_timer() {
        let source = poll();
        let twitch = results(&source, 0, false, false);
        let sample = Poll { ends_ms: 0, ..source };
        let yt = results(&sample, 0, true, true);
        assert_ne!(yt.key, twitch.key);
        assert!(yt.time_left.is_none());
        assert!(yt.body.iter().all(|b| matches!(b, Block::OptionLabel(_))));
        assert_eq!(yt.summary, "Votes hidden");
    }

    #[test]
    fn predictions_use_actual_stakes_and_stop_the_clock_when_locked() {
        let sample = Prediction {
            id: "p".into(),
            title: "Next round".into(),
            outcomes: vec![
                Outcome { id: "a".into(), title: "Win".into(), blue: true, points: 0, users: 0, top: None },
                Outcome { id: "b".into(), title: "Lose".into(), blue: false, points: 0, users: 0, top: None },
            ],
            locks_ms: 7000,
            locked: false,
            ended: false,
            canceled: false,
            winner: None,
        };
        let item = predictions(&sample, 500);
        assert_eq!(item.time_left.as_deref(), Some("0:07"));
        assert!(item.body.iter().all(|b| matches!(b,Block::Bar {frac,detail: Some(text),..} if *frac==0.0 && !text.contains("return"))));
        let locked = predictions(&sample, 7000);
        assert!(locked.time_left.is_none());
        assert_eq!(locked.kind, "Prediction locked");
    }

    #[test]
    fn folded_header_and_continuous_rails_fit_on_small_windows() {
        let mut shapes = Vec::new();
        bar(&mut shapes, Rect::from_min_size(Pos2::ZERO, vec2(200.0, 4.0)), 0.375, Color32::WHITE);
        assert_eq!(shapes.len(), 2);
        assert!(matches!(&shapes[1],egui::Shape::Rect(r) if r.rect.width()==75.0));
        let sample = results(&poll(), 0, false, false);
        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        let mut output = ctx.run_ui(Default::default(), |ui| {
            for width in [300.0, 420.0, 820.0] {
                let folded = App::build_item(ui.painter(), &sample, width, true);
                assert_eq!(folded.height, 38.0);
                assert!(folded.head.right() <= folded.x_key.left());
                let expanded = App::build_item(ui.painter(), &sample, width, false);
                assert!(expanded.height > folded.height);
                for shape in expanded.shapes {
                    assert!(shape.visual_bounding_rect().right() <= width);
                }
            }
        });
        output.textures_delta.clear();
    }
}
