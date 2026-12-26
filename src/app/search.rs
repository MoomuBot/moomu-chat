//! Find in a tab's retained rows. The search stores only a query and a position.
//! Result text never escapes the visibility rules or remains in a separate index.
use super::*;
use crate::settings::Settings;

#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub(super) struct Anchor {
    seq: u64,
    inset: f32,
}

fn height(row: &Row) -> f32 {
    row.layout.as_ref().map_or(0., |l| l.height)
}

impl Anchor {
    pub(super) fn at(rows: &VecDeque<Row>, off: f32) -> Option<Self> {
        let mut y = 8.;
        for row in rows {
            let h = height(row);
            if h > 0. && y + h > off {
                return Some(Self { seq: row.seq, inset: off - y });
            }
            y += h;
        }
        None
    }

    pub(super) fn position(self, rows: &VecDeque<Row>) -> f32 {
        let mut y = 8.;
        for row in rows {
            let h = height(row);
            if row.seq >= self.seq && h > 0. {
                return if row.seq == self.seq { (y + self.inset.min(h - 1.)).max(0.) } else { y };
            }
            y += h;
        }
        y
    }
}

#[derive(Default)]
pub(super) struct Find {
    open: bool,
    focus: bool,
    query: String,
    platform: u8,
    kind: u8,
    original: Option<Anchor>,
    pub(super) current: Option<u64>,
}

impl Find {
    pub(super) fn matches(&self, rows: &VecDeque<Row>, prefs: &Settings) -> (Vec<u64>, Option<(u64, u64)>) {
        let query = self.query.trim().to_lowercase();
        let mut hits = vec![];
        let mut range = None;
        for row in rows {
            let ChatEvent::Msg { login, ts, hl, reply_me, first, .. } = &row.ev else { continue };
            if row.gone || row.hidden(prefs) {
                continue;
            }
            if *ts != 0 {
                range.get_or_insert((*ts, *ts)).1 = *ts;
            }
            if self.platform != 0
                && self.platform
                    != match Platform::of(login) {
                        Platform::Twitch => 1,
                        Platform::Kick => 2,
                        Platform::YouTube => 3,
                    }
            {
                continue;
            }
            if self.kind == 1 && !(*hl || *reply_me) || self.kind == 2 && !*first && row.mark != Mark::FirstStream {
                continue;
            }
            if query.is_empty() || row.plain().to_lowercase().contains(&query) || login.to_lowercase().contains(&query) {
                hits.push(row.seq);
            }
        }
        (hits, range)
    }
}

impl App {
    pub(super) fn reader_status(&self, ui: &mut egui::Ui, rect: Rect, composer_height: f32, now: f64) -> f32 {
        let room = self.room();
        let text = if Platform::of(&room.login) == Platform::Kick && !room.broadcaster && !room.id.is_empty() {
            "Kick · Send only. Messages won’t appear here.".into()
        } else if let Some((reason, retry)) = room.youtube_pause {
            let seconds = (retry - now).ceil() as u64;
            let when = match seconds {
                0 => "Checking…".into(),
                1..=59 => format!("Retry in {seconds}s"),
                _ => format!("Retry in {}m", seconds.div_ceil(60)),
            };
            if seconds > 0 {
                ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
            }
            format!("YouTube · {reason} · {when}")
        } else {
            return 0.;
        };
        let c = p();
        let g = widgets::wrapped(ui.painter(), text, text_m(12.), c.ink2, rect.width() - 28., 2);
        let h = g.size().y + 12.;
        let at = Rect::from_min_size(pos2(rect.left(), rect.bottom() - composer_height - h), vec2(rect.width(), h));
        ui.painter().rect_filled(at, 0., c.bar);
        ui.painter().galley(at.min + vec2(14., 6.), g, c.ink2);
        h
    }

    fn start_find(&mut self) {
        let room = self.room_mut();
        if !room.find.open {
            room.find = Find { open: true, original: room.anchor.get(), ..Find::default() };
        }
        room.find.focus = true;
        self.focus_composer = false;
        self.ctx_menu = None;
        self.picker.open = false;
    }

    fn go_live(&mut self) {
        self.pause_until = 0.;
        let room = self.room_mut();
        room.at_bottom = true;
        room.unseen = 0;
        room.find = Find::default();
        room.seek.set(None);
        room.jump = true;
    }

    pub(super) fn chat_keys(&mut self, ctx: &egui::Context) {
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F)) {
            self.start_find();
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::End)) {
            self.go_live();
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F1)) {
            self.settings_query.clear();
            self.settings_open = Some(settings_win::Section::About);
        }
    }

    // A separate strip keeps the catch-up button off people's messages.
    pub(super) fn reading_strip(&mut self, ui: &mut egui::Ui, r: Rect) {
        let room = self.room();
        let c = p();
        ui.painter().rect_filled(r, 0., c.panel);
        ui.painter().hline(r.x_range(), r.top(), Stroke::new(1., c.line));
        let key = |dx: f32, w: f32| Rect::from_min_size(pos2(r.left() + dx, r.center().y - 15.), vec2(w, 30.));
        let count = room.unseen + room.held.len();
        let catching = !room.at_bottom || count > 0 || room.find.open;
        let open = room.find.open;
        if catching {
            let text = if count == 0 {
                "Back to live".into()
            } else if r.width() < 360. {
                format!("Live · {} new", count.min(9999))
            } else {
                format!("Back to live · {} new", count.min(9999))
            };
            if widgets::small_key_with(ui, key(8., r.width() - 122.), Id::unique("jump-key"), &text, Some("down"), Tone::Primary, true).clicked() {
                self.go_live();
                ui.ctx().request_repaint();
            }
        } else {
            let label = if room.loading {
                "Loading"
            } else if self.pause_until > ui.input(|i| i.time) {
                "Paused"
            } else {
                "Following"
            };
            ui.painter().text(pos2(r.left() + 14., r.center().y), Align2::LEFT_CENTER, label, text_m(12.), c.muted);
        }
        if widgets::icon_key(ui, key(r.width() - 106., 32.), Id::unique("recent"), "search", 17., "Find in recent chat", Tone::Toggle(open)).clicked() {
            if open {
                self.end_find(false);
            } else {
                self.start_find();
            }
        }
        if widgets::icon_key(ui, key(r.width() - 72., 32.), Id::unique("reading"), "sliders", 18., "Reading settings", Tone::Quiet).clicked() {
            self.settings_open = Some(settings_win::Section::Chat);
            self.settings_query.clear();
        }
        if widgets::icon_key(ui, key(r.width() - 38., 32.), Id::unique("shortcuts"), "info", 17., "Keyboard shortcuts (F1)", Tone::Quiet).clicked() {
            self.settings_open = Some(settings_win::Section::About);
            self.settings_query.clear();
        }
    }

    fn end_find(&mut self, stay: bool) {
        let room = self.room_mut();
        let find = std::mem::take(&mut room.find);
        if stay {
            room.seek.set(find.current.map(|seq| Anchor { seq, inset: -12. }));
        } else {
            room.jump = find.original.is_none();
            room.seek.set(find.original);
        }
    }

    pub(super) fn find_panel(&mut self, ui: &mut egui::Ui, rect: Rect) -> f32 {
        if !self.room().find.open {
            return 0.;
        }
        let c = p();
        let mut find = std::mem::take(&mut self.room_mut().find);
        let bar = Rect::from_min_size(rect.min, vec2(rect.width(), 110.));
        ui.painter().rect_filled(bar, 0., c.panel);
        ui.painter().hline(bar.x_range(), bar.bottom(), Stroke::new(1., c.line));
        let area = |x, y, w| Rect::from_min_size(rect.min + vec2(x, y), vec2(w, 32.));
        let w = bar.width() - 20.;
        let id = Id::unique(("find", self.room().editor_id));
        let esc = self.ctx_menu.is_none() && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        let enter = ui.ctx().memory(|m| m.has_focus(id)) && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
        let field = widgets::search_field_at(ui, area(10., 6., w - 36.), id, &mut find.query, "Find in recent chat");
        if std::mem::take(&mut find.focus) {
            field.request_focus();
        }
        let cancel = widgets::icon_key(ui, area(w - 22., 6., 32.), id.with("close"), "x", 16., "Restore original position (Esc)", Tone::Quiet).clicked();
        let col = (w - 6.) / 2.;
        let mut changed = field.changed();
        for (i, items, value) in [
            (0, &["All sources", "Twitch", "Kick", "YouTube"][..], &mut find.platform),
            (1, &["All messages", "Mentions", "First messages"][..], &mut find.kind),
        ] {
            ui.scope_builder(UiBuilder::new().max_rect(area(10. + i as f32 * (col + 6.), 39., col)), |ui| {
                changed |= widgets::dropdown(ui, id.with(i), items, value);
            });
        }
        let (hits, range) = find.matches(&self.room().rows, &crate::settings::get());
        let n = hits.len();
        let mut index = find.current.and_then(|seq| hits.iter().position(|&x| x == seq));
        let prev = widgets::small_key_at(ui, area(w - 131., 75., 32.), id.with("older"), "<", Tone::Plain, n > 0).on_hover_text("Older result").clicked();
        let next = widgets::small_key_at(ui, area(w - 95., 75., 32.), id.with("newer"), ">", Tone::Plain, n > 0).on_hover_text("Newer result").clicked();
        let stay = widgets::small_key_at(ui, area(w - 59., 75., 69.), id.with("jump"), "Jump", Tone::Plain, n > 0).on_hover_text("Jump to message").clicked();
        if n == 0 {
            find.current = None;
        } else if changed || prev || next || enter || stay || (index.is_none() && find.current.is_some()) {
            let at = match index {
                Some(i) if prev || enter => (i + n - 1) % n,
                Some(i) if next => (i + 1) % n,
                Some(i) if stay => i,
                _ => n - 1,
            };
            index = Some(at);
            let seq = hits[at];
            find.current = Some(seq);
            self.room().seek.set(Some(Anchor { seq, inset: -12. }));
        }
        let summary = match index {
            Some(i) => format!("{} of {n}", i + 1),
            None if n == 0 => "No matches".to_string(),
            None => format!("{n} messages"),
        };
        let (span, span_font) = match range {
            Some((a, b)) => (format!("{}–{}", clock(a), clock(b)), mono(11.)),
            None => ("Recent chat".into(), theme::text(11.)),
        };
        for (y, line, font) in [(76., summary, theme::text(11.)), (91., span, span_font)] {
            let g = widgets::one_line(ui.painter(), line, font, c.ink2, w - 146.);
            ui.painter().galley(rect.min + vec2(10., y), g, c.ink2);
        }
        self.room_mut().find = find;
        if esc || cancel || stay {
            self.end_find(stay);
            ui.ctx().request_repaint();
        }
        bar.height()
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::msg;
    use super::*;
    #[test]
    fn find_only_uses_retained_visible_messages() {
        let mut source = msg("hi", true);
        if let ChatEvent::Msg { login, ts, .. } = &mut source {
            *login = "kick:ana".into();
            *ts = 42;
        }
        let mut rows = VecDeque::from([Row::new(1, msg("hi", false)), Row::new(2, source), Row::new(3, msg("hi", true))]);
        rows[2].gone = true;
        let mut prefs = Settings { hide_deleted: false, ..Settings::default() };
        let mut find = Find { query: "HI".into(), ..Default::default() };
        assert_eq!(find.matches(&rows, &prefs), (vec![1, 2], Some((42, 42))));
        find.kind = 1;
        assert_eq!(find.matches(&rows, &prefs).0, [2]);
        find.kind = 2;
        find.platform = 1;
        assert_eq!(find.matches(&rows, &prefs).0, [1]);
        prefs.block("ana");
        assert!(find.matches(&rows, &prefs).0.is_empty());
    }
    #[test]
    fn anchor_survives_reflow_and_trimming() {
        let mut rows = VecDeque::new();
        for i in 0..4 {
            let mut r = Row::new(i, msg("abc", false));
            r.layout = Some(Layout { height: 30., ..Layout::empty(300.) });
            rows.push_back(r);
        }
        let anchor = Anchor::at(&rows, 70.).unwrap();
        assert_eq!(anchor.seq, 2);
        rows[1].layout.as_mut().unwrap().height += 35.;
        assert_eq!(anchor.position(&rows), 105.);
        rows.pop_front();
        assert_eq!(anchor.position(&rows), 75.);
    }
}
