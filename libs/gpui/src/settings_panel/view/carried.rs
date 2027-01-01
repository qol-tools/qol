use std::cell::Cell;
use std::collections::HashSet;
use std::rc::Rc;

use gpui::Context;

use super::super::devices::DevicePane;
use super::super::rows::{page_sections_for, Row, RowControl, RowSection};
use super::super::CustomPanelView;
use super::choose_card::ChooseOrigin;
use super::subpages::PendingToggle;
use super::{ActiveControl, Level, LevelHeader, ParentLink, SettingsPanelView};
use crate::scroll_list::SelectionScroll;
use crate::text_edit::TextField;

#[derive(Default)]
pub(in crate::settings_panel) struct Carried {
    pub(super) link: Option<ParentLink>,
    pub(super) views: Vec<(String, CustomPanelView)>,
    pub(super) place: Option<Place>,
}

pub(super) struct Place {
    source_menu: bool,
    rail_kept: bool,
    rail_scroll: SelectionScroll,
    page: Option<String>,
    source_ids: Vec<String>,
    stack: Vec<Level>,
    baselines: Vec<Option<serde_json::Value>>,
    devices: Vec<Option<DevicePane>>,
    card_marks: Vec<Option<f32>>,
    filter: TextField,
    filter_open: bool,
    save_error: Option<String>,
    attention: HashSet<String>,
    pending_toggle: Option<PendingToggle>,
}

struct Layout<'a> {
    sources: &'a [String],
    rows: &'a [Row],
    sections: &'a [RowSection],
}

#[derive(Default)]
struct Moves {
    rows: Vec<Option<usize>>,
    sources: Vec<Option<usize>>,
    sections: Vec<Option<usize>>,
}

impl Moves {
    fn between(old: Layout<'_>, new: Layout<'_>) -> Self {
        let rows = old
            .rows
            .iter()
            .map(|row| {
                let plugin = old.sources.get(row.source)?;
                new.rows.iter().position(|fresh| {
                    fresh.id == row.id && new.sources.get(fresh.source) == Some(plugin)
                })
            })
            .collect();
        let sources = old
            .sources
            .iter()
            .map(|plugin| new.sources.iter().position(|fresh| fresh == plugin))
            .collect();
        let mut moves = Self {
            rows,
            sources,
            sections: Vec::new(),
        };
        moves.sections = old
            .sections
            .iter()
            .map(|section| {
                let row = section.rows.iter().find_map(|row| moves.row(*row))?;
                new.sections
                    .iter()
                    .position(|fresh| fresh.rows.contains(&row))
            })
            .collect();
        moves
    }

    fn row(&self, old: usize) -> Option<usize> {
        self.rows.get(old).copied().flatten()
    }

    fn source(&self, old: usize) -> Option<usize> {
        self.sources.get(old).copied().flatten()
    }

    fn section(&self, old: usize) -> Option<usize> {
        self.sections.get(old).copied().flatten()
    }
}

impl SettingsPanelView {
    pub(in crate::settings_panel) fn hand_over(&mut self, cx: &mut Context<Self>) -> Carried {
        let pending_toggle = self.pending_toggle.take();
        self.window_left(cx);
        while self.closing {
            self.closing = false;
            self.finish_pop(cx);
        }
        self.pause_runtime_poll();
        self.close_wheel_popup(cx);
        let baselines = if self.stack.len() > 1 {
            (0..self.sources.len())
                .map(|index| self.saved_baseline(index))
                .collect()
        } else {
            Vec::new()
        };
        let page = self.selected_source_id().map(str::to_string);
        let source_ids = self.source_ids();
        let devices = self
            .sources
            .iter_mut()
            .map(|source| source.devices.take())
            .collect();
        let views = self
            .panel
            .sources
            .iter()
            .zip(std::mem::take(&mut self.custom_views))
            .filter_map(|(source, view)| view.map(|view| (source.plugin_id.clone(), view)))
            .collect();
        let stack = std::mem::replace(&mut self.stack, vec![Level::root(Vec::new(), Vec::new())]);
        Carried {
            link: Some(Rc::clone(&self.parent_link)),
            views,
            place: Some(Place {
                source_menu: self.source_menu,
                rail_kept: self.rail_kept,
                rail_scroll: std::mem::take(&mut self.rail_scroll),
                page,
                source_ids,
                stack,
                baselines,
                devices,
                card_marks: std::mem::take(&mut self.card_marks),
                filter: std::mem::take(&mut self.filter),
                filter_open: self.filter_open,
                save_error: self.save_error.take(),
                attention: std::mem::take(&mut self.attention),
                pending_toggle,
            }),
        }
    }

    pub(super) fn return_to(&mut self, place: Place) {
        self.source_menu = place.source_menu;
        self.rail_kept = place.rail_kept;
        self.rail_scroll = place.rail_scroll;
        self.attention = place.attention;
        self.save_error = place.save_error;
        if place.page.as_deref() != self.selected_source_id() {
            self.source_menu = true;
            return;
        }
        self.filter = place.filter;
        self.filter_open = place.filter_open;
        let mut old_stack = place.stack.into_iter();
        let Some(old_root) = old_stack.next() else {
            return;
        };
        let source_ids = self.source_ids();
        let moves = Moves::between(
            Layout {
                sources: &place.source_ids,
                rows: &old_root.rows,
                sections: &old_root.sections,
            },
            Layout {
                sources: &source_ids,
                rows: &self.root().rows,
                sections: &self.root().sections,
            },
        );
        self.return_devices(place.devices, &moves);
        let changed: HashSet<usize> = place
            .baselines
            .iter()
            .enumerate()
            .filter_map(|(old, baseline)| {
                let new = moves.source(old)?;
                (*baseline != self.saved_baseline(new)).then_some(new)
            })
            .collect();
        let Some(mut root) = self.stack.pop() else {
            return;
        };
        carry_root(&mut root, old_root, &moves);
        self.stack = carry_cards(root, old_stack.collect(), &moves, &changed);
        self.card_marks = place.card_marks;
        self.card_marks.truncate(self.stack.len() - 1);
        self.pending_toggle = place.pending_toggle.and_then(|mut toggle| {
            toggle.row_index = moves.row(toggle.row_index)?;
            Some(toggle)
        });
    }

    fn return_devices(&mut self, panes: Vec<Option<DevicePane>>, moves: &Moves) {
        for (old, pane) in panes.into_iter().enumerate() {
            let Some(mut pane) = pane else {
                continue;
            };
            let Some(new) = moves.source(old) else {
                continue;
            };
            let Some(source) = self.sources.get_mut(new) else {
                continue;
            };
            if source.devices.as_ref().map(|fresh| &fresh.query) != Some(&pane.query) {
                continue;
            }
            let answered = (self.applied_query_payloads.source == Some(new))
                .then(|| self.applied_query_payloads.payloads.get(&pane.query))
                .flatten();
            if let Some(Ok(value)) = answered {
                pane.answer(value);
            }
            source.devices = Some(pane);
        }
    }

    fn source_ids(&self) -> Vec<String> {
        self.sources
            .iter()
            .map(|source| source.plugin_id.clone())
            .collect()
    }
}

fn carry_root(fresh: &mut Level, mut old: Level, moves: &Moves) {
    if let Some(selected) = moves.row(old.selected) {
        fresh.selected = selected;
        fresh.active_control = typed_edit(old.active_control.take());
    }
    fresh.active_section = old
        .active_section
        .and_then(|section| moves.section(section));
    if let Some(section) = moves.section(old.selected_section) {
        fresh.selected_section = section;
    }
    for (index, row) in old.rows.into_iter().enumerate() {
        let RowControl::List { list, .. } = row.control else {
            continue;
        };
        let Some(RowControl::List {
            list: fresh_list, ..
        }) = moves
            .row(index)
            .and_then(|new| fresh.rows.get_mut(new))
            .map(|row| &mut row.control)
        else {
            continue;
        };
        *fresh_list = list;
    }
    fresh.body_scroll = old.body_scroll;
}

fn carry_cards(
    root: Level,
    cards: Vec<Level>,
    moves: &Moves,
    changed: &HashSet<usize>,
) -> Vec<Level> {
    let mut stack = vec![root];
    for card in cards {
        let on_root_rows = matches!(
            stack.last().map(|level| &level.header),
            Some(LevelHeader::Root | LevelHeader::Page(_))
        );
        let carried = if card.is_page() {
            carry_page(card, &stack[0], moves)
        } else {
            carry_card(card, &stack[0].rows, on_root_rows, moves, changed)
        };
        let Some(carried) = carried else {
            break;
        };
        stack.push(carried);
    }
    stack
}

fn carry_page(mut page: Level, root: &Level, moves: &Moves) -> Option<Level> {
    let origin = moves.row(page.origin_row?)?;
    let row = root.rows.get(origin)?;
    let sections = page_sections_for(&root.sections, row.source, &row.id);
    let first = sections
        .iter()
        .find_map(|section| section.rows.first().copied())?;
    let last = sections.len() - 1;
    page.selected = moves.row(page.selected).unwrap_or(first);
    page.active_section = page.active_section.map(|section| section.min(last));
    page.selected_section = page.selected_section.min(last);
    page.row_bounds = (0..root.rows.len())
        .map(|_| Rc::new(Cell::new(None)))
        .collect();
    page.origin_row = Some(origin);
    page.sections = sections;
    Some(page)
}

fn carry_card(
    mut card: Level,
    root: &[Row],
    on_root_rows: bool,
    moves: &Moves,
    changed: &HashSet<usize>,
) -> Option<Level> {
    if card.display_layout.is_some() {
        return None;
    }
    let origin_is_card_local = card.choose.is_some() && !on_root_rows;
    if let (false, Some(old)) = (origin_is_card_local, card.origin_row) {
        let new = moves.row(old)?;
        if changed.contains(&root.get(new)?.source) {
            return None;
        }
        card.origin_row = Some(new);
        if let Some(ChooseOrigin::Row(row)) = card.choose.as_mut().map(|choose| &mut choose.origin)
        {
            *row = new;
        }
    }
    if let Some(item) = card.list_item.as_mut() {
        item.origin_row = moves.row(item.origin_row)?;
    }
    for row in &mut card.rows {
        row.source = moves.source(row.source)?;
    }
    for section in &mut card.sections {
        section.source = moves.source(section.source)?;
    }
    card.active_control = typed_edit(card.active_control.take());
    Some(card)
}

fn typed_edit(control: Option<ActiveControl>) -> Option<ActiveControl> {
    control.filter(|control| matches!(control, ActiveControl::Edit(..)))
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::rc::Rc;

    use gpui::AppContext as _;

    use super::super::choose_card::{ChooseOrigin, ChooseState};
    use super::super::tests::{level, rows, source_section};
    use super::super::{ActiveControl, Level, LevelHeader, SettingsPanelState, SettingsPanelView};
    use super::{carry_cards, carry_root, Layout, Moves, Row, RowSection};
    use crate::settings_panel::number_slider::NumberEdit;
    use crate::settings_panel::{
        CustomPanelNotifier, SettingsDestination, SettingsPanel, SettingsRuntime, SourceState,
    };
    use crate::surface::SurfaceDismisser;
    use crate::text_edit::TextField;

    type Move = (&'static [&'static str], [Option<usize>; 2], Option<usize>);

    fn named(source: usize, id: &str) -> Row {
        let mut row = rows(&[false]).remove(0);
        row.id = id.into();
        row.source = source;
        row
    }

    fn page(plugins: &[&str]) -> (Vec<String>, Vec<Row>, Vec<RowSection>) {
        let ids = plugins.iter().map(|plugin| plugin.to_string()).collect();
        let rows = (0..plugins.len())
            .flat_map(|source| [named(source, "one"), named(source, "two")])
            .collect();
        let sections = plugins
            .iter()
            .enumerate()
            .map(|(source, plugin)| {
                source_section(plugin, source, vec![source * 2, source * 2 + 1])
            })
            .collect();
        (ids, rows, sections)
    }

    fn moves(before: &[&str], after: &[&str]) -> Moves {
        let (old_ids, old_rows, old_sections) = page(before);
        let (new_ids, new_rows, new_sections) = page(after);
        Moves::between(
            Layout {
                sources: &old_ids,
                rows: &old_rows,
                sections: &old_sections,
            },
            Layout {
                sources: &new_ids,
                rows: &new_rows,
                sections: &new_sections,
            },
        )
    }

    fn root(plugins: &[&str]) -> Level {
        let (_, rows, sections) = page(plugins);
        Level::root(rows, sections)
    }

    fn card(origin_row: usize, source: usize) -> Level {
        let mut card = level(0);
        card.header = LevelHeader::Card(SettingsDestination::from_static("Card"));
        card.origin_row = Some(origin_row);
        card.rows = vec![named(source, "item")];
        card.sections = vec![source_section("Card", source, vec![0])];
        card
    }

    fn choose_card(origin_row: usize) -> Level {
        let mut choose = card(origin_row, 0);
        choose.choose = Some(ChooseState {
            origin: ChooseOrigin::Row(origin_row),
            highlighted: None,
        });
        choose
    }

    fn chosen_row(level: &Level) -> Option<usize> {
        match level.choose.as_ref()?.origin {
            ChooseOrigin::Row(row) => Some(row),
            ChooseOrigin::DisplayModes => None,
        }
    }

    #[test]
    fn rows_follow_their_plugin_when_the_list_changes() {
        let cases: [Move; 4] = [
            (&["beta"], [Some(0), Some(1)], Some(0)),
            (&["alpha", "beta"], [Some(2), Some(3)], Some(1)),
            (&["beta", "gamma"], [Some(0), Some(1)], Some(0)),
            (&["alpha"], [None, None], None),
        ];
        for (after, expected_rows, expected_section) in cases {
            let moves = moves(&["beta"], after);
            assert_eq!([moves.row(0), moves.row(1)], expected_rows, "{after:?}");
            assert_eq!(moves.section(0), expected_section, "{after:?}");
        }
    }

    #[test]
    fn the_selection_and_a_half_typed_number_follow_their_row() {
        let mut old = root(&["beta"]);
        old.selected = 1;
        old.active_section = Some(0);
        old.active_control = Some(ActiveControl::Edit(NumberEdit::begin(45.0)));
        let mut fresh = root(&["alpha", "beta"]);

        carry_root(&mut fresh, old, &moves(&["beta"], &["alpha", "beta"]));

        assert_eq!(fresh.selected, 3);
        assert_eq!(fresh.active_section, Some(1));
        assert!(matches!(
            fresh.active_control,
            Some(ActiveControl::Edit(..))
        ));
    }

    #[test]
    fn open_cards_stay_open_on_the_row_that_opened_them() {
        let moves = moves(&["beta"], &["alpha", "beta"]);
        let mut open = card(1, 0);
        open.selected = 2;
        let stack = carry_cards(
            root(&["alpha", "beta"]),
            vec![open, choose_card(0)],
            &moves,
            &HashSet::new(),
        );
        assert_eq!(stack.len(), 3);
        assert_eq!(stack[1].origin_row, Some(3));
        assert_eq!(stack[1].selected, 2);
        assert_eq!(stack[1].rows[0].source, 1);
        assert_eq!(stack[1].sections[0].source, 1);
        assert_eq!(stack[2].origin_row, Some(0), "local to the card below");
        assert_eq!(chosen_row(&stack[2]), Some(0), "local to the card below");

        let stack = carry_cards(
            root(&["alpha", "beta"]),
            vec![choose_card(1)],
            &moves,
            &HashSet::new(),
        );
        assert_eq!(stack[1].origin_row, Some(3));
        assert_eq!(chosen_row(&stack[1]), Some(3));
    }

    #[test]
    fn a_card_closes_when_its_plugin_is_gone_or_its_values_changed() {
        let cases: [(&[&str], HashSet<usize>, usize); 3] = [
            (&["alpha", "beta"], HashSet::new(), 2),
            (&["alpha", "beta"], HashSet::from([1]), 1),
            (&["alpha"], HashSet::new(), 1),
        ];
        for (after, changed, depth) in cases {
            let stack = carry_cards(
                root(after),
                vec![card(1, 0)],
                &moves(&["beta"], after),
                &changed,
            );
            assert_eq!(stack.len(), depth, "{after:?} {changed:?}");
        }
    }

    fn panel(plugins: &[&str], focus: &str) -> SettingsPanel {
        let single = |plugin: &str| {
            SettingsPanel::single(plugin.to_string(), String::new(), plugin.to_string())
        };
        let mut panel = single(focus);
        panel.sources = plugins
            .iter()
            .flat_map(|plugin| single(plugin).sources)
            .collect();
        panel.focus = Some(focus.to_string());
        panel
    }

    fn state(plugins: &[&str]) -> SettingsPanelState {
        let (ids, rows, sections) = page(plugins);
        let sources = ids
            .into_iter()
            .map(|plugin_id| SourceState {
                plugin_id,
                values: serde_json::json!({}),
                path: None,
                runtime: SettingsRuntime::empty(),
                daemon_port: None,
                copy: Default::default(),
                pages: None,
                devices: None,
            })
            .collect();
        SettingsPanelState {
            rows,
            sections,
            sources,
            query_states: Default::default(),
            opening_answers: Default::default(),
            height_cap: 800.0,
            screen_aspect: 1.6,
            min_size: gpui::size(gpui::px(400.0), gpui::px(300.0)),
            width_room: 1200.0,
        }
    }

    fn quiet() -> CustomPanelNotifier {
        Rc::new(|_, _, _| {})
    }

    #[gpui::test]
    fn a_rebuild_leaves_the_open_page_where_it_was(cx: &mut gpui::TestAppContext) {
        let open = cx.new(|cx| {
            SettingsPanelView::new(
                panel(&["beta", "gamma"], "beta"),
                state(&["beta", "gamma"]),
                SurfaceDismisser::detached(),
                Vec::new(),
                quiet(),
                cx,
            )
        });
        let carried = open.update(cx, |view, cx| {
            view.level_mut().selected = 1;
            view.filter = TextField::with_text("label");
            view.filter_open = true;
            view.hand_over(cx)
        });
        let rebuilt = cx.new(|cx| {
            SettingsPanelView::new_carrying(
                panel(&["alpha", "beta", "gamma"], "beta"),
                state(&["alpha", "beta", "gamma"]),
                SurfaceDismisser::detached(),
                Vec::new(),
                quiet(),
                carried,
                cx,
            )
        });

        rebuilt.update(cx, |view, _| {
            assert_eq!(view.rail_transition.step, 0, "the page slid in again");
            assert!(!view.source_menu);
            assert_eq!(view.level().selected, 3);
            assert_eq!(view.level().active_section, Some(1));
            assert_eq!(view.filter.text(), "label");
            assert!(view.filter_open);
        });
    }
}
