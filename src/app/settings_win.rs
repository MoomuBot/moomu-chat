//! The Settings window: a floating window of its own with a sidebar of sections, a search that
//! finds rows across all of them, and panels of rows with their controls on one right edge.

use super::widgets::{self, Glyph, Tone};
use super::*;
use crate::platform::Platform;
use crate::settings::{Pattern, Settings};

#[derive(Clone, Copy, PartialEq)]
pub enum Section {
    General,
    Links,
    Ignores,
    Highlights,
    Account,
    About,
}

const SECTIONS: [Section; 6] = [Section::General, Section::Links, Section::Ignores, Section::Highlights, Section::Account, Section::About];

impl Section {
    fn title(self) -> &'static str {
        match self {
            Section::General => "General",
            Section::Links => "Links",
            Section::Ignores => "Ignores",
            Section::Highlights => "Highlights",
            Section::Account => "Account",
            Section::About => "About",
        }
    }
    fn icon(self) -> &'static str {
        match self {
            Section::General => "sliders",
            Section::Links => "link",
            Section::Ignores => "ban",
            Section::Highlights => "spark",
            Section::Account => "user",
            Section::About => "info",
        }
    }
    fn lede(self) -> &'static str {
        match self {
            Section::General => "How chat looks and behaves on this computer.",
            Section::Links => "Previews of the pages people link in chat.",
            Section::Ignores => "People and words you don't want to see.",
            Section::Highlights => "Messages that stand out, each with its own tag.",
            Section::Account => "The Twitch, Kick and YouTube accounts Moomu Chat uses.",
            Section::About => "Your version of Moomu Chat and its updates.",
        }
    }
}

const SIDEBAR: f32 = 200.0;
const COLUMN: f32 = 520.0;

/// Rows of one group: the label at 24 above and 8 below, then a panel of rows. Rows that don't
/// match the search are left out, and a group with none left shows nothing.
struct Group<'a> {
    title: &'a str,
    q: &'a str,
    bg: Option<(egui::layers::ShapeIdx, f32)>,
}

impl<'a> Group<'a> {
    fn new(title: &'a str, q: &'a str) -> Self {
        Self { title, q, bg: None }
    }

    fn matches(&self, label: &str, desc: Option<&str>) -> bool {
        if self.q.is_empty() {
            return true;
        }
        let q = self.q.to_lowercase();
        label.to_lowercase().contains(&q) || desc.is_some_and(|d| d.to_lowercase().contains(&q)) || self.title.to_lowercase().contains(&q)
    }

    /// Starts a row: draws the group label and panel the first time, or a hairline between rows.
    fn begin(&mut self, ui: &mut egui::Ui) {
        let c = p();
        match self.bg {
            None => {
                ui.add_space(24.0);
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 16.0), Sense::hover());
                ui.painter().text(pos2(r.left() + 16.0, r.center().y), Align2::LEFT_CENTER, self.title, theme::text(12.0), c.muted);
                ui.add_space(8.0);
                let idx = ui.painter().add(egui::Shape::Noop);
                self.bg = Some((idx, ui.cursor().top()));
            }
            Some(_) => {
                let y = ui.cursor().top();
                let x = ui.max_rect().x_range();
                ui.painter().hline((x.min + 16.0)..=x.max, y, Stroke::new(1.0, c.line));
            }
        }
    }

    /// A row with a label, an optional description and a control on the right.
    fn row(&mut self, ui: &mut egui::Ui, label: &str, desc: Option<&str>, control: impl FnOnce(&mut egui::Ui)) {
        if !self.matches(label, desc) {
            return;
        }
        self.begin(ui);
        let c = p();
        let w = ui.available_width();
        let h = if desc.is_some() { 8.0 + 20.0 + 40.0 + 8.0 } else { KEY };
        // Lay the control out first so the label knows how wide it may be.
        let (rect, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
        let ctrl = rect.shrink2(vec2(16.0, 0.0));
        let used = ui
            .scope_builder(
                UiBuilder::new()
                    .max_rect(Rect::from_min_max(
                        pos2(ctrl.left(), rect.top() + (rect.height() - KEY) / 2.0),
                        pos2(ctrl.right(), rect.top() + (rect.height() + KEY) / 2.0),
                    ))
                    .layout(egui::Layout::right_to_left(egui::Align::Center)),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    control(ui);
                    ui.min_rect().width()
                },
            )
            .inner;
        let text_w = (ctrl.width() - used - 16.0).max(80.0);
        let painter = ui.painter();
        match desc {
            None => {
                let g = widgets::wrapped(painter, label, theme::text(14.0), c.ink, text_w, 2);
                painter.galley(pos2(ctrl.left(), rect.center().y - g.size().y / 2.0), g, c.ink);
            }
            Some(d) => {
                let g = widgets::one_line(painter, label, theme::text(14.0), c.ink, text_w);
                painter.galley(pos2(ctrl.left(), rect.top() + 8.0), g, c.ink);
                let dg = widgets::wrapped(painter, d, theme::text(13.0), c.muted, text_w, 2);
                painter.galley(pos2(ctrl.left(), rect.top() + 8.0 + 20.0), dg, c.muted);
            }
        }
    }

    fn switch(&mut self, ui: &mut egui::Ui, label: &str, desc: Option<&str>, on: &mut bool) {
        let id = Id::unique(("set-switch", label));
        self.row(ui, label, desc, |ui| {
            let (r, _) = ui.allocate_exact_size(vec2(48.0, KEY), Sense::hover());
            if widgets::switch(ui, r, id, *on).clicked() {
                *on = !*on;
            }
        });
    }

    /// Segmented for two or three choices, a dropdown for four or more.
    fn choice(&mut self, ui: &mut egui::Ui, label: &str, choices: &[&str], value: &mut u8) {
        let id = Id::unique(("set-choice", label));
        self.row(ui, label, None, |ui| {
            if choices.len() <= 3 {
                widgets::segmented(ui, id, choices, value);
            } else {
                widgets::dropdown(ui, id, choices, value);
            }
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn stepper(&mut self, ui: &mut egui::Ui, label: &str, desc: Option<&str>, value: &mut u32, min: u32, max: u32, step: u32, unit: &str) {
        let id = Id::unique(("set-step", label));
        self.row(ui, label, desc, |ui| {
            widgets::stepper(ui, id, value, min, max, step, unit);
        });
    }

    /// A row of free content in the panel, like the list of blocked people.
    fn custom(&mut self, ui: &mut egui::Ui, label: &str, content: impl FnOnce(&mut egui::Ui)) {
        if !self.matches(label, None) {
            return;
        }
        self.begin(ui);
        let w = ui.available_width();
        ui.scope_builder(
            UiBuilder::new().max_rect(Rect::from_min_size(ui.cursor().min, vec2(w, f32::INFINITY))).layout(egui::Layout::top_down(egui::Align::Min)),
            |ui| {
                egui::Frame::new().inner_margin(egui::Margin::symmetric(16, 8)).show(ui, |ui| {
                    ui.set_width(w - 32.0);
                    content(ui);
                });
            },
        );
    }

    /// Fills the panel behind the rows that were drawn.
    fn end(self, ui: &mut egui::Ui) {
        if let Some((idx, top)) = self.bg {
            let r = Rect::from_min_max(pos2(ui.max_rect().left(), top), pos2(ui.max_rect().right(), ui.cursor().top()));
            ui.painter().set(idx, egui::epaint::RectShape::filled(r, R_MD, p().panel));
        }
    }
}

/// A one-line field with a key after it, for adding to a list. Returns the text when added.
fn add_field(ui: &mut egui::Ui, id: Id, hint: &str, key: &str) -> Option<String> {
    let w = ui.available_width();
    let mut text: String = ui.ctx().data(|d| d.get_temp(id)).unwrap_or_default();
    let kw = widgets::key_width(ui, key, None);
    let (r, _) = ui.allocate_exact_size(vec2(w, KEY), Sense::hover());
    let field = widgets::field_at(ui, Rect::from_min_size(r.min, vec2(w - kw - 8.0, KEY)), id.with("f"), &mut text, hint, theme::text(16.0), true, false);
    let enter = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    let clicked =
        widgets::key_at(ui, Rect::from_min_size(pos2(r.right() - kw, r.top()), vec2(kw, KEY)), id.with("k"), key, None, Tone::Plain, !text.trim().is_empty())
            .clicked();
    let out = if (enter || clicked) && !text.trim().is_empty() { Some(std::mem::take(&mut text).trim().to_string()) } else { None };
    if out.is_some() && enter {
        field.request_focus();
    }
    ui.ctx().data_mut(|d| d.insert_temp(id, text));
    out
}

/// A list of names, each with a quiet key to take it off. Returns the one taken off.
fn name_list(ui: &mut egui::Ui, items: &[String], key: &str, empty: &str) -> Option<String> {
    let c = p();
    let w = ui.available_width();
    if items.is_empty() {
        let (r, _) = ui.allocate_exact_size(vec2(w, KEY), Sense::hover());
        ui.painter().text(pos2(r.left(), r.center().y), Align2::LEFT_CENTER, empty, theme::text(14.0), c.muted);
        return None;
    }
    let mut out = None;
    let kw = widgets::key_width(ui, key, None);
    for (i, b) in items.iter().enumerate() {
        let (r, _) = ui.allocate_exact_size(vec2(w, KEY), Sense::hover());
        if i > 0 {
            ui.painter().hline(r.x_range(), r.top(), Stroke::new(1.0, c.line));
        }
        let g = widgets::one_line(ui.painter(), b.clone(), mono(13.0), c.ink, w - kw - 16.0);
        ui.painter().galley(pos2(r.left(), r.center().y - g.size().y / 2.0), g, c.ink);
        if widgets::key_at(
            ui,
            Rect::from_min_size(pos2(r.right() - kw, r.top()), vec2(kw, KEY)),
            Id::unique(("list-key", key, b)),
            key,
            None,
            Tone::Quiet,
            true,
        )
        .clicked()
        {
            out = Some(b.clone());
        }
    }
    out
}

fn note(ui: &mut egui::Ui, text: &str) {
    let w = ui.available_width();
    let g = widgets::wrapped(ui.painter(), text, theme::text(13.0), p().muted, w - 32.0, 4);
    ui.add_space(8.0);
    let (r, _) = ui.allocate_exact_size(vec2(w, g.size().y), Sense::hover());
    ui.painter().galley(pos2(r.left() + 16.0, r.top()), g, p().muted);
}

/// A quiet "Reset to defaults" at the end of a section. Returns true when pressed.
fn reset(ui: &mut egui::Ui, id: &str) -> bool {
    ui.add_space(24.0);
    let kw = widgets::key_width(ui, "Reset to defaults", None);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), KEY), Sense::hover());
    widgets::key_at(ui, Rect::from_min_size(r.min, vec2(kw, KEY)), Id::unique(("reset", id)), "Reset to defaults", None, Tone::Quiet, true).clicked()
}

fn general(ui: &mut egui::Ui, s: &mut Settings, q: &str) {
    let mut g = Group::new("Window", q);
    g.choice(ui, "Theme", &["Dark", "Light", "System"], &mut s.theme);
    g.switch(ui, "Reduce motion", Some("Title bar notes appear without fading and loading rows don't pulse."), &mut s.reduce_motion);
    g.end(ui);

    let mut g = Group::new("Messages", q);
    g.switch(ui, "Show timestamps", None, &mut s.timestamps);
    g.choice(ui, "Timestamp format", &["h:mm", "hh:mm", "h:mm AM", "h:mm:ss"], &mut s.time_format);
    g.switch(ui, "Separate messages with lines", None, &mut s.separators);
    g.switch(ui, "Dim message history", None, &mut s.dim_history);
    g.switch(ui, "Show the message a reply answers", None, &mut s.reply_context);
    g.switch(ui, "Hide deleted messages", None, &mut s.hide_deleted);
    g.stepper(ui, "Deleted messages shown up to", Some("0 shows the whole message."), &mut s.deleted_len, 0, 500, 10, "chars");
    g.switch(ui, "Show Shared Chat channel pictures", Some("Each message shows the picture of the channel it was sent in."), &mut s.shared_badge);
    g.end(ui);

    let mut g = Group::new("Mentions and completion", q);
    g.switch(ui, "Bold @usernames", None, &mut s.bold_mentions);
    g.switch(ui, "Color @usernames", None, &mut s.color_mentions);
    g.switch(ui, "Complete usernames with Tab", None, &mut s.name_complete);
    g.switch(ui, "Add a comma after a name at the start", None, &mut s.mention_comma);
    g.switch(ui, "Complete emotes with Tab", None, &mut s.emote_complete);
    g.end(ui);

    let mut g = Group::new("Emotes and emoji", q);
    g.switch(ui, "Show emotes", None, &mut s.emotes);
    g.switch(ui, "Animate emotes", None, &mut s.animate);
    g.switch(ui, "Animate only when the window is focused", None, &mut s.animate_focused_only);
    g.switch(ui, "Space between emotes", None, &mut s.emote_gap);
    g.choice(ui, "Emote size", &["Small", "Default", "Large"], &mut s.emote_size);
    g.switch(ui, "Enlarge emotes, emoji and badges on hover", None, &mut s.hover_cards);
    g.switch(ui, "Show emoji as color pictures", None, &mut s.twemoji);
    g.switch(ui, "Show GIFs", Some("GIFs that Tier 2 and 3 subscribers send. Off shows their titles."), &mut s.gifs);
    g.end(ui);

    let mut g = Group::new("Visible badges", q);
    g.switch(ui, "Authority", Some("Broadcaster, moderator, VIP and staff."), &mut s.badge_authority);
    g.switch(ui, "Predictions", None, &mut s.badge_prediction);
    g.switch(ui, "Subscriber", None, &mut s.badge_subscriber);
    g.switch(ui, "Vanity", Some("Bits, Turbo, Prime and others."), &mut s.badge_vanity);
    g.end(ui);

    let mut g = Group::new("Chat", q);
    g.choice(ui, "Scroll speed", &["0.5x", "0.75x", "1x", "1.5x", "2x", "3x"], &mut s.scroll_speed);
    g.choice(ui, "Scroll smoothness", &["Off", "Light", "Smooth", "Very smooth"], &mut s.scroll_smooth);
    g.switch(ui, "Pause while the pointer moves over chat", None, &mut s.pause_on_hover);
    g.switch(ui, "Show message length while typing", None, &mut s.show_length);
    g.switch(ui, "Load message history on connect", None, &mut s.load_history);
    g.stepper(ui, "Messages to load on connect", Some("Applies the next time chat opens."), &mut s.history_limit, 50, 800, 50, "msgs");
    g.stepper(ui, "Messages kept per person", Some("For their card. Applies the next time chat opens."), &mut s.usercard_limit, 50, 5000, 50, "msgs");
    g.end(ui);

    if q.is_empty() && reset(ui, "general") {
        let d = Settings::default();
        let keep = s.clone();
        *s = Settings {
            link_previews: keep.link_previews,
            link_mode: keep.link_mode,
            link_size: keep.link_size,
            link_image: keep.link_image,
            link_description: keep.link_description,
            link_sites_only: keep.link_sites_only,
            link_sites: keep.link_sites,
            blocked: keep.blocked,
            patterns: keep.patterns,
            show_blocked: keep.show_blocked,
            notes: keep.notes,
            no_highlight: keep.no_highlight,
            hl_mention: keep.hl_mention,
            hl_first_stream: keep.hl_first_stream,
            hl_first_ever: keep.hl_first_ever,
            hl_suspicious: keep.hl_suspicious,
            auto_update: keep.auto_update,
            channels: keep.channels,
            active_channel: keep.active_channel,
            unread_dots: keep.unread_dots,
            ..d
        };
    }
}

fn links(ui: &mut egui::Ui, s: &mut Settings, q: &str) {
    let mut g = Group::new("Link previews", q);
    g.switch(ui, "Show link previews", Some("Pages are fetched by this computer, never by Moomu."), &mut s.link_previews);
    if s.link_previews {
        g.choice(ui, "Where", &["On hover", "Under the message"], &mut s.link_mode);
        g.choice(ui, "Size", &["Small", "Default", "Large"], &mut s.link_size);
        g.switch(ui, "Show the picture", None, &mut s.link_image);
        g.switch(ui, "Show the description", None, &mut s.link_description);
    }
    g.end(ui);

    let mut g = Group::new("Sites", q);
    let mut only = s.link_sites_only as u8;
    g.choice(ui, "Preview", &["All except the list", "Only the list"], &mut only);
    s.link_sites_only = only == 1;
    let mut add = None;
    let mut remove = None;
    let sites = s.link_sites.clone();
    g.custom(ui, "Sites list", |ui| {
        add = add_field(ui, Id::unique("site-add"), "Add a site, like example.com", "Add");
        ui.add_space(8.0);
        remove = name_list(ui, &sites, "Remove", "The list is empty.");
    });
    g.end(ui);
    if q.is_empty() {
        note(ui, "A site also covers its subdomains, so youtube.com covers m.youtube.com.");
    }
    if let Some(a) = add {
        let site = crate::links::host(&a);
        if !site.is_empty() && !s.link_sites.contains(&site) {
            s.link_sites.push(site);
        }
    }
    if let Some(r) = remove {
        s.link_sites.retain(|x| *x != r);
    }

    if q.is_empty() && reset(ui, "links") {
        let d = Settings::default();
        s.link_previews = d.link_previews;
        s.link_mode = d.link_mode;
        s.link_size = d.link_size;
        s.link_image = d.link_image;
        s.link_description = d.link_description;
        s.link_sites_only = d.link_sites_only;
    }
}

fn ignores(ui: &mut egui::Ui, s: &mut Settings, q: &str) {
    let mut g = Group::new("Blocked people", q);
    g.switch(ui, "Show blocked people's messages", Some("They show faded instead of hidden."), &mut s.show_blocked);
    let mut add = None;
    let mut remove = None;
    let blocked = s.blocked.clone();
    g.custom(ui, "Blocked list block unblock", |ui| {
        add = add_field(ui, Id::unique("block-add"), "Add someone to block", "Block");
        ui.add_space(8.0);
        remove = name_list(ui, &blocked, "Unblock", "No one is blocked.");
    });
    g.end(ui);
    if let Some(a) = add {
        s.block(&a);
    }
    if let Some(r) = remove {
        s.unblock(&r);
    }
    if q.is_empty() {
        note(ui, "/block name and /unblock name in the chat box work too, and so does the switch on someone's card.");
    }

    let mut g = Group::new("Ignored messages", q);
    let mut del: Option<usize> = None;
    let mut swap: Option<(usize, usize)> = None;
    let n = s.patterns.len();
    let mut new_pattern = false;
    g.custom(ui, "Patterns pattern regular expression replacement", |ui| {
        let c = p();
        let w = ui.available_width();
        for (i, pat) in s.patterns.iter_mut().enumerate() {
            if i > 0 {
                ui.add_space(8.0);
                let (r, _) = ui.allocate_exact_size(vec2(w, 1.0), Sense::hover());
                ui.painter().hline(r.x_range(), r.top(), Stroke::new(1.0, c.line));
                ui.add_space(8.0);
            }
            let invalid = pat.regex && !pat.pattern.is_empty() && pat.compile().is_none();
            let (r, _) = ui.allocate_exact_size(vec2(w, KEY), Sense::hover());
            widgets::field_at(
                ui,
                r,
                Id::unique(("pat", i)),
                &mut pat.pattern,
                "Pattern",
                if pat.regex { mono(16.0) } else { theme::text(16.0) },
                true,
                invalid,
            );
            if invalid {
                let (r, _) = ui.allocate_exact_size(vec2(w, 20.0), Sense::hover());
                ui.painter().text(pos2(r.left(), r.center().y), Align2::LEFT_CENTER, "This isn't a valid regular expression.", theme::text(13.0), c.danger);
            }
            for (label, on) in [("Regular expression", &mut pat.regex), ("Case sensitive", &mut pat.case_sensitive), ("Hide the whole message", &mut pat.block)]
            {
                let (r, _) = ui.allocate_exact_size(vec2(w, KEY), Sense::hover());
                ui.painter().text(pos2(r.left(), r.center().y), Align2::LEFT_CENTER, label, theme::text(14.0), c.ink);
                if widgets::switch(ui, Rect::from_min_size(pos2(r.right() - 48.0, r.top()), vec2(48.0, KEY)), Id::unique(("pat-sw", i, label)), *on).clicked() {
                    *on = !*on;
                }
            }
            if !pat.block {
                let (r, _) = ui.allocate_exact_size(vec2(w, KEY), Sense::hover());
                widgets::field_at(ui, r, Id::unique(("rep", i)), &mut pat.replacement, "Replacement", theme::text(16.0), true, false);
            }
            ui.add_space(8.0);
            let (r, _) = ui.allocate_exact_size(vec2(w, KEY), Sense::hover());
            let mut x = r.left();
            for (label, act, show) in [("Move up", 0u8, i > 0), ("Move down", 1, i + 1 < n), ("Remove", 2, true)] {
                if !show {
                    continue;
                }
                let kw = widgets::key_width(ui, label, None);
                let tone = if act == 2 { Tone::QuietDanger } else { Tone::Plain };
                if widgets::key_at(ui, Rect::from_min_size(pos2(x, r.top()), vec2(kw, KEY)), Id::unique(("pat-key", i, act)), label, None, tone, true).clicked()
                {
                    match act {
                        0 => swap = Some((i, i - 1)),
                        1 => swap = Some((i, i + 1)),
                        _ => del = Some(i),
                    }
                }
                x += kw + 8.0;
            }
        }
        if n > 0 {
            ui.add_space(16.0);
        }
        let kw = widgets::key_width(ui, "Add a pattern", Some("plus"));
        let (r, _) = ui.allocate_exact_size(vec2(w, KEY), Sense::hover());
        if widgets::key_at(ui, Rect::from_min_size(r.min, vec2(kw, KEY)), Id::unique("pat-add"), "Add a pattern", Some("plus"), Tone::Plain, true).clicked() {
            new_pattern = true;
        }
    });
    g.end(ui);
    if q.is_empty() {
        note(ui, "Hide messages that match a pattern, or swap the matching words. Patterns run top to bottom.");
    }
    if new_pattern {
        s.patterns.push(Pattern::default());
    }
    if let Some((a, b)) = swap {
        s.patterns.swap(a, b);
    }
    if let Some(i) = del {
        if i < s.patterns.len() {
            s.patterns.remove(i);
        }
    }
}

/// A highlight as chat draws it: the washed row, its 2px edge and its label.
fn flag_preview(ui: &mut egui::Ui, flag: Flag) {
    let t = flag.tint();
    let g = flag_label(ui.painter(), flag.label(), t.ink());
    let (r, _) = ui.allocate_exact_size(vec2(2.0 + 8.0 + g.size().x + 8.0, 24.0), Sense::hover());
    ui.painter().rect_filled(r, 0.0, t.wash(false));
    ui.painter().rect_filled(Rect::from_min_size(r.min, vec2(2.0, r.height())), 0.0, t.edge());
    ui.painter().galley(pos2(r.left() + 2.0 + 8.0, r.center().y - g.size().y / 2.0), g, t.ink());
}

fn highlights(ui: &mut egui::Ui, s: &mut Settings, q: &str) {
    let mut g = Group::new("Stand out in chat", q);
    g.row(ui, "Messages that mention you", None, |ui| {
        let (r, _) = ui.allocate_exact_size(vec2(48.0, KEY), Sense::hover());
        if widgets::switch(ui, r, Id::unique("hl-mention"), s.hl_mention).clicked() {
            s.hl_mention = !s.hl_mention;
        }
        flag_preview(ui, Flag::Mention);
    });
    for (flag, label, which) in
        [(Flag::FirstStream, "First message this stream", 0u8), (Flag::FirstEver, "First message ever", 1), (Flag::Suspicious, "Suspicious or restricted", 2)]
    {
        let on = match which {
            0 => &mut s.hl_first_stream,
            1 => &mut s.hl_first_ever,
            _ => &mut s.hl_suspicious,
        };
        g.row(ui, label, None, |ui| {
            let (r, _) = ui.allocate_exact_size(vec2(48.0, KEY), Sense::hover());
            if widgets::switch(ui, r, Id::unique(("hl", which)), *on).clicked() {
                *on = !*on;
            }
            flag_preview(ui, flag);
        });
    }
    g.end(ui);
    if q.is_empty() {
        note(ui, "Highlighted messages get a tinted row, an edge and a label, as on Twitch. Restricted people show in red, monitored ones in sun. Turn highlights off for one person from their card.");
    }
    if q.is_empty() && reset(ui, "highlights") {
        let d = Settings::default();
        s.hl_mention = d.hl_mention;
        s.hl_first_stream = d.hl_first_stream;
        s.hl_first_ever = d.hl_first_ever;
        s.hl_suspicious = d.hl_suspicious;
    }
}

/// What the Account and About sections ask the app to do.
enum WinAsk {
    Reconnect,
    SignOut,
    Restart,
    Check,
    /// Kick or YouTube: sign in with this Client ID and secret, sign out, or stop waiting.
    PlatformIn(Platform, String, String),
    PlatformOut(Platform),
    PlatformCancel(Platform),
    /// Your own Kick and YouTube chats were joined into your tab, or taken out.
    SyncMerged,
    /// Sign in to Moomu, stop waiting for the browser, or sign out.
    MoomuIn,
    MoomuCancel,
    MoomuOut,
}

/// What each platform needs to sign in: where its apps are made, and what to set there.
fn platform_help(plat: Platform) -> (&'static str, &'static str) {
    match plat {
        Platform::Kick => (
            "https://kick.com/settings/developer",
            "Make an app in Kick's developer settings with http://localhost:51743/kick as its redirect URL, then paste its Client ID and secret here.",
        ),
        _ => (
            "https://console.cloud.google.com/apis/credentials",
            "In a Google Cloud project with the YouTube Data API v3 turned on, make an OAuth client of the type Desktop app, then paste its Client ID and secret here.",
        ),
    }
}

impl App {
    /// Kick or YouTube: who is signed in, or the app's Client ID and secret and a key to sign in.
    fn platform_account(&self, ui: &mut egui::Ui, plat: Platform, q: &str, asks: &mut Vec<WinAsk>) {
        use crate::ui_events::AccountState;
        let c = p();
        let acc = self.accounts.get(&plat).cloned().unwrap_or_default();
        let pname = plat.name();
        let mut g = Group::new(pname, q);
        let (hue, tag_label, title, sub): (Option<Hue>, &str, String, String) = match &acc.state {
            AccountState::Off => (None, "Signed out", "Not signed in".into(), format!("Sign in to read and send {pname} chat here.")),
            AccountState::Waiting => (Some(Hue::Grey), "Waiting", "Finish in your browser".into(), "Allow Moomu Chat on the page that opened.".into()),
            AccountState::On { name, moomu: true, .. } => (Some(Hue::Accent), "Connected", name.clone(), "Kept signed in by Moomu".into()),
            AccountState::On { name, .. } => (Some(Hue::Accent), "Connected", name.clone(), "Signed in on this computer".into()),
            AccountState::Failed(why) => (Some(Hue::Grey), "Not connected", "Not signed in".into(), why.clone()),
        };
        let avatar = match &acc.state {
            AccountState::On { avatar, .. } if !avatar.is_empty() => self.images.get(avatar),
            _ => None,
        };
        let mark = plat.mark();
        g.custom(ui, &format!("{pname} account signed in name"), |ui| {
            let w = ui.available_width();
            let (r, _) = ui.allocate_exact_size(vec2(w, 56.0), Sense::hover());
            let av = Rect::from_min_size(pos2(r.left(), r.center().y - 16.0), vec2(32.0, 32.0));
            match &avatar {
                Some(a) => {
                    ui.put(av, egui::Image::new((a.frame(0).0.id(), av.size())).corner_radius(16));
                }
                None => {
                    if let Some((icon, h)) = crate::platform::parse_mark(&mark.src) {
                        let (fill, ink) = super::mark_colors(h);
                        ui.painter().rect_filled(av, R_SM, fill);
                        icons::paint(ui.painter(), icon, av.center(), if icons::is_solid(icon) { 24.0 } else { 20.0 }, ink);
                    }
                }
            }
            let tw = widgets::tag_width(ui.painter(), tag_label);
            let text_w = (w - 32.0 - 16.0 - tw - 16.0).max(40.0);
            let n = widgets::one_line(ui.painter(), title.clone(), text_m(14.0), c.ink, text_w);
            ui.painter().galley(pos2(av.right() + 16.0, r.top() + 8.0), n, c.ink);
            let s = widgets::one_line(ui.painter(), sub.clone(), theme::text(13.0), c.muted, text_w);
            ui.painter().galley(pos2(av.right() + 16.0, r.top() + 28.0), s, c.muted);
            widgets::tag(ui.painter(), pos2(r.right() - tw, r.center().y - 12.0), hue, Glyph::Dot, tag_label);
        });
        let signing_in = matches!(acc.state, AccountState::Off | AccountState::Failed(_));
        let id_key = Id::unique(("plat-client-id", pname));
        let secret_key = Id::unique(("plat-client-secret", pname));
        if signing_in {
            let mut id_text: String = ui.ctx().data(|d| d.get_temp(id_key)).unwrap_or_else(|| acc.client_id.clone());
            let mut secret: String = ui.ctx().data(|d| d.get_temp(secret_key)).unwrap_or_default();
            g.row(ui, "Client ID", None, |ui| {
                let (r, _) = ui.allocate_exact_size(vec2(260.0, KEY), Sense::hover());
                let f = Rect::from_center_size(r.center(), vec2(r.width(), 32.0));
                widgets::field_at(ui, f, id_key.with("f"), &mut id_text, "Paste it here", mono(13.0), true, false);
            });
            let hint = if acc.has_secret && id_text.trim() == acc.client_id { "Saved" } else { "Paste it here" };
            g.row(ui, "Client secret", None, |ui| {
                let (r, _) = ui.allocate_exact_size(vec2(260.0, KEY), Sense::hover());
                let f = Rect::from_center_size(r.center(), vec2(r.width(), 32.0));
                widgets::secret_at(ui, f, secret_key.with("f"), &mut secret, hint, mono(13.0), true);
            });
            let ready = !id_text.trim().is_empty() && (!secret.trim().is_empty() || (acc.has_secret && id_text.trim() == acc.client_id));
            ui.ctx().data_mut(|d| {
                d.insert_temp(id_key, id_text.clone());
                d.insert_temp(secret_key, secret.clone());
            });
            g.end(ui);
            if q.is_empty() {
                let (console, help) = platform_help(plat);
                ui.add_space(16.0);
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), KEY), Sense::hover());
                let label = format!("Sign in with {pname}");
                let a = widgets::key_width(ui, &label, None);
                if widgets::key_at(ui, Rect::from_min_size(r.min, vec2(a, KEY)), Id::unique(("plat-in", pname)), &label, None, Tone::Primary, ready).clicked() {
                    ui.ctx().data_mut(|d| d.remove::<String>(secret_key));
                    asks.push(WinAsk::PlatformIn(plat, id_text.trim().to_string(), secret.trim().to_string()));
                }
                let b = widgets::key_width(ui, "Get a Client ID", Some("ext"));
                if widgets::key_at(
                    ui,
                    Rect::from_min_size(pos2(r.left() + a + 8.0, r.top()), vec2(b, KEY)),
                    Id::unique(("plat-console", pname)),
                    "Get a Client ID",
                    Some("ext"),
                    Tone::Quiet,
                    true,
                )
                .clicked()
                {
                    let _ = open::that_detached(console);
                }
                note(ui, help);
            }
            return;
        }
        g.end(ui);
        if !q.is_empty() {
            return;
        }
        ui.add_space(16.0);
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), KEY), Sense::hover());
        if acc.state == AccountState::Waiting {
            let a = widgets::key_width(ui, "Cancel", None);
            if widgets::key_at(ui, Rect::from_min_size(r.min, vec2(a, KEY)), Id::unique(("plat-cancel", pname)), "Cancel", None, Tone::Plain, true).clicked() {
                asks.push(WinAsk::PlatformCancel(plat));
            }
        } else {
            let a = widgets::key_width(ui, "Sign out", Some("logout"));
            if widgets::key_at(
                ui,
                Rect::from_min_size(r.min, vec2(a, KEY)),
                Id::unique(("plat-out", pname)),
                "Sign out",
                Some("logout"),
                Tone::QuietDanger,
                true,
            )
            .clicked()
            {
                asks.push(WinAsk::PlatformOut(plat));
            }
        }
    }

    /// Moomu: Kick only hands chat to web servers, so your own Kick chat comes in from moomu.live.
    fn moomu_account(&self, ui: &mut egui::Ui, q: &str, asks: &mut Vec<WinAsk>) {
        use crate::ui_events::MoomuState;
        let c = p();
        let mut g = Group::new("Moomu", q);
        let (hue, tag_label, title, sub): (Option<Hue>, &str, String, String) = match &self.moomu {
            MoomuState::Off => (None, "Signed out", "Not signed in".into(), "Sign in once to stay signed in to Twitch and Kick for good.".into()),
            MoomuState::Waiting { code } => {
                (Some(Hue::Grey), "Waiting", "Finish in your browser".into(), format!("Allow Moomu Chat on the page that opened. It shows {code}."))
            }
            MoomuState::On { name, control, live } => (
                Some(if *live { Hue::Accent } else { Hue::Grey }),
                if *live { "Connected" } else { "Connecting" },
                name.clone(),
                if *control { "Using Moomu Control's sign-in on this computer".into() } else { "Signed in on this computer".into() },
            ),
            MoomuState::Failed(why) => (Some(Hue::Grey), "Not connected", "Not signed in".into(), why.clone()),
        };
        g.custom(ui, "Moomu account signed in name Kick", |ui| {
            let w = ui.available_width();
            let (r, _) = ui.allocate_exact_size(vec2(w, 56.0), Sense::hover());
            let av = Rect::from_min_size(pos2(r.left(), r.center().y - 16.0), vec2(32.0, 32.0));
            ui.painter().rect_filled(av, R_SM, c.sunk);
            icons::paint(ui.painter(), "snout", av.center(), 20.0, c.ink);
            let tw = widgets::tag_width(ui.painter(), tag_label);
            let text_w = (w - 32.0 - 16.0 - tw - 16.0).max(40.0);
            let n = widgets::one_line(ui.painter(), title.clone(), text_m(14.0), c.ink, text_w);
            ui.painter().galley(pos2(av.right() + 16.0, r.top() + 8.0), n, c.ink);
            let s = widgets::one_line(ui.painter(), sub.clone(), theme::text(13.0), c.muted, text_w);
            ui.painter().galley(pos2(av.right() + 16.0, r.top() + 28.0), s, c.muted);
            widgets::tag(ui.painter(), pos2(r.right() - tw, r.center().y - 12.0), hue, Glyph::Dot, tag_label);
        });
        g.end(ui);
        if !q.is_empty() {
            return;
        }
        ui.add_space(16.0);
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), KEY), Sense::hover());
        match &self.moomu {
            MoomuState::Off | MoomuState::Failed(_) => {
                let label = "Sign in with Moomu";
                let a = widgets::key_width(ui, label, None);
                if widgets::key_at(ui, Rect::from_min_size(r.min, vec2(a, KEY)), Id::unique("moomu-in"), label, None, Tone::Primary, true).clicked() {
                    asks.push(WinAsk::MoomuIn);
                }
            }
            MoomuState::Waiting { .. } => {
                let a = widgets::key_width(ui, "Cancel", None);
                if widgets::key_at(ui, Rect::from_min_size(r.min, vec2(a, KEY)), Id::unique("moomu-cancel"), "Cancel", None, Tone::Plain, true).clicked() {
                    asks.push(WinAsk::MoomuCancel);
                }
            }
            MoomuState::On { .. } => {
                let a = widgets::key_width(ui, "Sign out", Some("logout"));
                if widgets::key_at(ui, Rect::from_min_size(r.min, vec2(a, KEY)), Id::unique("moomu-out"), "Sign out", Some("logout"), Tone::QuietDanger, true)
                    .clicked()
                {
                    asks.push(WinAsk::MoomuOut);
                }
            }
        }
        note(ui, "Moomu keeps your Twitch and Kick sign-ins and renews them, so Moomu Chat and Moomu Control never ask again. Your own Kick chat comes in through moomu.live too. Moomu Control's sign-in works here as well, and signing out here leaves Moomu Control signed in.");
    }

    /// How Kick and YouTube sit beside Twitch.
    fn platforms(&self, ui: &mut egui::Ui, s: &mut Settings, q: &str, asks: &mut Vec<WinAsk>) {
        let mut g = Group::new("Kick and YouTube", q);
        let merge = s.merge_own;
        g.switch(ui, "Show my Kick and YouTube chats in my tab", Some("Your own chats on every platform you signed in to, in one list."), &mut s.merge_own);
        if merge != s.merge_own {
            asks.push(WinAsk::SyncMerged);
        }
        g.switch(ui, "Send to every platform", Some("Messages from your own tab go out on every platform in it."), &mut s.send_everywhere);
        g.switch(ui, "Platform marks", Some("A small square on each line saying where it came from."), &mut s.platform_marks);
        g.end(ui);
        if q.is_empty() {
            note(ui, "Kick and YouTube tabs open from the + key: paste a kick.com or youtube.com link. YouTube counts every read and send against a daily limit for your Google project.");
        }
    }

    fn account(&self, ui: &mut egui::Ui, s: &mut Settings, q: &str, asks: &mut Vec<WinAsk>) {
        let c = p();
        let mut g = Group::new("Twitch", q);
        let name = self.me_profile.as_ref().map(|p| p.name.clone()).or_else(|| self.me.as_ref().map(|m| m.login.clone()));
        let (tag_hue, tag_label) = match (&self.me, &self.problem, self.retrying) {
            (None, ..) => (None, "Signed out"),
            (_, _, true) => (Some(Hue::Grey), "Reconnecting"),
            (_, Some((Problem::Rejected, _)), _) => (Some(Hue::Grey), "Signed out by Twitch"),
            (_, Some((Problem::Scopes, _)), _) => (Some(Hue::Grey), "Needs permissions"),
            (_, Some((Problem::Offline, _)), _) => (Some(Hue::Grey), "Can't reach Twitch"),
            (_, Some((Problem::Allow, _)), _) => (Some(Hue::Grey), "Needs Twitch's OK"),
            _ => (Some(Hue::Accent), "Connected"),
        };
        let avatar = self.me_profile.as_ref().filter(|p| !p.avatar.is_empty()).and_then(|p| self.images.get(&p.avatar));
        g.custom(ui, "Account signed in name", |ui| {
            let w = ui.available_width();
            let (r, _) = ui.allocate_exact_size(vec2(w, 56.0), Sense::hover());
            let av = Rect::from_min_size(pos2(r.left(), r.center().y - 16.0), vec2(32.0, 32.0));
            match &avatar {
                Some(a) => {
                    ui.put(av, egui::Image::new((a.frame(0).0.id(), av.size())).corner_radius(16));
                }
                None => {
                    ui.painter().circle_filled(av.center(), 16.0, c.bar);
                    icons::paint(ui.painter(), "user", av.center(), 16.0, c.ink2);
                }
            }
            let tw = widgets::tag_width(ui.painter(), tag_label);
            let text_w = (w - 32.0 - 16.0 - tw - 16.0).max(40.0);
            let n = widgets::one_line(ui.painter(), name.clone().unwrap_or_else(|| "Not signed in".into()), text_m(14.0), c.ink, text_w);
            ui.painter().galley(pos2(av.right() + 16.0, r.top() + 8.0), n, c.ink);
            let sub = widgets::one_line(
                ui.painter(),
                match &self.me {
                    Some(m) if m.moomu => "Kept signed in by Moomu",
                    Some(_) => "Signed in on this computer",
                    None => "Sign in from the main window",
                },
                theme::text(13.0),
                c.muted,
                text_w,
            );
            ui.painter().galley(pos2(av.right() + 16.0, r.top() + 28.0), sub, c.muted);
            widgets::tag(ui.painter(), pos2(r.right() - tw, r.center().y - 12.0), tag_hue, Glyph::Dot, tag_label);
        });
        let by_moomu = self.me.as_ref().is_some_and(|m| m.moomu);
        if !by_moomu {
            let client = if self.saved_client_id.is_empty() { "None yet".to_string() } else { self.saved_client_id.clone() };
            g.row(ui, "Client ID", None, |ui| {
                let g = widgets::one_line(ui.painter(), client.clone(), mono(13.0), c.ink2, 260.0);
                let (r, _) = ui.allocate_exact_size(vec2(g.size().x, KEY), Sense::hover());
                ui.painter().galley(pos2(r.left(), r.center().y - g.size().y / 2.0), g, c.ink2);
            });
        }
        g.end(ui);
        if self.me.is_some() && q.is_empty() {
            ui.add_space(24.0);
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), KEY), Sense::hover());
            let a = if by_moomu { -8.0 } else { widgets::key_width(ui, "Reconnect account", Some("refresh")) };
            if !by_moomu
                && widgets::key_at(
                    ui,
                    Rect::from_min_size(r.min, vec2(a, KEY)),
                    Id::unique("acc-reconnect"),
                    "Reconnect account",
                    Some("refresh"),
                    Tone::Plain,
                    true,
                )
                .clicked()
            {
                asks.push(WinAsk::Reconnect);
            }
            let b = widgets::key_width(ui, "Sign out", Some("logout"));
            if widgets::key_at(
                ui,
                Rect::from_min_size(pos2(r.left() + a + 8.0, r.top()), vec2(b, KEY)),
                Id::unique("acc-signout"),
                "Sign out",
                Some("logout"),
                Tone::QuietDanger,
                true,
            )
            .clicked()
            {
                asks.push(WinAsk::SignOut);
            }
            note(
                ui,
                if by_moomu {
                    "Moomu keeps Twitch and Kick signed in for Moomu Chat and Moomu Control, so they never ask again. Signing out here signs this computer out of Moomu too."
                } else {
                    "Reconnect account signs you out and straight back in, so Twitch asks for every permission again."
                },
            );
        }
        for plat in [Platform::Kick, Platform::YouTube] {
            self.platform_account(ui, plat, q, asks);
        }
        self.moomu_account(ui, q, asks);
        self.platforms(ui, s, q, asks);
    }

    fn about(&self, ui: &mut egui::Ui, s: &mut Settings, q: &str, now: f64, asks: &mut Vec<WinAsk>) {
        let c = p();
        let mut g = Group::new("Moomu Chat", q);
        g.row(ui, "Version", None, |ui| {
            let g = ui.painter().layout_no_wrap(env!("CARGO_PKG_VERSION").to_string(), mono(13.0), c.muted);
            let (r, _) = ui.allocate_exact_size(vec2(g.size().x, KEY), Sense::hover());
            ui.painter().galley(pos2(r.left(), r.center().y - g.size().y / 2.0), g, c.muted);
        });
        match &self.update {
            Some(v) => {
                let title = format!("Moomu Chat {v} is ready");
                let updating = self.updating;
                g.row(ui, &title, Some("It restarts in a few seconds and opens your chat where it was."), |ui| {
                    let label = if updating { "Updating\u{2026}" } else { "Restart to update" };
                    let kw = widgets::key_width(ui, label, Some("dl"));
                    let (r, _) = ui.allocate_exact_size(vec2(kw, KEY), Sense::hover());
                    if widgets::key_at(ui, r, Id::unique("about-restart"), label, Some("dl"), Tone::Primary, !updating).clicked() {
                        asks.push(WinAsk::Restart);
                    }
                });
            }
            None => {
                let checked = match self.checked_at {
                    Some(t) if now - t < 60.0 => "Checked just now".to_string(),
                    Some(t) if now - t < 3600.0 => {
                        format!("Checked {} min ago", ((now - t) / 60.0) as u32)
                    }
                    _ => "Checks by itself every few hours".to_string(),
                };
                g.row(ui, "Up to date", Some(&checked), |ui| {
                    let kw = widgets::key_width(ui, "Check now", None);
                    let (r, _) = ui.allocate_exact_size(vec2(kw, KEY), Sense::hover());
                    if widgets::key_at(ui, r, Id::unique("about-check"), "Check now", None, Tone::Quiet, true).clicked() {
                        asks.push(WinAsk::Check);
                    }
                });
            }
        }
        g.switch(ui, "Update when Moomu Chat closes", Some("A downloaded update installs as you close the window."), &mut s.auto_update);
        g.end(ui);
    }

    /// The Settings window, as its own native window where the system allows it.
    pub(super) fn settings_window(&mut self, ctx: &egui::Context) {
        if self.settings_open.is_none() {
            return;
        }
        let builder = egui::ViewportBuilder::default()
            .with_title("Moomu Settings")
            .with_inner_size([760.0, 520.0])
            .with_min_inner_size([480.0, 400.0])
            .with_decorations(false)
            .with_resizable(true);
        let id = egui::ViewportId::from_hash_of("moomu-settings");
        ctx.show_viewport_immediate(id, builder, |ui, class| self.settings_ui(ui, class));
    }

    fn settings_ui(&mut self, ui: &mut egui::Ui, class: egui::ViewportClass) {
        let ctx = ui.ctx().clone();
        let c = p();
        let Some(mut section) = self.settings_open else {
            return;
        };
        let full = if class == egui::ViewportClass::EmbeddedWindow { ui.max_rect() } else { ctx.content_rect() };
        let embedded = class == egui::ViewportClass::EmbeddedWindow;
        let now = ctx.input(|i| i.time);
        ui.painter().rect_filled(full, 0.0, c.side);
        let mut close = ctx.input(|i| i.viewport().close_requested());
        if close && !embedded {
            // Closing the window just hides Settings; the app keeps running.
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        }

        // Title bar: mark, wordmark, "Settings", close. It drags the window.
        let bar = Rect::from_min_size(full.min, vec2(full.width(), TITLEBAR));
        let drag = ui.interact(bar, Id::unique("settings-titlebar"), Sense::click_and_drag());
        if !embedded && drag.drag_started_by(egui::PointerButton::Primary) {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }
        super::chrome::brand(ui.painter(), bar.left() + 16.0, bar.center().y, "Settings");
        let xr = Rect::from_min_size(pos2(bar.right() - KEY - 2.0, bar.top() + (bar.height() - KEY) / 2.0), vec2(KEY, KEY));
        if widgets::icon_key(ui, xr, Id::unique("settings-close"), "win-close", 16.0, "Close", Tone::Quiet).clicked() {
            close = true;
        }

        let body = Rect::from_min_max(pos2(full.left(), bar.bottom()), full.max);
        let narrow = body.width() < 640.0;
        let mut asks: Vec<WinAsk> = Vec::new();
        let mut query = std::mem::take(&mut self.settings_query);
        // Sidebar, or a wrapping row of pills on top when narrow.
        let nav_rect =
            if narrow { Rect::from_min_max(body.min, pos2(body.right(), body.top())) } else { Rect::from_min_size(body.min, vec2(SIDEBAR, body.height())) };
        let mut nav_bottom = body.top();
        ui.scope_builder(
            UiBuilder::new().max_rect(if narrow {
                Rect::from_min_max(body.min + vec2(16.0, 8.0), pos2(body.right() - 16.0, body.bottom()))
            } else {
                nav_rect.shrink2(vec2(8.0, 8.0))
            }),
            |ui| {
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                let w = ui.available_width();
                let (fr, _) = ui.allocate_exact_size(vec2(if narrow { w.min(320.0) } else { w }, KEY), Sense::hover());
                let field = Rect::from_center_size(fr.center(), vec2(fr.width(), 32.0));
                widgets::field_at(ui, field, Id::unique("settings-search"), &mut query, "Search settings", theme::text(14.0), true, false);
                icons::paint(ui.painter(), "search", pos2(field.right() - 16.0, field.center().y), 16.0, c.muted);
                ui.add_space(8.0);
                let mut pill = |ui: &mut egui::Ui, s: Section, r: Rect| {
                    let on = s == section && query.is_empty();
                    let id = Id::unique(("nav", s.title()));
                    let resp = ui.interact(r, id, Sense::click());
                    let pr = Rect::from_center_size(r.center(), vec2(r.width(), 32.0));
                    let t = hover_t(ui.ctx(), id.with("h"), resp.hovered());
                    let fill = if on {
                        c.barh
                    } else if resp.is_pointer_button_down_on() {
                        c.barp
                    } else {
                        mix(Color32::TRANSPARENT, c.bar, t)
                    };
                    ui.painter().rect_filled(pr, R_MD, fill);
                    let ink = if on { c.ink } else { c.ink2 };
                    icons::paint(ui.painter(), s.icon(), pos2(pr.left() + 12.0 + 8.0, pr.center().y), 16.0, ink);
                    let font = if on { theme::text_m(14.0) } else { theme::text(14.0) };
                    ui.painter().text(pos2(pr.left() + 12.0 + 16.0 + 8.0, pr.center().y), Align2::LEFT_CENTER, s.title(), font, ink);
                    widgets::focus_ring(ui, pr, &resp, R_MD);
                    if resp.hovered() {
                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                    }
                    if resp.clicked() {
                        section = s;
                        query.clear();
                    }
                };
                if narrow {
                    let mut x = ui.cursor().left();
                    let left = x;
                    let mut y = ui.cursor().top();
                    for s in SECTIONS {
                        let tw = ui.painter().layout_no_wrap(s.title().into(), theme::text(14.0), c.ink).size().x + 12.0 + 16.0 + 8.0 + 12.0;
                        if x > left && x + tw > left + w {
                            x = left;
                            y += KEY;
                        }
                        pill(ui, s, Rect::from_min_size(pos2(x, y), vec2(tw, KEY)));
                        x += tw + 4.0;
                    }
                    nav_bottom = y + KEY + 8.0;
                } else {
                    for s in SECTIONS {
                        let (r, _) = ui.allocate_exact_size(vec2(w, KEY), Sense::hover());
                        pill(ui, s, r);
                    }
                }
            },
        );

        // The content on pane fill, top-left radius 8.
        let pane = if narrow {
            Rect::from_min_max(pos2(body.left(), nav_bottom), body.max)
        } else {
            Rect::from_min_max(pos2(body.left() + SIDEBAR, body.top()), body.max)
        };
        ui.painter().rect_filled(pane, CornerRadius { nw: if narrow { 0 } else { 8 }, ne: 0, sw: 0, se: 0 }, c.pane);
        let mut draft = crate::settings::get().as_ref().clone();
        ui.scope_builder(UiBuilder::new().max_rect(pane), |ui| {
            egui::ScrollArea::vertical().id_salt(("settings-scroll", section.title(), query.is_empty())).auto_shrink([false, false]).show(ui, |ui| {
                let w = (pane.width() - 64.0).clamp(200.0, COLUMN);
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                egui::Frame::new().inner_margin(egui::Margin { left: 32, right: 32, top: 24, bottom: 32 }).show(ui, |ui| {
                    ui.set_width(w);
                    let (title, lede) = if query.is_empty() {
                        (section.title().to_string(), section.lede().to_string())
                    } else {
                        (format!("Results for \u{201c}{}\u{201d}", query.trim()), "Rows from every section that match.".to_string())
                    };
                    let g = widgets::one_line(ui.painter(), title, head(24.0), c.ink, w);
                    let (r, _) = ui.allocate_exact_size(vec2(w, 32.0), Sense::hover());
                    ui.painter().galley(pos2(r.left(), r.center().y - g.size().y / 2.0), g, c.ink);
                    let g = widgets::wrapped(ui.painter(), lede, theme::text(13.0), c.muted, w, 2);
                    let (r, _) = ui.allocate_exact_size(vec2(w, g.size().y.max(20.0)), Sense::hover());
                    ui.painter().galley(r.min, g, c.muted);
                    let q = query.trim().to_string();
                    let start = ui.cursor().top();
                    let show = |s: Section| q.is_empty() && s == section || !q.is_empty();
                    if show(Section::General) {
                        general(ui, &mut draft, &q);
                    }
                    if show(Section::Links) {
                        links(ui, &mut draft, &q);
                    }
                    if show(Section::Ignores) {
                        ignores(ui, &mut draft, &q);
                    }
                    if show(Section::Highlights) {
                        highlights(ui, &mut draft, &q);
                    }
                    if show(Section::Account) {
                        self.account(ui, &mut draft, &q, &mut asks);
                    }
                    if show(Section::About) {
                        self.about(ui, &mut draft, &q, now, &mut asks);
                    }
                    if !q.is_empty() && ui.cursor().top() <= start + 1.0 {
                        ui.add_space(24.0);
                        let (r, _) = ui.allocate_exact_size(vec2(w, 20.0), Sense::hover());
                        ui.painter().text(pos2(r.left(), r.center().y), Align2::LEFT_CENTER, "No settings match.", theme::text(14.0), c.muted);
                    }
                });
            });
        });
        self.settings_query = query;
        self.settings_open = Some(section);
        if draft != *crate::settings::get() {
            crate::settings::set(draft);
            ctx.request_repaint();
        }
        for a in asks {
            match a {
                WinAsk::Reconnect => self.reconnect_account(),
                WinAsk::SignOut => self.sign_out(),
                WinAsk::Restart => self.restart_to_update(),
                WinAsk::Check => {
                    self.checked_at = Some(now);
                    let b = self.backend.clone();
                    self.spawn(async move { b.check_for_update().await });
                }
                WinAsk::PlatformIn(plat, id, secret) => {
                    let b = self.backend.clone();
                    self.spawn(async move { b.platform_sign_in(plat, id, secret).await });
                }
                WinAsk::PlatformOut(plat) => {
                    let b = self.backend.clone();
                    self.spawn(async move { b.platform_sign_out(plat).await });
                }
                WinAsk::PlatformCancel(plat) => {
                    let b = self.backend.clone();
                    self.spawn(async move { b.cancel_platform_sign_in(plat).await });
                }
                WinAsk::SyncMerged => {
                    let b = self.backend.clone();
                    self.spawn(async move { b.sync_merged().await });
                }
                WinAsk::MoomuIn => {
                    let b = self.backend.clone();
                    self.spawn(async move { b.moomu_sign_in().await });
                }
                WinAsk::MoomuCancel => {
                    let b = self.backend.clone();
                    self.spawn(async move { b.cancel_moomu_sign_in().await });
                }
                WinAsk::MoomuOut => {
                    let b = self.backend.clone();
                    self.spawn(async move { b.moomu_sign_out().await });
                }
            }
        }
        if !embedded {
            self.edges(&ctx);
        }
        let esc = ctx.input(|i| i.key_pressed(Key::Escape)) && ctx.memory(|m| m.focused().is_none());
        if close || esc {
            self.settings_open = None;
        }
    }
}
