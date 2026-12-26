use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    anchored, canvas, deferred, div, font, px, relative, rgb, rgba, AnyElement, App, Bounds, Div,
    ElementId, MouseButton, Pixels, Rgba, SharedString, Stateful, Window,
};
use qol_theme::{translucent, Alpha, TextStyle};

use crate::kit::Kit;
use crate::scroll_list::SelectionScroll;
use crate::scrollbar::OVERFLOW_FADE_HEIGHT;
use crate::text::{laid_out_width, shaped_width, TextStyled};
use crate::text_edit::{visible_char_count, TextFieldElement, CARET_WIDTH};

mod path_edit;

pub use path_edit::{PathEdit, PathKey};

pub const CRUMB_MAX_WIDTH: f32 = 200.0;
pub const SUGGESTION_ROWS: usize = 8;

pub type CrumbClick = Rc<dyn Fn(usize, &mut Window, &mut App)>;
pub type EditRequest = Rc<dyn Fn(&mut Window, &mut App)>;
pub type FoldToggle = Rc<dyn Fn(bool, &mut Window, &mut App)>;

const FOLD_MENU_WIDTH: f32 =
    CRUMB_MAX_WIDTH + 2.0 * (qol_theme::SPACE_INSET + qol_theme::SPACE_TIGHT);
const MENU_HEIGHT: f32 = SUGGESTION_ROWS as f32 * qol_theme::HEIGHT_INLINE;

#[derive(Default)]
struct SuggestionScroll {
    scroll: SelectionScroll,
    generation: Cell<Option<usize>>,
}

struct Editing {
    edit: PathEdit,
    width: f32,
}

#[derive(IntoElement)]
pub struct CrumbTrail {
    id: ElementId,
    crumbs: Vec<SharedString>,
    editing: Option<Editing>,
    fit: Option<f32>,
    on_crumb: Option<CrumbClick>,
    live: usize,
    on_edit: Option<EditRequest>,
    on_suggestion: Option<CrumbClick>,
    on_caret: Option<CrumbClick>,
    folds: Option<Folds>,
    kit: Kit,
}

struct Folds {
    open: bool,
    on_toggle: FoldToggle,
}

impl CrumbTrail {
    pub fn new(
        id: impl Into<ElementId>,
        crumbs: impl IntoIterator<Item = impl Into<SharedString>>,
        kit: Kit,
    ) -> Self {
        Self {
            id: id.into(),
            crumbs: crumbs.into_iter().map(Into::into).collect(),
            editing: None,
            fit: None,
            on_crumb: None,
            live: usize::MAX,
            on_edit: None,
            on_suggestion: None,
            on_caret: None,
            folds: None,
            kit,
        }
    }

    pub fn on_crumb(mut self, on_crumb: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_crumb = Some(Rc::new(on_crumb));
        self
    }

    pub fn live_until(mut self, index: usize) -> Self {
        self.live = index;
        self
    }

    pub fn on_edit(mut self, on_edit: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_edit = Some(Rc::new(on_edit));
        self
    }

    pub fn on_suggestion(
        mut self,
        on_suggestion: impl Fn(usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_suggestion = Some(Rc::new(on_suggestion));
        self
    }

    pub fn on_caret(mut self, on_caret: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_caret = Some(Rc::new(on_caret));
        self
    }

    pub fn folds(
        mut self,
        open: bool,
        on_toggle: impl Fn(bool, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.folds = Some(Folds {
            open,
            on_toggle: Rc::new(on_toggle),
        });
        self
    }

    pub fn fit(mut self, width: f32) -> Self {
        self.fit = Some(width);
        self
    }

    pub fn editing(mut self, edit: &PathEdit, width: f32) -> Self {
        self.editing = Some(Editing {
            edit: edit.clone(),
            width,
        });
        self
    }
}

impl RenderOnce for CrumbTrail {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let CrumbTrail {
            id,
            crumbs,
            editing,
            fit,
            on_crumb,
            live,
            on_edit,
            on_suggestion,
            on_caret,
            folds,
            kit,
        } = self;
        match editing {
            Some(Editing { edit, width }) => path_field(
                &id,
                &edit,
                width,
                Handlers {
                    on_suggestion,
                    on_caret,
                },
                kit,
                window,
                cx,
            ),
            None => {
                let folded = fit.map_or(0..0, |width| folded_run(&crumbs, width, window));
                let hidden: Vec<(usize, SharedString)> = folded
                    .clone()
                    .filter_map(|index| Some((index, crumbs.get(index)?.clone())))
                    .collect();
                let mark = fold_mark(&id, hidden, on_crumb.clone(), folds, kit, window, cx);
                let targets = Targets {
                    on_crumb,
                    live,
                    on_edit,
                };
                read_only(id, crumbs, folded, mark, targets, kit)
            }
        }
    }
}

fn folded_run(crumbs: &[SharedString], width: f32, window: &mut Window) -> Range<usize> {
    let mut measure = |text: &str| laid_out_width(window, text, TextStyle::Heading);
    let separator = measure("/") + 2.0 * qol_theme::SPACE_TIGHT;
    let last = crumbs.len().saturating_sub(1);
    let widths: Vec<f32> = crumbs
        .iter()
        .enumerate()
        .map(|(index, label)| {
            let label = measure(label);
            if index == last {
                label
            } else {
                label.min(CRUMB_MAX_WIDTH)
            }
        })
        .collect();
    let ellipsis = measure("…");
    fold(&widths, separator, ellipsis, width)
}

fn fold(widths: &[f32], separator: f32, ellipsis: f32, width: f32) -> Range<usize> {
    let last = widths.len().saturating_sub(1);
    let mut shown = widths.iter().sum::<f32>() + separator * last as f32;
    if shown <= width || widths.len() < 3 {
        return 0..0;
    }
    shown += ellipsis + separator;
    let mut end = 1;
    while end < last && shown > width {
        shown -= widths[end] + separator;
        end += 1;
    }
    1..end
}

fn separator(color: Rgba) -> AnyElement {
    div()
        .flex_none()
        .px(px(qol_theme::SPACE_TIGHT))
        .text_color(color)
        .child("/")
        .into_any_element()
}

struct Targets {
    on_crumb: Option<CrumbClick>,
    live: usize,
    on_edit: Option<EditRequest>,
}

fn read_only(
    id: ElementId,
    crumbs: Vec<SharedString>,
    folded: Range<usize>,
    mark: AnyElement,
    targets: Targets,
    kit: Kit,
) -> AnyElement {
    let Targets {
        on_crumb,
        live,
        on_edit,
    } = targets;
    let last = crumbs.len().saturating_sub(1);
    let divider = rgba(translucent(kit.grounds.pane.faint, Alpha::Veil));
    let mut children = Vec::with_capacity(crumbs.len() * 2);
    let faint = rgb(kit.grounds.pane.faint);
    let mut mark = Some(mark);
    for (index, label) in crumbs.into_iter().enumerate() {
        if folded.contains(&index) {
            if let Some(mark) = mark.take() {
                children.push(separator(divider));
                children.push(mark);
            }
            continue;
        }
        if index > 0 {
            children.push(separator(divider));
        }
        let crumb = if index == last {
            div().min_w_0().text_color(rgb(kit.grounds.pane.ink))
        } else {
            div()
                .flex_none()
                .max_w(px(CRUMB_MAX_WIDTH))
                .text_color(faint)
        };
        let crumb = match &on_crumb {
            Some(on_crumb) if index < live => {
                crumb
                    .relative()
                    .child(crumb_target(index, on_crumb.clone(), kit))
            }
            _ => crumb,
        };
        children.push(crumb.child(label).into_any_element());
    }
    let trail = kit.crumb_row().children(children);
    if on_crumb.is_none() && on_edit.is_none() {
        return trail.into_any_element();
    }
    let trail = trail.id(id);
    match on_edit {
        Some(on_edit) => trail
            .flex_1()
            .cursor_text()
            .on_click(move |_, window, cx| on_edit(window, cx))
            .into_any_element(),
        None => trail.into_any_element(),
    }
}

fn fold_mark(
    id: &ElementId,
    hidden: Vec<(usize, SharedString)>,
    on_crumb: Option<CrumbClick>,
    folds: Option<Folds>,
    kit: Kit,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let mark = div()
        .relative()
        .flex_none()
        .text_color(rgb(kit.grounds.pane.faint));
    let (Some(Folds { open, on_toggle }), Some(on_crumb)) = (folds, on_crumb) else {
        return mark.child("…").into_any_element();
    };
    if hidden.is_empty() {
        if open {
            window.defer(cx, move |window, cx| on_toggle(false, window, cx));
        }
        return mark.child("…").into_any_element();
    }
    let scroll = window.use_keyed_state(
        ElementId::NamedChild(Box::new(id.clone()), "folds".into()),
        cx,
        |_, _| SelectionScroll::new(),
    );
    let mark_bounds: Rc<Cell<Option<Bounds<Pixels>>>> = Rc::default();
    let measured = mark_bounds.clone();
    let toggle = on_toggle.clone();
    let reset = scroll.clone();
    let menu = open.then(|| {
        let pick: CrumbClick = Rc::new(move |index, window, cx| {
            on_toggle(false, window, cx);
            on_crumb(index, window, cx);
        });
        fold_menu(
            hidden,
            scroll.read(cx),
            mark_bounds,
            toggle.clone(),
            pick,
            kit,
        )
    });
    let press = crumb_ground("folds", kit).on_click(move |_, window, cx| {
        cx.stop_propagation();
        if !open {
            reset.read(cx).rewind();
        }
        toggle(!open, window, cx);
    });
    mark.child(press)
        .child("…")
        .child(
            canvas(
                move |bounds, _, _| measured.set(Some(bounds)),
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
        .when_some(menu, |mark, menu| {
            mark.child(
                div()
                    .absolute()
                    .left_0()
                    .top(relative(1.0))
                    .pt(px(qol_theme::SPACE_TIGHT))
                    .child(deferred(anchored().child(menu))),
            )
        })
        .into_any_element()
}

fn fold_menu(
    hidden: Vec<(usize, SharedString)>,
    scroll: &SelectionScroll,
    mark_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    on_toggle: FoldToggle,
    pick: CrumbClick,
    kit: Kit,
) -> Div {
    let rows: Vec<AnyElement> = hidden
        .iter()
        .map(|(index, label)| {
            menu_row(
                ("fold", *index).into(),
                label,
                *index,
                false,
                Some(pick.clone()),
                kit,
            )
        })
        .collect();
    scroll
        .scroller(
            "crumb-folds",
            kit.menu(FOLD_MENU_WIDTH),
            menu_list(),
            rows,
            kit.grounds.menu,
        )
        .on_mouse_down_out(move |event, window, cx| {
            if mark_bounds
                .get()
                .is_some_and(|bounds| bounds.contains(&event.position))
            {
                return;
            }
            on_toggle(false, window, cx);
        })
}

fn crumb_ground(id: impl Into<ElementId>, kit: Kit) -> Stateful<Div> {
    kit.pointable(
        div()
            .id(id)
            .absolute()
            .top_0()
            .bottom_0()
            .left(px(-qol_theme::SPACE_STACK))
            .right(px(-qol_theme::SPACE_STACK))
            .rounded(px(qol_theme::RADIUS_TIGHT))
            .cursor_pointer(),
        rgb(kit.grounds.pane.lift),
    )
}

fn crumb_target(index: usize, on_crumb: CrumbClick, kit: Kit) -> Stateful<Div> {
    crumb_ground(index, kit).on_click(move |_, window, cx| {
        cx.stop_propagation();
        on_crumb(index, window, cx);
    })
}

fn menu_list() -> Div {
    div().max_h(px(MENU_HEIGHT)).flex().flex_col()
}

struct Handlers {
    on_suggestion: Option<CrumbClick>,
    on_caret: Option<CrumbClick>,
}

fn path_field(
    id: &ElementId,
    edit: &PathEdit,
    width: f32,
    handlers: Handlers,
    kit: Kit,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let scroll = window.use_keyed_state(
        ElementId::NamedChild(Box::new(id.clone()), "suggestions".into()),
        cx,
        |_, _| SuggestionScroll::default(),
    );
    let pane = kit.grounds.pane;
    let size = TextStyle::Code.spec().size;
    let mono = font(qol_theme::font_mono());
    let advance = shaped_width(window, "0", mono.clone(), size);
    let visible = visible_char_count(width - 2.0 * qol_theme::SPACE_CELL - CARET_WIDTH, advance);
    let mut text = TextFieldElement::new(edit.field(), visible, advance)
        .with_marks()
        .measure(|shown| shaped_width(window, shown, font(qol_theme::font_mono()), size))
        .on(pane);
    let shown = text.shown_text();
    let text = text.render();
    let text_bounds: Rc<Cell<Option<Bounds<Pixels>>>> = Rc::default();
    let measured = text_bounds.clone();
    let text = div()
        .relative()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .child(text)
        .child(
            canvas(
                move |bounds, _, _| measured.set(Some(bounds)),
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        );
    let field = div()
        .flex()
        .items_center()
        .w(px(width))
        .h(px(qol_theme::HEIGHT_CONTROL))
        .px(px(qol_theme::SPACE_CELL))
        .rounded(px(qol_theme::RADIUS_CONTROL))
        .bg(rgba(pane.well.packed()))
        .map(|field| kit.ringed(field, pane, qol_theme::RADIUS_CONTROL))
        .text(TextStyle::Code)
        .text_color(rgb(pane.ink))
        .child(text)
        .when_some(handlers.on_caret, |field, on_caret| {
            field
                .cursor_text()
                .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                    let Some(bounds) = text_bounds.get() else {
                        return;
                    };
                    cx.stop_propagation();
                    let x = f32::from(event.position.x - bounds.origin.x);
                    let index = shown
                        .caret_at(x, |prefix| shaped_width(window, prefix, mono.clone(), size));
                    on_caret(index, window, cx);
                })
        });
    div()
        .relative()
        .flex_none()
        .w(px(width))
        .child(field)
        .when_some(
            suggestion_menu(edit, width, handlers.on_suggestion, scroll.read(cx), kit),
            |slot, menu| {
                slot.child(
                    div()
                        .absolute()
                        .left_0()
                        .top(px(qol_theme::HEIGHT_CONTROL + qol_theme::SPACE_TIGHT))
                        .child(deferred(anchored().child(menu))),
                )
            },
        )
        .into_any_element()
}

fn suggestion_menu(
    edit: &PathEdit,
    width: f32,
    on_suggestion: Option<CrumbClick>,
    scroll: &SuggestionScroll,
    kit: Kit,
) -> Option<Div> {
    if edit.suggestions().is_empty() {
        return None;
    }
    let generation = Some(edit.generation());
    if scroll.generation.replace(generation) != generation {
        scroll.scroll.rewind();
    }
    let selected = edit.selected();
    scroll
        .scroll
        .follow(selected, None, px(OVERFLOW_FADE_HEIGHT));
    let rows = edit
        .suggestions()
        .iter()
        .enumerate()
        .map(|(index, name)| {
            menu_row(
                ("suggestion", index).into(),
                name,
                index,
                selected == Some(index),
                on_suggestion.clone(),
                kit,
            )
        })
        .collect();
    Some(scroll.scroll.scroller(
        "crumb-suggestions",
        kit.menu(width),
        menu_list(),
        rows,
        kit.grounds.menu,
    ))
}

fn menu_row(
    id: ElementId,
    name: &str,
    index: usize,
    selected: bool,
    on_click: Option<CrumbClick>,
    kit: Kit,
) -> AnyElement {
    let row = kit.menu_row(id, name.to_owned(), None, selected);
    match on_click {
        Some(on_click) => row
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                on_click(index, window, cx);
            })
            .into_any_element(),
        None => row.into_any_element(),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use gpui::prelude::*;
    use gpui::{div, point, px, Context, Modifiers, TestAppContext, Window};
    use qol_theme::{TextStyle, ThemeMode, LIGHT_SYSTEM};

    use super::{fold, CrumbTrail};
    use crate::kit::Kit;
    use crate::text::laid_out_width;

    struct OpenFolds {
        fit: f32,
        closed: Rc<Cell<bool>>,
    }

    impl Render for OpenFolds {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let closed = self.closed.clone();
            div().child(
                CrumbTrail::new(
                    "trail",
                    ["home", "qol", "deep", "leaf"],
                    Kit::new(ThemeMode::Light, LIGHT_SYSTEM),
                )
                .fit(self.fit)
                .on_crumb(|_, _, _| {})
                .folds(true, move |open, _, _| closed.set(!open)),
            )
        }
    }

    #[gpui::test]
    fn an_open_fold_menu_closes_once_nothing_is_folded(cx: &mut TestAppContext) {
        for (fit, closes) in [(0.0, false), (f32::MAX, true)] {
            let closed = Rc::new(Cell::new(false));
            let seen = closed.clone();
            cx.add_window_view(|_, _| OpenFolds { fit, closed: seen });
            assert_eq!(closed.get(), closes, "fit {fit}");
        }
    }

    struct Band {
        live: usize,
        picked: Rc<Cell<Option<usize>>>,
    }

    impl Render for Band {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let picked = self.picked.clone();
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .w(px(600.0))
                .child(
                    CrumbTrail::new("trail", LABELS, Kit::new(ThemeMode::Light, LIGHT_SYSTEM))
                        .live_until(self.live)
                        .on_crumb(move |index, _, _| picked.set(Some(index))),
                )
        }
    }

    const LABELS: [&str; 2] = ["qol settings", "notifications"];

    #[gpui::test]
    fn the_last_crumb_keeps_its_whole_word_and_takes_a_click_only_while_live(
        cx: &mut TestAppContext,
    ) {
        for (live, expected) in [(2, Some(1)), (1, None)] {
            assert_eq!(click_last_crumb(live, cx), expected, "live until {live}");
        }
    }

    fn click_last_crumb(live: usize, cx: &mut TestAppContext) -> Option<usize> {
        let picked = Rc::new(Cell::new(None));
        let seen = picked.clone();
        let (_, cx) = cx.add_window_view(|_, _| Band { live, picked: seen });
        let width = cx.update(|window, _| {
            LABELS
                .iter()
                .map(|label| laid_out_width(window, label, TextStyle::Heading))
                .sum::<f32>()
        });
        cx.simulate_click(point(px(width), px(10.0)), Modifiers::none());
        picked.get()
    }

    #[test]
    fn a_trail_that_fits_folds_nothing() {
        assert_eq!(fold(&[50.0, 50.0, 50.0], 10.0, 10.0, 170.0), 0..0);
        assert_eq!(fold(&[500.0, 500.0], 10.0, 10.0, 100.0), 0..0);
    }

    #[test]
    fn an_overflowing_trail_folds_the_crumbs_after_the_first_until_the_rest_fit() {
        let widths = [40.0; 10];
        assert_eq!(fold(&widths, 10.0, 10.0, 200.0), 1..8);
        assert_eq!(fold(&widths, 10.0, 10.0, 0.0), 1..9);
    }
}
