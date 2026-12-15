//! The font shaper handles glyph order within a word. Chat lays out each word,
//! link and emote separately, so resolve their visual order after wrapping.
use super::{Item, ItemKind, Part};
use unicode_bidi::{bidi_class, BidiClass, BidiInfo, Level};

/// Only allocate a bidi layout for messages containing right-to-left text.
/// Keep the same paragraph direction across soft line breaks.
pub(super) fn direction(parts: &[Part]) -> Option<Level> {
    let mut first = None;
    for part in parts {
        let (Part::Text { v } | Part::Link { v, .. } | Part::Mention { v, .. }) = part else { continue };
        if v.is_ascii() {
            if first.is_none() && v.bytes().any(|b| b.is_ascii_alphabetic()) {
                first = Some(Level::ltr());
            }
            continue;
        }
        for ch in v.chars() {
            match bidi_class(ch) {
                BidiClass::R | BidiClass::AL => return Some(first.unwrap_or_else(Level::rtl)),
                BidiClass::L => first = Some(Level::ltr()),
                _ => {}
            }
        }
    }
    None
}

fn visual_order<'a>(words: impl Iterator<Item = &'a str>, base: Level) -> Vec<usize> {
    let mut text = String::new();
    let mut offsets = Vec::new();
    for word in words {
        offsets.push(text.len());
        // Treat images and empty items as neutral objects, preserving links and numbers.
        text.push_str(if word.is_empty() { "\u{fffc}" } else { word });
    }
    let info = BidiInfo::new(&text, Some(base));
    let levels: Vec<_> = offsets.into_iter().map(|start| info.levels[start]).collect();
    BidiInfo::reorder_visual(&levels)
}

pub(super) fn position(items: &mut [Item], base: Level) {
    if items.len() < 2 {
        return;
    }
    let order = visual_order(
        items.iter().map(|item| match &item.kind {
            ItemKind::Galley(g) => g.text(),
            _ => "",
        }),
        base,
    );
    // Move rectangles only. Text, links, selection and clipboard order stay logical.
    let mut x = items[0].rect.left();
    let advances: Vec<_> =
        items.iter().enumerate().map(|(i, item)| items.get(i + 1).map_or(item.rect.width(), |next| next.rect.left() - item.rect.left())).collect();
    for i in order {
        let r = &mut items[i].rect;
        *r = r.translate(eframe::egui::vec2(x - r.left(), 0.0));
        x += advances[i];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_message_order_without_reversing_words_or_numbers() {
        let rtl = Level::rtl();
        assert_eq!(visual_order(["مرحبا", " ", "بالعالم"].into_iter(), rtl), [2, 1, 0]);
        assert_eq!(visual_order(["שלום", " ", "עולם", " ", "123", " ", "live"].into_iter(), rtl), [6, 5, 4, 3, 2, 1, 0]);
        assert_eq!(visual_order(["hi", " ", "שלום", " ", "עולם", " ", "🌱"].into_iter(), Level::ltr()), [0, 1, 4, 3, 2, 5, 6]);
        assert_eq!(visual_order(["مرحبا", "", "هنا"].into_iter(), rtl), [2, 1, 0]);
    }

    #[test]
    fn only_apply_to_bidi_content_and_keep_the_first_strong_direction() {
        let base = |v: &str| direction(&[Part::Text { v: v.into() }]);
        assert_eq!(base("hello 🌱 世界 안녕하세요"), None);
        assert_eq!(base("2026 مرحبا بالعالم"), Some(Level::rtl()));
        assert_eq!(base("hello שלום עולם"), Some(Level::ltr()));
    }
}
