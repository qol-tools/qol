use gpui::{div, App, ClickEvent, Div, ElementId, ParentElement, Stateful, Styled, Window};

use super::{Command, Keymap};
use crate::hint_bar::{fit_hints, BarItem, HintDescriptor};
use crate::key::Key;
use crate::settings_panel::components::{HintTone, SettingsHint};
use crate::settings_panel::CustomHints;
use crate::word::{HintLabel, Word};

enum Says<M: 'static> {
    Word(Word),
    Asks(fn(&M) -> Option<HintLabel>),
}

pub struct Hint<M: 'static> {
    says: Says<M>,
    tone: fn(&M) -> HintTone,
    priority: u8,
    pinned: bool,
}

impl<M: 'static> Hint<M> {
    const fn saying(says: Says<M>, priority: u8, pinned: bool) -> Self {
        Self {
            says,
            tone: |_| HintTone::Plain,
            priority,
            pinned,
        }
    }

    pub const fn new(word: Word, priority: u8) -> Self {
        Self::saying(Says::Word(word), priority, false)
    }

    pub const fn pinned(word: Word) -> Self {
        Self::saying(Says::Word(word), 0, true)
    }

    pub const fn asks(label: fn(&M) -> Option<HintLabel>, priority: u8) -> Self {
        Self::saying(Says::Asks(label), priority, false)
    }

    pub const fn toned(self, tone: fn(&M) -> HintTone) -> Self {
        Self {
            says: self.says,
            tone,
            priority: self.priority,
            pinned: self.pinned,
        }
    }

    pub fn label(&self, mode: &M) -> Option<HintLabel> {
        match self.says {
            Says::Word(word) => Some(word.into()),
            Says::Asks(label) => label(mode),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Offer<C> {
    pub key: Key,
    pub label: HintLabel,
    pub tone: HintTone,
    pub priority: u8,
    pub pinned: bool,
    pub command: Option<C>,
}

impl<C: Command<M>, M: 'static> Keymap<C, M> {
    pub fn offers(&self, mode: &M) -> Vec<Offer<C>> {
        self.table
            .iter()
            .zip(&self.keys)
            .filter(|(binding, _)| {
                (binding.when)(mode) && binding.action.is_none_or(|action| action.enabled(mode))
            })
            .filter_map(|(binding, keys)| {
                let hint = binding.hint.as_ref()?;
                if !self.runs(binding.id, keys, mode) {
                    return None;
                }
                let shown = binding.shown.filter(|shown| self.stands(*shown));
                Some(Offer {
                    key: shown.or_else(|| keys.first().copied())?,
                    label: hint.label(mode)?,
                    tone: (hint.tone)(mode),
                    priority: hint.priority,
                    pinned: hint.pinned,
                    command: binding.action,
                })
            })
            .collect()
    }

    pub fn legend(&self, mode: &M) -> Vec<BarItem> {
        let (pinned, free): (Vec<_>, Vec<_>) = self
            .offers(mode)
            .into_iter()
            .partition(|offer| offer.pinned);
        let mut items: Vec<_> = free
            .into_iter()
            .map(|offer| BarItem::Hint(HintDescriptor::new(offer.key, offer.label, offer.priority)))
            .collect();
        if pinned.is_empty() {
            return items;
        }
        items.push(BarItem::Spacer);
        items.extend(
            pinned
                .into_iter()
                .map(|offer| BarItem::Hint(HintDescriptor::pinned(offer.key, offer.label))),
        );
        items
    }

    pub fn legend_bar(&self, mode: &M, width: f32) -> Div {
        self.legend_in(crate::kit::kit().hint_bar(), mode, width)
    }

    pub fn legend_in(&self, bar: Div, mode: &M, width: f32) -> Div {
        let kit = crate::kit::kit();
        fit_hints(width, &self.legend(mode))
            .into_iter()
            .fold(bar, |bar, item| match item {
                BarItem::Hint(hint) => bar.child(kit.hint(hint.key, hint.label)),
                BarItem::FixedWidth(_) => bar,
                BarItem::Spacer => bar.child(div().flex_1()),
            })
    }

    pub fn settings_hints(&self, mode: &M) -> CustomHints {
        let (right, left): (Vec<_>, Vec<_>) = self
            .offers(mode)
            .into_iter()
            .partition(|offer| offer.pinned);
        let shown = |offers: Vec<Offer<C>>| {
            offers
                .into_iter()
                .map(|offer| SettingsHint::new(offer.key, offer.label).tone(offer.tone))
                .collect()
        };
        CustomHints {
            left: shown(left),
            right: shown(right),
        }
    }

    pub fn legend_buttons<H>(
        &self,
        mode: &M,
        id: &'static str,
        click: impl Fn(C) -> H,
    ) -> Vec<Stateful<Div>>
    where
        H: Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    {
        let kit = crate::kit::kit();
        self.offers(mode)
            .into_iter()
            .enumerate()
            .filter_map(|(index, offer)| {
                let id = ElementId::from((id, index));
                Some(kit.hint_button(id, offer.key, offer.label, click(offer.command?)))
            })
            .collect()
    }

    fn runs(&self, id: &str, keys: &[Key], mode: &M) -> bool {
        let Some(stroke) = keys.first().and_then(|key| key.keystroke()) else {
            return true;
        };
        self.live(mode)
            .filter(|(binding, _)| binding.action.is_some())
            .find(|(_, keys)| keys.iter().any(|key| key.matches(&stroke)))
            .is_none_or(|(binding, _)| binding.id == id)
    }

    fn stands(&self, shown: Key) -> bool {
        self.table
            .iter()
            .zip(&self.rebound)
            .all(|(binding, rebound)| !rebound || binding.shown != Some(shown))
    }
}
