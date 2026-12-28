use std::collections::BTreeSet;

use gpui::{Keystroke, Modifiers};
use qol_hotkeys::chord::{self, Cap, Chord, Glyph, ModifierToken};
use qol_hotkeys::grammar::{self, NamedKey};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Press {
    Key(grammar::Key),
    UpDown,
    LeftRight,
    Arrows,
    Type,
    Drag,
    Held,
    Wheel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key {
    mods: u8,
    press: Press,
}

impl Key {
    pub const ENTER: Self = Self::named(NamedKey::Enter);
    pub const ESC: Self = Self::named(NamedKey::Escape);
    pub const TAB: Self = Self::named(NamedKey::Tab);
    pub const BACKSPACE: Self = Self::named(NamedKey::Backspace);
    pub const SPACE: Self = Self::named(NamedKey::Space);
    pub const DELETE: Self = Self::named(NamedKey::Delete);
    pub const HOME: Self = Self::named(NamedKey::Home);
    pub const END: Self = Self::named(NamedKey::End);
    pub const PAGE_UP: Self = Self::named(NamedKey::PageUp);
    pub const PAGE_DOWN: Self = Self::named(NamedKey::PageDown);
    pub const UP: Self = Self::named(NamedKey::Up);
    pub const DOWN: Self = Self::named(NamedKey::Down);
    pub const LEFT: Self = Self::named(NamedKey::Left);
    pub const RIGHT: Self = Self::named(NamedKey::Right);
    pub const UP_DOWN: Self = Self::press(Press::UpDown);
    pub const LEFT_RIGHT: Self = Self::press(Press::LeftRight);
    pub const ARROWS: Self = Self::press(Press::Arrows);
    pub const TYPE: Self = Self::press(Press::Type);
    pub const DRAG: Self = Self::press(Press::Drag);
    pub const CTRL: Self = Self::press(Press::Held).ctrl();
    pub const SHIFT: Self = Self::press(Press::Held).shift();
    pub const WHEEL: Self = Self::press(Press::Wheel);

    const fn press(press: Press) -> Self {
        Self { mods: 0, press }
    }

    const fn named(named: NamedKey) -> Self {
        Self::press(Press::Key(grammar::Key::Named(named)))
    }

    pub const fn letter(letter: char) -> Self {
        let lower = letter.to_ascii_lowercase();
        assert!(lower.is_ascii_lowercase());
        Self::press(Press::Key(grammar::Key::Letter(lower as u8 - b'a')))
    }

    pub const fn symbol(symbol: char) -> Self {
        Self::press(Press::Key(grammar::Key::Symbol(symbol)))
    }

    pub fn parse(spec: &str) -> Option<Self> {
        let chord = chord::parse(spec)?;
        let mods = chord
            .mods
            .iter()
            .fold(0, |bits, modifier| bits | bit(*modifier));
        Some(Self {
            mods,
            press: Press::Key(chord.key),
        })
    }

    const fn with(self, modifier: ModifierToken) -> Self {
        Self {
            mods: self.mods | bit(modifier),
            press: self.press,
        }
    }

    pub const fn ctrl(self) -> Self {
        self.with(ModifierToken::Ctrl)
    }

    pub const fn alt(self) -> Self {
        self.with(ModifierToken::Alt)
    }

    pub const fn shift(self) -> Self {
        self.with(ModifierToken::Shift)
    }

    pub const fn platform(self) -> Self {
        self.with(ModifierToken::Platform)
    }

    pub const fn secondary(self) -> Self {
        self.with(ModifierToken::Secondary)
    }

    pub fn keystroke(self) -> Option<Keystroke> {
        let Press::Key(key) = self.press else {
            return None;
        };
        Some(self.strike(key_name(key)))
    }

    pub fn matches(self, keystroke: &Keystroke) -> bool {
        let Press::Key(key) = self.press else {
            return false;
        };
        let wanted = self.strike(key_name(key));
        let shift_types_it = matches!(key, grammar::Key::Symbol(_)) && !wanted.modifiers.shift;
        let pressed = keystroke.modifiers;
        keystroke.key == wanted.key
            && pressed.control == wanted.modifiers.control
            && pressed.alt == wanted.modifiers.alt
            && pressed.platform == wanted.modifiers.platform
            && (shift_types_it || pressed.shift == wanted.modifiers.shift)
    }

    pub fn cap_keystrokes(self) -> Vec<Option<Keystroke>> {
        let arrows: &[NamedKey] = match self.press {
            Press::UpDown => &[NamedKey::Up, NamedKey::Down],
            Press::LeftRight => &[NamedKey::Left, NamedKey::Right],
            Press::Arrows => &[
                NamedKey::Left,
                NamedKey::Right,
                NamedKey::Up,
                NamedKey::Down,
            ],
            Press::Key(_) | Press::Type | Press::Drag | Press::Held | Press::Wheel => {
                return Vec::new()
            }
        };
        let lead = self.caps().len().saturating_sub(arrows.len());
        std::iter::repeat_with(|| None)
            .take(lead)
            .chain(
                arrows
                    .iter()
                    .map(|arrow| Some(self.strike(key_name(grammar::Key::Named(*arrow))))),
            )
            .collect()
    }

    fn strike(self, key: String) -> Keystroke {
        let has = |modifier: ModifierToken| self.mods & bit(modifier) != 0;
        let secondary = if has(ModifierToken::Secondary) {
            Modifiers::secondary_key()
        } else {
            Modifiers::default()
        };
        Keystroke {
            modifiers: Modifiers {
                control: has(ModifierToken::Ctrl) || secondary.control,
                alt: has(ModifierToken::Alt),
                shift: has(ModifierToken::Shift),
                platform: has(ModifierToken::Platform) || secondary.platform,
                function: false,
            },
            key,
            key_char: None,
        }
    }

    pub fn caps(self) -> Vec<Cap> {
        let mods = MODIFIERS
            .into_iter()
            .filter(|modifier| self.mods & bit(*modifier) != 0)
            .collect::<BTreeSet<_>>();
        let glyphs = |glyphs: &[Glyph]| {
            let mut caps = chord::modifier_caps(&mods);
            caps.extend(glyphs.iter().map(|glyph| Cap::Glyph(*glyph)));
            caps
        };
        match self.press {
            Press::Key(key) => chord::caps(&Chord { mods, key }).unwrap_or_default(),
            Press::UpDown => glyphs(&[Glyph::Up, Glyph::Down]),
            Press::LeftRight => glyphs(&[Glyph::Left, Glyph::Right]),
            Press::Arrows => glyphs(&[Glyph::Left, Glyph::Right, Glyph::Up, Glyph::Down]),
            Press::Type => vec![Cap::Text("type".to_owned())],
            Press::Drag => vec![Cap::Text("drag".to_owned())],
            Press::Held => chord::held_caps(&mods),
            Press::Wheel => {
                let mut caps = chord::modifier_caps(&mods);
                chord::push(&mut caps, Cap::Text("wheel".to_owned()));
                caps
            }
        }
    }
}

fn key_name(key: grammar::Key) -> String {
    match key {
        grammar::Key::Letter(index) => char::from(b'a' + index).to_string(),
        grammar::Key::Digit(index) => char::from(b'0' + index).to_string(),
        grammar::Key::Function(number) => format!("f{number}"),
        grammar::Key::Symbol(symbol) => symbol.to_string(),
        grammar::Key::Named(named) => match named {
            NamedKey::Space => "space",
            NamedKey::Enter => "enter",
            NamedKey::Escape => "escape",
            NamedKey::Tab => "tab",
            NamedKey::Backspace => "backspace",
            NamedKey::Delete => "delete",
            NamedKey::Insert => "insert",
            NamedKey::Home => "home",
            NamedKey::End => "end",
            NamedKey::PageUp => "pageup",
            NamedKey::PageDown => "pagedown",
            NamedKey::Up => "up",
            NamedKey::Down => "down",
            NamedKey::Left => "left",
            NamedKey::Right => "right",
            NamedKey::PrintScreen => "printscreen",
            NamedKey::Pause => "pause",
        }
        .to_owned(),
    }
}

const MODIFIERS: [ModifierToken; 5] = [
    ModifierToken::Ctrl,
    ModifierToken::Alt,
    ModifierToken::Shift,
    ModifierToken::Platform,
    ModifierToken::Secondary,
];

const fn bit(modifier: ModifierToken) -> u8 {
    match modifier {
        ModifierToken::Ctrl => 1,
        ModifierToken::Alt => 2,
        ModifierToken::Shift => 4,
        ModifierToken::Platform => 8,
        ModifierToken::Secondary => 16,
    }
}

#[cfg(test)]
mod tests {
    use super::Key;
    use gpui::{Keystroke, Modifiers};
    use qol_hotkeys::chord::{Cap, Glyph};

    #[test]
    fn a_key_names_itself_through_the_one_namer() {
        assert_eq!(Key::ENTER.caps(), [Cap::Glyph(Glyph::Enter)]);
        assert_eq!(Key::ESC.caps(), [Cap::Text("esc".into())]);
        assert_eq!(
            Key::UP_DOWN.caps(),
            [Cap::Glyph(Glyph::Up), Cap::Glyph(Glyph::Down)]
        );
        assert_eq!(Key::letter('A').caps(), [Cap::Text("a".into())]);
        assert_eq!(Key::parse("alt+s"), Some(Key::letter('s').alt()));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn modifiers_are_lowercase_words_on_linux() {
        assert_eq!(
            Key::ENTER.shift().caps(),
            [Cap::Text("shift+".into()), Cap::Glyph(Glyph::Enter)]
        );
        assert_eq!(
            Key::letter('w').platform().caps(),
            [Cap::Text("super+w".into())]
        );
        assert_eq!(
            Key::UP_DOWN.ctrl().caps(),
            [
                Cap::Text("ctrl+".into()),
                Cap::Glyph(Glyph::Up),
                Cap::Glyph(Glyph::Down)
            ]
        );
        assert_eq!(Key::CTRL.caps(), [Cap::Text("ctrl".into())]);
        assert_eq!(Key::SHIFT.caps(), [Cap::Text("shift".into())]);
    }

    fn stroke(key: &str, modifiers: Modifiers) -> Keystroke {
        Keystroke {
            modifiers,
            key: key.to_owned(),
            key_char: None,
        }
    }

    #[test]
    fn a_concrete_key_becomes_the_keystroke_it_names() {
        let cases = [
            (Key::ENTER, "enter"),
            (Key::ESC, "escape"),
            (Key::TAB, "tab"),
            (Key::BACKSPACE, "backspace"),
            (Key::SPACE, "space"),
            (Key::DELETE, "delete"),
            (Key::HOME, "home"),
            (Key::END, "end"),
            (Key::UP, "up"),
            (Key::DOWN, "down"),
            (Key::LEFT, "left"),
            (Key::RIGHT, "right"),
            (Key::letter('R'), "r"),
            (Key::symbol('/'), "/"),
        ];
        for (key, name) in cases {
            assert_eq!(
                key.keystroke(),
                Some(stroke(name, Modifiers::default())),
                "key: {name}"
            );
        }
    }

    #[test]
    fn modifiers_ride_on_the_keystroke() {
        let shift = Modifiers {
            shift: true,
            ..Modifiers::default()
        };
        let alt = Modifiers {
            alt: true,
            ..Modifiers::default()
        };
        let ctrl = Modifiers {
            control: true,
            ..Modifiers::default()
        };
        assert_eq!(Key::ENTER.shift().keystroke(), Some(stroke("enter", shift)));
        assert_eq!(Key::letter('s').alt().keystroke(), Some(stroke("s", alt)));
        assert_eq!(Key::UP.ctrl().keystroke(), Some(stroke("up", ctrl)));
        assert_eq!(
            Key::ENTER.secondary().keystroke(),
            Some(stroke("enter", Modifiers::secondary_key()))
        );
        assert_eq!(
            Key::parse("ctrl+shift+f5").and_then(Key::keystroke),
            Some(stroke(
                "f5",
                Modifiers {
                    control: true,
                    shift: true,
                    ..Modifiers::default()
                }
            ))
        );
    }

    #[test]
    fn a_key_matches_the_keystroke_it_names_and_nothing_else() {
        let none = Modifiers::default();
        let ctrl = Modifiers {
            control: true,
            ..Modifiers::default()
        };
        let shift = Modifiers {
            shift: true,
            ..Modifiers::default()
        };
        let cases = [
            ("left", Key::LEFT, stroke("left", none), true),
            (
                "left with ctrl held",
                Key::LEFT,
                stroke("left", ctrl),
                false,
            ),
            ("ctrl+left", Key::LEFT.ctrl(), stroke("left", ctrl), true),
            (
                "ctrl+left without ctrl",
                Key::LEFT.ctrl(),
                stroke("left", none),
                false,
            ),
            ("another key", Key::LEFT, stroke("right", none), false),
            ("a letter", Key::letter('a'), stroke("a", none), true),
            (
                "a letter with shift",
                Key::letter('a'),
                stroke("a", shift),
                false,
            ),
            (
                "shift+a",
                Key::letter('a').shift(),
                stroke("a", shift),
                true,
            ),
            (
                "a symbol typed with shift",
                Key::symbol('+'),
                stroke("+", shift),
                true,
            ),
            (
                "a symbol typed without shift",
                Key::symbol('+'),
                stroke("+", none),
                true,
            ),
            (
                "a symbol with ctrl held",
                Key::symbol('+'),
                stroke("+", ctrl),
                false,
            ),
        ];
        for (name, key, keystroke, expected) in cases {
            assert_eq!(key.matches(&keystroke), expected, "{name}");
        }
    }

    #[test]
    fn a_parsed_key_matches_its_keystroke() {
        let ctrl_shift = Modifiers {
            control: true,
            shift: true,
            ..Modifiers::default()
        };
        let cases = [
            ("PageUp", stroke("pageup", Modifiers::default())),
            ("Plus", stroke("+", Modifiers::default())),
            ("Escape", stroke("escape", Modifiers::default())),
            ("ctrl+shift+f5", stroke("f5", ctrl_shift)),
        ];
        for (spec, keystroke) in cases {
            let key = Key::parse(spec).expect(spec);
            assert!(key.matches(&keystroke), "{spec}");
        }
    }

    #[test]
    fn a_composite_key_matches_no_keystroke() {
        for key in [
            Key::TYPE,
            Key::DRAG,
            Key::CTRL,
            Key::SHIFT,
            Key::UP_DOWN,
            Key::WHEEL,
        ] {
            assert!(
                !key.matches(&stroke("up", Modifiers::default())),
                "key: {key:?}"
            );
        }
    }

    #[test]
    fn the_wheel_names_its_modifiers_before_it() {
        assert_eq!(Key::WHEEL.caps(), [Cap::Text("wheel".into())]);
        assert_eq!(Key::WHEEL.keystroke(), None);
        assert!(Key::WHEEL.cap_keystrokes().is_empty());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn ctrl_wheel_reads_as_one_word_on_linux() {
        assert_eq!(Key::WHEEL.ctrl().caps(), [Cap::Text("ctrl+wheel".into())]);
        assert_eq!(
            Key::WHEEL.secondary().caps(),
            [Cap::Text("ctrl+wheel".into())]
        );
    }

    #[test]
    fn typing_dragging_and_held_keys_have_no_keystroke() {
        for key in [
            Key::TYPE,
            Key::DRAG,
            Key::CTRL,
            Key::SHIFT,
            Key::UP_DOWN,
            Key::ARROWS,
            Key::WHEEL,
        ] {
            assert_eq!(key.keystroke(), None, "key: {key:?}");
        }
    }

    #[test]
    fn a_composite_key_clicks_per_arrow() {
        let none = Modifiers::default();
        assert_eq!(
            Key::UP_DOWN.cap_keystrokes(),
            [Some(stroke("up", none)), Some(stroke("down", none))]
        );
        assert_eq!(
            Key::LEFT_RIGHT.cap_keystrokes(),
            [Some(stroke("left", none)), Some(stroke("right", none))]
        );
        assert_eq!(
            Key::ARROWS.cap_keystrokes(),
            [
                Some(stroke("left", none)),
                Some(stroke("right", none)),
                Some(stroke("up", none)),
                Some(stroke("down", none)),
            ]
        );
    }

    #[test]
    fn a_composite_with_a_modifier_keeps_it_on_every_arrow() {
        let held = Key::UP_DOWN.ctrl();
        let strokes = held.cap_keystrokes();
        assert_eq!(strokes.len(), held.caps().len());
        let ctrl = Modifiers {
            control: true,
            ..Modifiers::default()
        };
        let lead = strokes.len() - 2;
        assert_eq!(
            &strokes[lead..],
            [Some(stroke("up", ctrl)), Some(stroke("down", ctrl))]
        );
        assert!(strokes[..lead].iter().all(Option::is_none));
    }

    #[test]
    fn a_plain_key_has_no_per_arrow_keystrokes() {
        for key in [Key::ENTER, Key::TYPE, Key::DRAG, Key::CTRL, Key::SHIFT] {
            assert!(key.cap_keystrokes().is_empty(), "key: {key:?}");
        }
    }
}
