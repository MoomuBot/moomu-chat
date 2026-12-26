//! The Settings window: a floating window of its own with a sidebar of sections, a search that
//! finds rows across all of them, and panels of rows with their controls on one right edge.

use super::widgets::{self, Tone};
use super::*;
use crate::moomu::Page;
use crate::platform::Platform;
use crate::settings::{Pattern, Settings};

#[derive(Clone, Copy, PartialEq)]
pub enum Section {
    General,
    Chat,
    Links,
    Ignores,
    Highlights,
    Account,
    About,
}

const SECTIONS: [Section; 7] = [Section::General, Section::Chat, Section::Account, Section::Highlights, Section::Ignores, Section::Links, Section::About];

impl Section {
    fn title(self) -> &'static str {
        match self {
            Section::General => "Appearance",
            Section::Chat => "Reading",
            Section::Links => "Links",
            Section::Ignores => "Filters",
            Section::Highlights => "Highlights",
            Section::Account => "Accounts",
            Section::About => "About",
        }
    }
    fn icon(self) -> &'static str {
        match self {
            Section::General => "sliders",
            Section::Chat => "chat",
            Section::Links => "link",
            Section::Ignores => "ban",
            Section::Highlights => "spark",
            Section::Account => "user",
            Section::About => "info",
        }
    }
    fn lede(self) -> &'static str {
        match self {
            Section::General => "Interface font, scale, theme and motion.",
            Section::Chat => "Message style, chat history and writing.",
            Section::Links => "Previews of the pages people link in chat.",
            Section::Ignores => "People and words you don't want to see.",
            Section::Highlights => "Choose which messages stand out as you read.",
            Section::Account => "Manage sign-ins and choose where messages go.",
            Section::About => "Your version of Moomu Chat and its updates.",
        }
    }
}

/// The sections list: 16 each side, lined up with the title bar's logo, and 192 for the
/// search field and the sections.
const SIDEBAR: f32 = 204.0;
/// One section in the list, and the gap between rows of sections when they wrap on top.
const NAV_ROW: f32 = 36.0;
const COLUMN: f32 = 640.0;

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
                ui.add_space(22.0);
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 16.0), Sense::hover());
                ui.painter().text(pos2(r.left(), r.center().y), Align2::LEFT_CENTER, self.title, text_sb(14.0), c.ink);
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
        self.place_row(ui, label, desc, false, control);
    }

    fn place_row(&mut self, ui: &mut egui::Ui, label: &str, desc: Option<&str>, toggle: bool, control: impl FnOnce(&mut egui::Ui)) {
        if !self.matches(label, desc) {
            return;
        }
        self.begin(ui);
        let c = p();
        let w = ui.available_width();
        if !toggle && w < 342.0 {
            let title = widgets::wrapped(ui.painter(), label, text_m(13.0), c.ink, w - 32.0, 3);
            let info = desc.map(|d| widgets::wrapped(ui.painter(), d, theme::text(12.0), c.muted, w - 32.0, 5));
            let h = title.size().y + info.as_ref().map_or(0.0, |g| g.size().y + 3.0) + KEY + 24.0;
            let (row, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
            let top = row.min + vec2(16.0, 10.0);
            let by = top.y + title.size().y + 3.0;
            ui.painter().galley(top, title, c.ink);
            if let Some(g) = info {
                ui.painter().galley(pos2(top.x, by), g, c.muted);
            }
            let controls = Rect::from_min_size(pos2(top.x, row.bottom() - KEY - 8.0), vec2(w - 32.0, KEY));
            let mut child = ui.new_child(UiBuilder::new().max_rect(controls).layout(egui::Layout::left_to_right(egui::Align::Center)));
            control(&mut child);
            return;
        }
        let h = if toggle {
            let text_w = w - 92.0;
            let title = widgets::wrapped(ui.painter(), label, text_m(13.0), c.ink, text_w, 3);
            let desc_h = desc.map_or(0.0, |d| widgets::wrapped(ui.painter(), d, theme::text(12.0), c.muted, text_w, 6).size().y + 3.0);
            (title.size().y + desc_h + 20.0).max(46.0)
        } else if desc.is_some() {
            76.0
        } else {
            46.0
        };
        // Lay the control out first so the label knows how wide it may be.
        let (rect, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
        let ctrl = rect.shrink2(vec2(16.0, 0.0));
        // Drawing controls inside an already allocated slot must not change the parent
        // cursor. Finishing the row at the control would clip multiline descriptions.
        let slot = Rect::from_center_size(ctrl.center(), vec2(ctrl.width(), KEY));
        let mut child = ui.new_child(UiBuilder::new().max_rect(slot).layout(egui::Layout::right_to_left(egui::Align::Center)));
        child.spacing_mut().item_spacing.x = 8.0;
        control(&mut child);
        let used = child.min_rect().width();
        let text_w = (ctrl.width() - used - 12.0).max(40.0);
        let painter = ui.painter();
        match desc {
            None => {
                let g = widgets::wrapped(painter, label, theme::text(13.0), c.ink, text_w, 2);
                painter.galley(pos2(ctrl.left(), rect.center().y - g.size().y / 2.0), g, c.ink);
            }
            Some(d) => {
                let g = widgets::wrapped(painter, label, text_m(13.0), c.ink, text_w, 2);
                let desc = widgets::wrapped(painter, d, theme::text(12.0), c.muted, text_w, if toggle { 6 } else { 2 });
                let top = rect.center().y - (g.size().y + desc.size().y + 3.0) * 0.5;
                let y = top + g.size().y + 3.0;
                painter.galley(pos2(ctrl.left(), top), g, c.ink);
                painter.galley(pos2(ctrl.left(), y), desc, c.muted);
            }
        }
    }

    fn switch(&mut self, ui: &mut egui::Ui, label: &str, desc: Option<&str>, on: &mut bool) {
        let id = Id::unique(("set-switch", label));
        self.place_row(ui, label, desc, true, |ui| {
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
            if choices.len() <= 3 && choices.iter().all(|s| s.len() <= 8) && ui.available_width() > 400.0 {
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

    /// A row of free content that draws its own padding, like an account.
    fn custom_flush(&mut self, ui: &mut egui::Ui, label: &str, content: impl FnOnce(&mut egui::Ui)) {
        if !self.matches(label, None) {
            return;
        }
        self.begin(ui);
        let w = ui.available_width();
        ui.scope_builder(
            UiBuilder::new().max_rect(Rect::from_min_size(ui.cursor().min, vec2(w, f32::INFINITY))).layout(egui::Layout::top_down(egui::Align::Min)),
            content,
        );
    }

    /// Fills the panel behind the rows that were drawn.
    fn end(self, ui: &mut egui::Ui) {
        if let Some((idx, top)) = self.bg {
            let r = Rect::from_min_max(pos2(ui.max_rect().left(), top), pos2(ui.max_rect().right(), ui.cursor().top()));
            ui.painter().set(idx, egui::epaint::RectShape::filled(r, R_MD, p().panel));
            ui.painter().rect_stroke(r, R_MD, Stroke::new(1., p().line), egui::StrokeKind::Inside);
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
        let g = widgets::one_line(ui.painter(), b.clone(), theme::text(13.0), c.ink, w - kw - 16.0);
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

// Use the same wrapping, line heights, highlights and emote dimensions as the timeline.
// The sample emote is painted locally, without fetching anything from a channel.
fn sample(ui: &mut egui::Ui, images: &Images) {
    let colors = HashMap::new();
    let cx = LayoutCx { colors: &colors, shared: &[], avatars: &colors, room_id: "", room_name: "", mixed: true };
    let row = Row::new(
        0,
        ChatEvent::Msg {
            id: String::new(),
            login: String::new(),
            name: "MapleAfterMidnight".into(),
            color: "#2a92ff".into(),
            badges: vec![],
            action: false,
            hl: true,
            reply_me: false,
            first: false,
            reply: None,
            ts: super::band::wall_ms(),
            old: false,
            source: None,
            origin: None,
            paid: None,
            parts: vec![
                Part::Mention { v: "@you".into(), login: "you".into() },
                Part::Text { v: " !song  012Il  你好  שלום  ".into() },
                Part::Emote {
                    code: "Wave".into(),
                    layers: vec![],
                    e: crate::emotes::Emote { src: String::new(), srcset: String::new(), w: 32, h: 32, zw: false, by: "Sample", global: false },
                },
            ],
        },
    );
    let width = ui.available_width();
    let l = layout_row(&row, width, ui.painter(), images, &cx);
    let (r, _) = ui.allocate_exact_size(vec2(width, l.height), Sense::hover());
    let painter = ui.painter_at(r);
    if let Some(t) = l.tint {
        painter.rect_filled(r, R_SM, t.wash(false));
        painter.vline(r.left(), r.y_range(), Stroke::new(2., t.edge()));
    }
    for it in l.items {
        let rect = it.rect.translate(r.min.to_vec2());
        match it.kind {
            ItemKind::Galley(g) => {
                painter.galley(rect.min, g, p().ink);
            }
            ItemKind::Mark { fill, ink, icon, .. } => {
                painter.rect_filled(rect, R_SM, fill);
                icons::paint(&painter, &icon, rect.center(), 14., ink);
            }
            ItemKind::Image { .. } => icons::paint(&painter, "smile", rect.center(), rect.height(), accent_text()),
            _ => {}
        }
    }
}

fn typography(ui: &mut egui::Ui, s: &mut Settings, q: &str, images: &Images, reading: bool) {
    let mut g = Group::new(if reading { "Message typography" } else { "Interface typography" }, q);
    if reading {
        g.choice(ui, "Message font", &["Use interface", "JetBrains Mono", "Inter", "System sans"], &mut s.read_font);
        g.stepper(ui, "Message size", None, &mut s.read_size, 12, 26, 1, "pt");
        g.choice(ui, "Line spacing", &["1.2", "1.3", "1.4", "1.5", "1.6", "1.7", "1.8"], &mut s.leading);
        g.choice(ui, "Padding", &["Compact", "Standard", "Spacious"], &mut s.density);
        g.switch(ui, "Semibold messages", None, &mut s.read_bold);
        g.switch(ui, "Emphasize names", None, &mut s.name_bold);
    } else {
        g.choice(ui, "Interface font", &["Inter + Jakarta", "Inter", "System sans", "JetBrains Mono"], &mut s.ui_font);
        g.choice(ui, "Interface scale", &["90%", "100%", "110%", "125%", "150%"], &mut s.ui_scale);
    }
    if reading || q.is_empty() {
        g.custom(ui, "Live preview sample", |ui| sample(ui, images));
        g.custom(ui, "Reset typography", |ui| {
            let (r, _) = ui.allocate_exact_size(vec2(widgets::key_width(ui, "Reset typography", None), KEY), Sense::hover());
            if widgets::key_at(ui, r, Id::unique("reset-type"), "Reset typography", None, Tone::Plain, true).clicked() {
                s.reset_type();
            }
        });
    }
    g.end(ui);
}

fn general(ui: &mut egui::Ui, s: &mut Settings, q: &str, images: &Images) {
    let mut g = Group::new("Window", q);
    g.choice(ui, "Theme", &["Dark", "Light", "System"], &mut s.theme);
    g.switch(ui, "Reduce motion", Some("Pause GIFs, emotes and interface animations."), &mut s.reduce_motion);
    if s.reduce_motion || !q.is_empty() {
        g.switch(ui, "Allow animated media", Some("Keep GIFs and emotes moving when motion is reduced."), &mut s.motion_override);
    }
    g.end(ui);
    typography(ui, s, q, images, false);
    if q.is_empty() {
        note(ui, "Message font, size, spacing and colors are in Reading.");
    }
}

fn chat_options(ui: &mut egui::Ui, s: &mut Settings, q: &str, images: &Images) {
    let q = if q.eq_ignore_ascii_case("chat") { "" } else { q };
    typography(ui, s, q, images, true);

    let mut g = Group::new("Live events", q);
    g.switch(ui, "Show Twitch polls", Some("Show polls above chat. YouTube polls and Twitch predictions are separate."), &mut s.show_twitch_polls);
    g.end(ui);

    let mut g = Group::new("Messages", q);
    g.switch(ui, "Show timestamps", None, &mut s.timestamps);
    if s.timestamps || !q.is_empty() {
        g.choice(ui, "Timestamp format", &["h:mm", "hh:mm", "h:mm AM", "h:mm:ss"], &mut s.time_format);
    }
    g.switch(ui, "Separate messages with lines", None, &mut s.separators);
    g.switch(ui, "Dim message history", None, &mut s.dim_history);
    g.switch(ui, "Show reply context", None, &mut s.reply_context);
    g.switch(ui, "Hide deleted messages", None, &mut s.hide_deleted);
    if !s.hide_deleted || !q.is_empty() {
        g.stepper(ui, "Deleted message length", Some("Set to 0 to keep the full text."), &mut s.deleted_len, 0, 500, 10, "chars");
    }
    g.switch(ui, "Show Shared Chat channel pictures", Some("Each message shows the picture of the channel it was sent in."), &mut s.shared_badge);
    g.end(ui);

    let mut g = Group::new("Viewer names", q);
    g.choice(ui, "Name colors", &["Soft", "Original", "Neutral"], &mut s.name_tone);
    g.switch(ui, "Bold @usernames", None, &mut s.bold_mentions);
    g.switch(ui, "Color @usernames", None, &mut s.color_mentions);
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

    let mut g = Group::new("Writing messages", q);
    g.switch(ui, "Show character count", Some("Always visible near the limit, even when this is off."), &mut s.show_length);
    g.switch(ui, "Complete usernames with Tab", None, &mut s.name_complete);
    g.switch(ui, "Add a comma after a name at the start", None, &mut s.mention_comma);
    g.switch(ui, "Complete emotes with Tab", None, &mut s.emote_complete);
    g.end(ui);

    let mut g = Group::new("Reading chat", q);
    g.choice(ui, "Scroll speed", &["0.5x", "0.75x", "1x", "1.5x", "2x", "3x"], &mut s.scroll_speed);
    g.choice(ui, "Scroll smoothness", &["Off", "Light", "Smooth", "Very smooth"], &mut s.scroll_smooth);
    g.switch(ui, "Pause while the pointer moves over chat", None, &mut s.pause_on_hover);
    g.switch(ui, "Mark tabs with unread messages", None, &mut s.unread_dots);
    g.end(ui);
    let mut g = Group::new("History", q);
    g.switch(ui, "Load Twitch history", Some("Fetch recent chat from recent-messages.robotty.de on connect."), &mut s.load_history);
    g.stepper(ui, "Twitch messages to load", Some("Recent chat search covers up to 800 retained rows per tab."), &mut s.history_limit, 50, 800, 50, "msgs");
    g.stepper(ui, "Messages kept per person", Some("For their card. Applies the next time chat opens."), &mut s.usercard_limit, 50, 5000, 50, "msgs");
    g.end(ui);

    if q.is_empty() && reset(ui, "chat-options") {
        let d = Settings::default();
        s.reset_reading();
        s.show_length = d.show_length;
        s.name_complete = d.name_complete;
        s.mention_comma = d.mention_comma;
        s.emote_complete = d.emote_complete;
        s.scroll_speed = d.scroll_speed;
        s.scroll_smooth = d.scroll_smooth;
        s.pause_on_hover = d.pause_on_hover;
        s.unread_dots = d.unread_dots;
        s.load_history = d.load_history;
        s.history_limit = d.history_limit;
        s.usercard_limit = d.usercard_limit;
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

fn ignores(app: &App, ui: &mut egui::Ui, s: &mut Settings, q: &str) {
    let mut g = Group::new("Blocked people", q);
    g.switch(ui, "Show blocked people's messages", Some("They show faded instead of hidden."), &mut s.show_blocked);
    let mut add = None;
    let mut remove = None;
    let blocked = s.blocked.clone();
    g.custom(ui, "Blocked list block unblock", |ui| {
        add = add_field(ui, Id::unique(("block-add", &s.owner_channel)), "Add someone to block", "Block");
        ui.add_space(8.0);
        remove = name_list(ui, &blocked, "Unblock", "No one is blocked.");
    });
    g.end(ui);
    if let Some(a) = add {
        let error_id = Id::unique(("block-error", &s.owner_channel));
        match app.resolve_block(&a) {
            Ok(key) => {
                s.block(&key);
                ui.ctx().data_mut(|d| d.remove::<String>(error_id));
            }
            Err(message) => {
                ui.ctx().data_mut(|d| {
                    d.insert_temp(Id::unique(("block-add", &s.owner_channel)), a);
                    d.insert_temp(error_id, message);
                });
            }
        }
    }
    if let Some(r) = remove {
        s.unblock(&r);
    }
    if q.is_empty() {
        let error = ui.ctx().data(|d| d.get_temp::<String>(Id::unique(("block-error", &s.owner_channel))));
        note(ui, error.as_deref().unwrap_or("Use a recent name, twitch:name, kick:name or yt:channelID. You can also block someone on their card."));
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
                Id::unique(("pat", &s.owner_channel, i)),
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
                widgets::field_at(ui, r, Id::unique(("rep", &s.owner_channel, i)), &mut pat.replacement, "Replacement", theme::text(16.0), true, false);
            }
            ui.add_space(8.0);
            let (r, _) = ui.allocate_exact_size(vec2(w, 32.0), Sense::hover());
            let mut x = r.left();
            for (label, act, show) in [("Move up", 0u8, i > 0), ("Move down", 1, i + 1 < n), ("Remove", 2, true)] {
                if !show {
                    continue;
                }
                let label = if w < 308.0 {
                    match act {
                        0 => "Up",
                        1 => "Down",
                        _ => label,
                    }
                } else {
                    label
                };
                let kw = widgets::small_key_width(ui, label);
                let tone = if act == 2 { Tone::QuietDanger } else { Tone::Plain };
                if widgets::small_key_at(ui, Rect::from_min_size(pos2(x, r.top()), vec2(kw, 32.0)), Id::unique(("pat-key", i, act)), label, tone, true)
                    .clicked()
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
    g.row(ui, "Quiet reading", Some("Keep mentions and safety alerts. Hide first-message highlights."), |ui| {
        let (r, _) = ui.allocate_exact_size(vec2(80., 32.), Sense::hover());
        if widgets::small_key_at(ui, r, Id::unique("quiet"), "Apply", Tone::Plain, true).clicked() {
            s.hl_first_ever = false;
            s.hl_first_stream = false;
            s.hl_mention = true;
            s.hl_suspicious = true;
        }
    });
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
        note(ui, "To mute highlights for a specific viewer, open their profile and choose Ignore highlights.");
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
    /// Twitch: sign out and straight back in through Moomu.
    Reconnect,
    /// Twitch: open the page where Twitch allows Moomu.
    Allow,
    /// Twitch, on a channel made with Kick or YouTube: link it on Moomu.
    TwitchLink,
    SignOut,
    Restart,
    Check,
    /// Kick or YouTube: sign in through Moomu, sign out, or stop waiting.
    PlatformIn(Platform),
    PlatformOut(Platform),
    PlatformCancel(Platform),
    /// Your own Kick and YouTube chats were joined into your tab, or taken out.
    SyncMerged,
    /// Sign in to Moomu, stop waiting for the browser, or sign out.
    MoomuIn,
    MoomuCancel,
    MoomuOut,
    Dashboard(Page),
}

/// One account in a settings panel, 56 tall as in Moomu Control: a 32 tile, the account's name,
/// where its sign-in stands under it, and at most one small key on the right. Returns true when
/// the key is pressed.
struct AccountRow<'a> {
    tile: Tile,
    title: String,
    status: String,
    /// The status needs you: it reads in the danger colour.
    alert: bool,
    key: Option<(&'a str, Tone, bool)>,
}

/// A row's key: its label, tone, whether it can be pressed, and what pressing it asks for.
type RowKey = (&'static str, Tone, bool, WinAsk);

enum Tile {
    Mark(crate::emotes::Badge),
    Snout,
}

impl AccountRow<'_> {
    fn show(self, ui: &mut egui::Ui, g: &mut Group, id: Id) -> bool {
        let c = p();
        let mut pressed = false;
        let label = format!("{} {} {}", self.title, self.status, g.title);
        g.custom_flush(ui, &label, |ui| {
            let w = ui.available_width();
            let (r, _) = ui.allocate_exact_size(vec2(w, 56.0), Sense::hover());
            let inner = r.shrink2(vec2(16.0, 0.0));
            let av = Rect::from_min_size(pos2(inner.left(), r.center().y - 16.0), vec2(32.0, 32.0));
            match &self.tile {
                Tile::Mark(mark) => {
                    if let Some((icon, h)) = crate::platform::parse_mark(&mark.src) {
                        icons::paint(ui.painter(), icon, av.center(), 20.0, platform_color(h));
                    }
                }
                Tile::Snout => {
                    ui.painter().rect_filled(av, R_SM, c.barh);
                    icons::paint(ui.painter(), "snout", av.center(), 20.0, c.ink);
                }
            }
            let kw = self.key.map(|(l, ..)| widgets::small_key_width(ui, l)).unwrap_or(0.0);
            let text_w = (inner.width() - 32.0 - 16.0 - if kw > 0.0 { kw + 16.0 } else { 0.0 }).max(40.0);
            let x = av.right() + 16.0;
            let n = widgets::one_line(ui.painter(), self.title.clone(), text_m(14.0), c.ink, text_w);
            ui.painter().galley(pos2(x, r.top() + 18.0 - n.size().y / 2.0), n, c.ink);
            let col = if self.alert { c.danger } else { c.muted };
            let s = widgets::one_line(ui.painter(), self.status.clone(), theme::text(12.0), col, text_w);
            if s.elided {
                let response = ui.interact(Rect::from_min_size(pos2(x, r.top()), vec2(text_w, r.height())), id.with("status"), Sense::hover());
                widgets::tip(ui.ctx(), &response, &self.status);
            }
            ui.painter().galley(pos2(x, r.top() + 38.0 - s.size().y / 2.0), s, col);
            if let Some((l, tone, on)) = self.key {
                let kr = Rect::from_min_size(pos2(inner.right() - kw, r.center().y - 16.0), vec2(kw, 32.0));
                pressed = widgets::small_key_at(ui, kr, id, l, tone, on).clicked();
            }
        });
        pressed
    }
}

impl App {
    pub(super) fn open_dashboard(&mut self, ctx: &egui::Context, page: Page) {
        let Some(url) = self.workspace.as_ref().and_then(|owner| page.url(&owner.key)) else {
            return self.report(ctx, "Sign in with the channel owner to open Moomu.", true);
        };
        if open::that_detached(url).is_err() {
            self.report(ctx, "Couldn’t open your browser. Visit moomu.live to manage this channel.", true);
        }
    }

    /// How your platforms share your own tab.
    fn platforms(&self, ui: &mut egui::Ui, s: &mut Settings, q: &str, asks: &mut Vec<WinAsk>) {
        let mut g = Group::new("Platforms", q);
        let merge = s.merge_own;
        g.switch(ui, "Merge my chats", Some("Show messages from your linked accounts together."), &mut s.merge_own);
        if merge != s.merge_own {
            asks.push(WinAsk::SyncMerged);
        }
        if s.merge_own || !q.is_empty() {
            g.switch(
                ui,
                "Send to all chats by default",
                Some("For new messages in merged chat. Replies stay on the original platform."),
                &mut s.send_everywhere,
            );
        }
        g.switch(ui, "Platform marks", Some("Identify the source of messages and events."), &mut s.platform_marks);
        g.end(ui);
        if q.is_empty() {
            note(ui, "Use + to open a channel by name or paste a Kick, Twitch or YouTube link.");
        }
    }

    /// Moomu first, since it keeps the rest signed in, then one row for each platform.
    fn account(&self, ui: &mut egui::Ui, s: &mut Settings, q: &str, asks: &mut Vec<WinAsk>) {
        use crate::ui_events::{AccountState, MoomuState};
        let moomu_on = matches!(self.moomu, MoomuState::On { .. });
        // One panel, as in Moomu Control: Moomu, then the platforms it keeps signed in.
        let mut g = Group::new("Sign-ins", q);
        let (title, status, alert, key) = match &self.moomu {
            MoomuState::Off => ("Not signed in to Moomu".to_string(), "Moomu".to_string(), false, ("Sign in", Tone::Primary, WinAsk::MoomuIn)),
            MoomuState::Waiting { code } => {
                ("Signing in to Moomu".into(), format!("Approve {code} on the page that opened"), false, ("Cancel", Tone::Plain, WinAsk::MoomuCancel))
            }
            MoomuState::On { name, control, live } => (
                self.workspace.as_ref().map(|w| w.name.clone()).unwrap_or_else(|| name.clone()),
                {
                    let mut labels = Vec::new();
                    if let Some(handle) = self.workspace.as_ref().and_then(|w| w.handle.as_ref()) {
                        labels.push(format!("@{}", handle.trim_start_matches('@')));
                    }
                    if *control {
                        labels.push("Signed in through Control".into());
                    }
                    if !*live {
                        labels.push("Connecting to Moomu".into());
                    }
                    if labels.is_empty() {
                        labels.push("Moomu".into());
                    }
                    labels.join(" · ")
                },
                false,
                ("Sign out", Tone::QuietDanger, WinAsk::MoomuOut),
            ),
            MoomuState::Failed(why) => ("Not signed in to Moomu".into(), why.clone(), true, ("Sign in", Tone::Primary, WinAsk::MoomuIn)),
        };
        let (kl, kt, ka) = key;
        if (AccountRow { tile: Tile::Snout, title, status, alert, key: Some((kl, kt, true)) }).show(ui, &mut g, Id::unique("acc-moomu")) {
            asks.push(ka);
        }
        // Kick, Twitch and YouTube in the same order as everywhere else; none of them comes first.
        for plat in [Platform::Kick, Platform::Twitch, Platform::YouTube] {
            let check = self.checks.as_ref().and_then(|snapshot| snapshot.get(plat));
            let acc = self.accounts.get(&plat).cloned().unwrap_or_default();
            let waiting = acc.state == AccountState::Waiting;
            let connected =
                if plat == Platform::Twitch { self.me.as_ref().is_some_and(|me| !me.login.is_empty()) } else { matches!(acc.state, AccountState::On { .. }) };
            let local_error = plat == Platform::Twitch && self.problem.is_some();
            if let Some(current) = check.filter(|_| !waiting) {
                let label = plat.name();
                let title = if current.name.is_empty() { label.into() } else { current.name.clone() };
                let row = if current.off() {
                    Some((format!("{label} · Off in Connections"), false, Some(("Manage", Page::Connections))))
                } else if current.needs_link() {
                    Some((format!("{label} · Access expired"), true, Some(("Reconnect", Page::Connection(plat)))))
                } else if current.state != "connected" && !local_error {
                    let detail = if let Some(at) = current.retry_at.and_then(chrono::DateTime::from_timestamp_millis) {
                        format!("Retry after {}", at.with_timezone(&chrono::Local).format("%H:%M"))
                    } else {
                        current.detail.clone()
                    };
                    Some((format!("{label} · {detail}"), false, Some(("Review", Page::Connection(plat)))))
                } else if !local_error && connected {
                    let state = if current.live { "Live now" } else { "Connected" };
                    Some((format!("{label} · {state}"), false, None))
                } else if !local_error && !matches!(acc.state, AccountState::Failed(_)) {
                    Some((format!("{label} · Connecting"), false, None))
                } else {
                    None
                };
                if let Some((status, alert, action)) = row {
                    let key = action.map(|(label, _)| (label, Tone::Plain, true));
                    if (AccountRow { tile: Tile::Mark(plat.mark()), title, status, alert, key }).show(ui, &mut g, Id::unique(("acc-plat", label))) {
                        if let Some((_, page)) = action {
                            asks.push(WinAsk::Dashboard(page));
                        }
                    }
                    continue;
                }
            }
            if plat == Platform::Twitch {
                self.twitch_row(ui, &mut g, moomu_on, asks);
                continue;
            }
            let pname = plat.name();
            let (title, status, alert, key): (String, String, bool, Option<RowKey>) = match &acc.state {
                AccountState::Off => (pname.into(), "Not linked".into(), false, Some(("Link", Tone::Plain, moomu_on, WinAsk::PlatformIn(plat)))),
                AccountState::Waiting => {
                    (pname.into(), "Finish on the Moomu page that opened".into(), false, Some(("Cancel", Tone::Plain, true, WinAsk::PlatformCancel(plat))))
                }
                AccountState::On { name, moomu: true, .. } => (name.clone(), "Kept signed in by Moomu".into(), false, None),
                AccountState::On { name, .. } => {
                    (name.clone(), "Signed in on this computer".into(), false, Some(("Sign out", Tone::Quiet, true, WinAsk::PlatformOut(plat))))
                }
                AccountState::Failed(why) => (pname.into(), why.clone(), true, Some(("Link again", Tone::Primary, moomu_on, WinAsk::PlatformIn(plat)))),
            };
            let (k, ask) = match key {
                Some((l, t, on, a)) => (Some((l, t, on)), Some(a)),
                None => (None, None),
            };
            if (AccountRow { tile: Tile::Mark(plat.mark()), title, status, alert, key: k }).show(ui, &mut g, Id::unique(("acc-plat", pname))) {
                asks.extend(ask);
            }
        }
        g.end(ui);
        if q.is_empty() {
            note(
                ui,
                if matches!(self.moomu, MoomuState::On { control: true, .. }) {
                    "Signed in through Control. Signing out of Control also disconnects Chat. Signing out here leaves Control signed in."
                } else if moomu_on {
                    "Signing out of Chat leaves Moomu Control signed in."
                } else {
                    "Sign in to Moomu to link streaming accounts."
                },
            );
        }
        self.platforms(ui, s, q, asks);
        if self.workspace.is_some() {
            let mut g = Group::new("On moomu.live", q);
            for (title, page) in [
                ("Connections", Page::Connections),
                ("Stream check", Page::Checks),
                ("Chat commands and timers", Page::Commands),
                ("Moderation", Page::Moderation),
                ("Connected apps", Page::Apps),
            ] {
                g.row(ui, title, None, |ui| {
                    let w = widgets::small_key_width(ui, "Open");
                    let (r, _) = ui.allocate_exact_size(vec2(w, KEY), Sense::hover());
                    let r = Rect::from_center_size(r.center(), vec2(w, 32.0));
                    if widgets::small_key_at(ui, r, Id::unique(("dashboard", title)), "Open", Tone::Plain, true).clicked() {
                        asks.push(WinAsk::Dashboard(page));
                    }
                });
            }
            g.end(ui);
        }
    }

    /// Twitch's row: kept by Moomu, signed in here, or linked on Moomu like the others.
    fn twitch_row(&self, ui: &mut egui::Ui, g: &mut Group, moomu_on: bool, asks: &mut Vec<WinAsk>) {
        let name = self.me_profile.as_ref().map(|p| p.name.clone()).or_else(|| self.me.as_ref().map(|m| m.login.clone())).filter(|n| !n.is_empty());
        // Signed in with a channel that has no Twitch: Twitch is linked like Kick and YouTube.
        let unlinked = self.me.as_ref().is_some_and(|m| m.login.is_empty());
        let lent = self.me.as_ref().is_some_and(|m| m.moomu);
        let (status, alert, key): (&str, bool, Option<(&str, Tone, WinAsk)>) = match (&self.me, &self.problem, self.retrying) {
            (None, ..) if moomu_on => ("Waiting for Moomu", false, None),
            (None, ..) => ("Not linked", false, None),
            (_, _, true) => ("Reconnecting", false, None),
            (_, Some((Problem::Rejected, _)), _) => ("Moomu needs you to sign in again", true, Some(("Sign in again", Tone::Primary, WinAsk::Reconnect))),
            (_, Some((Problem::Scopes, _)), _) => ("Needs more permissions", true, Some(("Sign in again", Tone::Plain, WinAsk::Reconnect))),
            (_, Some((Problem::Allow, _)), _) => ("Needs your OK on Twitch", true, Some(("Allow on Twitch", Tone::Primary, WinAsk::Allow))),
            (_, Some((Problem::Offline, _)), _) => ("Can't reach Twitch", true, None),
            _ if unlinked => ("Not linked", false, moomu_on.then_some(("Link", Tone::Plain, WinAsk::TwitchLink))),
            _ if lent => ("Kept signed in by Moomu", false, None),
            _ => ("Signed in on this computer", false, Some(("Sign out", Tone::Quiet, WinAsk::SignOut))),
        };
        let (k, ask) = match key {
            Some((l, t, a)) => (Some((l, t, true)), Some(a)),
            None => (None, None),
        };
        let row =
            AccountRow { tile: Tile::Mark(Platform::Twitch.mark()), title: name.unwrap_or_else(|| "Twitch".into()), status: status.into(), alert, key: k };
        if row.show(ui, g, Id::unique("acc-twitch")) {
            asks.extend(ask);
        }
    }

    fn about(&self, ui: &mut egui::Ui, s: &mut Settings, q: &str, now: f64, asks: &mut Vec<WinAsk>) {
        let c = p();
        let mut shortcuts = Group::new("Keyboard shortcuts", q);
        for (label, key) in [
            ("Find in recent chat", "Ctrl+F"),
            ("Back to live", "Ctrl+End"),
            ("Message actions", "Shift+F10"),
            ("Join a channel", "Ctrl+T"),
            ("Switch tabs", "Ctrl+Tab"),
            ("Open tab 1–9", "Ctrl+1–9"),
            ("Interface scale", "Ctrl+− / + / 0"),
            ("Keyboard shortcuts", "F1"),
        ] {
            shortcuts.row(ui, label, None, |ui| {
                let key = if cfg!(target_os = "macos") { key.replace("Ctrl", "Cmd") } else { key.into() };
                let g = ui.painter().layout_no_wrap(key, text_m(13.), c.ink2);
                let (r, _) = ui.allocate_exact_size(vec2(g.size().x, KEY), Sense::hover());
                ui.painter().galley(pos2(r.left(), r.center().y - g.size().y / 2.), g, c.ink2);
            });
        }
        shortcuts.end(ui);
        let mut g = Group::new("Moomu Chat", q);
        g.row(ui, "Version", None, |ui| {
            let g = ui.painter().layout_no_wrap(env!("CARGO_PKG_VERSION").to_string(), theme::text(13.0), c.muted);
            let (r, _) = ui.allocate_exact_size(vec2(g.size().x, KEY), Sense::hover());
            ui.painter().galley(pos2(r.left(), r.center().y - g.size().y / 2.0), g, c.muted);
        });
        match &self.update {
            Some(v) => {
                let title = format!("Moomu Chat {v} is ready");
                let updating = self.updating;
                g.row(ui, &title, Some("It restarts in a few seconds and opens your chat where it was."), |ui| {
                    let label = if updating { "Updating\u{2026}" } else { "Restart to update" };
                    let kw = widgets::small_key_width_with(ui, label, Some("dl"));
                    let (r, _) = ui.allocate_exact_size(vec2(kw, KEY), Sense::hover());
                    let r = Rect::from_center_size(r.center(), vec2(kw, 32.0));
                    if widgets::small_key_with(ui, r, Id::unique("about-restart"), label, Some("dl"), Tone::Primary, !updating).clicked() {
                        asks.push(WinAsk::Restart);
                    }
                });
            }
            None => {
                let checked = match self.checked_at {
                    _ if self.checking => "Checking for a newer version…".into(),
                    _ if self.check_failed => "Couldn’t check. Try again when connected.".into(),
                    Some(t) if now - t < 60.0 => "Up to date. Checked just now.".to_string(),
                    Some(t) if now - t < 3600.0 => {
                        format!("Checked {} min ago", ((now - t) / 60.0) as u32)
                    }
                    _ => "Every six hours while Chat is open".to_string(),
                };
                g.row(ui, "Software updates", Some(&checked), |ui| {
                    let kw = widgets::small_key_width(ui, "Check for updates");
                    let (r, _) = ui.allocate_exact_size(vec2(kw, KEY), Sense::hover());
                    let r = Rect::from_center_size(r.center(), vec2(kw, 32.0));
                    if widgets::small_key_at(
                        ui,
                        r,
                        Id::unique("about-check"),
                        if self.checking { "Checking…" } else { "Check for updates" },
                        Tone::Plain,
                        !self.checking,
                    )
                    .clicked()
                    {
                        asks.push(WinAsk::Check);
                    }
                });
            }
        }
        g.switch(ui, "Update when Moomu Chat closes", Some("Download and install available updates when you close Chat."), &mut s.auto_update);
        g.end(ui);
        let mut licenses = Group::new("Font licenses", q);
        for (family, license) in [
            ("Inter", include_str!("../../assets/fonts/LICENSE-Inter.txt")),
            ("Plus Jakarta Sans", include_str!("../../assets/fonts/LICENSE-PlusJakartaSans.txt")),
            ("JetBrains Mono", include_str!("../../assets/fonts/LICENSE-JetBrainsMono.txt")),
        ] {
            licenses.custom(ui, family, |ui| {
                egui::CollapsingHeader::new(egui::RichText::new(family).font(text_m(14.))).show(ui, |ui| {
                    ui.add(egui::Label::new(egui::RichText::new(license).font(theme::text(13.))).wrap().selectable(true));
                });
            });
        }
        licenses.end(ui);
    }

    /// The Settings window, as its own native window where the system allows it.
    pub(super) fn settings_window(&mut self, ctx: &egui::Context) {
        if self.settings_open.is_none() {
            return;
        }
        let builder = egui::ViewportBuilder::default()
            .with_title("Moomu Chat Settings")
            .with_inner_size([800.0, 640.0])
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
        super::chrome::brand(ui.painter(), bar.left() + 16.0, bar.center().y, "Chat Settings");
        let xr = Rect::from_min_size(pos2(bar.right() - KEY, bar.top() + (bar.height() - KEY) / 2.0), vec2(KEY, KEY));
        if widgets::icon_key(ui, xr, Id::unique("settings-close"), "win-close", 16.0, "Close", Tone::Quiet).clicked() {
            close = true;
        }

        let body = Rect::from_min_max(pos2(full.left(), bar.bottom()), full.max);
        let narrow = body.width() < 670.0;
        let mut asks: Vec<WinAsk> = Vec::new();
        let mut query = std::mem::take(&mut self.settings_query);
        // On a narrow display keep search and navigation on one line.
        let nav_rect =
            if narrow { Rect::from_min_max(body.min, pos2(body.right(), body.top())) } else { Rect::from_min_size(body.min, vec2(SIDEBAR, body.height())) };
        let mut nav_bottom = body.top();
        ui.scope_builder(
            UiBuilder::new().max_rect(if narrow {
                Rect::from_min_max(body.min + vec2(16.0, 8.0), pos2(body.right() - 16.0, body.bottom()))
            } else {
                nav_rect.shrink2(vec2(16.0, 8.0))
            }),
            |ui| {
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                let w = ui.available_width();
                let (mut field, _) = ui.allocate_exact_size(vec2(w, 32.0), Sense::hover());
                if narrow {
                    let section_rect = Rect::from_min_size(field.left_top() - vec2(0.0, 2.0), vec2(136.0, KEY));
                    let mut selected = SECTIONS.iter().position(|&s| s == section).unwrap_or(0) as u8;
                    let options = SECTIONS.map(|s| s.title());
                    ui.scope_builder(UiBuilder::new().max_rect(section_rect), |ui| {
                        if widgets::dropdown(ui, Id::unique("settings-section"), &options, &mut selected) {
                            section = SECTIONS[selected as usize];
                            query.clear();
                        }
                    });
                    field.min.x = section_rect.right() + 8.0;
                    nav_bottom = field.bottom() + 10.0;
                }
                let hint = "Search";
                let search = widgets::search_field_at(ui, field, Id::unique("settings-search"), &mut query, hint);
                if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F)) {
                    search.request_focus();
                }
                ui.add_space(8.0);
                // A section: 12, its 16 icon, 8, its name, on a 4 rounded fill while open, as
                // the search field above it and small keys are laid out.
                let mut item = |ui: &mut egui::Ui, s: Section, r: Rect| {
                    let on = s == section && query.is_empty();
                    let id = Id::unique(("nav", s.title()));
                    let resp = ui.interact(r, id, Sense::click());
                    let t = hover_t(ui.ctx(), id.with("h"), resp.hovered());
                    let fill = if on {
                        c.steel
                    } else if resp.is_pointer_button_down_on() {
                        c.barp
                    } else {
                        mix(Color32::TRANSPARENT, c.bar, t)
                    };
                    ui.painter().rect_filled(r, R_SM, fill);
                    let ink = if on { theme::accent_text() } else { c.ink2 };
                    icons::paint(ui.painter(), s.icon(), pos2(r.left() + 12.0 + 8.0, r.center().y), 16.0, ink);
                    let font = if on { text_sb(13.0) } else { text_m(13.0) };
                    ui.painter().text(pos2(r.left() + 12.0 + 16.0 + 8.0, r.center().y), Align2::LEFT_CENTER, s.title(), font, ink);
                    widgets::focus_ring(ui, r, &resp, R_SM);
                    if resp.hovered() {
                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                    }
                    if resp.clicked() {
                        section = s;
                        query.clear();
                    }
                };
                if !narrow {
                    for s in SECTIONS {
                        let (r, _) = ui.allocate_exact_size(vec2(w, NAV_ROW), Sense::hover());
                        item(ui, s, r);
                    }
                }
            },
        );

        // The content on pane fill.
        let pane = if narrow {
            Rect::from_min_max(pos2(body.left(), nav_bottom), body.max)
        } else {
            Rect::from_min_max(pos2(body.left() + SIDEBAR, body.top()), body.max)
        };
        ui.painter().rect_filled(pane, CornerRadius::ZERO, c.pane);
        // A hairline between the sections and the pane, or under the sections on top.
        let edge = if narrow { [pane.left_top(), pane.right_top()] } else { [pane.left_top(), pane.left_bottom()] };
        ui.painter().line_segment(edge, Stroke::new(1.0, c.line));
        let mut draft = crate::settings::get().as_ref().clone();
        ui.scope_builder(UiBuilder::new().max_rect(pane), |ui| {
            egui::ScrollArea::vertical().id_salt(("settings-scroll", section.title(), query.is_empty())).auto_shrink([false, false]).show(ui, |ui| {
                let margin = if narrow { 14 } else { 28 };
                let w = (pane.width() - 2.0 * margin as f32).clamp(200.0, COLUMN);
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                egui::Frame::new().inner_margin(egui::Margin { left: margin, right: margin, top: if narrow { 14 } else { 24 }, bottom: 24 }).show(ui, |ui| {
                    ui.set_width(w);
                    let (title, lede) = if query.is_empty() {
                        (section.title().to_string(), section.lede().to_string())
                    } else {
                        (format!("Results for \u{201c}{}\u{201d}", query.trim()), "Matching settings across all sections.".to_string())
                    };
                    let g = widgets::one_line(ui.painter(), title, notch(22.0), c.ink, w);
                    let (r, _) = ui.allocate_exact_size(vec2(w, 32.0), Sense::hover());
                    ui.painter().galley(pos2(r.left(), r.center().y - g.size().y / 2.0), g, c.ink);
                    let g = widgets::wrapped(ui.painter(), lede, theme::text(13.0), c.muted, w, 2);
                    let (r, _) = ui.allocate_exact_size(vec2(w, g.size().y.max(20.0)), Sense::hover());
                    ui.painter().galley(r.min, g, c.muted);
                    let q = query.trim().to_string();
                    let start = ui.cursor().top();
                    let show = |s: Section| q.is_empty() && s == section || !q.is_empty();
                    if show(Section::General) {
                        general(ui, &mut draft, &q, &self.images);
                    }
                    if show(Section::Chat) {
                        chat_options(ui, &mut draft, &q, &self.images);
                    }
                    if show(Section::Links) {
                        links(ui, &mut draft, &q);
                    }
                    if show(Section::Ignores) {
                        ignores(self, ui, &mut draft, &q);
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
        let before = crate::settings::get();
        if draft != *before {
            if before.send_everywhere != draft.send_everywhere || before.merge_own != draft.merge_own {
                self.send_pick = None;
                for room in &mut self.rooms {
                    room.draft.reset_pick();
                    if !draft.merge_own && Platform::of(&room.login) != Platform::YouTube {
                        room.live.youtube_poll = None;
                    }
                }
            }
            crate::settings::set(draft);
            ctx.request_repaint();
        }
        for a in asks {
            match a {
                WinAsk::Dashboard(page) => self.open_dashboard(&ctx, page),
                WinAsk::Reconnect => self.reconnect_account(),
                WinAsk::Allow => {
                    if let Some(url) = self.allow_url.clone() {
                        let b = self.backend.clone();
                        self.spawn(async move { b.allow_on_twitch(url).await });
                    }
                }
                WinAsk::TwitchLink => {
                    let b = self.backend.clone();
                    self.spawn(async move { b.link_twitch().await });
                }
                WinAsk::SignOut => self.sign_out(),
                WinAsk::Restart => self.restart_to_update(),
                WinAsk::Check => {
                    self.checking = true;
                    let b = self.backend.clone();
                    self.spawn(async move { b.check_for_update().await });
                }
                WinAsk::PlatformIn(plat) => {
                    let b = self.backend.clone();
                    self.spawn(async move { b.platform_sign_in(plat).await });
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui_events::{AccountState, MoomuState};

    #[test]
    fn search_finds_twitch_poll_switch_from_other_sections() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = App::new(&cc, rt.handle().clone());
        app.settings_open = Some(Section::General);
        app.settings_query = "TWITCH POLLS".into();
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(480., 600.))), ..Default::default() };
        let mut frame = ctx.run_ui(input, |ui| app.settings_ui(ui, egui::ViewportClass::Root));
        frame.textures_delta.clear();
        assert!(frame.shapes.iter().any(|s| matches!(&s.shape,egui::Shape::Text(t) if t.galley.text()=="Show Twitch polls")));
    }

    // A current-thread runtime that is never entered keeps background sign-in,
    // network, and updater work parked. Only the local paint pass runs here.
    #[test]
    fn account_rows_and_actions_fit_both_layouts() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = App::new(&cc, rt.handle().clone());
        app.moomu = MoomuState::On { name: "Old".into(), live: true, control: true };
        app.workspace = Some(crate::moomu::Me { key: "kick:42".into(), name: "Maple".into(), handle: Some("maple".into()) });
        app.checks = Some(
            serde_json::from_value(serde_json::json!({"connections":[
                {"platform":"kick","name":"Maple K","enabled":true,"state":"connected","detail":"Linked","live":true},
                {"platform":"twitch","name":"Maple T","enabled":false,"state":"off","detail":"Disabled"},
                {"platform":"youtube","name":"Maple Y","enabled":true,"state":"relink","detail":"Expired"}
            ]}))
            .unwrap(),
        );
        app.accounts.entry(Platform::Kick).or_default().state = AccountState::On { name: "Maple".into(), avatar: String::new(), moomu: true };
        for dark in [true, false] {
            theme::apply(&ctx, dark);
            for width in [480., 670., 800.] {
                let bounds = Rect::from_min_size(Pos2::ZERO, vec2(width, 1400.));
                app.settings_open = Some(Section::Account);
                let mut frame = ctx.run_ui(egui::RawInput { screen_rect: Some(bounds), ..Default::default() }, |ui| {
                    app.settings_ui(ui, egui::ViewportClass::Root);
                });
                frame.textures_delta.clear();
                let labels: Vec<_> = frame
                    .shapes
                    .iter()
                    .filter_map(|s| match &s.shape {
                        egui::Shape::Text(t) => Some((t.galley.text(), t.visual_bounding_rect())),
                        _ => None,
                    })
                    .collect();
                let find =
                    |needle: &str| labels.iter().find(|(text, _)| *text == needle).unwrap_or_else(|| panic!("Missing {needle} at {width}: {labels:?}")).1;
                for label in [
                    "Maple",
                    "Kick · Live now",
                    "Twitch · Off in Connections",
                    "YouTube · Access expired",
                    "Connected apps",
                    "Chat commands and timers",
                    "Moderation",
                ] {
                    let rect = find(label);
                    assert!(bounds.expand(1.).contains_rect(rect), "{label} at {width} is outside: {rect:?}");
                }
                let manage = find("Manage");
                let reconnect = find("Reconnect");
                assert!((manage.center().y - find("Maple T").center().y).abs() <= 12.);
                assert!((reconnect.center().y - find("Maple Y").center().y).abs() <= 12.);
                assert!(find("Twitch · Off in Connections").right() < manage.left());
                assert!(find("YouTube · Access expired").right() < reconnect.left());
            }
            for (width, permission) in [(300., false), (420., true)] {
                let bounds = Rect::from_min_size(Pos2::ZERO, vec2(width, 640.));
                app.problem = permission.then(|| (Problem::Allow, "Allow access".into()));
                let mut frame = ctx.run_ui(egui::RawInput { screen_rect: Some(bounds), ..Default::default() }, |ui| {
                    app.no_channels(ui, bounds);
                });
                frame.textures_delta.clear();
                let key = if permission { "Allow on Twitch" } else { "Open Connections" };
                let mut found = false;
                for s in frame.shapes {
                    if let egui::Shape::Text(t) = s.shape {
                        assert!(bounds.expand(1.).contains_rect(t.visual_bounding_rect()), "{} outside {width}", t.galley.text());
                        found |= t.galley.text() == key;
                    }
                }
                assert!(found, "Missing {key} at {width}");
            }
            app.problem = None;
        }
    }
}
