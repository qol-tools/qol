use gpui::Keystroke;

pub const ALL: &[&str] = &["Up", "Down", "PageUp", "PageDown", "Home", "End"];
pub const BESIDE_TEXT: &[&str] = &["Up", "Down", "PageUp", "PageDown"];
pub const BACK: &[&str] = &["Up", "PageUp"];
pub const ONWARD: &[&str] = &["Down", "PageDown"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListStep {
    Up,
    Down,
    PageUp,
    PageDown,
    First,
    Last,
}

impl ListStep {
    pub fn named(key: &str) -> Option<Self> {
        match key {
            "up" => Some(Self::Up),
            "down" => Some(Self::Down),
            "pageup" => Some(Self::PageUp),
            "pagedown" => Some(Self::PageDown),
            "home" => Some(Self::First),
            "end" => Some(Self::Last),
            _ => None,
        }
    }

    pub fn of(keystroke: &Keystroke) -> Option<Self> {
        Self::named(&keystroke.key)
    }

    pub fn beside_text(keystroke: &Keystroke) -> Option<Self> {
        Self::of(keystroke).filter(|step| !matches!(step, Self::First | Self::Last))
    }

    pub fn bound(keystroke: &Keystroke) -> Option<Self> {
        Self::of(keystroke).or(match keystroke.key.as_str() {
            "tab" if keystroke.modifiers.shift => Some(Self::Up),
            "tab" | "j" => Some(Self::Down),
            "k" => Some(Self::Up),
            _ => None,
        })
    }

    pub fn back(self) -> bool {
        matches!(self, Self::Up | Self::PageUp | Self::First)
    }

    pub fn direction(self) -> isize {
        if self.back() {
            -1
        } else {
            1
        }
    }

    pub fn reach<T>(self, line: T, page: T, whole: T) -> T {
        match self {
            Self::Up | Self::Down => line,
            Self::PageUp | Self::PageDown => page,
            Self::First | Self::Last => whole,
        }
    }

    pub fn along(self, count: usize, selected: usize, page: usize) -> usize {
        self.across(1, count, selected, page)
    }

    pub fn across(self, columns: usize, count: usize, selected: usize, page: usize) -> usize {
        let last = count.saturating_sub(1);
        let columns = columns.max(1);
        let reach = self.reach(columns, page.max(1) * columns, count);
        let target = if self.back() {
            selected.saturating_sub(reach)
        } else {
            selected.saturating_add(reach)
        };
        target.min(last)
    }

    pub fn walk<T: Copy + PartialEq>(self, rows: &[T], selected: T, page: usize) -> Option<T> {
        let Some(position) = rows.iter().position(|row| *row == selected) else {
            let edge = if self == Self::Last {
                rows.last()
            } else {
                rows.first()
            };
            return edge.copied();
        };
        rows.get(self.along(rows.len(), position, page)).copied()
    }
}

#[cfg(test)]
mod tests {
    use gpui::Keystroke;

    use super::{ListStep, ALL, BESIDE_TEXT};
    use crate::key::Key;

    fn key(name: &str) -> Keystroke {
        Keystroke::parse(name).expect("a readable key")
    }

    #[test]
    fn every_bound_key_is_a_step() {
        for name in ALL {
            let stroke = Key::parse(name).and_then(Key::keystroke).expect(name);
            assert!(ListStep::of(&stroke).is_some(), "{name}");
            assert_eq!(
                ListStep::beside_text(&stroke).is_some(),
                BESIDE_TEXT.contains(name),
                "{name}"
            );
        }
    }

    #[test]
    fn letters_and_tab_step_only_where_a_table_binds_them() {
        for (name, step) in [
            ("tab", ListStep::Down),
            ("shift-tab", ListStep::Up),
            ("j", ListStep::Down),
            ("k", ListStep::Up),
        ] {
            assert_eq!(ListStep::of(&key(name)), None, "{name}");
            assert_eq!(ListStep::bound(&key(name)), Some(step), "{name}");
        }
        assert_eq!(ListStep::bound(&key("left")), None);
    }

    #[test]
    fn every_step_stops_at_both_ends() {
        for (step, from, to) in [
            (ListStep::Up, 0, 0),
            (ListStep::Up, 5, 4),
            (ListStep::Down, 5, 6),
            (ListStep::Down, 9, 9),
            (ListStep::PageUp, 2, 0),
            (ListStep::PageUp, 7, 3),
            (ListStep::PageDown, 1, 5),
            (ListStep::PageDown, 8, 9),
            (ListStep::First, 6, 0),
            (ListStep::Last, 6, 9),
        ] {
            assert_eq!(step.along(10, from, 4), to, "{step:?} from {from}");
        }
        assert_eq!(ListStep::Down.along(0, 0, 4), 0);
        assert_eq!(ListStep::Last.along(0, 3, 4), 0);
        assert_eq!(ListStep::PageDown.along(10, 1, 0), 2);
    }

    #[test]
    fn a_walk_skips_what_cannot_be_chosen_and_finds_its_way_back() {
        let rows = [1, 2, 5, 8];
        assert_eq!(ListStep::Down.walk(&rows, 2, 2), Some(5));
        assert_eq!(ListStep::Up.walk(&rows, 5, 2), Some(2));
        assert_eq!(ListStep::PageDown.walk(&rows, 1, 2), Some(5));
        assert_eq!(ListStep::Last.walk(&rows, 1, 2), Some(8));
        assert_eq!(ListStep::Down.walk(&rows, 3, 2), Some(1));
        assert_eq!(ListStep::Last.walk(&rows, 3, 2), Some(8));
        assert_eq!(ListStep::Down.walk(&[], 3, 2), None);
    }
}
