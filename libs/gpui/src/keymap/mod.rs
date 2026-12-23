use std::collections::BTreeMap;

use gpui::{div, Div, Keystroke, ParentElement, Styled};

use crate::hint_bar::{fit_hints, BarItem, HintDescriptor};
use crate::key::Key;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hint {
    pub label: &'static str,
    pub priority: u8,
    pub pinned: bool,
}

impl Hint {
    pub const fn new(label: &'static str, priority: u8) -> Self {
        Self {
            label,
            priority,
            pinned: false,
        }
    }

    pub const fn pinned(label: &'static str) -> Self {
        Self {
            label,
            priority: 0,
            pinned: true,
        }
    }
}

pub trait Command<M>: Copy + 'static {
    fn enabled(self, mode: &M) -> bool;
}

pub struct Binding<C: 'static, M: 'static> {
    pub id: &'static str,
    pub action: Option<C>,
    pub keys: &'static [&'static str],
    pub shown: Option<Key>,
    pub hint: Option<Hint>,
    pub when: fn(&M) -> bool,
}

impl<C: 'static, M: 'static> Binding<C, M> {
    pub fn rebindable(&self) -> bool {
        self.action.is_some() && !self.keys.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Clash {
    pub first: &'static str,
    pub second: &'static str,
    pub key: String,
}

pub struct Keymap<C: 'static, M: 'static> {
    table: &'static [Binding<C, M>],
    keys: Vec<Vec<Key>>,
    rebound: Vec<bool>,
    unreadable: Vec<String>,
}

impl<C: Command<M>, M: 'static> Keymap<C, M> {
    pub fn new(table: &'static [Binding<C, M>], chosen: &BTreeMap<String, Vec<String>>) -> Self {
        let mut unreadable = Vec::new();
        let mut keys = Vec::with_capacity(table.len());
        let mut rebound = Vec::with_capacity(table.len());
        for binding in table {
            let mut read = |spec: &str| {
                let key = Key::parse(spec);
                if key.is_none() {
                    unreadable.push(format!("{}: {spec}", binding.id));
                }
                key
            };
            let own: Vec<Key> = binding.keys.iter().filter_map(|spec| read(spec)).collect();
            let live = match chosen.get(binding.id) {
                Some(specs) if binding.rebindable() => {
                    let picked: Vec<Key> = specs.iter().filter_map(|spec| read(spec)).collect();
                    if picked.is_empty() && !specs.is_empty() {
                        own.clone()
                    } else {
                        picked
                    }
                }
                _ => own.clone(),
            };
            rebound.push(live != own);
            keys.push(live);
        }
        Self {
            table,
            keys,
            rebound,
            unreadable,
        }
    }

    pub fn unreadable(&self) -> &[String] {
        &self.unreadable
    }

    pub fn action(&self, keystroke: &Keystroke, mode: &M) -> Option<C> {
        self.live(mode)
            .filter(|(_, keys)| keys.iter().any(|key| key.matches(keystroke)))
            .find_map(|(binding, _)| binding.action)
            .filter(|action| action.enabled(mode))
    }

    pub fn keys(&self, id: &str) -> &[Key] {
        self.table
            .iter()
            .position(|binding| binding.id == id)
            .map(|index| self.keys[index].as_slice())
            .unwrap_or_default()
    }

    pub fn legend(&self, mode: &M) -> Vec<BarItem> {
        let mut items = Vec::new();
        let mut pinned = Vec::new();
        for (index, binding) in self.table.iter().enumerate() {
            if !(binding.when)(mode) || binding.action.is_some_and(|action| !action.enabled(mode)) {
                continue;
            }
            let Some(hint) = binding.hint else {
                continue;
            };
            let shown = binding.shown.filter(|shown| self.stands(*shown));
            let Some(key) = shown.or_else(|| self.keys[index].first().copied()) else {
                continue;
            };
            if hint.pinned {
                pinned.push(BarItem::Hint(HintDescriptor::pinned(key, hint.label)));
            } else {
                items.push(BarItem::Hint(HintDescriptor::new(
                    key,
                    hint.label,
                    hint.priority,
                )));
            }
        }
        if !pinned.is_empty() {
            items.push(BarItem::Spacer);
            items.extend(pinned);
        }
        items
    }

    pub fn legend_bar(&self, mode: &M, width: f32) -> Div {
        let kit = crate::kit::kit();
        let mut bar = kit.hint_bar();
        for item in fit_hints(width, &self.legend(mode)) {
            bar = match item {
                BarItem::Hint(hint) => bar.child(kit.hint(hint.key, hint.label)),
                BarItem::FixedWidth(_) => bar,
                BarItem::Spacer => bar.child(div().flex_1()),
            };
        }
        bar
    }

    pub fn clashes(&self, modes: &[M]) -> Vec<Clash> {
        let rows: Vec<_> = self
            .table
            .iter()
            .zip(&self.keys)
            .filter(|(binding, _)| binding.action.is_some())
            .collect();
        let mut clashes = Vec::new();
        for (index, (first, first_keys)) in rows.iter().enumerate() {
            for (second, second_keys) in &rows[index + 1..] {
                let Some(key) = first_keys.iter().find(|key| {
                    let stroke = key.keystroke();
                    second_keys.iter().any(|other| other.keystroke() == stroke)
                }) else {
                    continue;
                };
                if modes
                    .iter()
                    .any(|mode| (first.when)(mode) && (second.when)(mode))
                {
                    clashes.push(Clash {
                        first: first.id,
                        second: second.id,
                        key: format!("{key:?}"),
                    });
                }
            }
        }
        clashes
    }

    fn stands(&self, shown: Key) -> bool {
        self.table
            .iter()
            .zip(&self.rebound)
            .all(|(binding, rebound)| !rebound || binding.shown != Some(shown))
    }

    fn live<'a>(&'a self, mode: &'a M) -> impl Iterator<Item = (&'a Binding<C, M>, &'a [Key])> {
        self.table
            .iter()
            .zip(&self.keys)
            .filter(move |(binding, _)| (binding.when)(mode))
            .map(|(binding, keys)| (binding, keys.as_slice()))
    }
}

pub fn default_keys<C: 'static, M: 'static>(
    table: &'static [Binding<C, M>],
) -> BTreeMap<String, Vec<String>> {
    table
        .iter()
        .filter(|binding| binding.rebindable())
        .map(|binding| {
            (
                binding.id.to_owned(),
                binding.keys.iter().map(|spec| (*spec).to_owned()).collect(),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests;
