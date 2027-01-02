use crate::word::{HintLabel, Word};
use qol_config::pages::{Control, Enter, Go, Page, Pages, Row};

use crate::list_keys::ListStep;
use crate::scroll_list::SelectionScroll;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Item {
    Header(usize),
    Row(usize, usize),
}

pub(super) fn items(page: &Page) -> Vec<Item> {
    let mut items = Vec::new();
    for (group, rows) in page.groups.iter().enumerate() {
        items.push(Item::Header(group));
        items.extend((0..rows.rows.len()).map(|row| Item::Row(group, row)));
    }
    items
}

pub(super) fn row_at<'a>(page: &'a Page, items: &[Item], index: usize) -> Option<&'a Row> {
    match items.get(index)? {
        Item::Row(group, row) => page.groups.get(*group)?.rows.get(*row),
        Item::Header(_) => None,
    }
}

pub(super) fn selectable(page: &Page, items: &[Item]) -> Vec<usize> {
    (0..items.len())
        .filter(|index| row_at(page, items, *index).is_some())
        .collect()
}

pub(super) fn header_of(items: &[Item], index: usize) -> Option<usize> {
    items
        .get(..=index)?
        .iter()
        .rposition(|item| matches!(item, Item::Header(_)))
}

pub(super) fn resolve(page: &Page, wanted: &[&str], previous: usize) -> Option<usize> {
    let items = items(page);
    let selectable = selectable(page, &items);
    for id in wanted {
        let found = selectable
            .iter()
            .copied()
            .find(|index| row_at(page, &items, *index).is_some_and(|row| row.id == *id));
        if found.is_some() {
            return found;
        }
    }
    let acting: Vec<usize> = selectable
        .iter()
        .copied()
        .filter(|index| row_at(page, &items, *index).is_some_and(Row::acts))
        .collect();
    let candidates = if acting.is_empty() {
        &selectable
    } else {
        &acting
    };
    candidates
        .iter()
        .copied()
        .find(|index| *index >= previous)
        .or_else(|| candidates.last().copied())
}

pub(super) fn settle(page: &Page, place: &Place) -> Option<usize> {
    let wanted: Vec<&str> = [place.selected.as_deref(), page.focus.as_deref()]
        .into_iter()
        .flatten()
        .collect();
    resolve(page, &wanted, place.index)
}

pub(super) fn step(page: &Page, place: &Place, step: ListStep) -> Option<usize> {
    let rows = selectable(page, &items(page));
    step.walk(&rows, place.index, place.scroll.page(rows.len()))
}

pub(super) fn moves(page: &Page, current: usize) -> bool {
    selectable(page, &items(page))
        .iter()
        .any(|index| *index != current)
}

pub(super) fn enter_verb(row: &Row) -> Option<HintLabel> {
    match (&row.control, &row.enter) {
        (_, None) => None,
        (Some(Control::Toggle(_)), _) => Some(Word::FLIP.into()),
        (Some(Control::Button(label)), _) => Some(HintLabel::from_plugin(label)),
        (Some(Control::Destroy { verb, .. }), _) => Some(HintLabel::from_plugin(verb)),
        (_, Some(Enter::Press)) if row.opens => Some(Word::OPEN.into()),
        (_, Some(Enter::Open(_) | Enter::Replace(_))) => Some(Word::OPEN.into()),
        (_, Some(Enter::Back)) => Some(Word::BACK.into()),
        (_, Some(Enter::Press)) => Some(Word::CHOOSE.into()),
    }
}

pub(super) fn enter_label(row: &Row, asking: bool, waits: bool) -> Option<HintLabel> {
    let verb = enter_verb(row)?;
    match &row.control {
        Some(Control::Destroy { ask, .. }) if asking => {
            (!waits).then(|| HintLabel::from_plugin(ask))
        }
        Some(Control::Destroy { .. }) => Some(verb),
        Some(
            Control::Toggle(_)
            | Control::Button(_)
            | Control::Check
            | Control::Feature { .. }
            | Control::Qr(_),
        )
        | None => (!waits).then_some(verb),
    }
}

/// Whether enter on this row opens a page, so the row ends in the open part.
pub(super) fn opens(row: &Row) -> bool {
    enter_verb(row) == Some(Word::OPEN.into())
}

#[derive(Clone, Debug)]
pub(super) struct Place {
    pub(super) page: String,
    pub(super) selected: Option<String>,
    pub(super) index: usize,
    pub(super) mark: Option<f32>,
    pub(super) scroll: SelectionScroll,
}

impl Place {
    pub(super) fn new(page: impl Into<String>) -> Self {
        Self {
            page: page.into(),
            selected: None,
            index: 0,
            mark: None,
            scroll: SelectionScroll::new(),
        }
    }
}

#[derive(Debug)]
pub(super) enum Moved {
    Pushed,
    Popped(Vec<Place>),
    Stayed,
}

pub(super) fn go(stack: &mut Vec<Place>, go: &Go, mark: Option<f32>) -> Moved {
    match go {
        Go::Back => pop_to(stack, stack.len().saturating_sub(2)),
        Go::Root => pop_to(stack, 0),
        Go::Open(page) => push(stack, page, mark),
        Go::Replace(page) => {
            if stack.len() > 1 {
                stack.pop();
            }
            push(stack, page, mark)
        }
    }
}

fn push(stack: &mut Vec<Place>, page: &str, mark: Option<f32>) -> Moved {
    if let Some(top) = stack.last_mut() {
        top.mark = mark;
    }
    stack.push(Place::new(page));
    Moved::Pushed
}

pub(super) fn pop_to(stack: &mut Vec<Place>, level: usize) -> Moved {
    if level + 1 >= stack.len() {
        return Moved::Stayed;
    }
    Moved::Popped(stack.split_off(level + 1))
}

pub(super) fn reconcile(stack: &mut Vec<Place>, pages: &Pages) -> bool {
    match stack.first_mut() {
        Some(root) => root.page.clone_from(&pages.root),
        None => stack.push(Place::new(pages.root.clone())),
    }
    let keep = stack
        .iter()
        .position(|place| pages.page(&place.page).is_none())
        .unwrap_or(stack.len())
        .max(1);
    let trimmed = keep < stack.len();
    stack.truncate(keep);
    if trimmed {
        if let Some(top) = stack.last_mut() {
            top.selected = None;
        }
    }
    trimmed
}

pub(super) fn land(stack: &mut Vec<Place>, pages: &Pages) -> bool {
    let Some(target) = pages.landing.last() else {
        return false;
    };
    if stack.iter().any(|place| &place.page == target) {
        return false;
    }
    stack.truncate(1);
    let way = pages.landing.iter().filter(|id| pages.page(id).is_some());
    stack.extend(way.map(Place::new));
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use qol_config::pages::Group;

    fn page() -> Page {
        Page::new("restart")
            .group(
                Group::new("restart", "1 update finishes.")
                    .row(Row::new("time", "Time").value("01:30").open("time"))
                    .row(Row::new("tonight", "Restart tonight").toggle(false)),
            )
            .group(
                Group::new("what finishes", "installed, waiting.")
                    .row(Row::new("kernel", "Linux kernel 6.8.0-147"))
                    .row(Row::new("now", "Restart now").button("restart…").press()),
            )
    }

    #[test]
    fn items_flatten_headers_before_their_rows() {
        assert_eq!(
            items(&page()),
            [
                Item::Header(0),
                Item::Row(0, 0),
                Item::Row(0, 1),
                Item::Header(1),
                Item::Row(1, 0),
                Item::Row(1, 1),
            ]
        );
        assert_eq!(selectable(&page(), &items(&page())), [1, 2, 4, 5]);
        assert_eq!(header_of(&items(&page()), 5), Some(3));
        assert_eq!(header_of(&items(&page()), 2), Some(0));
    }

    #[test]
    fn selection_follows_the_row_id_then_the_old_place() {
        assert_eq!(resolve(&page(), &["now"], 0), Some(5));
        assert_eq!(resolve(&page(), &["gone"], 3), Some(5));
        assert_eq!(resolve(&page(), &["kernel"], 0), Some(4));
        assert_eq!(resolve(&page(), &["gone"], 9), Some(5));
        assert_eq!(resolve(&page(), &["gone", "tonight"], 9), Some(2));
        assert_eq!(resolve(&page(), &[], 0), Some(1));
        assert_eq!(resolve(&Page::new("empty"), &[], 0), None);
    }

    #[test]
    fn a_page_without_focus_opens_on_a_row_that_acts_before_one_that_only_shows() {
        let notes = Page::new("ask").group(
            Group::new("ask", "the computer restarts.")
                .row(Row::new("in-use", "Speakers stop playing"))
                .row(Row::new("cancel", "Cancel").back())
                .row(Row::new("go", "Restart now").button("restart").press()),
        );
        assert_eq!(resolve(&notes, &[], 0), Some(2));
        let only = Page::new("about").group(
            Group::new("this computer", "on this network.")
                .row(Row::new("hostname", "Hostname").value("desk"))
                .row(Row::new("ip", "IP address").value("10.0.0.2")),
        );
        assert_eq!(resolve(&only, &[], 0), Some(1));
        assert_eq!(resolve(&only, &[], 9), Some(2));
    }

    #[test]
    fn a_new_place_opens_on_the_page_focus_and_then_keeps_its_own() {
        let page = page().focus("now");
        let mut place = Place::new("restart");
        assert_eq!(settle(&page, &place), Some(5));
        place.selected = Some("tonight".into());
        assert_eq!(settle(&page, &place), Some(2));
        assert_eq!(
            settle(&page.clone().focus("gone"), &Place::new("restart")),
            Some(1)
        );
        place.selected = Some("removed".into());
        place.index = 1;
        assert_eq!(settle(&page, &place), Some(5));
    }

    #[test]
    fn steps_skip_headers_and_stop_at_the_ends() {
        for (from, key, to) in [
            (2, ListStep::Down, 4),
            (4, ListStep::Down, 5),
            (5, ListStep::Up, 4),
            (5, ListStep::Down, 5),
            (1, ListStep::Up, 1),
            (1, ListStep::Last, 5),
            (5, ListStep::First, 1),
        ] {
            let mut place = Place::new("restart");
            place.index = from;
            assert_eq!(step(&page(), &place, key), Some(to), "{key:?} from {from}");
        }
    }

    #[test]
    fn enter_verbs_name_what_enter_does() {
        let rows: Vec<Row> = page().rows().cloned().collect();
        let verbs: Vec<Option<HintLabel>> = rows.iter().map(enter_verb).collect();
        assert_eq!(
            verbs,
            [
                Some(Word::OPEN.into()),
                Some(Word::FLIP.into()),
                None,
                Some(Word::RESTART.into()),
            ]
        );
        assert_eq!(
            enter_verb(&Row::new("cancel", "Cancel").back()),
            Some(Word::BACK.into())
        );
        assert_eq!(
            enter_verb(&Row::new("c", "02:00").check(true).press()),
            Some(Word::CHOOSE.into())
        );
        let pair = Row::new("pair", "Pair a phone").press_open();
        assert_eq!(enter_verb(&pair), Some(Word::OPEN.into()));
        assert!(opens(&pair));
        let remove = Row::new("remove", "Remove this phone").destroy("remove", "remove Pixel 8");
        assert_eq!(enter_verb(&remove), Some(Word::REMOVE.into()));
        assert!(!opens(&remove));
        let server = Row::new("server", "PointZerver").feature(true, "1 phone", "pointzerver");
        assert_eq!(enter_verb(&server), Some(Word::OPEN.into()));
        assert_eq!(
            enter_verb(&Row::new("app", "Get the phone app").qr("https://example.com")),
            None
        );
    }

    #[test]
    fn a_row_that_waits_names_nothing_but_a_removal_still_asks_first() {
        let restart = Row::new("now", "Restart now").button("restart…").press();
        assert_eq!(
            enter_label(&restart, false, false),
            Some(Word::RESTART.into())
        );
        assert_eq!(enter_label(&restart, false, true), None);
        let remove = Row::new("remove", "Remove this phone").destroy("remove", "remove Pixel 8");
        assert_eq!(enter_label(&remove, false, true), Some(Word::REMOVE.into()));
        assert_eq!(
            enter_label(&remove, true, false),
            Some(HintLabel::from_plugin("remove Pixel 8"))
        );
        assert_eq!(enter_label(&remove, true, true), None);
    }

    fn stack(pages: &[&str]) -> Vec<Place> {
        pages.iter().map(|page| Place::new(*page)).collect()
    }

    fn names(stack: &[Place]) -> Vec<&str> {
        stack.iter().map(|place| place.page.as_str()).collect()
    }

    #[test]
    fn go_moves_the_stack_like_the_reply_says() {
        let mut places = stack(&["main", "restart"]);
        assert!(matches!(
            go(&mut places, &Go::Open("time".into()), Some(80.0)),
            Moved::Pushed
        ));
        assert_eq!(names(&places), ["main", "restart", "time"]);
        assert_eq!(places[1].mark, Some(80.0));

        assert!(
            matches!(go(&mut places, &Go::Back, None), Moved::Popped(gone) if names(&gone) == ["time"])
        );
        assert_eq!(names(&places), ["main", "restart"]);

        go(&mut places, &Go::Replace("ask".into()), None);
        assert_eq!(names(&places), ["main", "ask"]);

        assert!(matches!(go(&mut places, &Go::Root, None), Moved::Popped(_)));
        assert_eq!(names(&places), ["main"]);
        assert!(matches!(go(&mut places, &Go::Back, None), Moved::Stayed));
        assert_eq!(names(&places), ["main"]);
    }

    #[test]
    fn landing_opens_the_way_to_the_page_once() {
        let mut pages = Pages::new("main").landing(["waiting", "code"]);
        for id in ["main", "waiting", "code", "app"] {
            pages.insert(id, Page::new(id));
        }
        for before in [&["main"][..], &["main", "app"]] {
            let mut places = stack(before);
            assert!(land(&mut places, &pages));
            assert_eq!(names(&places), ["main", "waiting", "code"]);
            assert!(!land(&mut places, &pages));
        }
        let mut quiet = stack(&["main", "app"]);
        assert!(!land(&mut quiet, &pages.landing([""; 0])));
        assert_eq!(names(&quiet), ["main", "app"]);
    }

    #[test]
    fn reconcile_drops_pages_that_vanished_and_keeps_the_root() {
        let mut pages = Pages::new("main");
        pages.insert("main", Page::new("Update Manager"));
        pages.insert("waiting", Page::new("waiting"));
        let mut places = stack(&["main", "waiting", "update:urllib3", "install:urllib3"]);
        assert!(reconcile(&mut places, &pages));
        assert_eq!(names(&places), ["main", "waiting"]);
        assert!(!reconcile(&mut places, &pages));

        let mut empty = Vec::new();
        reconcile(&mut empty, &pages);
        assert_eq!(names(&empty), ["main"]);

        let mut exposed = stack(&["main", "waiting", "gone"]);
        exposed[1].selected = Some("old".into());
        assert!(reconcile(&mut exposed, &pages));
        assert_eq!(exposed[1].selected, None);
        let mut kept = stack(&["main", "waiting"]);
        kept[1].selected = Some("old".into());
        assert!(!reconcile(&mut kept, &pages));
        assert_eq!(kept[1].selected.as_deref(), Some("old"));

        let mut lost = stack(&["main", "waiting"]);
        assert!(reconcile(&mut lost, &Pages::new("main")));
        assert_eq!(names(&lost), ["main"]);
    }
}
