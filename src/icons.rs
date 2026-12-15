//! The app's line icons, drawn from the design guide's SVG paths (24 by 24, round caps
//! and joins) and rasterised once per size at the screen's scale, then tinted when painted.
//!
//! Stroke follows the guide: 1.75 at 16 and 20px, 2 at 14 and 24px and up.

use eframe::egui::{self, Color32, ColorImage, Pos2, Rect, TextureHandle, TextureOptions};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// Name and inner SVG of each icon. `currentColor` is drawn white and tinted.
const ICONS: &[(&str, &str)] = &[
    ("chat", r#"<path d="M5 5h14a1 1 0 0 1 1 1v10a1 1 0 0 1-1 1h-8l-4 3v-3H5a1 1 0 0 1-1-1V6a1 1 0 0 1 1-1z"/>"#),
    ("star", r#"<path d="M12 3l2.7 5.6 6.1.9-4.4 4.3 1 6.1L12 17l-5.4 2.9 1-6.1-4.4-4.3 6.1-.9z"/>"#),
    ("spark", r#"<path d="M12 3l2 7 7 2-7 2-2 7-2-7-7-2 7-2z"/>"#),
    ("bot", r#"<rect x="5" y="8" width="14" height="11"/><path d="M12 4v4M9 13h.01M15 13h.01"/>"#),
    ("caret", r#"<path d="M6 9l6 6 6-6"/>"#),
    ("check", r#"<path d="M5 12.5l4.5 4.5L19 7.5"/>"#),
    ("x", r#"<path d="M6 6l12 12M18 6L6 18"/>"#),
    ("reply", r#"<path d="M9 14L4 9l5-5"/><path d="M4 9h10a6 6 0 0 1 6 6v4"/>"#),
    ("pin", r#"<path d="M12 16v6"/><path d="M8 3h8l-1 6 3 3v2H6v-2l3-3z"/>"#),
    ("copy", r#"<rect x="8" y="8" width="12" height="12"/><path d="M16 8V4H4v12h4"/>"#),
    ("trash", r#"<path d="M4 7h16M10 11v6M14 11v6M6 7l1 13h10l1-13M9 7V4h6v3"/>"#),
    ("clock", r#"<circle cx="12" cy="12" r="8"/><path d="M12 8v4l3 2"/>"#),
    ("ban", r#"<circle cx="12" cy="12" r="8"/><path d="M6.5 6.5l11 11"/>"#),
    ("more", r#"<path d="M5 12h.01M12 12h.01M19 12h.01" stroke-width="3"/>"#),
    ("down", r#"<path d="M12 5v14M6 13l6 6 6-6"/>"#),
    ("send", r#"<path d="M4 12l16-8-6 16-3-7z"/><path d="M11 13l9-9"/>"#),
    ("user", r#"<circle cx="12" cy="8" r="4"/><path d="M4 21c1-4 4-6 8-6s7 2 8 6"/>"#),
    (
        "gear",
        r#"<circle cx="12" cy="12" r="3"/><path d="M12 3v3M12 18v3M3 12h3M18 12h3M5.6 5.6l2.1 2.1M16.3 16.3l2.1 2.1M5.6 18.4l2.1-2.1M16.3 7.7l2.1-2.1"/>"#,
    ),
    ("refresh", r#"<path d="M20 11a8 8 0 0 0-14-5L4 8"/><path d="M4 4v4h4"/><path d="M4 13a8 8 0 0 0 14 5l2-2"/><path d="M20 20v-4h-4"/>"#),
    ("logout", r#"<path d="M15 4h4v16h-4"/><path d="M10 8l-4 4 4 4M6 12h10"/>"#),
    ("ext", r#"<path d="M7 17L17 7M9 7h8v8"/>"#),
    ("mega", r#"<path d="M4 10v4h3l8 5V5L7 10z"/><path d="M18 9a4 4 0 0 1 0 6"/>"#),
    ("raid", r#"<path d="M4 12h12M12 6l6 6-6 6"/>"#),
    ("video", r#"<rect x="3" y="7" width="13" height="10"/><path d="M16 11l5-3v8l-5-3"/>"#),
    ("sword", r#"<path d="M14 4h6v6L9 21l-3-3z"/><path d="M5 14l5 5"/>"#),
    ("at", r#"<circle cx="12" cy="12" r="3.5"/><path d="M15.5 12v1.5a2.5 2.5 0 0 0 5 0V12a8.5 8.5 0 1 0-3.5 6.9"/>"#),
    ("note", r#"<path d="M5 4h14v16H5z"/><path d="M9 9h6M9 13h6M9 17h3"/>"#),
    ("plus", r#"<path d="M12 5v14M5 12h14"/>"#),
    ("minus", r#"<path d="M5 12h14"/>"#),
    (
        "cog",
        r#"<circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z"/>"#,
    ),
    ("sliders", r#"<path d="M4 7h9M17 7h3M4 17h3M11 17h9"/><circle cx="15" cy="7" r="2"/><circle cx="9" cy="17" r="2"/>"#),
    ("hype", r#"<path d="M13 3L5 13.5h6L10 21l8-10.5h-6z"/>"#),
    ("poll", r#"<path d="M5 20V11M12 20V5M19 20v-6"/>"#),
    ("trend", r#"<path d="M4 16l5-5 4 4 7-7"/><path d="M15 8h5v5"/>"#),
    (
        "users",
        r#"<circle cx="9" cy="8" r="3.5"/><path d="M3 20c.7-3.5 3-5.5 6-5.5s5.3 2 6 5.5"/><path d="M16 4.5a3.5 3.5 0 0 1 0 7M18 14.8c1.6.8 2.6 2.6 3 5.2"/>"#,
    ),
    ("up", r#"<path d="M6 15l6-6 6 6"/>"#),
    ("dl", r#"<path d="M12 4v11M7 10l5 5 5-5M5 20h14"/>"#),
    ("warn", r#"<path d="M12 4l9 16H3z"/><path d="M12 10v4M12 17h.01"/>"#),
    ("bell", r#"<path d="M6 16v-5a6 6 0 0 1 12 0v5l2 2H4z"/><path d="M10 21h4"/>"#),
    ("info", r#"<circle cx="12" cy="12" r="8"/><path d="M12 11v5M12 8h.01"/>"#),
    ("alert", r#"<circle cx="12" cy="12" r="8"/><path d="M12 8v5M12 16h.01"/>"#),
    ("link", r#"<path d="M10 14a4 4 0 0 0 6 0l3-3a4 4 0 0 0-6-6l-1 1"/><path d="M14 10a4 4 0 0 0-6 0l-3 3a4 4 0 0 0 6 6l1-1"/>"#),
    ("doc", r#"<path d="M6 3h9l3 3v15H6z"/><path d="M9 10h6M9 14h6"/>"#),
    ("smile", r#"<circle cx="12" cy="12" r="8.5"/><path d="M8.5 14q3.5 3.5 7 0"/><path d="M9 10h.01M15 10h.01" stroke-width="2.6"/>"#),
    ("search", r#"<circle cx="11" cy="11" r="6"/><path d="M20 20l-4.5-4.5"/>"#),
    (
        "sstar",
        r#"<path fill="currentColor" stroke="none" d="M12 2.6L14.47 9.2L21.51 9.51L15.99 13.9L17.88 20.69L12 16.8L6.12 20.69L8.01 13.9L2.49 9.51L9.53 9.2Z"/>"#,
    ),
    ("crown", r#"<path fill="currentColor" stroke="none" d="M2 17V6l5.5 4.5L12 3l4.5 7.5L22 6v11ZM2 18.5h20V21H2Z"/>"#),
    ("gem", r#"<path fill="currentColor" stroke="none" d="M7 4h10l5 6-10 11L2 10Z"/>"#),
    (
        "dollar",
        r#"<path fill="currentColor" stroke="none" d="M5 4.5h14V7H5ZM5 4.5h2.5v8.75H5ZM5 10.75h14v2.5H5ZM16.5 10.75H19v8.75h-2.5ZM5 17h14v2.5H5ZM10.75 2h2.5v20h-2.5Z"/>"#,
    ),
    // Platform marks: where a line, tab or chatter comes from.
    (
        "p-twitch",
        r#"<path fill="currentColor" stroke="none" fill-rule="evenodd" d="M11.571 4.714h1.715v5.143H11.57zm4.715 0H18v5.143h-1.714zM6 0L1.714 4.286v15.428h5.143V24l4.286-4.286h3.428L22.286 12V0zm14.571 11.143l-3.428 3.428h-3.429l-3 3v-3H6.857V1.714h13.714Z"/>"#,
    ),
    (
        "p-kick",
        r#"<path fill="currentColor" stroke="none" fill-rule="evenodd" d="M1.333 0h8v5.333H12V2.667h2.667V0h8v8H20v2.667h-2.667v2.666H20V16h2.667v8h-8v-2.667H12v-2.666H9.333V24h-8Z"/>"#,
    ),
    (
        "p-yt",
        r#"<path fill="currentColor" stroke="none" fill-rule="evenodd" d="M23.498 6.186a3.016 3.016 0 0 0-2.122-2.136C19.505 3.545 12 3.545 12 3.545s-7.505 0-9.377.505A3.017 3.017 0 0 0 .502 6.186C0 8.07 0 12 0 12s0 3.93.502 5.814a3.016 3.016 0 0 0 2.122 2.136c1.871.505 9.376.505 9.376.505s7.505 0 9.377-.505a3.015 3.015 0 0 0 2.122-2.136C24 15.93 24 12 24 12s0-3.93-.502-5.814zM9.545 15.568V8.432L15.818 12l-6.273 3.568z"/>"#,
    ),
];

/// Solid glyphs: filled, drawn larger in event squares.
pub fn is_solid(name: &str) -> bool {
    matches!(name, "sstar" | "crown" | "gem" | "dollar" | "p-kick" | "p-twitch" | "p-yt")
}

/// The window keys' own 16px glyphs, with square caps.
const WINDOW: &[(&str, &str)] = &[
    ("win-min", r#"<path d="M3 8h10"/>"#),
    ("win-max", r#"<rect x="3" y="3" width="10" height="10"/>"#),
    ("win-restore", r#"<rect x="3" y="5" width="8" height="8"/><path d="M5.5 5V3h7.5v7.5h-2"/>"#),
    ("win-close", r#"<path d="M3.5 3.5l9 9M12.5 3.5l-9 9"/>"#),
];

const LOCKUP: &str = include_str!("../assets/logo/lockup.svg");
const MARK: &str = include_str!("../assets/logo/mark.svg");

type Cache = Mutex<HashMap<(String, u32, u32), Option<TextureHandle>>>;

fn cache() -> &'static Cache {
    static C: OnceLock<Cache> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

fn stroke_for(size: f32) -> f32 {
    if (15.0..23.0).contains(&size) {
        1.75
    } else {
        2.0
    }
}

fn source(name: &str, size: f32) -> Option<String> {
    if name == "logo" {
        return Some(LOCKUP.into());
    }
    if name == "snout" {
        return Some(MARK.into());
    }
    if let Some((_, inner)) = WINDOW.iter().find(|(n, _)| *n == name) {
        return Some(format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="#fff" stroke-width="1.25" stroke-linecap="square">{inner}</svg>"##
        ));
    }
    let (_, inner) = ICONS.iter().find(|(n, _)| *n == name)?;
    let inner = inner.replace("currentColor", "#fff");
    Some(format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="{}" stroke-linecap="round" stroke-linejoin="round">{inner}</svg>"##,
        stroke_for(size)
    ))
}

fn rasterise(svg: &str, w: u32, h: u32) -> Option<ColorImage> {
    let tree = resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default()).ok()?;
    let mut pix = resvg::tiny_skia::Pixmap::new(w.max(1), h.max(1))?;
    let size = tree.size();
    let t = resvg::tiny_skia::Transform::from_scale(w as f32 / size.width(), h as f32 / size.height());
    resvg::render(&tree, t, &mut pix.as_mut());
    Some(ColorImage::from_rgba_premultiplied([w as usize, h as usize], pix.data()))
}

pub fn texture(ctx: &egui::Context, name: &str, size: egui::Vec2) -> Option<TextureHandle> {
    let ppp = ctx.pixels_per_point();
    let (w, h) = ((size.x * ppp).round().max(1.0) as u32, (size.y * ppp).round().max(1.0) as u32);
    let key = (name.to_string(), w, h);
    let mut map = cache().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(t) = map.get(&key) {
        return t.clone();
    }
    let tex =
        source(name, size.x).and_then(|svg| rasterise(&svg, w, h)).map(|img| ctx.load_texture(format!("icon-{name}-{w}x{h}"), img, TextureOptions::LINEAR));
    if tex.is_none() {
        log::warn!("icon {name} could not be drawn");
    }
    map.insert(key, tex.clone());
    tex
}

/// Align small SVG textures to the physical grid, also on fractional scaling displays.
pub fn pixel_rect(painter: &egui::Painter, center: Pos2, size: egui::Vec2) -> Rect {
    let scale = painter.ctx().pixels_per_point();
    let snap = |v: f32| (v * scale).round() / scale;
    let size = egui::vec2(snap(size.x), snap(size.y));
    let min = egui::pos2(snap(center.x), snap(center.y)) - size * 0.5;
    Rect::from_min_size(egui::pos2(snap(min.x), snap(min.y)), size)
}

/// Paints the icon `name`, `size` points square, centred on `center`, in `color`.
pub fn paint(painter: &egui::Painter, name: &str, center: Pos2, size: f32, color: Color32) {
    let rect = pixel_rect(
        painter,
        center,
        match name {
            "snout" => egui::vec2(size, size * 518.0 / 608.0),
            _ => egui::vec2(size, size),
        },
    );
    if let Some(tex) = texture(painter.ctx(), name, rect.size()) {
        painter.image(tex.id(), rect, Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), color);
    }
}

/// Paint the dashboard lockup at its native aspect ratio.
pub fn paint_logo(painter: &egui::Painter, left: f32, cy: f32, height: f32, color: Color32) -> f32 {
    // Match Control. Derive width from the raster height to preserve the aspect ratio,
    // and draw one texel per physical pixel at fractional display scales.
    let scale = painter.ctx().pixels_per_point();
    let aspect = 2872.0 / 518.0;
    let px = (height * scale).round().clamp(4.0, 1024.0);
    let logical_width = aspect * height;
    let size = egui::vec2((px * aspect).round() / scale, px / scale);
    let center = egui::pos2(left + logical_width * 0.5, cy);
    let min = center - size * 0.5;
    let rect = Rect::from_min_size(egui::pos2((min.x * scale).round() / scale, (min.y * scale).round() / scale), size);
    if let Some(tex) = texture(painter.ctx(), "logo", size) {
        painter.image(tex.id(), rect, Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), color);
    }
    left + logical_width.round()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_draws() {
        for (name, _) in ICONS.iter().chain(WINDOW.iter()).chain([("logo", ""), ("snout", "")].iter()) {
            let svg = source(name, 16.0).unwrap_or_default();
            let img = rasterise(&svg, 32, 32);
            assert!(img.is_some(), "{name}");
            let img = img.unwrap_or_else(|| ColorImage::new([1, 1], vec![Color32::TRANSPARENT]));
            assert!(img.pixels.iter().any(|p| p.a() > 0), "{name} is blank");
        }
    }

    #[test]
    fn strokes_follow_the_guide() {
        assert_eq!(stroke_for(14.0), 2.0);
        assert_eq!(stroke_for(16.0), 1.75);
        assert_eq!(stroke_for(20.0), 1.75);
        assert_eq!(stroke_for(24.0), 2.0);
    }
}
