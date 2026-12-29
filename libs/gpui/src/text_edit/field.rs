use std::ops::Range;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    canvas, div, px, rgb, rgba, App, DispatchPhase, Div, HighlightStyle, Hsla, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, SharedString, StyledText, TextLayout, Window,
};
use qol_theme::{translucent, Alpha, Ground};

use super::{word_around, word_end_after, word_start_before, Span};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextField {
    text: String,
    cursor: usize,
    anchor: Option<usize>,
    history: History,
    held: Option<Held>,
    seen: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Held {
    start: usize,
    end: usize,
    unit: Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    Press { clicks: usize, extends: bool },
    Drag,
    Release,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextPress {
    edge: usize,
    letter: usize,
    seen: usize,
    act: Act,
}

impl TextPress {
    pub fn starts(&self) -> bool {
        matches!(self.act, Act::Press { .. })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct History {
    undone: Vec<Snapshot>,
    redone: Vec<Snapshot>,
    typing: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Snapshot {
    text: String,
    cursor: usize,
    anchor: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Caret {
    color: Hsla,
    height: f32,
    top: f32,
}

pub const CARET_WIDTH: f32 = 2.0;
const CARET_HEIGHT: f32 = 16.0;
const CARET_TOP: f32 = 1.0;
const FIT_SLACK: f32 = 0.5;
const PULL_ROOM: f32 = qol_theme::SPACE_INSET;

type Measure<'a> = Box<dyn FnMut(&str) -> f32 + 'a>;
pub type OnTextPress = Box<dyn Fn(&TextPress, &mut Window, &mut App)>;
type SharedPress = Rc<dyn Fn(&TextPress, &mut Window, &mut App)>;

pub struct TextFieldElement<'a> {
    field: &'a TextField,
    visible: usize,
    budget: f32,
    advance: f32,
    marks: bool,
    measure: Option<Measure<'a>>,
    selection: Option<(Hsla, Option<Hsla>)>,
    caret: Option<Caret>,
    focused: bool,
    placeholder: Option<SharedString>,
    hint: Option<Hsla>,
}

#[derive(Clone)]
struct ShownLine {
    start: usize,
    text: String,
    layout: TextLayout,
}

impl ShownLine {
    fn press(&self, x: f32, act: Act) -> TextPress {
        let edges: Vec<f32> = self
            .text
            .char_indices()
            .map(|(index, _)| index)
            .chain([self.text.len()])
            .map_while(|index| self.layout.position_for_index(index))
            .map(|edge| f32::from(edge.x))
            .collect();
        let edge = if act == Act::Drag {
            pulled(&edges, x, self.start)
        } else {
            self.start + nearest(edges.iter().copied(), x)
        };
        TextPress {
            edge,
            letter: self.start + edges.iter().rposition(|edge| *edge <= x).unwrap_or(0),
            seen: self.start,
            act,
        }
    }
}

fn pulled(edges: &[f32], x: f32, start: usize) -> usize {
    let (Some(first), Some(last)) = (edges.first(), edges.last()) else {
        return start;
    };
    if x < first - PULL_ROOM {
        return start.saturating_sub(1);
    }
    if x > last + PULL_ROOM {
        return start + edges.len();
    }
    start + nearest(edges.iter().copied(), x)
}

fn nearest(edges: impl Iterator<Item = f32>, x: f32) -> usize {
    edges
        .map(|edge| (edge - x).abs())
        .enumerate()
        .fold((0, f32::INFINITY), |best, (index, distance)| {
            if distance <= best.1 {
                (index, distance)
            } else {
                best
            }
        })
        .0
}

fn typed_into<E: Styled + InteractiveElement>(
    element: E,
    shown: Option<ShownLine>,
    on_press: SharedPress,
) -> E {
    crate::kit::kit().typable(element).on_mouse_down(
        MouseButton::Left,
        move |event: &MouseDownEvent, window, cx| {
            cx.stop_propagation();
            let act = Act::Press {
                clicks: event.click_count,
                extends: event.modifiers.shift,
            };
            let press = match &shown {
                Some(shown) => shown.press(f32::from(event.position.x), act),
                None => TextPress {
                    edge: 0,
                    letter: 0,
                    seen: 0,
                    act,
                },
            };
            on_press(&press, window, cx);
        },
    )
}

fn held_line(shown: ShownLine, on_press: SharedPress) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            let released = shown.clone();
            let on_release = on_press.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                let act = if event.dragging() {
                    Act::Drag
                } else {
                    Act::Release
                };
                on_press(&shown.press(f32::from(event.position.x), act), window, cx);
            });
            window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                    let press = released.press(f32::from(event.position.x), Act::Release);
                    on_release(&press, window, cx);
                }
            });
        },
    )
    .absolute()
    .size_0()
}

pub fn typed_line<E: Styled + InteractiveElement>(
    text: impl Into<String>,
    on_press: impl Fn(&TextPress, &mut Window, &mut App) + 'static,
    shell: impl FnOnce(Div) -> E,
) -> E {
    let text = text.into();
    let styled = StyledText::new(SharedString::from(text.clone()));
    let shown = ShownLine {
        start: 0,
        text,
        layout: styled.layout().clone(),
    };
    typed_into(shell(div().child(styled)), Some(shown), Rc::new(on_press))
}

pub fn visible_char_count(available_px: f32, advance_px: f32) -> usize {
    fitting_char_count(available_px, advance_px).max(8)
}

fn fitting_char_count(available_px: f32, advance_px: f32) -> usize {
    if advance_px > 0.0 && available_px > 0.0 {
        (available_px / advance_px).floor() as usize
    } else {
        0
    }
}

fn char_to_byte(text: &str, char_idx: usize) -> usize {
    text.char_indices()
        .nth(char_idx)
        .map(|(index, _)| index)
        .unwrap_or(text.len())
}

pub(crate) fn caret_bar() -> Div {
    div()
        .w(px(CARET_WIDTH))
        .h(px(CARET_HEIGHT))
        .rounded(px(CARET_WIDTH / 2.0))
}

fn caret_element(caret: Caret, x: f32) -> Div {
    caret_bar()
        .absolute()
        .left(px((x - CARET_WIDTH / 2.0).max(0.0)))
        .top(px(caret.top))
        .h(px(caret.height))
        .bg(caret.color)
}

/// Strips control characters (newlines, tabs, carriage returns) so the text fits a single-line field.
pub fn single_line(text: &str) -> String {
    text.chars().filter(|ch| !ch.is_control()).collect()
}

pub fn needs_mark(letter: char) -> bool {
    letter.is_control()
        || matches!(
            letter,
            '\u{061C}'
                | '\u{200B}'
                | '\u{200E}'
                | '\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2060}'
                | '\u{2066}'..='\u{2069}'
                | '\u{FEFF}'
        )
}

pub fn marked(text: &str) -> String {
    text.chars()
        .map(|letter| {
            if needs_mark(letter) {
                char::REPLACEMENT_CHARACTER
            } else {
                letter
            }
        })
        .collect()
}

impl TextField {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_text(text: impl Into<String>) -> Self {
        let text = single_line(&text.into());
        let cursor = text.chars().count();
        Self {
            text,
            cursor,
            ..Self::default()
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn into_text(self) -> String {
        self.text
    }

    pub fn set_text(&mut self, text: impl Into<String>) {
        *self = Self::with_text(text);
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn step_back(&mut self) -> bool {
        if self.is_empty() {
            return false;
        }
        self.clear();
        true
    }

    pub(super) fn undo(&mut self) -> bool {
        let Some(earlier) = self.history.undone.pop() else {
            return false;
        };
        let now = self.snapshot();
        self.history.redone.push(now);
        self.restore(earlier);
        true
    }

    pub(super) fn redo(&mut self) -> bool {
        let Some(later) = self.history.redone.pop() else {
            return false;
        };
        let now = self.snapshot();
        self.history.undone.push(now);
        self.restore(later);
        true
    }

    pub(crate) fn retype(&mut self, text: impl Into<String>) {
        let typed = Self::with_text(text);
        self.text = typed.text;
        self.cursor = typed.cursor;
        self.anchor = None;
    }

    pub(crate) fn replace(&mut self, text: impl Into<String>) -> bool {
        let before = self.snapshot();
        self.retype(text);
        if self.text == before.text {
            return false;
        }
        self.remember(before, false);
        true
    }

    pub(super) fn snapshot(&self) -> Snapshot {
        Snapshot {
            text: self.text.clone(),
            cursor: self.cursor,
            anchor: self.anchor,
        }
    }

    pub(super) fn remember(&mut self, before: Snapshot, typed: bool) {
        if !(typed && self.history.typing) {
            self.history.undone.push(before);
        }
        self.history.redone.clear();
        self.history.typing = typed;
    }

    pub(super) fn end_typing(&mut self) {
        self.history.typing = false;
    }

    fn restore(&mut self, snapshot: Snapshot) {
        self.text = snapshot.text;
        self.cursor = snapshot.cursor;
        self.anchor = snapshot.anchor;
        self.history.typing = false;
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn char_len(&self) -> usize {
        self.text.chars().count()
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn set_cursor(&mut self, cursor: usize) {
        self.cursor = cursor.min(self.char_len());
    }

    pub fn anchor(&self) -> Option<usize> {
        self.anchor
    }

    pub fn clear_selection(&mut self) {
        self.anchor = None;
    }

    pub fn place_caret(&mut self, index: usize) {
        self.clear_selection();
        self.set_cursor(index);
        self.end_typing();
    }

    pub fn press_text(&mut self, press: &TextPress) {
        self.seen = Some(press.seen);
        match press.act {
            Act::Press { clicks, extends } => self.take_hold(press, clicks, extends),
            Act::Drag => self.pull(press),
            Act::Release => self.held = None,
        }
    }

    fn take_hold(&mut self, press: &TextPress, clicks: usize, extends: bool) {
        self.end_typing();
        let from = self.anchor.unwrap_or(self.cursor);
        let (start, end, unit) = match clicks {
            _ if extends => (from, from, Span::Char),
            0 | 1 => (press.edge, press.edge, Span::Char),
            2 => {
                let (start, end) = word_around(&self.text, press.letter);
                (start, end, Span::Word)
            }
            _ => (0, self.char_len(), Span::Line),
        };
        self.held = (!self.is_empty()).then_some(Held { start, end, unit });
        self.select_between(start, if extends { press.edge } else { end });
    }

    fn pull(&mut self, press: &TextPress) {
        let Some(held) = self.held else {
            return;
        };
        let (start, end) = match held.unit {
            Span::Char => (press.edge, press.edge),
            Span::Word => word_around(&self.text, press.letter),
            Span::Line => (0, self.char_len()),
        };
        if start < held.start {
            self.select_between(held.end, start);
            return;
        }
        self.select_between(held.start, end.max(held.end));
    }

    fn select_between(&mut self, anchor: usize, cursor: usize) {
        self.set_cursor(cursor);
        self.anchor = Some(anchor.min(self.char_len())).filter(|anchor| *anchor != self.cursor);
    }

    pub fn selected_range(&self) -> Option<(usize, usize)> {
        let anchor = self.anchor?;
        if anchor == self.cursor {
            None
        } else {
            Some((anchor.min(self.cursor), anchor.max(self.cursor)))
        }
    }

    pub(super) fn selection_text(&self) -> Option<String> {
        let (start, end) = self.selected_range()?;
        let start_byte = char_to_byte(&self.text, start);
        let end_byte = char_to_byte(&self.text, end);
        Some(self.text[start_byte..end_byte].to_string())
    }

    pub fn select_all(&mut self) {
        self.anchor = Some(0);
        self.cursor = self.char_len();
    }

    pub(crate) fn insert_str(&mut self, text: &str) {
        let text = single_line(text);
        if text.is_empty() {
            return;
        }
        self.delete_selection();
        let index = char_to_byte(&self.text, self.cursor);
        self.text.insert_str(index, &text);
        self.cursor += text.chars().count();
        self.anchor = None;
    }

    pub(super) fn paste(&mut self, text: &str) -> bool {
        let text = single_line(text);
        if text.is_empty() {
            return false;
        }
        self.insert_str(&text);
        true
    }

    pub fn delete_selection(&mut self) -> bool {
        let Some((start, end)) = self.selected_range() else {
            return false;
        };
        let start_byte = char_to_byte(&self.text, start);
        let end_byte = char_to_byte(&self.text, end);
        self.text.replace_range(start_byte..end_byte, "");
        self.cursor = start;
        self.anchor = None;
        true
    }

    pub(super) fn cut_selection(&mut self) -> Option<String> {
        let selected = self.selection_text()?;
        self.delete_selection();
        Some(selected)
    }

    pub(crate) fn backspace(&mut self, span: Span) -> bool {
        if self.delete_selection() {
            return true;
        }
        let start = self.span_start(span);
        self.delete_chars(start, self.cursor)
    }

    pub(super) fn delete_forward(&mut self, span: Span) -> bool {
        if self.delete_selection() {
            return true;
        }
        let end = self.span_end(span);
        self.delete_chars(self.cursor, end)
    }

    pub(super) fn move_left(&mut self, selecting: bool, span: Span) {
        let previous = self.cursor;
        self.cursor = self.span_start(span);
        self.update_selection_anchor(selecting, previous);
    }

    pub(super) fn move_right(&mut self, selecting: bool, span: Span) {
        let previous = self.cursor;
        self.cursor = self.span_end(span);
        self.update_selection_anchor(selecting, previous);
    }

    pub(super) fn move_home(&mut self, selecting: bool) {
        let previous = self.cursor;
        self.cursor = 0;
        self.update_selection_anchor(selecting, previous);
    }

    pub(super) fn move_end(&mut self, selecting: bool) {
        let previous = self.cursor;
        self.cursor = self.char_len();
        self.update_selection_anchor(selecting, previous);
    }

    pub fn visible_window(&self, visible: usize) -> (usize, usize) {
        let char_count = self.char_len();
        let view_start = if char_count <= visible {
            0
        } else {
            self.seen_start(visible)
                .unwrap_or_else(|| self.cursor.saturating_sub(visible.saturating_sub(2)))
                .min(char_count.saturating_sub(visible))
        };
        let view_end = (view_start + visible).min(char_count);
        (view_start, view_end)
    }

    fn seen_start(&self, visible: usize) -> Option<usize> {
        let seen = self.seen?;
        Some(seen.clamp(self.cursor.saturating_sub(visible), self.cursor))
    }

    fn seen_within(
        &self,
        seen: usize,
        visible: usize,
        budget: f32,
        mut width: impl FnMut(usize, usize) -> f32,
    ) -> (usize, usize) {
        let count = self.char_len();
        let mut start = seen;
        let mut end = (start + visible).min(count);
        while end > self.cursor && width(start, end) > budget {
            end -= 1;
        }
        while start < end && width(start, end) > budget {
            start += 1;
        }
        while end == count && start > 0 && end - start < visible && width(start - 1, end) <= budget
        {
            start -= 1;
        }
        (start, end)
    }

    fn window_within(
        &self,
        visible: usize,
        budget: f32,
        mut width: impl FnMut(usize, usize) -> f32,
    ) -> (usize, usize) {
        if let Some(seen) = self.seen_start(visible) {
            return self.seen_within(seen, visible, budget, width);
        }
        let (mut start, mut end) = self.visible_window(visible);
        while end > start && width(start, end) > budget {
            if self.cursor - start > end - self.cursor {
                start += 1;
            } else {
                end -= 1;
            }
        }
        (start, end)
    }

    pub fn cursor_offset(&self, visible: usize) -> usize {
        let (view_start, view_end) = self.visible_window(visible);
        self.cursor
            .saturating_sub(view_start)
            .min(view_end - view_start)
    }

    pub fn cursor_x(&self, visible: usize, advance: f32) -> f32 {
        self.cursor_offset(visible) as f32 * advance
    }

    fn span_start(&self, span: Span) -> usize {
        match span {
            Span::Char => self.cursor.saturating_sub(1),
            Span::Word => word_start_before(&self.text, self.cursor),
            Span::Line => 0,
        }
    }

    fn span_end(&self, span: Span) -> usize {
        match span {
            Span::Char => (self.cursor + 1).min(self.char_len()),
            Span::Word => word_end_after(&self.text, self.cursor),
            Span::Line => self.char_len(),
        }
    }

    fn delete_chars(&mut self, start: usize, end: usize) -> bool {
        if start >= end {
            return false;
        }
        let start_byte = char_to_byte(&self.text, start);
        let end_byte = char_to_byte(&self.text, end);
        self.text.replace_range(start_byte..end_byte, "");
        self.cursor = start;
        self.anchor = None;
        true
    }

    fn update_selection_anchor(&mut self, selecting: bool, previous: usize) {
        if !selecting {
            self.anchor = None;
            return;
        }
        if self.anchor.is_none() {
            self.anchor = Some(previous);
        }
    }
}

impl<'a> TextFieldElement<'a> {
    pub fn new(field: &'a TextField, visible: usize, advance: f32) -> Self {
        Self {
            field,
            visible,
            budget: visible as f32 * advance + FIT_SLACK,
            advance,
            marks: false,
            measure: None,
            selection: None,
            caret: None,
            focused: true,
            placeholder: None,
            hint: None,
        }
    }

    pub fn fit(field: &'a TextField, width: f32, advance: f32) -> Self {
        Self {
            budget: width.max(0.0),
            ..Self::new(field, fitting_char_count(width, advance), advance)
        }
    }

    pub fn with_marks(mut self) -> Self {
        self.marks = true;
        self
    }

    pub fn measure(mut self, measure: impl FnMut(&str) -> f32 + 'a) -> Self {
        self.measure = Some(Box::new(measure));
        self
    }

    pub fn on(mut self, ground: Ground) -> Self {
        let (fill, ink) = crate::kit::kit().grounds.selected_text(ground);
        self.selection = Some((rgb(fill).into(), Some(rgb(ink).into())));
        self.caret = Some(Caret {
            color: rgb(ground.cursor()).into(),
            height: CARET_HEIGHT,
            top: CARET_TOP,
        });
        self.hint = Some(rgb(ground.faint).into());
        self
    }

    pub fn on_picture(mut self, ink: u32, line_height: f32) -> Self {
        let accent = crate::kit::kit().palette.accent;
        self.selection = Some((
            rgba(translucent(accent, Alpha::Wash)).into(),
            Some(rgb(ink).into()),
        ));
        self.caret = Some(Caret {
            color: rgb(accent).into(),
            height: line_height,
            top: 0.0,
        });
        self
    }

    pub fn focused(mut self, focused: bool) -> Self {
        self.focused = focused;
        self
    }

    pub fn placeholder(mut self, text: impl Into<SharedString>) -> Self {
        self.placeholder = Some(text.into());
        self
    }

    fn shown_text(&mut self) -> (usize, String) {
        let mut measure = self.measure.take();
        let (start, end) = self.window(measure.as_mut());
        self.measure = measure;
        (start, self.shown(start, end))
    }

    fn window(&self, measure: Option<&mut Measure<'a>>) -> (usize, usize) {
        match measure {
            Some(measure) => self
                .field
                .window_within(self.visible, self.budget, |start, end| {
                    measure(&self.shown(start, end))
                }),
            None => self.field.visible_window(self.visible),
        }
    }

    fn shown(&self, start: usize, end: usize) -> String {
        let text = self.field.text();
        let slice = &text[char_to_byte(text, start)..char_to_byte(text, end)];
        if self.marks {
            marked(slice)
        } else {
            slice.to_owned()
        }
    }

    pub fn render<E: Styled + InteractiveElement>(
        self,
        on_press: impl Fn(&TextPress, &mut Window, &mut App) + 'static,
        shell: impl FnOnce(Div) -> E,
    ) -> E {
        let on_press: SharedPress = Rc::new(on_press);
        let held = self.field.held.is_some();
        let (row, shown) = self.row();
        let watched = shown.clone().filter(|_| held);
        let row = row.children(watched.map(|shown| held_line(shown, on_press.clone())));
        typed_into(shell(row), shown, on_press)
    }

    fn row(mut self) -> (Div, Option<ShownLine>) {
        let caret = self
            .caret
            .filter(|_| self.focused && self.field.selected_range().is_none());
        if self.field.is_empty() {
            let mut row = div().relative();
            if let Some(hint) = self.hint {
                row = row.text_color(hint);
            }
            if let Some(placeholder) = self.placeholder {
                row = row.child(placeholder);
            }
            if let Some(caret) = caret {
                row = row.child(caret_element(caret, 0.0));
            }
            return (row, None);
        }

        let (view_start, windowed) = self.shown_text();
        let width = windowed.chars().count();

        let mut highlights: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
        if let (Some((background, foreground)), Some((selection_start, selection_end))) =
            (self.selection, self.field.selected_range())
        {
            let adjusted_start = selection_start.saturating_sub(view_start).min(width);
            let adjusted_end = selection_end.saturating_sub(view_start).min(width);
            let start = char_to_byte(&windowed, adjusted_start);
            let end = char_to_byte(&windowed, adjusted_end);
            if start < end {
                highlights.push((
                    start..end,
                    HighlightStyle {
                        color: foreground,
                        background_color: Some(background),
                        ..HighlightStyle::default()
                    },
                ));
            }
        }

        let caret_x = caret.map(|_| {
            let offset = self.field.cursor().saturating_sub(view_start).min(width);
            match self.measure.as_mut() {
                Some(measure) => measure(&windowed[..char_to_byte(&windowed, offset)]),
                None => offset as f32 * self.advance,
            }
        });
        let styled =
            StyledText::new(SharedString::from(windowed.clone())).with_highlights(highlights);
        let shown = ShownLine {
            start: view_start,
            text: windowed,
            layout: styled.layout().clone(),
        };
        let mut row = div().relative().child(styled);
        if let (Some(caret), Some(x)) = (caret, caret_x) {
            row = row.child(caret_element(caret, x));
        }
        (row, Some(shown))
    }
}

#[cfg(test)]
mod tests {
    use gpui::prelude::*;
    use gpui::{
        div, point, px, Context, Entity, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent,
        Pixels, Point, TestAppContext, VisualTestContext, Window,
    };
    use qol_theme::TextStyle;

    use super::{
        marked, nearest, single_line, visible_char_count, TextField, TextFieldElement, TextPress,
    };
    use crate::text::{laid_out_width, TextStyled};
    use crate::text_edit::Span;

    fn field(text: &str, cursor: usize) -> TextField {
        let mut field = TextField::with_text(text);
        field.set_cursor(cursor);
        field
    }

    #[test]
    fn a_step_back_clears_typed_text_once() {
        let mut field = TextField::with_text("qol memory");
        assert!(field.step_back());
        assert!(field.is_empty());
        assert!(!field.step_back());
    }

    #[test]
    fn with_text_places_the_cursor_at_the_end() {
        let field = TextField::with_text("qol memory");
        assert_eq!(field.text(), "qol memory");
        assert_eq!(field.cursor(), 10);
        assert_eq!(field.anchor(), None);
        assert_eq!(field.selected_range(), None);
    }

    #[test]
    fn insert_replaces_the_selection_and_collapses_it() {
        let mut field = field("qol memory", 10);
        field.select_all();
        assert_eq!(field.selected_range(), Some((0, 10)));
        field.insert_str("x");
        assert_eq!(field.text(), "x");
        assert_eq!(field.cursor(), 1);
        assert_eq!(field.selected_range(), None);
    }

    #[test]
    fn insert_str_lands_at_the_cursor() {
        let mut field = field("qol", 1);
        field.insert_str("xy");
        assert_eq!(field.text(), "qxyol");
        assert_eq!(field.cursor(), 3);
    }

    #[test]
    fn paste_rejects_empty_and_replaces_the_selection() {
        let mut field = field("qol memory", 10);
        assert!(!field.paste(""));
        field.select_all();
        assert!(field.paste("shot"));
        assert_eq!(field.text(), "shot");
        assert_eq!(field.cursor(), 4);
    }

    #[test]
    fn single_line_strips_control_characters() {
        let mut field = field("qol", 3);
        field.set_text("a\nb");
        assert_eq!(field.text(), "ab");
        assert_eq!(field.cursor(), 2);

        assert_eq!(TextField::with_text("a\r\nb").text(), "ab");
        assert_eq!(single_line("x\ty"), "xy");
    }

    #[test]
    fn paste_rejects_control_only_text_and_leaves_the_field_unchanged() {
        let mut field = field("qol memory", 5);
        assert!(!field.paste("\n"));
        assert_eq!(field.text(), "qol memory");
        assert_eq!(field.cursor(), 5);
        assert!(field.paste("a\nb"));
        assert_eq!(field.text(), "qol mabemory");
        assert_eq!(field.cursor(), 7);
    }

    #[test]
    fn insertion_rejects_control_characters() {
        let mut field = field("qol", 1);
        field.insert_str("\t");
        assert_eq!(field.text(), "qol");
        assert_eq!(field.cursor(), 1);

        field.insert_str("x\ny");
        assert_eq!(field.text(), "qxyol");
        assert_eq!(field.cursor(), 3);
    }

    #[test]
    fn backspace_reaches_char_and_word() {
        for (text, cursor, span, expect_text, expect_cursor, changed) in [
            ("qol memory", 10, Span::Char, "qol memor", 9, true),
            ("qol memory", 10, Span::Word, "qol ", 4, true),
            ("qol memory", 0, Span::Char, "qol memory", 0, false),
            ("qol memory", 0, Span::Line, "qol memory", 0, false),
        ] {
            let mut field = field(text, cursor);
            assert_eq!(
                field.backspace(span),
                changed,
                "{text:?} at {cursor} {span:?}"
            );
            assert_eq!(field.text(), expect_text, "{text:?} at {cursor} {span:?}");
            assert_eq!(
                field.cursor(),
                expect_cursor,
                "{text:?} at {cursor} {span:?}"
            );
        }
    }

    #[test]
    fn backspace_removes_the_selection_first() {
        let mut field = field("qol memory", 10);
        field.select_all();
        assert!(field.backspace(Span::Char));
        assert_eq!(field.text(), "");
        assert_eq!(field.cursor(), 0);
    }

    #[test]
    fn delete_forward_reaches_char_and_word() {
        for (text, cursor, span, expect_text, expect_cursor) in [
            ("qol", 1, Span::Char, "ql", 1),
            ("qol memory", 0, Span::Word, " memory", 0),
            ("qol memory", 10, Span::Char, "qol memory", 10),
            ("qol memory", 10, Span::Line, "qol memory", 10),
        ] {
            let mut field = field(text, cursor);
            field.delete_forward(span);
            assert_eq!(field.text(), expect_text, "{text:?} at {cursor} {span:?}");
            assert_eq!(
                field.cursor(),
                expect_cursor,
                "{text:?} at {cursor} {span:?}"
            );
        }
    }

    #[test]
    fn motion_collapses_or_extends_the_selection() {
        let mut field = field("qol memory", 10);
        field.move_home(true);
        assert_eq!(field.cursor(), 0);
        assert_eq!(field.selected_range(), Some((0, 10)));
        field.move_right(true, Span::Char);
        assert_eq!(field.cursor(), 1);
        assert_eq!(field.selected_range(), Some((1, 10)));
        field.move_end(false);
        assert_eq!(field.cursor(), 10);
        assert_eq!(field.selected_range(), None);
    }

    #[test]
    fn word_motion_matches_the_launcher() {
        let mut field = field("qol memory", 10);
        field.move_left(false, Span::Word);
        assert_eq!(field.cursor(), 4);
        field.move_left(false, Span::Word);
        assert_eq!(field.cursor(), 0);
        field.move_right(false, Span::Word);
        assert_eq!(field.cursor(), 3);
        field.move_right(false, Span::Word);
        assert_eq!(field.cursor(), 10);
    }

    #[test]
    fn delete_after_collapsed_selection_leaves_no_phantom_range() {
        let mut field = field("qol", 1);
        field.move_left(true, Span::Char);
        field.move_right(true, Span::Char);
        assert_eq!(field.selected_range(), None);
        assert!(field.backspace(Span::Char));
        assert_eq!(field.text(), "ol");
        assert_eq!(field.cursor(), 0);
        assert_eq!(field.selected_range(), None);
    }

    #[test]
    fn marked_text_shows_direction_and_zero_width_characters_as_a_mark_but_keeps_joiners() {
        assert_eq!(
            marked("a\u{202E}b\u{200B}c\u{200D}d\u{7}e\u{2066}f"),
            "a\u{FFFD}b\u{FFFD}c\u{200D}d\u{FFFD}e\u{FFFD}f"
        );
        assert_eq!(marked("plain/path"), "plain/path");
    }

    #[test]
    fn cut_selection_returns_the_removed_text() {
        let mut field = field("qol memory", 10);
        field.select_all();
        assert_eq!(field.cut_selection(), Some("qol memory".to_string()));
        assert_eq!(field.text(), "");
        assert_eq!(field.cursor(), 0);
        assert_eq!(field.cut_selection(), None);
    }

    #[test]
    fn visible_window_matches_the_launcher_policy() {
        let cases = [
            (10usize, 3usize, 25usize, (0, 10)),
            (25, 25, 25, (0, 25)),
            (60, 5, 25, (0, 25)),
            (60, 30, 25, (7, 32)),
            (60, 60, 25, (35, 60)),
        ];
        for (len, cursor, visible, expect) in cases {
            let text = "a".repeat(len);
            let mut field = TextField::with_text(text);
            field.set_cursor(cursor);
            assert_eq!(
                field.visible_window(visible),
                expect,
                "len={len} cursor={cursor} visible={visible}"
            );
        }
    }

    #[test]
    fn cursor_x_tracks_the_window() {
        let mut field = TextField::with_text("a".repeat(60));
        field.set_cursor(30);
        assert_eq!(field.cursor_offset(25), 23);
        assert_eq!(field.cursor_x(25, 10.0), 230.0);
        assert_eq!(TextField::new().cursor_x(25, 10.0), 0.0);
    }

    #[test]
    fn wide_letters_shrink_the_window_around_the_cursor() {
        let wide = |field: &TextField, start: usize, end: usize| -> f32 {
            field
                .text()
                .chars()
                .skip(start)
                .take(end - start)
                .map(|letter| {
                    if letter == char::REPLACEMENT_CHARACTER {
                        2.0
                    } else {
                        1.0
                    }
                })
                .sum()
        };
        let at_end = TextField::with_text(format!("{}{}", "a".repeat(30), "\u{FFFD}".repeat(10)));
        let window = at_end.window_within(25, 25.0, |start, end| wide(&at_end, start, end));
        assert_eq!(window, (25, 40));
        let at_home = field(&format!("{}{}", "\u{FFFD}".repeat(10), "a".repeat(30)), 0);
        let window = at_home.window_within(25, 25.0, |start, end| wide(&at_home, start, end));
        assert_eq!(window, (0, 15));
    }

    fn table_width(shown: &str) -> f32 {
        shown
            .chars()
            .map(|letter| match letter {
                'i' => 4.0,
                'n' => 10.0,
                'W' => 18.0,
                '\u{FFFD}' => 12.0,
                other => panic!("no width set for {other:?}"),
            })
            .sum()
    }

    #[test]
    fn a_click_lands_on_the_nearest_edge_between_letters() {
        for (x, expect) in [
            (-5.0, 0),
            (1.9, 0),
            (2.0, 1),
            (12.9, 1),
            (13.0, 2),
            (26.9, 2),
            (27.0, 3),
            (500.0, 3),
        ] {
            let edges = [0.0, 4.0, 22.0, 32.0].into_iter();
            assert_eq!(nearest(edges, x), expect, "x={x}");
        }
        assert_eq!(nearest(std::iter::empty(), 4.0), 0);
    }

    #[test]
    fn placing_the_caret_drops_the_selection_and_stays_inside_the_text() {
        for (index, expect) in [(0, 0), (3, 3), (99, 7)] {
            let mut field = TextField::with_text("placing");
            field.select_all();
            field.place_caret(index);
            assert_eq!(field.cursor(), expect);
            assert_eq!(field.selected_range(), None);
        }
    }

    struct Typed {
        field: TextField,
        visible: usize,
    }

    const PADDING: f32 = 12.0;

    impl Render for Typed {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let advance = laid_out_width(window, "0", TextStyle::Code);
            TextFieldElement::new(&self.field, self.visible, advance).render(
                cx.listener(|view, press: &TextPress, _, cx| {
                    view.field.press_text(press);
                    cx.notify();
                }),
                |text| {
                    div()
                        .w(px(400.0))
                        .h(px(36.0))
                        .px(px(PADDING))
                        .text(TextStyle::Code)
                        .child(text)
                },
            )
        }
    }

    #[gpui::test]
    fn a_click_in_the_box_places_the_caret_at_the_letter_under_it(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, _| Typed {
            field: field("placing", 7),
            visible: 20,
        });
        let advance = cx.update(|window, _| laid_out_width(window, "p", TextStyle::Code));
        for (x, expect) in [
            (1.0, 0),
            (PADDING + 3.1 * advance, 3),
            (PADDING + 4.9 * advance, 5),
            (390.0, 7),
        ] {
            cx.simulate_click(point(px(x), px(18.0)), Modifiers::none());
            view.read_with(cx, |view, _| {
                assert_eq!(view.field.cursor(), expect, "x={x}")
            });
        }
    }

    #[gpui::test]
    fn a_click_in_scrolled_text_counts_the_letters_scrolled_away(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, _| Typed {
            field: field(&"n".repeat(60), 60),
            visible: 10,
        });
        cx.simulate_click(point(px(1.0), px(18.0)), Modifiers::none());
        view.read_with(cx, |view, _| assert_eq!(view.field.cursor(), 50));
    }

    #[gpui::test]
    fn a_click_in_an_empty_box_keeps_the_caret_at_the_start(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, _| Typed {
            field: TextField::new(),
            visible: 10,
        });
        cx.simulate_click(point(px(200.0), px(18.0)), Modifiers::none());
        view.read_with(cx, |view, _| assert_eq!(view.field.cursor(), 0));
    }

    #[gpui::test]
    fn a_press_in_an_empty_box_holds_nothing_for_the_text_typed_after_it(cx: &mut TestAppContext) {
        let (view, cx) = typed_box(cx, "", 20);
        press(&view, cx, 0.0, 1, Modifiers::none());
        view.update(cx, |view, cx| {
            view.field.paste("file name");
            cx.notify();
        });
        cx.run_until_parked();
        drag(&view, cx, 3.0);
        assert_eq!(selected(&view, cx), None);
    }

    fn letter(view: &Entity<Typed>, cx: &mut VisualTestContext, letters: f32) -> Point<Pixels> {
        let shown: Vec<char> = view.read_with(cx, |view, _| {
            let (start, end) = view.field.visible_window(view.visible);
            view.field.text().chars().take(end).skip(start).collect()
        });
        let whole = (letters.max(0.0) as usize).min(shown.len());
        let before: String = shown[..whole].iter().collect();
        let next = shown.get(whole).map_or("n".to_string(), char::to_string);
        let part = letters - whole as f32;
        let x = cx.update(|window, _| {
            laid_out_width(window, &before, TextStyle::Code)
                + part * laid_out_width(window, &next, TextStyle::Code)
        });
        point(px(PADDING + x), px(18.0))
    }

    fn press(
        view: &Entity<Typed>,
        cx: &mut VisualTestContext,
        letters: f32,
        click_count: usize,
        modifiers: Modifiers,
    ) {
        let position = letter(view, cx, letters);
        cx.simulate_event(MouseDownEvent {
            position,
            modifiers,
            button: MouseButton::Left,
            click_count,
            first_mouse: false,
        });
    }

    fn drag(view: &Entity<Typed>, cx: &mut VisualTestContext, letters: f32) {
        let position = letter(view, cx, letters);
        cx.simulate_event(MouseMoveEvent {
            position,
            pressed_button: Some(MouseButton::Left),
            modifiers: Modifiers::none(),
        });
    }

    fn let_go(view: &Entity<Typed>, cx: &mut VisualTestContext, letters: f32) {
        let position = letter(view, cx, letters);
        cx.simulate_mouse_up(position, MouseButton::Left, Modifiers::none());
    }

    fn selected(view: &Entity<Typed>, cx: &mut VisualTestContext) -> Option<String> {
        view.read_with(cx, |view, _| view.field.selection_text())
    }

    fn typed_box<'a>(
        cx: &'a mut TestAppContext,
        text: &str,
        visible: usize,
    ) -> (Entity<Typed>, &'a mut VisualTestContext) {
        let field = TextField::with_text(text);
        cx.add_window_view(|_, _| Typed { field, visible })
    }

    #[gpui::test]
    fn a_drag_selects_both_ways_and_stops_when_the_button_is_let_go(cx: &mut TestAppContext) {
        let (view, cx) = typed_box(cx, "my file name", 20);
        press(&view, cx, 3.1, 1, Modifiers::none());
        drag(&view, cx, 6.9);
        assert_eq!(selected(&view, cx).as_deref(), Some("file"));
        drag(&view, cx, 1.1);
        assert_eq!(selected(&view, cx).as_deref(), Some("y "));
        let_go(&view, cx, 1.1);
        drag(&view, cx, 9.0);
        assert_eq!(selected(&view, cx).as_deref(), Some("y "));
    }

    #[gpui::test]
    fn a_move_without_the_button_ends_the_drag(cx: &mut TestAppContext) {
        let (view, cx) = typed_box(cx, "my file name", 20);
        press(&view, cx, 3.1, 1, Modifiers::none());
        let away = letter(&view, cx, 5.0);
        cx.simulate_mouse_move(away, None, Modifiers::none());
        drag(&view, cx, 9.0);
        assert_eq!(selected(&view, cx), None);
    }

    #[gpui::test]
    fn more_clicks_take_the_word_then_the_line(cx: &mut TestAppContext) {
        let (view, cx) = typed_box(cx, "my file.name", 20);
        for (clicks, letters, expect) in [
            (2, 3.1, Some("file")),
            (2, 6.6, Some("file")),
            (2, 7.5, Some(".")),
            (2, 20.0, Some("name")),
            (3, 4.0, Some("my file.name")),
            (1, 4.0, None),
        ] {
            press(&view, cx, letters, clicks, Modifiers::none());
            let_go(&view, cx, letters);
            assert_eq!(
                selected(&view, cx).as_deref(),
                expect,
                "{clicks} clicks at {letters}"
            );
        }
    }

    #[gpui::test]
    fn a_drag_after_a_double_click_goes_on_by_words(cx: &mut TestAppContext) {
        let (view, cx) = typed_box(cx, "one two three", 20);
        press(&view, cx, 5.0, 2, Modifiers::none());
        drag(&view, cx, 9.5);
        assert_eq!(selected(&view, cx).as_deref(), Some("two three"));
        drag(&view, cx, 1.5);
        assert_eq!(selected(&view, cx).as_deref(), Some("one two"));
        drag(&view, cx, 5.0);
        assert_eq!(selected(&view, cx).as_deref(), Some("two"));
    }

    #[gpui::test]
    fn a_shift_click_selects_from_the_cursor_and_moves_only_that_end(cx: &mut TestAppContext) {
        let (view, cx) = typed_box(cx, "one two three", 20);
        press(&view, cx, 4.1, 1, Modifiers::none());
        let_go(&view, cx, 4.1);
        for (letters, expect) in [(7.1, "two"), (13.0, "two three"), (0.0, "one ")] {
            press(&view, cx, letters, 1, Modifiers::shift());
            let_go(&view, cx, letters);
            assert_eq!(selected(&view, cx).as_deref(), Some(expect), "{letters}");
        }
    }

    #[gpui::test]
    fn a_click_and_a_drag_keep_scrolled_text_where_it_is(cx: &mut TestAppContext) {
        let (view, cx) = typed_box(cx, &"abcdefghij".repeat(3), 10);
        press(&view, cx, 2.1, 1, Modifiers::none());
        drag(&view, cx, 5.1);
        assert_eq!(selected(&view, cx).as_deref(), Some("cde"));
        view.read_with(cx, |view, _| {
            assert_eq!(view.field.visible_window(10), (20, 30));
        });
    }

    #[gpui::test]
    fn a_drag_past_the_edge_scrolls_the_text(cx: &mut TestAppContext) {
        let (view, cx) = typed_box(cx, &"abcdefghij".repeat(3), 10);
        press(&view, cx, 2.1, 1, Modifiers::none());
        for _ in 0..4 {
            drag(&view, cx, -1.4);
        }
        assert_eq!(selected(&view, cx).as_deref(), Some("ghijab"));
        view.read_with(cx, |view, _| {
            assert_eq!(view.field.visible_window(10), (16, 26));
        });
    }

    #[test]
    fn a_measured_field_keeps_its_start_while_the_cursor_moves_inside_it() {
        let mut field = field(&"nWi".repeat(10), 30);
        let start = |field: &TextField| {
            TextFieldElement::fit(field, 60.0, 10.0)
                .measure(table_width)
                .shown_text()
        };
        let (seen, text) = start(&field);
        field.seen = Some(seen);
        for cursor in seen..=30 {
            field.set_cursor(cursor);
            assert_eq!(start(&field), (seen, text.clone()), "cursor {cursor}");
        }
        field.set_cursor(seen - 1);
        assert_eq!(start(&field).0, seen - 1);
    }

    #[test]
    fn a_fitted_field_scrolls_to_keep_the_caret_inside_its_width() {
        let field = field(&"nWi".repeat(10), 30);
        let (start, text) = TextFieldElement::fit(&field, 30.0, 10.0)
            .measure(table_width)
            .shown_text();
        assert_eq!((start, text.as_str()), (28, "Wi"));
        assert!(table_width(&text) <= 30.0);
    }

    #[test]
    fn a_fitted_field_scrolls_to_a_caret_in_the_middle() {
        let field = field(&"nWi".repeat(10), 15);
        let (start, text) = TextFieldElement::fit(&field, 40.0, 10.0)
            .measure(table_width)
            .shown_text();
        assert!(start < 15 && 15 <= start + text.chars().count());
        assert!(table_width(&text) <= 40.0, "{text:?}");
    }

    #[test]
    fn a_fitted_field_narrower_than_eight_letters_shows_fewer_letters() {
        let field = field(&"n".repeat(20), 20);
        let (start, text) = TextFieldElement::fit(&field, 25.0, 10.0)
            .measure(table_width)
            .shown_text();
        assert_eq!((start, text.as_str()), (18, "nn"));
        let (_, floored) = TextFieldElement::new(&field, visible_char_count(25.0, 10.0), 10.0)
            .measure(table_width)
            .shown_text();
        assert!(table_width(&floored) > 25.0, "{floored:?}");
    }

    #[test]
    fn a_letter_wider_than_the_whole_field_leaves_only_the_caret() {
        let field = field("nW", 2);
        let (start, text) = TextFieldElement::fit(&field, 12.0, 10.0)
            .measure(table_width)
            .shown_text();
        assert_eq!((start, text.as_str()), (2, ""));
        let (_, none) = TextFieldElement::fit(&field, 0.0, 10.0).shown_text();
        assert_eq!(none, "");
    }

    #[test]
    fn marked_letters_are_shown_as_drawn() {
        let field = field("n\u{202E}n", 3);
        let (_, text) = TextFieldElement::new(&field, 25, 10.0)
            .with_marks()
            .measure(table_width)
            .shown_text();
        assert_eq!(text, "n\u{FFFD}n");
    }

    #[test]
    fn visible_char_count_matches_the_launcher_policy() {
        assert_eq!(visible_char_count(300.0, 10.0), 30);
        assert_eq!(visible_char_count(309.0, 10.0), 30);
        assert_eq!(visible_char_count(79.0, 10.0), 8);
        assert_eq!(visible_char_count(0.0, 10.0), 8);
        assert_eq!(visible_char_count(300.0, 0.0), 8);
    }
}
