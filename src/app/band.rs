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
    pub prediction: Option<(Prediction, u64)>,
    pub shared: Vec<Participant>,
    pub pin: Option<Pin>,
    pub dismissed: HashSet<String>,
    /// Folded by hand, and items the person folded or opened by hand.
    pub collapsed: HashSet<String>,
    pub touched: HashSet<String>,
}

pub struct Pin {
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
        frac: f32,
        fill: Color32,
    },
    /// The prediction's split bar and its two columns.
    Split {
        sides: [Side; 2],
    },
    /// Two columns of a small label over a value.
    Columns(Vec<(String, LayoutJob)>),
    Note(String),
}

struct Side {
    name: String,
    won: bool,
    frac: f32,
    hue: Hue,
    grey: bool,
    points: u64,
    ret: String,
    people: u64,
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
                let until = if t.ended { now + 30_000 } else { t.expires_ms.max(now) + 10_000 };
                room.live.train = Some((t, until));
            }
            Live::Poll(p) => {
                let until = if p.ended {
                    now + 30_000
                } else if p.ends_ms > 0 {
                    p.ends_ms + 60_000
                } else {
                    u64::MAX
                };
                room.live.poll = Some((p, until));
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

    fn band_items(&mut self, now: u64) -> (Vec<Item>, bool) {
        let c = p();
        let l = &mut self.room_mut().live;
        if l.train.as_ref().is_some_and(|t| now > t.1) {
            l.train = None;
        }
        if l.poll.as_ref().is_some_and(|t| now > t.1) {
            l.poll = None;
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
            timed |= !t.ended;
            let kind = t.kind.title(!t.shared_with.is_empty()).to_string();
            let mut body = Vec::new();
            let (title, summary, time_left);
            if t.ended {
                title = format!("Ended at level {}", t.level);
                summary = title.clone();
                time_left = None;
                if t.cooldown_ms > now {
                    let mins = (t.cooldown_ms - now).div_ceil(60_000);
                    body.push(Block::Note(format!("The next one can start in {}.", plural(mins, "minute", "minutes"))));
                }
            } else {
                let frac = if t.goal > 0 { (t.progress as f32 / t.goal as f32).clamp(0.0, 1.0) } else { 0.0 };
                let p100 = pct(t.progress, t.goal);
                title = format!("Level {}", t.level);
                summary = format!("Level {}, {p100}% of the way to {}", t.level, t.level + 1);
                time_left = Some(left(t.expires_ms, now));
                body.push(Block::Bar {
                    label: format!("{} of {} to level {}", n(t.progress), n(t.goal), t.level + 1),
                    bold: false,
                    check: false,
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
        if let Some((pr, _)) = &l.prediction {
            timed |= !pr.locked && !pr.ended;
            let kind = if pr.canceled {
                "Prediction canceled"
            } else if pr.ended || pr.winner.is_some() {
                "Prediction ended"
            } else if pr.locked {
                "Prediction locked"
            } else {
                "Prediction"
            };
            let total: u64 = pr.outcomes.iter().map(|o| o.points).sum();
            let users: u64 = pr.outcomes.iter().map(|o| o.users).sum();
            let mut body = Vec::new();
            let hue_of = |o: &crate::live::Outcome| if o.blue { Hue::Accent } else { Hue::Grey };
            if pr.outcomes.len() == 2 {
                let mk = |o: &crate::live::Outcome| {
                    let won = pr.winner.as_deref() == Some(o.id.as_str());
                    Side {
                        name: o.title.clone(),
                        won,
                        frac: if total > 0 { o.points as f32 / total as f32 } else { 0.5 },
                        hue: hue_of(o),
                        grey: pr.canceled || (pr.winner.is_some() && !won),
                        points: o.points,
                        ret: if o.points > 0 { format!("1:{:.2}", total as f64 / o.points as f64) } else { "1:1.00".into() },
                        people: o.users,
                    }
                };
                body.push(Block::Split { sides: [mk(&pr.outcomes[0]), mk(&pr.outcomes[1])] });
            } else {
                for o in &pr.outcomes {
                    let won = pr.winner.as_deref() == Some(o.id.as_str());
                    let grey = pr.canceled || (pr.winner.is_some() && !won);
                    body.push(Block::Bar {
                        label: o.title.clone(),
                        bold: won,
                        check: won,
                        value: format!("{}%", pct(o.points, total)),
                        frac: if total > 0 { o.points as f32 / total as f32 } else { 0.0 },
                        fill: if grey { c.barh } else { hue_of(o).bright() },
                    });
                }
            }
            let winner = pr.outcomes.iter().find(|o| pr.winner.as_deref() == Some(o.id.as_str()));
            let footer = if pr.canceled {
                "Everyone got their points back.".to_string()
            } else if let Some(w) = winner {
                format!("{} won. {} split {} points.", w.title, plural(w.users, "person", "people"), n(total))
            } else if pr.locked {
                "No more predictions. Waiting for the result.".to_string()
            } else {
                format!("{} {} predicted {} points.", plural(users, "person", "people"), if users == 1 { "has" } else { "have" }, n(total))
            };
            body.push(Block::Note(footer.clone()));
            let lead = pr.outcomes.iter().max_by_key(|o| o.points);
            let summary = match (winner, lead) {
                (Some(w), _) => format!("{} won", w.title),
                _ if pr.canceled => "Canceled".to_string(),
                (None, Some(o)) if total > 0 => {
                    format!("{} leads with {}%", o.title, pct(o.points, total))
                }
                _ => footer,
            };
            let time_left = (!pr.locked && !pr.ended && pr.locks_ms > 0).then(|| left(pr.locks_ms, now));
            items.push(Item {
                key: format!("pred:{}", pr.id),
                icon: "trend",
                hue: Some(Hue::Accent),
                kind: kind.into(),
                title: Some(pr.title.clone()),
                message: None,
                time_left,
                dismiss: "Hide",
                body,
                summary,
            });
        }
        if let Some((po, _)) = &l.poll {
            timed |= !po.ended;
            let total: u64 = po.choices.iter().map(|x| x.votes).sum();
            let max = po.choices.iter().map(|x| x.votes).max().unwrap_or(0);
            let mut body = Vec::new();
            for ch in &po.choices {
                let won = po.ended && max > 0 && ch.votes == max;
                let grey = po.ended && !won;
                body.push(Block::Bar {
                    label: ch.title.clone(),
                    bold: won,
                    check: won,
                    value: format!("{}% ({})", pct(ch.votes, total), n(ch.votes)),
                    frac: if total > 0 { ch.votes as f32 / total as f32 } else { 0.0 },
                    fill: if grey { c.edge } else { Hue::Accent.text() },
                });
            }
            let lead = po.choices.iter().max_by_key(|x| x.votes);
            let votes = plural(total, "vote", "votes");
            let footer = match lead {
                Some(w) if po.ended && total > 0 => format!("{votes}. {} won.", w.title),
                _ if po.ended => format!("{votes}."),
                _ => format!("{votes} so far."),
            };
            body.push(Block::Note(footer.clone()));
            let summary = match lead {
                Some(w) if total > 0 && po.ended => {
                    format!("{} won with {}%", w.title, pct(w.votes, total))
                }
                Some(w) if total > 0 => format!("{} leads with {}%", w.title, pct(w.votes, total)),
                _ => footer,
            };
            let time_left = (!po.ended && po.ends_ms > 0).then(|| left(po.ends_ms, now));
            items.push(Item {
                key: format!("poll:{}", po.id),
                icon: "poll",
                hue: Some(Hue::Accent),
                kind: if po.ended { "Poll ended" } else { "Poll" }.into(),
                title: Some(po.title.clone()),
                message: None,
                time_left,
                dismiss: "Hide",
                body,
                summary,
            });
        }
        if let Some(pin) = &l.pin {
            let mut m = job(&[(&pin.name, text_sb(14.0), pin.color), (": ", theme::text(14.0), c.ink), (&pin.text, theme::text(14.0), c.ink)]);
            m.wrap.max_rows = 4;
            let time_left = pin.until.map(|u| left(u, now));
            timed |= pin.until.is_some();
            items.push(Item {
                key: "pin".into(),
                icon: "pin",
                hue: None,
                kind: format!("Pinned by {}", pin.by),
                title: None,
                message: Some(m),
                time_left,
                dismiss: "Unpin",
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

    /// Lays out one item at `width`.
    fn build_item(&self, painter: &egui::Painter, it: &Item, width: f32, folded: bool) -> Built {
        let c = p();
        let mut shapes = Vec::new();
        let (l, r) = (24.0, width - 24.0);
        let x_key = Rect::from_min_size(pos2(r - KEY, 0.0), vec2(KEY, KEY));
        let mut text_r = x_key.left() - 8.0;
        // Time left: clock and mono, right of the title.
        if let Some(t) = &it.time_left {
            let g = painter.layout_no_wrap(t.clone(), mono(13.0), c.ink);
            let gx = text_r - g.size().x;
            shapes.push(egui::Shape::galley(pos2(gx, KEY / 2.0 - g.size().y / 2.0), g.clone(), c.ink));
            let icon_c = pos2(gx - 4.0 - 8.0, KEY / 2.0);
            shapes.push(icon_shape(painter, "clock", icon_c, 16.0, c.ink2));
            text_r = icon_c.x - 8.0 - 8.0;
        }
        let foldable = !it.body.is_empty() || it.message.is_some();
        let hue_c = it.hue.map_or(c.ink2, |h| h.text());
        shapes.push(icon_shape(painter, it.icon, pos2(l + 8.0, 8.0), 16.0, hue_c));
        let kind = widgets::one_line(painter, it.kind.clone(), text_m(13.0), hue_c, text_r - l - 24.0 - 24.0);
        shapes.push(egui::Shape::galley(pos2(l + 24.0, 8.0 - kind.size().y / 2.0), kind.clone(), c.ink2));
        if foldable && it.message.is_none() {
            let cx = l + 24.0 + kind.size().x + 4.0 + 8.0;
            shapes.push(icon_shape(painter, if folded { "caret" } else { "up" }, pos2(cx, 8.0), 16.0, c.ink2));
        }
        let mut y = 20.0;
        if let Some(m) = &it.message {
            let mut m = m.clone();
            m.wrap.max_width = r - l;
            if folded {
                m.wrap.max_rows = 1;
            }
            let g = painter.layout_job(m);
            shapes.push(egui::Shape::galley(pos2(l, y + 2.0), g.clone(), c.ink));
            y += 2.0 + g.size().y.max(20.0);
        } else if let Some(t) = &it.title {
            let g = widgets::wrapped(painter, t.clone(), head_m(16.0), c.ink, text_r - l, if folded { 1 } else { 2 });
            shapes.push(egui::Shape::galley(pos2(l, y), g.clone(), c.ink));
            y += g.size().y.max(24.0);
        }
        y = y.max(KEY);
        let head = Rect::from_min_max(pos2(0.0, 0.0), pos2(x_key.left(), y));
        if folded && !it.summary.is_empty() && it.message.is_none() {
            let g = widgets::one_line(painter, it.summary.clone(), theme::text(13.0), c.ink2, r - l);
            shapes.push(egui::Shape::galley(pos2(l, y), g.clone(), c.ink2));
            y += g.size().y.max(20.0);
        } else if !folded {
            let w = r - l;
            for b in &it.body {
                y += 8.0;
                match b {
                    Block::Bar { label, bold, check, value, frac, fill } => {
                        let v = painter.layout_no_wrap(value.clone(), mono(13.0), c.ink);
                        let mut lx = l;
                        if *check {
                            shapes.push(icon_shape(painter, "check", pos2(l + 8.0, y + 10.0), 16.0, c.ink));
                            lx += 24.0;
                        }
                        let g =
                            widgets::one_line(painter, label.clone(), if *bold { text_sb(14.0) } else { theme::text(14.0) }, c.ink, r - lx - v.size().x - 8.0);
                        shapes.push(egui::Shape::galley(pos2(lx, y + 10.0 - g.size().y / 2.0), g, c.ink));
                        shapes.push(egui::Shape::galley(pos2(r - v.size().x, y + 10.0 - v.size().y / 2.0), v, c.ink));
                        y += 20.0 + 4.0;
                        bar(&mut shapes, Rect::from_min_size(pos2(l, y), vec2(w, 8.0)), *frac, *fill);
                        y += 8.0;
                    }
                    Block::Split { sides } => {
                        let gap = 4.0;
                        let a = (sides[0].frac.clamp(0.0, 1.0) * (w - gap)).clamp(8.0, w - gap - 8.0);
                        let fill = |s: &Side| if s.grey { c.barh } else { s.hue.bright() };
                        shapes.push(egui::Shape::rect_filled(Rect::from_min_size(pos2(l, y), vec2(a, 8.0)), CornerRadius::same(4), fill(&sides[0])));
                        shapes.push(egui::Shape::rect_filled(
                            Rect::from_min_max(pos2(l + a + gap, y), pos2(r, y + 8.0)),
                            CornerRadius::same(4),
                            fill(&sides[1]),
                        ));
                        y += 8.0 + 8.0;
                        let col_w = (w - 16.0) / 2.0;
                        let mut col_h: f32 = 0.0;
                        for (i, s) in sides.iter().enumerate() {
                            let x0 = l + i as f32 * (col_w + 16.0);
                            let mut cy = y;
                            let mut nx = x0;
                            if s.won {
                                shapes.push(icon_shape(painter, "check", pos2(x0 + 8.0, cy + 10.0), 16.0, c.ink));
                                nx += 24.0;
                            }
                            let g = widgets::one_line(painter, s.name.clone(), text_m(14.0), c.ink, x0 + col_w - nx);
                            shapes.push(egui::Shape::galley(pos2(nx, cy + 10.0 - g.size().y / 2.0), g, c.ink));
                            cy += 20.0;
                            let pc = painter.layout_no_wrap(
                                format!("{}%", (s.frac * 100.0).round() as u32),
                                notch(24.0),
                                if s.grey { c.muted } else { s.hue.text() },
                            );
                            shapes.push(egui::Shape::galley(pos2(x0, cy), pc.clone(), c.ink));
                            cy += pc.size().y.max(32.0);
                            for (label, value) in [("Points", n(s.points)), ("Return", s.ret.clone()), ("People", n(s.people))] {
                                let lg = painter.layout_no_wrap(label.to_string(), theme::text(13.0), c.ink2);
                                let vg = painter.layout_no_wrap(value, mono(13.0), c.ink);
                                shapes.push(egui::Shape::galley(pos2(x0, cy + 10.0 - lg.size().y / 2.0), lg, c.ink2));
                                shapes.push(egui::Shape::galley(pos2(x0 + col_w - vg.size().x, cy + 10.0 - vg.size().y / 2.0), vg, c.ink));
                                cy += 20.0;
                            }
                            col_h = col_h.max(cy - y);
                        }
                        y += col_h;
                    }
                    Block::Columns(cols) => {
                        let col_w = (w - 16.0) / cols.len().max(1) as f32;
                        let mut col_h: f32 = 0.0;
                        for (i, (label, value)) in cols.iter().enumerate() {
                            let x0 = l + i as f32 * (col_w + 16.0);
                            let lg = painter.layout_no_wrap(label.clone(), theme::text(12.0), c.ink2);
                            shapes.push(egui::Shape::galley(pos2(x0, y), lg.clone(), c.ink2));
                            let mut v = value.clone();
                            v.wrap.max_width = col_w;
                            v.wrap.max_rows = 1;
                            v.wrap.break_anywhere = true;
                            let vg = painter.layout_job(v);
                            shapes.push(egui::Shape::galley(pos2(x0, y + 16.0), vg.clone(), c.ink));
                            col_h = col_h.max(16.0 + vg.size().y.max(20.0));
                        }
                        y += col_h;
                    }
                    Block::Note(t) => {
                        let g = widgets::wrapped(painter, t.clone(), theme::text(13.0), c.ink2, w, 3);
                        shapes.push(egui::Shape::galley(pos2(l, y), g.clone(), c.ink2));
                        y += g.size().y.max(20.0);
                    }
                }
            }
        }
        Built { height: y + 8.0, shapes, head, x_key }
    }

    /// Draws the band and returns the height it takes.
    pub(super) fn band(&mut self, ui: &mut egui::Ui, rect: Rect) -> f32 {
        let now = wall_ms();
        let (items, timed) = self.band_items(now);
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
        let mut built: Vec<Built> = items.iter().zip(&folded).map(|(i, f)| self.build_item(&painter, i, width, *f)).collect();
        let total = |b: &[Built]| 16.0 + b.iter().map(|x| x.height).sum::<f32>() + 8.0 * (b.len().saturating_sub(1)) as f32;
        for i in 0..items.len() {
            if total(&built) <= budget {
                break;
            }
            let foldable = !items[i].body.is_empty() || items[i].message.is_some();
            if !folded[i] && foldable && !self.room().live.touched.contains(&items[i].key) {
                folded[i] = true;
                built[i] = self.build_item(&painter, &items[i], width, true);
            }
        }
        let content_h = total(&built);
        let h = content_h.min(budget);
        let band = Rect::from_min_size(rect.min, vec2(width, h));
        painter.rect_filled(band.shrink2(vec2(8.0, 2.0)), theme::R_MD, c.panel);
        let mut toggle: Option<String> = None;
        let mut dismiss: Option<String> = None;
        ui.scope_builder(UiBuilder::new().max_rect(band), |ui| {
            ui.set_clip_rect(band);
            egui::ScrollArea::vertical().id_salt("band").max_height(h).auto_shrink([false, false]).show(ui, |ui| {
                ui.set_width(width);
                ui.add_space(8.0);
                for (i, (it, b)) in items.iter().zip(&built).enumerate() {
                    if i > 0 {
                        ui.add_space(8.0);
                    }
                    let (r, _) = ui.allocate_exact_size(vec2(width, b.height), Sense::hover());
                    let off = r.min.to_vec2();
                    ui.painter().extend(b.shapes.iter().cloned().map(|mut s| {
                        s.translate(off);
                        s
                    }));
                    let foldable = !it.body.is_empty() || it.message.is_some();
                    if foldable {
                        let hid = Id::unique(("band-head", &it.key));
                        let hr = ui.interact(b.head.translate(off), hid, Sense::click());
                        if hr.hovered() {
                            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                        }
                        widgets::tip(ui.ctx(), &hr, if folded[i] { "Show more" } else { "Show less" });
                        if hr.clicked() {
                            toggle = Some(it.key.clone());
                        }
                    }
                    if widgets::icon_key(ui, b.x_key.translate(off), Id::unique(("band-x", &it.key)), "x", 20.0, it.dismiss, Tone::Quiet).clicked() {
                        dismiss = Some(it.key.clone());
                    }
                }
                ui.add_space(8.0);
            });
        });
        // A hairline where the band meets chat, so a band that scrolls never runs into the rows.
        painter.hline(band.x_range(), band.bottom() - 0.5, Stroke::new(1.0, c.line));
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

/// Square cells stay square at every width. Only their spacing changes.
fn bar(shapes: &mut Vec<egui::Shape>, track: Rect, frac: f32, fill: Color32) {
    let count = (track.width() / 8.0).floor().max(1.0) as usize;
    let step = (track.width() - 5.0) / count.saturating_sub(1).max(1) as f32;
    let active = (frac.clamp(0.0, 1.0) * count as f32).round() as usize;
    for i in 0..count {
        let center = pos2(track.left() + 2.5 + i as f32 * step, track.center().y);
        let cell = Rect::from_center_size(center, vec2(5.0, 5.0));
        shapes.push(egui::Shape::rect_filled(cell, 1.0, if i < active { fill } else { p().barp }));
    }
}

/// An icon as a shape, so it can be laid out before it is drawn.
fn icon_shape(painter: &egui::Painter, name: &str, center: Pos2, size: f32, color: Color32) -> egui::Shape {
    match icons::texture(painter.ctx(), name, vec2(size, size)) {
        Some(tex) => egui::Shape::image(tex.id(), Rect::from_center_size(center, vec2(size, size)), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), color),
        None => egui::Shape::Noop,
    }
}
