use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    px, Entity, Focusable, Modifiers, RenderImage, SharedString, TestAppContext, VisualTestContext,
};

use super::{GridEvent, GroupLayout, SourceGrid, SourceGroup, SourceTile, TileRect};

fn id(text: &str) -> SharedString {
    text.to_owned().into()
}

fn tile(name: &str, bounds: Option<TileRect>) -> SourceTile {
    SourceTile {
        id: id(name),
        label: id(name),
        caption: None,
        detail: format!("{name} detail").into(),
        bounds,
        icon: None,
        preview: None,
    }
}

fn screen(x: f32, y: f32) -> Option<TileRect> {
    Some(TileRect {
        x,
        y,
        width: 1920.0,
        height: 1080.0,
    })
}

fn group(layout: GroupLayout, tiles: Vec<SourceTile>) -> SourceGroup {
    SourceGroup {
        title: "group".into(),
        layout,
        tiles,
        empty: "nothing here".into(),
    }
}

fn desktop() -> SourceGroup {
    group(
        GroupLayout::Arranged,
        vec![
            tile("a", screen(0.0, 0.0)),
            tile("b", screen(1920.0, 0.0)),
            tile("c", screen(0.0, 1080.0)),
            tile("d", screen(1920.0, 1080.0)),
        ],
    )
}

fn open<'a>(
    cx: &'a mut TestAppContext,
    groups: Vec<SourceGroup>,
    selected: Option<&str>,
) -> (Entity<SourceGrid>, &'a mut VisualTestContext) {
    let selected = selected.map(id);
    let (grid, cx) =
        cx.add_window_view(move |_, cx| SourceGrid::new("share".into(), groups, selected, cx));
    cx.update(|window, cx| window.focus(&grid.focus_handle(cx)));
    (grid, cx)
}

fn watch(grid: &Entity<SourceGrid>, cx: &mut VisualTestContext) -> Rc<RefCell<Vec<GridEvent>>> {
    let log = Rc::new(RefCell::new(Vec::new()));
    let sink = log.clone();
    cx.update(|_, cx| {
        cx.subscribe(grid, move |_, event: &GridEvent, _| {
            sink.borrow_mut().push(event.clone())
        })
        .detach();
    });
    log
}

fn chosen(grid: &Entity<SourceGrid>, cx: &VisualTestContext) -> Option<SharedString> {
    grid.read_with(cx, |grid, _| grid.selected().map(|tile| tile.id.clone()))
}

fn picture() -> Arc<RenderImage> {
    crate::image::render_image(vec![200; 16], 2, 2).expect("a 2x2 picture")
}

#[gpui::test]
fn return_chooses_the_selected_tile(cx: &mut TestAppContext) {
    let (grid, cx) = open(cx, vec![desktop()], Some("c"));
    let events = watch(&grid, cx);
    cx.simulate_keystrokes("enter");
    assert_eq!(*events.borrow(), vec![GridEvent::Chose(id("c"))]);
}

#[gpui::test]
fn the_first_tile_is_selected_when_none_is_asked_for(cx: &mut TestAppContext) {
    let (grid, cx) = open(cx, vec![desktop()], None);
    let events = watch(&grid, cx);
    cx.simulate_keystrokes("enter");
    assert_eq!(*events.borrow(), vec![GridEvent::Chose(id("a"))]);
}

#[gpui::test]
fn escape_cancels_without_choosing(cx: &mut TestAppContext) {
    let (grid, cx) = open(cx, vec![desktop()], Some("b"));
    let events = watch(&grid, cx);
    cx.simulate_keystrokes("escape");
    assert_eq!(*events.borrow(), vec![GridEvent::Cancelled]);
}

#[gpui::test]
fn arrows_move_between_screens_and_report_each_selection(cx: &mut TestAppContext) {
    let (grid, cx) = open(cx, vec![desktop()], Some("a"));
    let events = watch(&grid, cx);
    cx.simulate_keystrokes("right down left up up left");
    assert_eq!(
        *events.borrow(),
        vec![
            GridEvent::Selected(Some(id("b"))),
            GridEvent::Selected(Some(id("d"))),
            GridEvent::Selected(Some(id("c"))),
            GridEvent::Selected(Some(id("a"))),
        ]
    );
    assert_eq!(chosen(&grid, cx), Some(id("a")));
}

#[gpui::test]
fn a_primary_click_on_a_tile_selects_and_chooses_it(cx: &mut TestAppContext) {
    let (grid, cx) = open(cx, vec![desktop()], Some("a"));
    let events = watch(&grid, cx);
    let bounds = cx
        .debug_bounds("qol-source-tile-3")
        .expect("tile d is drawn");
    cx.simulate_click(bounds.center(), Modifiers::default());
    assert_eq!(
        *events.borrow(),
        vec![
            GridEvent::Selected(Some(id("d"))),
            GridEvent::Chose(id("d")),
        ]
    );
}

#[gpui::test]
fn the_footer_buttons_send_the_same_events_as_their_keys(cx: &mut TestAppContext) {
    let (grid, cx) = open(cx, vec![desktop()], Some("b"));
    let events = watch(&grid, cx);
    for selector in ["qol-source-grid-share", "qol-source-grid-cancel"] {
        let bounds = cx.debug_bounds(selector).expect("the button is drawn");
        cx.simulate_click(bounds.center(), Modifiers::default());
    }
    assert_eq!(
        *events.borrow(),
        vec![GridEvent::Chose(id("b")), GridEvent::Cancelled]
    );
}

#[gpui::test]
fn a_missing_preview_still_draws_the_tile_and_a_late_one_changes_nothing_else(
    cx: &mut TestAppContext,
) {
    let (grid, cx) = open(cx, vec![desktop()], Some("b"));
    let events = watch(&grid, cx);
    let before: Vec<_> = ["qol-source-tile-0", "qol-source-tile-1"]
        .map(|selector| cx.debug_bounds(selector).expect("drawn without a preview"))
        .into();
    cx.simulate_keystrokes("enter");
    assert_eq!(*events.borrow(), vec![GridEvent::Chose(id("b"))]);
    events.borrow_mut().clear();
    grid.update(cx, |grid, cx| grid.set_preview("b", picture(), cx));
    cx.run_until_parked();
    let after: Vec<_> = ["qol-source-tile-0", "qol-source-tile-1"]
        .map(|selector| cx.debug_bounds(selector).expect("still drawn"))
        .into();
    assert_eq!(before, after);
    assert!(events.borrow().is_empty());
    assert_eq!(chosen(&grid, cx), Some(id("b")));
    assert!(grid.read_with(cx, |grid, _| grid.selected().unwrap().preview.is_some()));
}

#[gpui::test]
fn a_preview_for_an_unknown_tile_is_ignored(cx: &mut TestAppContext) {
    let (grid, cx) = open(cx, vec![desktop()], Some("a"));
    let events = watch(&grid, cx);
    let image = picture();
    grid.update(cx, |grid, cx| grid.set_preview("zzz", image.clone(), cx));
    cx.run_until_parked();
    assert_eq!(Arc::strong_count(&image), 1);
    assert!(events.borrow().is_empty());
}

#[gpui::test]
fn a_replaced_preview_is_released_on_the_next_frame(cx: &mut TestAppContext) {
    let (grid, cx) = open(cx, vec![desktop()], Some("a"));
    let first = picture();
    let second = picture();
    grid.update(cx, |grid, cx| grid.set_preview("a", first.clone(), cx));
    cx.run_until_parked();
    assert_eq!(Arc::strong_count(&first), 2);
    grid.update(cx, |grid, cx| grid.set_preview("a", second.clone(), cx));
    cx.run_until_parked();
    assert_eq!(Arc::strong_count(&first), 1);
    assert_eq!(Arc::strong_count(&second), 2);
}

#[gpui::test]
fn replacing_the_tiles_keeps_the_selection_by_id(cx: &mut TestAppContext) {
    let (grid, cx) = open(cx, vec![desktop()], Some("c"));
    let events = watch(&grid, cx);
    let reordered = vec![
        tile("d", screen(0.0, 0.0)),
        tile("c", screen(1920.0, 0.0)),
        tile("a", screen(3840.0, 0.0)),
    ];
    grid.update(cx, |grid, cx| grid.set_tiles(0, reordered, cx));
    cx.run_until_parked();
    assert!(events.borrow().is_empty());
    assert_eq!(chosen(&grid, cx), Some(id("c")));
    cx.simulate_keystrokes("enter");
    assert_eq!(*events.borrow(), vec![GridEvent::Chose(id("c"))]);
}

#[gpui::test]
fn removing_the_selected_tile_clears_the_selection_until_the_user_picks_again(
    cx: &mut TestAppContext,
) {
    let (grid, cx) = open(cx, vec![desktop()], Some("b"));
    let events = watch(&grid, cx);
    let remaining = vec![tile("a", screen(0.0, 0.0)), tile("c", screen(1920.0, 0.0))];
    grid.update(cx, |grid, cx| grid.set_tiles(0, remaining, cx));
    cx.run_until_parked();
    assert_eq!(*events.borrow(), vec![GridEvent::Selected(None)]);
    assert_eq!(chosen(&grid, cx), None);
    events.borrow_mut().clear();
    cx.simulate_keystrokes("enter");
    assert!(events.borrow().is_empty());
    cx.simulate_keystrokes("right");
    assert_eq!(*events.borrow(), vec![GridEvent::Selected(Some(id("a")))]);
    cx.simulate_keystrokes("enter");
    assert_eq!(events.borrow().last(), Some(&GridEvent::Chose(id("a"))));
}

#[gpui::test]
fn tab_switches_the_group_and_selects_its_first_tile(cx: &mut TestAppContext) {
    let windows = group(
        GroupLayout::Grid,
        vec![tile("w1", None), tile("w2", None), tile("w3", None)],
    );
    let (grid, cx) = open(cx, vec![desktop(), windows], Some("b"));
    let events = watch(&grid, cx);
    cx.simulate_keystrokes("tab");
    assert_eq!(chosen(&grid, cx), Some(id("w1")));
    cx.simulate_keystrokes("right");
    assert_eq!(chosen(&grid, cx), Some(id("w2")));
    cx.simulate_keystrokes("shift-tab");
    assert_eq!(chosen(&grid, cx), Some(id("a")));
    assert_eq!(
        *events.borrow(),
        vec![
            GridEvent::Selected(Some(id("w1"))),
            GridEvent::Selected(Some(id("w2"))),
            GridEvent::Selected(Some(id("a"))),
        ]
    );
}

#[gpui::test]
fn the_group_tab_row_shows_only_with_more_than_one_group(cx: &mut TestAppContext) {
    let (_grid, one) = open(cx, vec![desktop()], None);
    assert!(one.debug_bounds("qol-source-group-0").is_none());
    let windows = group(GroupLayout::Grid, vec![tile("w1", None)]);
    let (_grid, two) = open(&mut *cx, vec![desktop(), windows], None);
    assert!(two.debug_bounds("qol-source-group-1").is_some());
}

#[gpui::test]
fn clicking_a_group_tab_switches_group(cx: &mut TestAppContext) {
    let windows = group(GroupLayout::Grid, vec![tile("w1", None)]);
    let (grid, cx) = open(cx, vec![desktop(), windows], Some("a"));
    let bounds = cx
        .debug_bounds("qol-source-group-1")
        .expect("the tab is drawn");
    cx.simulate_click(bounds.center(), Modifiers::default());
    assert_eq!(chosen(&grid, cx), Some(id("w1")));
}

#[gpui::test]
fn an_empty_group_has_no_selection_and_enter_does_nothing(cx: &mut TestAppContext) {
    let (grid, cx) = open(cx, vec![group(GroupLayout::Grid, Vec::new())], None);
    let events = watch(&grid, cx);
    cx.simulate_keystrokes("enter down");
    assert!(events.borrow().is_empty());
    assert_eq!(chosen(&grid, cx), None);
}

#[test]
fn the_preferred_size_fits_the_tallest_group_and_adds_a_tab_row_for_several() {
    let one = SourceGrid::preferred_size(&[desktop()]);
    let windows = group(GroupLayout::Grid, vec![tile("w1", None)]);
    let two = SourceGrid::preferred_size(&[desktop(), windows]);
    assert!(one.width > px(0.0) && one.height > px(0.0));
    assert_eq!(one.width, two.width);
    assert!(two.height > one.height);
}
