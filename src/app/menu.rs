//! The right-click menu on a message: Copy, Reply, and for moderators Pin and Delete.

use super::band::{wall_ms, Pin};
use super::widgets;
use super::*;

/// What the menu shows: the rows, or the "Pin for" choices.
#[derive(Clone, Copy, PartialEq)]
enum Page {
    Main,
    PinFor,
    TwitchPin,
    ConfirmDelete,
}

pub struct CtxMenu {
    pub seq: u64,
    at: Pos2,
    page: Page,
    /// The row the arrow keys are on.
    focus: Option<usize>,
}

impl CtxMenu {
    pub fn new(seq: u64, at: Pos2) -> Self {
        Self { seq, at, page: Page::Main, focus: None }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Act {
    Copy,
    Person,
    AskDelete,
    Reply,
    PinFor,
    Pin(Option<u64>),
    TwitchPinFor,
    TwitchPin(Option<u64>),
    Unpin,
    Delete,
    Back,
    Sep,
}

const MENU_W: f32 = 252.0;

impl App {
    pub(super) fn message_menu(&mut self, ctx: &egui::Context) {
        let Some(menu) = &self.ctx_menu else {
            self.menu_rect = None;
            return;
        };
        let (seq, at, page, focus) = (menu.seq, menu.at, menu.page, menu.focus);
        let room = self.room();
        let found = room.rows.iter().chain(room.held.iter()).find(|r| r.seq == seq && !r.gone && !r.hidden(&crate::settings::get()));
        let Some(row) = found else {
            self.ctx_menu = None;
            self.menu_rect = None;
            return;
        };
        let login = row.login().unwrap_or_default().to_string();
        let id = row.id().map(str::to_string);
        let (name, text, color, is_msg) = match &row.ev {
            ChatEvent::Msg { name, parts, color, .. } => (name.clone(), plain(parts), color.clone(), true),
            ChatEvent::Event { name, parts, color, head, .. } => {
                (name.clone(), if parts.is_empty() { head.clone() } else { plain(parts) }, color.clone(), false)
            }
            _ => (String::new(), row.plain(), String::new(), false),
        };
        use crate::platform::Platform;
        let mine = self.me.as_ref().is_some_and(|m| m.login == login);
        // A Shared Chat message may belong to a different broadcaster.
        let moderator = room.moderator && is_msg;
        let channel = room.login.clone();
        let twitch = moderator
            && Platform::of(&channel) == Platform::Twitch
            && id.as_deref().is_some_and(|i| Platform::of(i) == Platform::Twitch)
            && matches!(&row.ev, ChatEvent::Msg { source: None, .. });
        let service = Platform::of(&login).name();
        let action = format!("Delete on {service}");
        let caption = if login.is_empty() { String::new() } else { format!("{} · {}", service, name) };
        let rows: Vec<(Act, &str, Option<&str>, bool)> = match page {
            Page::Main => {
                let mut v = vec![(Act::Copy, "Copy message", Some("copy"), false)];
                if !login.is_empty() {
                    v.push((Act::Person, "Viewer card", Some("user"), false));
                }
                if is_msg && id.is_some() {
                    v.push((Act::Reply, "Reply to message", Some("reply"), false));
                }
                if is_msg {
                    if room.live.pin.is_some() {
                        v.push((Act::Unpin, "Remove my local pin", Some("pin"), false));
                    } else {
                        v.push((Act::PinFor, "Pin for me", Some("pin"), false));
                    }
                }
                if moderator && !mine && id.is_some() || twitch {
                    v.push((Act::Sep, "", None, false));
                }
                if twitch && !room.live.twitch_pin.as_ref().is_some_and(|p| Some(&p.id) == id.as_ref()) {
                    v.push((Act::TwitchPinFor, "Pin on Twitch…", Some("pin"), false));
                }
                if moderator && !mine && id.is_some() {
                    v.push((Act::AskDelete, action.as_str(), Some("trash"), true));
                }
                v
            }
            Page::ConfirmDelete if moderator && !mine && id.is_some() => {
                vec![(Act::Back, "Cancel", None, false), (Act::Delete, "Confirm delete", Some("trash"), true)]
            }
            Page::TwitchPin if twitch => vec![
                (Act::Back, "Pin on Twitch", Some("caret"), false),
                (Act::Sep, "", None, false),
                (Act::TwitchPin(Some(300)), "5 minutes", None, false),
                (Act::TwitchPin(Some(900)), "15 minutes", None, false),
                (Act::TwitchPin(Some(1800)), "30 minutes", None, false),
                (Act::TwitchPin(None), "Until stream ends", None, false),
            ],
            Page::TwitchPin | Page::ConfirmDelete => {
                self.ctx_menu = None;
                self.menu_rect = None;
                return;
            }
            Page::PinFor => vec![
                (Act::Back, "Pin for me", Some("caret"), false),
                (Act::Sep, "", None, false),
                (Act::Pin(Some(300)), "5 minutes", None, false),
                (Act::Pin(Some(900)), "15 minutes", None, false),
                (Act::Pin(Some(3600)), "1 hour", None, false),
                (Act::Pin(None), "Until unpinned", None, false),
            ],
        };
        let actionable: Vec<usize> = rows.iter().enumerate().filter(|(_, r)| r.0 != Act::Sep).map(|(i, _)| i).collect();
        // Arrow keys move through the rows, Enter picks, Escape closes.
        let (down, up, enter, esc) =
            ctx.input(|i| (i.key_pressed(Key::ArrowDown), i.key_pressed(Key::ArrowUp), i.key_pressed(Key::Enter), i.key_pressed(Key::Escape)));
        let mut focus = focus.filter(|f| actionable.contains(f));
        if down || up {
            let at_i = focus.and_then(|f| actionable.iter().position(|x| *x == f));
            let n = actionable.len();
            if n > 0 {
                let next = match (at_i, down) {
                    (None, true) => 0,
                    (None, false) => n - 1,
                    (Some(i), true) => (i + 1) % n,
                    (Some(i), false) => (i + n - 1) % n,
                };
                focus = actionable.get(next).copied();
            }
        }
        let caption_h = if caption.is_empty() { 0. } else { 32. };
        let h: f32 = 8.0 + caption_h + rows.iter().map(|r| if r.0 == Act::Sep { 9.0 } else { KEY }).sum::<f32>();
        let screen = ctx.content_rect();
        let x = at.x.clamp(screen.left() + 8.0, (screen.right() - MENU_W - 8.0).max(screen.left() + 8.0));
        let y = if at.y + h > screen.bottom() - 8.0 { (at.y - h).max(TITLEBAR + 8.0) } else { at.y.max(TITLEBAR + 8.0) };
        let mut picked: Option<Act> = None;
        if enter {
            picked = focus.and_then(|f| rows.get(f)).map(|r| r.0);
        }
        let c = p();
        let area = egui::Area::new(Id::unique("msg-menu")).order(Order::Foreground).fixed_pos(pos2(x, y)).show(ctx, |ui| {
            widgets::float_frame(4).show(ui, |ui| {
                ui.set_width(MENU_W - 8.0);
                ui.spacing_mut().item_spacing.y = 0.0;
                if !caption.is_empty() {
                    let (r, response) = ui.allocate_exact_size(vec2(ui.available_width(), caption_h), Sense::hover());
                    let text = widgets::one_line(ui.painter(), &caption, text_sb(13.), c.ink2, r.width() - 24.);
                    ui.painter().galley(pos2(r.left() + 12., r.center().y - text.size().y / 2.), text, c.ink2);
                    response.on_hover_text(&caption);
                }
                for (i, (act, label, icon, danger)) in rows.iter().enumerate() {
                    if *act == Act::Sep {
                        widgets::menu_sep(ui);
                        continue;
                    }
                    let r = widgets::menu_row(ui, *icon, label, *danger, false);
                    if focus == Some(i) && !r.hovered() {
                        ui.painter().rect_filled(r.rect, R_SM, c.bar.gamma_multiply(0.6));
                        ui.painter().rect_stroke(r.rect.expand(2.0), R_SM + 2, Stroke::new(2.0, c.ink), egui::StrokeKind::Inside);
                    }
                    if r.clicked() {
                        picked = Some(*act);
                    }
                }
            });
        });
        let mut close = esc;
        match picked {
            Some(Act::Person) => {
                self.open_card(login);
                close = true;
            }
            Some(Act::AskDelete) => {
                if let Some(m) = &mut self.ctx_menu {
                    m.page = Page::ConfirmDelete;
                    m.focus = Some(0);
                }
            }
            Some(Act::Copy) => {
                ctx.copy_text(text);
                self.report(ctx, "Copied", false);
                close = true;
            }
            Some(Act::Reply) => {
                self.reply = Some((id.clone().unwrap_or_default(), if name.is_empty() { login.clone() } else { name.clone() }));
                self.focus_composer = true;
                close = true;
            }
            Some(Act::TwitchPinFor) => {
                if let Some(m) = &mut self.ctx_menu {
                    m.page = Page::TwitchPin;
                    m.focus = None;
                }
            }
            Some(Act::TwitchPin(seconds)) => {
                let b = self.backend.clone();
                self.act(async move { b.moderate(&channel, "pin", login, id, seconds).await });
                close = true;
            }
            Some(Act::PinFor) => {
                if let Some(m) = &mut self.ctx_menu {
                    m.page = Page::PinFor;
                    m.focus = None;
                }
            }
            Some(Act::Back) => {
                if let Some(m) = &mut self.ctx_menu {
                    m.page = Page::Main;
                    m.focus = None;
                }
            }
            Some(Act::Pin(secs)) => {
                self.room_mut().live.pin = Some(Pin {
                    login,
                    id: id.unwrap_or_default(),
                    by: self.me.as_ref().map(|m| m.login.clone()).unwrap_or_default(),
                    name: name.clone(),
                    color: theme::parse_hex(&color),
                    text: text.clone(),
                    until: secs.map(|s| wall_ms() + s * 1000),
                });
                close = true;
            }
            Some(Act::Unpin) => {
                self.room_mut().live.pin = None;
                close = true;
            }
            Some(Act::Delete) => {
                let (b, ch, l, i) = (self.backend.clone(), channel.clone(), login.clone(), id.clone());
                self.act(async move { b.moderate(&ch, "delete", l, i, None).await });
                close = true;
            }
            Some(Act::Sep) | None => {}
        }
        if let Some(m) = &mut self.ctx_menu {
            if picked.is_none() {
                m.focus = focus;
            }
        }
        self.menu_rect = Some(area.response.rect);
        let pressed_outside = ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !area.response.rect.contains(p)));
        if close || pressed_outside {
            self.ctx_menu = None;
            self.menu_rect = None;
        }
    }
}
