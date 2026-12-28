use std::path::{is_separator, MAIN_SEPARATOR};

use gpui::Keystroke;

use crate::text_edit::{apply_edit_key, Clipboard, EditKey, TextField, TextPress};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathKey {
    Changed,
    Handled,
    Submit,
    Cancel,
    Ignored,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PathEdit {
    field: TextField,
    suggestions: Vec<String>,
    selected: Option<usize>,
    picked: bool,
    generation: usize,
}

impl PathEdit {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            field: TextField::with_text(text),
            suggestions: Vec::new(),
            selected: None,
            picked: false,
            generation: 0,
        }
    }

    pub fn field(&self) -> &TextField {
        &self.field
    }

    pub fn text(&self) -> &str {
        self.field.text()
    }

    pub fn parent(&self) -> &str {
        &self.text()[..segment_start(self.text())]
    }

    pub fn segment(&self) -> &str {
        &self.text()[segment_start(self.text())..]
    }

    pub fn suggestions(&self) -> &[String] {
        &self.suggestions
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
            .filter(|&selected| selected < self.suggestions.len())
    }

    pub fn generation(&self) -> usize {
        self.generation
    }

    pub fn set_suggestions(&mut self, names: Vec<String>) {
        let kept = self
            .selected()
            .filter(|_| self.picked)
            .and_then(|selected| self.suggestions.get(selected))
            .and_then(|selected| names.iter().position(|name| name == selected));
        if names != self.suggestions {
            self.generation = self.generation.wrapping_add(1);
        }
        self.suggestions = names;
        let segment = self.segment();
        let auto = if segment.is_empty() || self.suggestions.is_empty() {
            None
        } else {
            let exact = self.suggestions.iter().position(|name| name == segment);
            Some(exact.unwrap_or(0))
        };
        self.selected = kept.or(auto);
    }

    pub fn select_all(&mut self) {
        self.field.select_all();
    }

    pub fn place_caret(&mut self, index: usize) {
        self.field.place_caret(index);
    }

    pub fn press_text(&mut self, press: &TextPress) {
        self.field.press_text(press);
    }

    pub fn select_next(&mut self) -> bool {
        if self.suggestions.is_empty() {
            return false;
        }
        let next = self.selected().map_or(0, |selected| selected + 1);
        self.selected = Some(next).filter(|&next| next < self.suggestions.len());
        self.picked = true;
        true
    }

    pub fn select_previous(&mut self) -> bool {
        if self.suggestions.is_empty() {
            return false;
        }
        self.selected = match self.selected() {
            Some(selected) => selected.checked_sub(1),
            None => Some(self.suggestions.len() - 1),
        };
        self.picked = true;
        true
    }

    pub fn complete(&mut self) -> bool {
        let Some(name) = self.suggestions.get(self.selected().unwrap_or(0)) else {
            return false;
        };
        let completed = format!("{}{name}{MAIN_SEPARATOR}", self.parent());
        self.field.set_text(completed);
        self.picked = false;
        true
    }

    pub fn pick(&mut self, index: usize) -> bool {
        if index >= self.suggestions.len() {
            return false;
        }
        self.selected = Some(index);
        self.complete()
    }

    pub fn key(&mut self, keystroke: &Keystroke, clipboard: &dyn Clipboard) -> PathKey {
        match keystroke.key.as_str() {
            "enter" => {
                if self.selected().is_some() {
                    self.complete();
                }
                PathKey::Submit
            }
            "escape" => PathKey::Cancel,
            "tab" if self.complete() => PathKey::Changed,
            "tab" => PathKey::Handled,
            "up" => {
                self.select_previous();
                PathKey::Handled
            }
            "down" => {
                self.select_next();
                PathKey::Handled
            }
            _ => match apply_edit_key(&mut self.field, keystroke, &PathClipboard(clipboard)) {
                EditKey::Changed => {
                    self.picked = false;
                    PathKey::Changed
                }
                EditKey::Handled => PathKey::Handled,
                EditKey::Ignored => PathKey::Ignored,
            },
        }
    }
}

struct PathClipboard<'a>(&'a dyn Clipboard);

impl Clipboard for PathClipboard<'_> {
    fn read(&self) -> Option<String> {
        self.0.read().map(|text| pasted_path(&text).to_owned())
    }

    fn write(&self, text: String) {
        self.0.write(text);
    }
}

fn pasted_path(text: &str) -> &str {
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    ['"', '\'']
        .into_iter()
        .find_map(|quote| line.strip_prefix(quote)?.strip_suffix(quote))
        .unwrap_or(line)
}

fn segment_start(text: &str) -> usize {
    text.char_indices()
        .rfind(|(_, ch)| is_separator(*ch))
        .map_or(0, |(index, ch)| index + ch.len_utf8())
}

#[cfg(test)]
mod tests {
    use super::{PathEdit, PathKey};
    use crate::text_edit::MemoryClipboard;
    use gpui::{Keystroke, Modifiers};
    use std::path::MAIN_SEPARATOR;

    fn key(key: &str, key_char: Option<&str>) -> Keystroke {
        Keystroke {
            modifiers: Modifiers::none(),
            key: key.to_string(),
            key_char: key_char.map(str::to_string),
        }
    }

    fn names(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    fn edit(text: &str, suggestions: &[&str]) -> PathEdit {
        let mut edit = PathEdit::new(text);
        edit.set_suggestions(names(suggestions));
        edit
    }

    #[test]
    fn the_last_segment_follows_the_last_separator() {
        for (text, parent, segment) in [
            ("~/Git/qo", "~/Git/", "qo"),
            ("~/Git/", "~/Git/", ""),
            ("Git", "", "Git"),
            ("", "", ""),
            ("/", "/", ""),
            ("~/héllo/wö", "~/héllo/", "wö"),
        ] {
            let edit = PathEdit::new(text);
            assert_eq!(edit.parent(), parent, "{text:?}");
            assert_eq!(edit.segment(), segment, "{text:?}");
        }
    }

    #[test]
    fn the_top_suggestion_is_selected_first() {
        assert_eq!(edit("~/G", &["Git", "Games"]).selected(), Some(0));
        assert_eq!(edit("~/G", &[]).selected(), None);
    }

    #[test]
    fn an_empty_segment_highlights_nothing_and_an_exact_name_wins() {
        assert_eq!(edit("~/", &["Git", "Games"]).selected(), None);
        assert_eq!(edit("~/b", &["B", "b", "beta"]).selected(), Some(1));
    }

    #[test]
    fn typing_drops_the_highlight_at_the_folder_level_and_an_arrow_pick_sticks() {
        let mut edit = edit("~/one/x", &["x"]);
        assert_eq!(edit.selected(), Some(0));
        assert_eq!(
            edit.key(&key("backspace", None), &MemoryClipboard::default()),
            PathKey::Changed
        );
        edit.set_suggestions(names(&["x"]));
        assert_eq!(edit.selected(), None);
        assert!(edit.select_next());
        edit.set_suggestions(names(&["w", "x"]));
        assert_eq!(edit.selected(), Some(1));
    }

    #[test]
    fn new_suggestions_keep_the_selected_name_when_it_is_still_there() {
        let mut edit = edit("~/G", &["Git", "Games"]);
        edit.select_next();
        edit.set_suggestions(names(&["Gadgets", "Games", "Git"]));
        assert_eq!(edit.selected(), Some(1));
    }

    #[test]
    fn new_suggestions_reset_the_selection_to_the_top() {
        let mut edit = edit("~/G", &["Git", "Games"]);
        edit.select_next();
        edit.set_suggestions(names(&["Go"]));
        assert_eq!(edit.selected(), Some(0));
    }

    #[test]
    fn up_and_down_cycle_through_the_typed_text() {
        let mut edit = edit("~/", &["a", "b", "c"]);
        let mut down = Vec::new();
        for _ in 0..5 {
            assert!(edit.select_next());
            down.push(edit.selected());
        }
        assert_eq!(down, [Some(0), Some(1), Some(2), None, Some(0)]);
        let mut up = Vec::new();
        for _ in 0..5 {
            assert!(edit.select_previous());
            up.push(edit.selected());
        }
        assert_eq!(up, [None, Some(2), Some(1), Some(0), None]);
        assert!(!PathEdit::new("~/").select_next());
        assert!(!PathEdit::new("~/").select_previous());
    }

    #[test]
    fn a_paste_takes_the_first_line_without_its_quotes_and_spaces() {
        for (clipboard, pasted) in [
            ("  \"/srv/beta\"  ", "/srv/beta"),
            ("'/srv/it is'", "/srv/it is"),
            ("\n/srv/alpha\n/srv/beta\n", "/srv/alpha"),
            ("/srv/alpha\r\n", "/srv/alpha"),
            ("\"/srv/half", "\"/srv/half"),
        ] {
            let mut edit = PathEdit::new("");
            let ctrl_v = Keystroke {
                modifiers: Modifiers::secondary_key(),
                key: "v".to_string(),
                key_char: Some("v".to_string()),
            };
            assert_eq!(
                edit.key(&ctrl_v, &MemoryClipboard::holding(clipboard)),
                PathKey::Changed
            );
            assert_eq!(edit.text(), pasted, "{clipboard:?}");
        }
    }

    #[test]
    fn a_click_places_the_caret_and_drops_the_selection() {
        let mut edit = PathEdit::new("~/Git/");
        edit.select_all();
        assert_eq!(edit.field().selected_range(), Some((0, 6)));
        edit.place_caret(2);
        assert_eq!(edit.field().selected_range(), None);
        assert_eq!(edit.field().cursor(), 2);
        edit.place_caret(99);
        assert_eq!(edit.field().cursor(), 6);
    }

    #[test]
    fn tab_completes_the_selected_suggestion_after_the_parent() {
        let mut edit = edit("~/Git/qo", &["qol-monorepo", "qol-skills"]);
        assert_eq!(
            edit.key(&key("down", None), &MemoryClipboard::default()),
            PathKey::Handled
        );
        assert_eq!(
            edit.key(&key("tab", None), &MemoryClipboard::default()),
            PathKey::Changed
        );
        assert_eq!(edit.text(), format!("~/Git/qol-skills{MAIN_SEPARATOR}"));
        assert_eq!(edit.field().cursor(), edit.text().chars().count());
    }

    #[test]
    fn picking_a_suggestion_completes_it() {
        let mut edit = edit("~/G", &["Git", "Games"]);
        assert!(edit.pick(1));
        assert_eq!(edit.text(), format!("~/Games{MAIN_SEPARATOR}"));
        assert!(!edit.pick(7));
    }

    #[test]
    fn tab_without_suggestions_is_handled_and_changes_nothing() {
        let mut edit = edit("~/Git/qo", &[]);
        assert_eq!(
            edit.key(&key("tab", None), &MemoryClipboard::default()),
            PathKey::Handled
        );
        assert_eq!(edit.text(), "~/Git/qo");
    }

    #[test]
    fn enter_takes_the_highlighted_suggestion_and_escape_cancels() {
        let mut edit = edit("~/Gi", &["Git"]);
        assert_eq!(
            edit.key(&key("enter", None), &MemoryClipboard::default()),
            PathKey::Submit
        );
        assert_eq!(edit.text(), format!("~/Git{MAIN_SEPARATOR}"));
        assert_eq!(
            edit.key(&key("escape", None), &MemoryClipboard::default()),
            PathKey::Cancel
        );
        assert_eq!(edit.text(), format!("~/Git{MAIN_SEPARATOR}"));
    }

    #[test]
    fn enter_without_a_highlight_submits_the_text_as_typed() {
        let mut bare = edit("~/", &["Git", "Games"]);
        assert_eq!(
            bare.key(&key("enter", None), &MemoryClipboard::default()),
            PathKey::Submit
        );
        assert_eq!(bare.text(), "~/");

        let mut unhighlighted = edit("~/Gi", &["Git"]);
        assert_eq!(
            unhighlighted.key(&key("up", None), &MemoryClipboard::default()),
            PathKey::Handled
        );
        assert_eq!(unhighlighted.selected(), None);
        assert_eq!(
            unhighlighted.key(&key("enter", None), &MemoryClipboard::default()),
            PathKey::Submit
        );
        assert_eq!(unhighlighted.text(), "~/Gi");
    }

    #[test]
    fn typing_and_backspace_edit_the_text() {
        let mut edit = edit("~/Gi", &["Git"]);
        assert_eq!(
            edit.key(&key("t", Some("t")), &MemoryClipboard::default()),
            PathKey::Changed
        );
        assert_eq!(edit.text(), "~/Git");
        assert_eq!(
            edit.key(&key("backspace", None), &MemoryClipboard::default()),
            PathKey::Changed
        );
        assert_eq!(edit.text(), "~/Gi");
        assert_eq!(
            edit.key(&key("left", None), &MemoryClipboard::default()),
            PathKey::Handled
        );
        assert_eq!(
            edit.key(&key("f1", None), &MemoryClipboard::default()),
            PathKey::Ignored
        );
    }

    #[test]
    fn only_a_different_list_of_suggestions_starts_a_new_generation() {
        let all = ["a", "b", "c"];
        let mut edit = edit("~/", &all);
        let first = edit.generation();
        edit.set_suggestions(names(&all));
        assert_eq!(edit.generation(), first, "the same names");
        edit.select_next();
        assert_eq!(edit.generation(), first, "an arrow key");
        edit.set_suggestions(names(&all[1..]));
        assert_ne!(edit.generation(), first, "a new list");
    }
}
