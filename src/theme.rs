//! Moomu's look for Chat: the dashboard's neutral tokens in light and dark, the desktop type
//! roles, radii, motion timings and the contrast lift for name colours.
//!
//! Colours are read through [`p()`] so the whole window can switch theme at runtime.

use eframe::egui::{self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Every colour token, for one theme.
pub struct Palette {
    pub dark: bool,
    pub paper: Color32,
    pub surface: Color32,
    pub sunk: Color32,
    pub raised: Color32,
    pub bar: Color32,
    pub barh: Color32,
    pub barp: Color32,
    pub line: Color32,
    pub edge: Color32,
    pub ink: Color32,
    pub ink2: Color32,
    pub muted: Color32,
    pub steel: Color32,
    pub red: Color32,
    pub danger: Color32,
    pub focusbar: Color32,
    pub side: Color32,
    pub pane: Color32,
    pub panel: Color32,
    pub shade: Color32,
    pub selection: Color32,
}

const fn rgb(n: u32) -> Color32 {
    Color32::from_rgb((n >> 16) as u8, (n >> 8) as u8, n as u8)
}

/// Premultiplied, so it can be a const.
const fn rgba(r: u8, g: u8, b: u8, a: f32) -> Color32 {
    let k = (a * 255.0) as u32;
    Color32::from_rgba_premultiplied(((r as u32 * k) / 255) as u8, ((g as u32 * k) / 255) as u8, ((b as u32 * k) / 255) as u8, k as u8)
}

// Paper anchors chat, panel separates live context and raised is reserved for menus.
pub const LIGHT: Palette = Palette {
    dark: false,
    paper: rgb(0xf8f9fa),
    surface: rgb(0xffffff),
    sunk: rgb(0xf1f3f5),
    raised: rgb(0xffffff),
    bar: rgb(0xf1f3f5),
    barh: rgb(0xe7e9f0),
    barp: rgb(0xdce0e9),
    line: rgb(0xe9ebef),
    edge: rgb(0x777e8d),
    ink: rgb(0x0b0d12),
    ink2: rgb(0x373b48),
    muted: rgb(0x5a5f6b),
    steel: rgb(0xeaf8c7),
    red: rgb(0xba322c),
    danger: rgb(0xbf3028),
    focusbar: rgb(0x426000),
    side: rgb(0xf1f3f5),
    pane: rgb(0xffffff),
    panel: rgb(0xffffff),
    shade: rgba(25, 26, 28, 0.12),
    selection: rgba(187, 247, 20, 0.39),
};

pub const DARK: Palette = Palette {
    dark: true,
    paper: rgb(0x121212),
    surface: rgb(0x1c1c1c),
    sunk: rgb(0x252525),
    raised: rgb(0x1c1c1c),
    bar: rgb(0x252525),
    barh: rgb(0x2c2c2c),
    barp: rgb(0x323232),
    line: rgb(0x323232),
    edge: rgb(0x484848),
    ink: rgb(0xf5f5f5),
    ink2: rgb(0xcacaca),
    muted: rgb(0xa3a3a3),
    steel: rgb(0x252525),
    red: rgb(0xac302d),
    danger: rgb(0xff867c),
    focusbar: LIME,
    side: rgb(0x1c1c1c),
    pane: rgb(0x121212),
    panel: rgb(0x1c1c1c),
    shade: rgba(0, 0, 0, 0.48),
    selection: rgba(187, 247, 20, 0.20),
};

static IS_DARK: AtomicBool = AtomicBool::new(true);

/// The palette for the theme in use.
pub fn p() -> &'static Palette {
    if IS_DARK.load(Ordering::Relaxed) {
        &DARK
    } else {
        &LIGHT
    }
}

pub fn is_dark() -> bool {
    IS_DARK.load(Ordering::Relaxed)
}

/// The few colours that mean something beyond grey: Moomu's one accent, a quiet grey for
/// states that need no colour, and the platforms' own colours for what came from them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hue {
    Accent,
    Grey,
    Twitch,
    Kick,
    YouTube,
}

/// Lime is the action fill in both themes. Text and focus rings use a
/// darker green on light surfaces so they stay readable.
const LIME: Color32 = rgb(0xbbf714);
pub const ON_ACCENT: Color32 = rgb(0x121212);

/// The accent fill for the theme in use.
pub fn accent() -> Color32 {
    LIME
}

/// The accent as text, links and focus on paper.
pub fn accent_text() -> Color32 {
    p().focusbar
}

impl Hue {
    /// The fill of a square, tag or bar.
    pub fn bright(self) -> Color32 {
        match self {
            Hue::Accent => accent(),
            Hue::Grey => p().barh,
            Hue::Twitch => rgb(0x9146ff),
            Hue::Kick => rgb(0x53fc18),
            Hue::YouTube => rgb(0xff0000),
        }
    }
    /// The ink on that fill.
    pub fn deep(self) -> Color32 {
        match self {
            Hue::Grey => p().ink,
            Hue::Kick => rgb(0x0b0e0f),
            Hue::Accent => ON_ACCENT,
            Hue::Twitch | Hue::YouTube => Color32::WHITE,
        }
    }
    /// The hue as text on paper.
    pub fn text(self) -> Color32 {
        match self {
            Hue::Accent => accent_text(),
            Hue::Grey => p().ink2,
            h => readable(h.bright()),
        }
    }
    /// The platform's own hue, for a line or event that came from it.
    pub fn of_platform(key: &str) -> Hue {
        if key.starts_with("kick:") {
            Hue::Kick
        } else if key.starts_with("yt:") {
            Hue::YouTube
        } else {
            Hue::Twitch
        }
    }
}

/// Text on a red fill.
pub const ON_RED: Color32 = rgb(0xfaf8f3);

// Radius scale: 0 for anything on the window edge, 4 for keys and tags, 8 for floating boxes.
pub const R_SM: CornerRadius = CornerRadius::same(4);
pub const R_MD: CornerRadius = CornerRadius::same(8);

pub const TITLEBAR: f32 = 42.0;
pub const CHANNEL_ROW: f32 = 40.0;
/// Standard desktop action and field height.
pub const KEY: f32 = 36.0;

// Motion.
pub const COLOR_TIME: f32 = 0.12;

static REDUCE_MOTION: AtomicBool = AtomicBool::new(false);

pub fn set_reduce_motion(on: bool) {
    REDUCE_MOTION.store(on, Ordering::Relaxed);
}
pub fn reduce_motion() -> bool {
    REDUCE_MOTION.load(Ordering::Relaxed)
}

/// 0 to 1 for a hover or press, over the colour time; at once under reduced motion.
pub fn hover_t(ctx: &egui::Context, id: egui::Id, on: bool) -> f32 {
    ctx.animate_bool_with_time(id, on, if reduce_motion() { 0.0 } else { COLOR_TIME })
}

pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_premultiplied(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()), l(a.a(), b.a()))
}

// ---- Type ----

fn fam(name: &str) -> FontFamily {
    FontFamily::Name(name.into())
}

// The base UI, composer and message body can each use the same family without
// tying the reading size to the window scale. Clocks and codes stay fixed-width.
const FACES: [[&str; 4]; 3] = [
    ["jet-400", "jet-500", "jet-600", "jet-700"],
    ["inter-400", "inter-500", "inter-600", "inter-700"],
    ["system-400", "system-500", "system-600", "system-700"],
];

fn face(size: f32, family: u8, weight: usize) -> FontId {
    FontId::new(size, fam(FACES[family.min(2) as usize][weight]))
}

pub fn text(size: f32) -> FontId {
    face(size, crate::settings::get().interface_font(), 0)
}
pub fn text_m(size: f32) -> FontId {
    face(size, crate::settings::get().interface_font(), 1)
}
pub fn text_sb(size: f32) -> FontId {
    face(size, crate::settings::get().interface_font(), 2)
}
pub fn text_b(size: f32) -> FontId {
    face(size, crate::settings::get().interface_font(), 3)
}
pub fn head(size: f32) -> FontId {
    text_m(size)
}
pub fn head_m(size: f32) -> FontId {
    if crate::settings::get().ui_font == 0 {
        FontId::new(size, fam("jakarta-600"))
    } else {
        text_sb(size)
    }
}
pub fn notch(size: f32) -> FontId {
    if crate::settings::get().ui_font == 0 {
        FontId::new(size, fam("jakarta-700"))
    } else {
        text_b(size)
    }
}
pub fn mono(size: f32) -> FontId {
    face(size, 0, 0)
}
pub fn mono_m(size: f32) -> FontId {
    face(size, 0, 1)
}

pub fn reading_size() -> f32 {
    crate::settings::get().reading_size()
}
pub fn reading_line() -> f32 {
    crate::settings::get().line_height()
}
pub fn reading_font() -> FontId {
    let s = crate::settings::get();
    face(reading_size(), s.resolved_font(), if s.read_bold { 2 } else { 0 })
}
pub fn reading_name(bold: bool) -> FontId {
    let s = crate::settings::get();
    face(reading_size(), s.resolved_font(), if bold { 2 } else { 0 })
}

pub fn parse_hex(hex: &str) -> Color32 {
    u32::from_str_radix(hex.trim_start_matches('#'), 16).map(rgb).unwrap_or(p().ink)
}

// ---- Contrast ----

fn channel(c: u8) -> f64 {
    let c = c as f64 / 255.0;
    if c <= 0.03928 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn luminance(c: Color32) -> f64 {
    0.2126 * channel(c.r()) + 0.7152 * channel(c.g()) + 0.0722 * channel(c.b())
}

pub fn contrast(a: Color32, b: Color32) -> f64 {
    let (x, y) = (luminance(a), luminance(b));
    let (hi, lo) = if x > y { (x, y) } else { (y, x) };
    (hi + 0.05) / (lo + 0.05)
}

fn to_hsl(c: Color32) -> (f64, f64, f64) {
    let (r, g, b) = (c.r() as f64 / 255.0, c.g() as f64 / 255.0, c.b() as f64 / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    if (max - min).abs() < f64::EPSILON {
        return (0.0, 0.0, l);
    }
    let d = max - min;
    let s = if l > 0.5 { d / (2.0 - max - min) } else { d / (max + min) };
    let h = if max == r {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    } / 6.0;
    (h, s, l)
}

fn from_hsl(h: f64, s: f64, l: f64) -> Color32 {
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    let ch = |mut t: f64| {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        let v = if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        };
        (v.clamp(0.0, 1.0) * 255.0).round() as u8
    };
    Color32::from_rgb(ch(h + 1.0 / 3.0), ch(h), ch(h - 1.0 / 3.0))
}

/// A name colour moved in lightness until it reads at 4.5:1 on both paper and bar of the
/// given palette: dark themes lighten it, light themes darken it.
pub fn readable_on(c: Color32, pal: &Palette) -> Color32 {
    let ok = |x: Color32| contrast(x, pal.paper) >= 4.5 && contrast(x, pal.bar) >= 4.5;
    if ok(c) {
        return c;
    }
    let (h, s, mut l) = to_hsl(c);
    for _ in 0..100 {
        l = if pal.dark { (l + 0.01).min(1.0) } else { (l - 0.01).max(0.0) };
        let x = from_hsl(h, s, l);
        if ok(x) || l <= 0.0 || l >= 1.0 {
            return x;
        }
    }
    pal.ink
}

/// Keep each viewer's hue while bringing very vivid colors closer to the surrounding type.
pub fn viewer_color(raw: Color32, mode: u8) -> Color32 {
    let pal = p();
    match mode {
        1 => readable_on(raw, pal),
        2 => pal.ink,
        _ => {
            let (h, s, l) = to_hsl(raw);
            let color = from_hsl(h, s.min(0.67), if pal.dark { l.max(0.69) } else { l.min(0.42) });
            readable_on(color, pal)
        }
    }
}

/// [`readable_on`] for the theme in use.
pub fn readable(c: Color32) -> Color32 {
    readable_on(c, p())
}

// ---- Install ----

/// Resolve generic sans with the same OS provider as eframe. Only query the
/// font collection when the user asks for it, and never persist its contents.
fn system_faces() -> &'static [Option<Arc<FontData>>; 4] {
    use fontique::{Attributes, Collection, FontWeight, GenericFamily, QueryFamily, QueryStatus, SourceCache};
    static FONTS: std::sync::OnceLock<[Option<Arc<FontData>>; 4]> = std::sync::OnceLock::new();
    FONTS.get_or_init(|| {
        let mut fonts = Collection::new(Default::default());
        let mut cache = SourceCache::new(Default::default());
        [400., 500., 600., 700.].map(|weight| {
            let mut query = fonts.query(&mut cache);
            query.set_families([QueryFamily::Generic(GenericFamily::SansSerif)]);
            query.set_attributes(Attributes { weight: FontWeight::new(weight), ..Default::default() });
            let mut found = None;
            query.matches_with(|font| {
                let (blob, _) = font.blob.clone().into_raw_parts();
                found = Some(Arc::new(FontData::from_blob(blob, font.index)));
                QueryStatus::Stop
            });
            found
        })
    })
}

pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let s = crate::settings::get();
    let system = (s.interface_font() == 2 || s.resolved_font() == 2).then(system_faces);
    let fallback = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    macro_rules! bundle {
        ($name:literal, $i:expr) => {
            for (weight, bytes) in [
                include_bytes!(concat!("../assets/fonts/", $name, "-Regular.ttf")).as_slice(),
                include_bytes!(concat!("../assets/fonts/", $name, "-Medium.ttf")).as_slice(),
                include_bytes!(concat!("../assets/fonts/", $name, "-SemiBold.ttf")).as_slice(),
                include_bytes!(concat!("../assets/fonts/", $name, "-Bold.ttf")).as_slice(),
            ]
            .into_iter()
            .enumerate()
            {
                fonts.font_data.insert(FACES[$i][weight].into(), Arc::new(FontData::from_static(bytes)));
            }
        };
    }
    bundle!("JetBrainsMono", 0);
    bundle!("Inter", 1);
    for (i, key) in FACES[2].iter().enumerate() {
        let font = system.and_then(|faces| faces[i].clone()).unwrap_or_else(|| fonts.font_data[FACES[1][i]].clone());
        fonts.font_data.insert((*key).into(), font);
    }
    for key in FACES.iter().flatten() {
        let mut order = vec![(*key).to_owned()];
        order.extend(fallback.iter().cloned());
        fonts.families.insert(fam(key), order);
    }
    for (key, bytes, weight) in [
        ("jakarta-600", include_bytes!("../assets/fonts/PlusJakartaSans-SemiBold.ttf").as_slice(), 2),
        ("jakarta-700", include_bytes!("../assets/fonts/PlusJakartaSans-Bold.ttf").as_slice(), 3),
    ] {
        fonts.font_data.insert(key.into(), Arc::new(FontData::from_static(bytes)));
        let mut order = fonts.families[&fam(FACES[1][weight])].clone();
        order.insert(0, key.into());
        fonts.families.insert(fam(key), order);
    }
    for (family, key) in [(FontFamily::Proportional, FACES[s.interface_font() as usize][0]), (FontFamily::Monospace, FACES[0][0])] {
        fonts.families.insert(family, fonts.families[&fam(key)].clone());
    }
    ctx.set_fonts(fonts);
}

/// Switches the theme and restyles egui's own widgets to match.
pub fn apply(ctx: &egui::Context, dark: bool) {
    IS_DARK.store(dark, Ordering::Relaxed);
    ctx.set_theme(if dark { egui::Theme::Dark } else { egui::Theme::Light });
    let c = p();
    ctx.all_styles_mut(|s| {
        let v = &mut s.visuals;
        v.dark_mode = dark;
        v.panel_fill = c.paper;
        v.window_fill = c.raised;
        v.extreme_bg_color = c.paper;
        v.faint_bg_color = c.bar;
        v.override_text_color = Some(c.ink);
        v.hyperlink_color = accent_text();
        v.selection.bg_fill = c.selection;
        v.selection.stroke.color = c.ink;
        v.text_cursor.stroke.color = c.ink;
        v.text_cursor.stroke.width = 1.5;
        v.window_stroke.width = 0.0;
        v.window_corner_radius = R_MD;
        v.menu_corner_radius = R_MD;
        v.window_shadow = egui::Shadow { offset: [0, 16], blur: 32, spread: 0, color: c.shade };
        v.popup_shadow = egui::Shadow { offset: [0, 16], blur: 32, spread: 0, color: c.shade };
        for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.noninteractive, &mut v.widgets.open] {
            w.corner_radius = R_SM;
            w.bg_stroke.width = 0.0;
            w.fg_stroke.color = c.ink;
            w.expansion = 0.0;
        }
        v.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0, c.line);
        v.widgets.inactive.weak_bg_fill = c.bar;
        v.widgets.inactive.bg_fill = c.bar;
        v.widgets.hovered.weak_bg_fill = c.barh;
        v.widgets.hovered.bg_fill = c.barh;
        v.widgets.active.weak_bg_fill = c.barp;
        v.widgets.active.bg_fill = c.barp;
        v.widgets.open.weak_bg_fill = c.barh;
        s.spacing.item_spacing = egui::vec2(8.0, 8.0);
        s.spacing.button_padding = egui::vec2(16.0, 8.0);
        s.spacing.scroll.bar_width = 4.0;
        s.spacing.scroll.floating = true;
        s.interaction.selectable_labels = false;
        s.animation_time = COLOR_TIME;
        s.text_styles.insert(egui::TextStyle::Body, text(14.0));
        s.text_styles.insert(egui::TextStyle::Button, head(16.0));
        s.text_styles.insert(egui::TextStyle::Small, text(13.0));
        s.text_styles.insert(egui::TextStyle::Monospace, mono(13.0));
        s.text_styles.insert(egui::TextStyle::Heading, head_m(24.0));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_surfaces_and_type_are_neutral_and_readable() {
        let c = DARK;
        for surface in [c.paper, c.surface, c.sunk, c.raised, c.bar, c.barh, c.barp, c.side, c.pane, c.panel, c.steel] {
            assert_eq!(surface, Color32::from_gray(surface.r()));
            for ink in [c.ink, c.ink2, c.muted] {
                assert_eq!(ink, Color32::from_gray(ink.r()));
                assert!(contrast(ink, surface) >= 4.5);
            }
        }
        for color in [c.edge, c.line, c.shade] {
            assert_eq!((color.r(), color.g()), (color.g(), color.b()));
        }
    }

    #[test]
    fn default_body_titles_and_fixed_width_have_distinct_roles() {
        assert_eq!(text(14.).family, fam("inter-400"));
        assert_eq!(reading_font().family, fam("inter-400"));
        assert_eq!(reading_name(true).family, fam("inter-600"));
        assert_eq!(head_m(14.).family, fam("jakarta-600"));
        assert_eq!(notch(22.).family, fam("jakarta-700"));
        assert_eq!(mono(11.).family, fam("jet-400"));
        assert_eq!(mono_m(12.).family, fam("jet-500"));
    }

    #[test]
    fn lifted_names_clear_both_backgrounds() {
        for hex in [0x0000ff, 0x000000, 0xffffff, 0x8a2be2, 0xffff00, 0x5f9ea0, 0x123456] {
            for pal in [&LIGHT, &DARK] {
                let c = readable_on(rgb(hex), pal);
                assert!(contrast(c, pal.paper) >= 4.5 && contrast(c, pal.bar) >= 4.5, "{hex:06x} dark={}", pal.dark);
            }
        }
    }

    #[test]
    fn readable_names_stay_as_they_are() {
        assert_eq!(readable_on(rgb(0xff4a4a), &DARK), rgb(0xff4a4a));
    }

    #[test]
    fn accent_follows_the_theme() {
        assert_eq!(Hue::Accent.bright(), rgb(0xbbf714));
        assert_eq!(DARK.focusbar, LIME);
        assert_eq!(LIGHT.focusbar, rgb(0x426000));
        for fill in [LIME, mix(LIME, Color32::BLACK, 0.16), mix(LIME, Color32::WHITE, 0.05)] {
            assert!(contrast(Hue::Accent.deep(), fill) >= 7.0);
        }
        for pal in [&DARK, &LIGHT] {
            for bg in [pal.paper, pal.panel, pal.bar, pal.barh, pal.barp, pal.steel] {
                assert!(contrast(pal.focusbar, bg) >= 4.5, "accent on {bg:?}");
            }
        }
        assert_eq!(Hue::Twitch.deep(), Color32::WHITE);
        assert_eq!(Hue::YouTube.deep(), Color32::WHITE);
    }
}
