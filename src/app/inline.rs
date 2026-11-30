//! Emotes in the message box. While a message is typed, each emote is one placeholder
//! character, so the caret, Backspace and a selection treat it as one picture, and the box
//! paints the emote over it. What is sent, copied or kept in history always has the emote's
//! name back.
//!
//! A name becomes a picture once a space follows it, as Twitch reads emotes: "Kappa " turns
//! into the picture, "Kappas" stays text. Typing against a picture, or taking away the space
//! after it, turns it back into its name.

use std::collections::HashMap;

/// The placeholders come from Supplementary Private Use Area A, which no keyboard types.
const FIRST: u32 = 0xF_0000;
const LAST: u32 = 0xF_FFFD;

#[derive(Default)]
pub struct Inline {
    by_code: HashMap<String, char>,
    by_char: HashMap<char, String>,
    next: u32,
}

/// What a pass over the box changed: the new text, and where each old character position
/// (0 to the old length, in chars) is now.
pub struct Normalized {
    pub text: String,
    pub map: Vec<usize>,
}

impl Normalized {
    pub fn at(&self, old: usize) -> usize {
        self.map.get(old).or(self.map.last()).copied().unwrap_or(0)
    }
}

impl Inline {
    /// The placeholder for `code`, made the first time it is asked for. None once the area is
    /// used up, which takes some 65,000 different emotes in one run.
    fn intern(&mut self, code: &str) -> Option<char> {
        if let Some(c) = self.by_code.get(code) {
            return Some(*c);
        }
        let n = FIRST + self.next;
        if n > LAST {
            return None;
        }
        let c = char::from_u32(n)?;
        self.next += 1;
        self.by_code.insert(code.to_string(), c);
        self.by_char.insert(c, code.to_string());
        Some(c)
    }

    /// The emote name a placeholder stands for.
    pub fn code(&self, c: char) -> Option<&str> {
        self.by_char.get(&c).map(String::as_str)
    }

    /// The text with every emote's name back.
    pub fn expand(&self, s: &str) -> String {
        let mut out = String::with_capacity(s.len());
        for ch in s.chars() {
            match self.code(ch) {
                Some(code) => out.push_str(code),
                None => out.push(ch),
            }
        }
        out
    }

    /// How many characters Twitch counts in the text.
    pub fn sent_len(&self, s: &str) -> usize {
        s.chars().map(|ch| self.code(ch).map_or(1, |c| c.chars().count())).sum()
    }

    /// Whether the text holds any placeholder.
    pub fn any(&self, s: &str) -> bool {
        s.chars().any(|ch| self.by_char.contains_key(&ch))
    }

    /// One pass over the box: names with a space after them become pictures, pictures that no
    /// longer stand alone become names again. `caret` is where the caret is, in chars: a name
    /// the caret is still at the end of stays text, so typing "Kappa" on the way to "KappaPride"
    /// doesn't flicker. `is_emote` says whether a name is an emote here. None when nothing
    /// changes.
    pub fn normalize(&mut self, s: &str, caret: Option<usize>, is_emote: impl Fn(&str) -> bool) -> Option<Normalized> {
        let chars: Vec<char> = s.chars().collect();
        let n = chars.len();
        let mut out: Vec<char> = Vec::with_capacity(n);
        let mut map = vec![0usize; n + 1];
        let mut changed = false;
        let mut i = 0;
        while i < n {
            if chars[i].is_whitespace() {
                map[i] = out.len();
                out.push(chars[i]);
                i += 1;
                continue;
            }
            let a = i;
            while i < n && !chars[i].is_whitespace() {
                i += 1;
            }
            let b = i;
            let word = &chars[a..b];
            let spaced = b < n;
            let new: Vec<char> = if spaced && word.len() == 1 && self.code(word[0]).is_some_and(&is_emote) {
                word.to_vec()
            } else {
                let text: String = word.iter().collect();
                let text = self.expand(&text);
                let at_end = caret == Some(b);
                match (spaced && !at_end && is_emote(&text)).then(|| self.intern(&text)).flatten() {
                    Some(c) => vec![c],
                    None => text.chars().collect(),
                }
            };
            let start = out.len();
            if new.as_slice() == word {
                for (k, slot) in map.iter_mut().enumerate().take(b).skip(a) {
                    *slot = start + (k - a);
                }
            } else {
                changed = true;
                map[a] = start;
                for slot in map.iter_mut().take(b).skip(a + 1) {
                    *slot = start + new.len();
                }
            }
            out.extend(new);
        }
        map[n] = out.len();
        changed.then(|| Normalized { text: out.into_iter().collect(), map })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn emote(s: &str) -> bool {
        matches!(s, "Kappa" | "sanglouBaldrave" | "LUL" | "LULW")
    }

    fn run(il: &mut Inline, s: &str, caret: Option<usize>) -> String {
        il.normalize(s, caret, emote).map_or_else(|| s.to_string(), |n| n.text)
    }

    #[test]
    fn a_name_with_a_space_after_it_becomes_one_picture() {
        let mut il = Inline::default();
        let t = run(&mut il, "hi Kappa ", Some(9));
        assert_eq!(t.chars().count(), 5);
        assert_eq!(il.expand(&t), "hi Kappa ");
        assert_eq!(il.sent_len(&t), 9);
    }

    #[test]
    fn the_word_being_typed_stays_text() {
        let mut il = Inline::default();
        assert_eq!(run(&mut il, "LUL", Some(3)), "LUL");
        assert_eq!(run(&mut il, "LUL more", Some(3)), "LUL more");
        // Once the caret moves on, it turns into the picture.
        let t = run(&mut il, "LUL more", Some(8));
        assert_eq!(t.chars().count(), 6);
    }

    #[test]
    fn typing_against_a_picture_turns_it_back_into_its_name() {
        let mut il = Inline::default();
        let t = run(&mut il, "LUL ", Some(4));
        let pic = t.chars().next().unwrap();
        // "W" typed right after the picture.
        let typed = format!("{pic}W ");
        let back = run(&mut il, &typed, Some(2));
        assert_eq!(back, "LULW ", "the caret is still at its end");
        let later = run(&mut il, &back, Some(5));
        assert_eq!(il.expand(&later), "LULW ");
        assert_eq!(later.chars().count(), 2, "LULW is an emote too, and the caret has left it");
    }

    #[test]
    fn taking_the_space_away_turns_a_picture_back_into_text() {
        let mut il = Inline::default();
        let t = run(&mut il, "Kappa ", Some(6));
        let without: String = t.chars().take(1).collect();
        let n = il.normalize(&without, Some(1), emote).expect("changes");
        assert_eq!(n.text, "Kappa");
        assert_eq!(n.at(1), 5, "the caret stays at the end of the name");
    }

    #[test]
    fn not_an_emote_here_means_text() {
        let mut il = Inline::default();
        let t = run(&mut il, "Kappa ", Some(6));
        let other = il.normalize(&t, Some(2), |_| false).expect("changes");
        assert_eq!(other.text, "Kappa ");
    }

    #[test]
    fn caret_positions_follow_the_text() {
        let mut il = Inline::default();
        let n = il.normalize("a Kappa b", Some(9), emote).expect("changes");
        assert_eq!(n.text.chars().count(), 5);
        assert_eq!(n.at(0), 0);
        assert_eq!(n.at(2), 2);
        assert_eq!(n.at(4), 3, "inside the name goes to after the picture");
        assert_eq!(n.at(7), 3);
        assert_eq!(n.at(9), 5);
        assert_eq!(n.at(99), 5);
    }

    #[test]
    fn plain_text_and_unknown_placeholders_pass_through() {
        let mut il = Inline::default();
        assert!(il.normalize("just words here ", Some(0), emote).is_none());
        let stray = "\u{F1234} x";
        assert!(il.normalize(stray, Some(0), emote).is_none());
        assert_eq!(il.expand(stray), stray);
    }

    #[test]
    fn the_same_name_gets_the_same_placeholder() {
        let mut il = Inline::default();
        let t = run(&mut il, "Kappa Kappa ", Some(12));
        let v: Vec<char> = t.chars().collect();
        assert_eq!(v.len(), 4);
        assert_eq!(v[0], v[2]);
        assert!(il.any(&t));
        assert!(!il.any("Kappa"));
    }
}
