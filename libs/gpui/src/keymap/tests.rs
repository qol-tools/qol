use crate::word::Word;
use std::collections::BTreeMap;

use gpui::{Keystroke, Modifiers};

use super::{default_keys, Binding, Command, Hint, Keymap};
use crate::hint_bar::{BarItem, HintDescriptor};
use crate::key::Key;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    Pick,
    Draw,
    Close,
    Deselect,
    Erase,
}

impl Command<Mode> for Act {
    fn enabled(self, mode: &Mode) -> bool {
        match self {
            Act::Pick | Act::Draw | Act::Close | Act::Deselect => true,
            Act::Erase => mode.selected,
        }
    }
}

#[derive(Clone, Copy)]
struct Mode {
    selected: bool,
}

fn always(_: &Mode) -> bool {
    true
}

fn idle(mode: &Mode) -> bool {
    !mode.selected
}

fn selected(mode: &Mode) -> bool {
    mode.selected
}

const TABLE: &[Binding<Act, Mode>] = &[
    Binding {
        id: "pick",
        action: Some(Act::Pick),
        keys: &["S"],
        shown: None,
        hint: Some(Hint::new(Word::CHOOSE, 2)),
        when: always,
    },
    Binding {
        id: "draw",
        action: Some(Act::Draw),
        keys: &["D", "Secondary+D"],
        shown: None,
        hint: Some(Hint::new(Word::DRAW, 1)),
        when: always,
    },
    Binding {
        id: "erase",
        action: Some(Act::Erase),
        keys: &["E"],
        shown: None,
        hint: Some(Hint::new(Word::REMOVE, 1)),
        when: always,
    },
    Binding {
        id: "drag",
        action: None,
        keys: &[],
        shown: Some(Key::DRAG),
        hint: Some(Hint::new(Word::MOVE, 0)),
        when: selected,
    },
    Binding {
        id: "deselect",
        action: Some(Act::Deselect),
        keys: &["Escape"],
        shown: None,
        hint: Some(Hint::pinned(Word::BACK)),
        when: selected,
    },
    Binding {
        id: "close",
        action: Some(Act::Close),
        keys: &["Escape"],
        shown: None,
        hint: Some(Hint::pinned(Word::CLOSE)),
        when: idle,
    },
];

const MODES: [Mode; 2] = [Mode { selected: false }, Mode { selected: true }];

fn stroke(key: &str, modifiers: Modifiers) -> Keystroke {
    Keystroke {
        modifiers,
        key: key.to_owned(),
        key_char: None,
    }
}

type Pick<'a> = (&'a str, &'a [&'a str]);

fn chosen(pairs: &[Pick]) -> BTreeMap<String, Vec<String>> {
    pairs
        .iter()
        .map(|(id, specs)| {
            (
                (*id).to_owned(),
                specs.iter().map(|spec| (*spec).to_owned()).collect(),
            )
        })
        .collect()
}

#[test]
fn one_key_does_what_the_active_mode_says() {
    let keymap = Keymap::new(TABLE, &BTreeMap::new());
    let escape = stroke("escape", Modifiers::none());
    assert_eq!(keymap.action(&escape, &MODES[0]), Some(Act::Close));
    assert_eq!(keymap.action(&escape, &MODES[1]), Some(Act::Deselect));
    let secondary_d = stroke("d", Modifiers::secondary_key());
    for mode in MODES {
        assert_eq!(keymap.action(&secondary_d, &mode), Some(Act::Draw));
        assert_eq!(
            keymap.action(&stroke("s", Modifiers::none()), &mode),
            Some(Act::Pick)
        );
        assert_eq!(keymap.action(&stroke("x", Modifiers::none()), &mode), None);
    }
}

#[test]
fn the_legend_shows_only_the_rows_live_in_the_mode() {
    let keymap = Keymap::new(TABLE, &BTreeMap::new());
    assert_eq!(
        keymap.legend(&MODES[0]),
        vec![
            BarItem::Hint(HintDescriptor::new(Key::letter('s'), Word::CHOOSE, 2)),
            BarItem::Hint(HintDescriptor::new(Key::letter('d'), Word::DRAW, 1)),
            BarItem::Spacer,
            BarItem::Hint(HintDescriptor::pinned(Key::ESC, Word::CLOSE)),
        ]
    );
    let selected = keymap.legend(&MODES[1]);
    assert!(selected.contains(&BarItem::Hint(HintDescriptor::new(
        Key::DRAG,
        Word::MOVE,
        0
    ))));
    assert!(selected.contains(&BarItem::Hint(HintDescriptor::pinned(Key::ESC, Word::BACK))));
    assert!(!selected.contains(&BarItem::Hint(HintDescriptor::pinned(
        Key::ESC,
        Word::CLOSE
    ))));
}

#[test]
fn a_disabled_command_neither_answers_its_key_nor_shows_its_hint() {
    let keymap = Keymap::new(TABLE, &BTreeMap::new());
    let erase = stroke("e", Modifiers::none());
    assert_eq!(keymap.action(&erase, &MODES[0]), None);
    assert_eq!(keymap.action(&erase, &MODES[1]), Some(Act::Erase));
    let shows_erase = |mode: &Mode| {
        keymap
            .legend(mode)
            .iter()
            .any(|item| matches!(item, BarItem::Hint(hint) if hint.label == Word::REMOVE))
    };
    assert!(!shows_erase(&MODES[0]));
    assert!(shows_erase(&MODES[1]));
}

#[test]
fn a_chosen_key_replaces_the_default_in_keys_and_legend() {
    let keymap = Keymap::new(TABLE, &chosen(&[("pick", &["V"])]));
    let mode = MODES[0];
    assert_eq!(
        keymap.action(&stroke("v", Modifiers::none()), &mode),
        Some(Act::Pick)
    );
    assert_eq!(keymap.action(&stroke("s", Modifiers::none()), &mode), None);
    assert_eq!(
        keymap.legend(&mode)[0],
        BarItem::Hint(HintDescriptor::new(Key::letter('v'), Word::CHOOSE, 2))
    );
}

#[test]
fn an_empty_choice_unbinds_and_hides_the_row() {
    let keymap = Keymap::new(TABLE, &chosen(&[("pick", &[])]));
    let mode = MODES[0];
    assert_eq!(keymap.action(&stroke("s", Modifiers::none()), &mode), None);
    assert!(keymap
        .legend(&mode)
        .iter()
        .all(|item| !matches!(item, BarItem::Hint(hint) if hint.label == Word::CHOOSE)));
}

#[test]
fn unreadable_keys_are_reported_and_the_readable_ones_kept() {
    let keymap = Keymap::new(TABLE, &chosen(&[("draw", &["Nope+Q", "E"])]));
    assert_eq!(keymap.unreadable(), ["draw: Nope+Q"]);
    assert_eq!(keymap.keys("draw"), [Key::letter('e')]);
}

#[test]
fn a_choice_without_a_readable_key_keeps_the_defaults() {
    let keymap = Keymap::new(TABLE, &chosen(&[("draw", &["Nope+Q", "Wat"])]));
    assert_eq!(keymap.unreadable(), ["draw: Nope+Q", "draw: Wat"]);
    let defaults = Keymap::new(TABLE, &BTreeMap::new());
    assert_eq!(keymap.keys("draw"), defaults.keys("draw"));
    assert_eq!(keymap.legend(&MODES[0]), defaults.legend(&MODES[0]));
}

const PAIR: &[Binding<Act, Mode>] = &[
    Binding {
        id: "previous",
        action: Some(Act::Pick),
        keys: &["Left"],
        shown: Some(Key::LEFT_RIGHT),
        hint: Some(Hint::new(Word::MOVE, 2)),
        when: always,
    },
    Binding {
        id: "next",
        action: Some(Act::Draw),
        keys: &["Right"],
        shown: Some(Key::LEFT_RIGHT),
        hint: None,
        when: always,
    },
];

#[test]
fn a_shared_legend_key_stands_only_while_every_row_that_shows_it_keeps_its_keys() {
    let cases: [(&[Pick], Option<Key>); 6] = [
        (&[], Some(Key::LEFT_RIGHT)),
        (&[("next", &["Right"])], Some(Key::LEFT_RIGHT)),
        (&[("previous", &["B"])], Some(Key::letter('b'))),
        (&[("next", &["N"])], Key::parse("Left")),
        (
            &[("previous", &["B"]), ("next", &["N"])],
            Some(Key::letter('b')),
        ),
        (&[("previous", &[])], None),
    ];
    for (picks, expected) in cases {
        let legend = Keymap::new(PAIR, &chosen(picks)).legend(&MODES[0]);
        let expected: Vec<_> = expected
            .map(|key| BarItem::Hint(HintDescriptor::new(key, Word::MOVE, 2)))
            .into_iter()
            .collect();
        assert_eq!(legend, expected, "{picks:?}");
    }
}

#[test]
fn rows_without_an_action_cannot_be_rebound() {
    let keymap = Keymap::new(TABLE, &chosen(&[("drag", &["X"])]));
    assert!(keymap.keys("drag").is_empty());
    assert!(!default_keys(TABLE).contains_key("drag"));
    assert_eq!(default_keys(TABLE)["draw"], ["D", "Secondary+D"]);
}

#[test]
fn clashes_are_found_per_mode_and_only_there() {
    assert!(Keymap::new(TABLE, &BTreeMap::new())
        .clashes(&MODES)
        .is_empty());
    let clashing = Keymap::new(TABLE, &chosen(&[("pick", &["Escape"])]));
    let pairs: Vec<_> = clashing
        .clashes(&MODES)
        .iter()
        .map(|clash| (clash.first, clash.second))
        .collect();
    assert_eq!(pairs, [("pick", "deselect"), ("pick", "close")]);
}

#[test]
fn a_secondary_chord_clashes_with_the_same_chord_written_again() {
    let clashing = Keymap::new(TABLE, &chosen(&[("pick", &["secondary+d"])]));
    assert_eq!(clashing.clashes(&MODES[..1]).len(), 1);
}
