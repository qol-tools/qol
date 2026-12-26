mod legend;

use std::collections::BTreeMap;

use gpui::Keystroke;

use crate::key::Key;

pub use legend::{Hint, Offer};

pub trait Command<M>: Copy + 'static {
    fn enabled(self, mode: &M) -> bool;
}

pub struct Binding<C: 'static, M: 'static> {
    pub id: &'static str,
    pub action: Option<C>,
    pub keys: &'static [&'static str],
    pub shown: Option<Key>,
    pub hint: Option<Hint<M>>,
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

    pub fn fixed(table: &'static [Binding<C, M>]) -> Self {
        let keymap = Self::new(table, &BTreeMap::new());
        debug_assert!(
            keymap.unreadable.is_empty(),
            "a key table names keys that do not exist: {:?}",
            keymap.unreadable
        );
        keymap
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
