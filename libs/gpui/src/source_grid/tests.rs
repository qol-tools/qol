use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    Entity, Focusable, Modifiers, RenderImage, SharedString, TestAppContext, VisualTestContext,
};

use qol_runtime::no;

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
        empty: no("tiles"),
    }
}

fn monitor(x: f32, width: f32, height: f32) -> Option<TileRect> {
    Some(TileRect {
        x,
        y: 0.0,
        width,
        height,
    })
}

fn desktop() -> SourceGroup {
    group(
        GroupLayout::Arranged,
        vec![
            tile("a", monitor(0.0, 1920.0, 1080.0)),
            tile("b", monitor(1920.0, 2560.0, 1440.0)),
            tile("c", monitor(4480.0, 2560.0, 1440.0)),
        ],
    )
}

fn windows_group(count: usize) -> SourceGroup {
    group(
        GroupLayout::Grid,
        (1..=count)
            .map(|number| tile(&format!("w{number}"), None))
            .collect(),
    )
}

fn drawn(cx: &mut VisualTestContext, index: usize) -> gpui::Bounds<gpui::Pixels> {
    const SELECTORS: [&str; 5] = [
        "qol-source-tile-0",
        "qol-source-tile-1",
        "qol-source-tile-2",
        "qol-source-tile-3",
        "qol-source-tile-4",
    ];
    cx.debug_bounds(SELECTORS[index])
        .expect("the tile is drawn")
}

fn near(left: f32, right: f32) -> bool {
    (left - right).abs() < 0.5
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
    cx.simulate_keystrokes("left right right right left up down left left");
    assert_eq!(
        *events.borrow(),
        vec![
            GridEvent::Selected(Some(id("b"))),
            GridEvent::Selected(Some(id("c"))),
            GridEvent::Selected(Some(id("b"))),
            GridEvent::Selected(Some(id("a"))),
        ]
    );
    assert_eq!(chosen(&grid, cx), Some(id("a")));
}

#[gpui::test]
fn hover_and_keyboard_share_selection_in_every_layout(cx: &mut TestAppContext) {
    for (group, index, hovered, next) in
        [(desktop(), 1, "b", "c"), (windows_group(5), 3, "w4", "w5")]
    {
        let (grid, view) = open(cx, vec![group], None);
        let events = watch(&grid, view);
        let point = drawn(view, index).center();
        view.simulate_mouse_move(point, None, Modifiers::default());
        view.simulate_mouse_move(point, None, Modifiers::default());
        assert_eq!(chosen(&grid, view), Some(id(hovered)));
        assert_eq!(
            *events.borrow(),
            vec![GridEvent::Selected(Some(id(hovered)))]
        );
        view.simulate_keystrokes("right enter");
        assert_eq!(
            *events.borrow(),
            vec![
                GridEvent::Selected(Some(id(hovered))),
                GridEvent::Selected(Some(id(next))),
                GridEvent::Chose(id(next)),
            ]
        );
    }
}

#[gpui::test]
fn a_primary_click_on_a_tile_selects_and_chooses_it(cx: &mut TestAppContext) {
    let (grid, cx) = open(cx, vec![desktop()], Some("a"));
    let events = watch(&grid, cx);
    let bounds = cx
        .debug_bounds("qol-source-tile-2")
        .expect("tile c is drawn");
    cx.simulate_click(bounds.center(), Modifiers::default());
    assert_eq!(
        *events.borrow(),
        vec![
            GridEvent::Selected(Some(id("c"))),
            GridEvent::Chose(id("c")),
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

#[gpui::test]
fn an_empty_group_offers_to_cancel_but_not_to_share(cx: &mut TestAppContext) {
    let (_grid, cx) = open(cx, vec![group(GroupLayout::Grid, Vec::new())], None);
    assert!(cx.debug_bounds("qol-source-grid-cancel").is_some());
    assert!(cx.debug_bounds("qol-source-grid-share").is_none());
}

#[gpui::test]
fn a_lone_tile_has_nowhere_to_move(cx: &mut TestAppContext) {
    for (count, expected) in [(1, false), (2, true)] {
        let (grid, view) = open(cx, vec![windows_group(count)], None);
        let can_move = grid.read_with(view, |grid, _| grid.can_move());
        assert_eq!(can_move, expected, "{count} tiles");
    }
}

#[test]
fn the_preferred_size_follows_the_row_and_adds_a_tab_row_for_several_groups() {
    let one = SourceGrid::preferred_size(&[desktop()]);
    let two = SourceGrid::preferred_size(&[desktop(), windows_group(1)]);
    assert_eq!(one.width, two.width);
    assert!(near(f32::from(two.height - one.height), 36.0));
}

#[test]
fn three_monitors_make_a_window_one_row_tall() {
    let size = SourceGrid::preferred_size(&[desktop()]);
    assert!(near(f32::from(size.width), 1018.0), "{size:?}");
    assert!(near(f32::from(size.height), 282.0), "{size:?}");
}

#[test]
fn the_window_height_follows_the_first_group_not_a_fixed_box() {
    let monitors = SourceGrid::preferred_size(&[desktop()]);
    let two = SourceGrid::preferred_size(&[desktop(), windows_group(9)]);
    let windows_first = SourceGrid::preferred_size(&[windows_group(9), desktop()]);
    assert!(near(f32::from(two.height - monitors.height), 36.0));
    assert!(f32::from(windows_first.height) > f32::from(two.height) + 150.0);
    let few = SourceGrid::preferred_size(&[windows_group(2)]);
    let many = SourceGrid::preferred_size(&[windows_group(30)]);
    assert!(f32::from(few.height) < f32::from(many.height));
    assert_eq!(
        many.height,
        SourceGrid::preferred_size(&[windows_group(6)]).height
    );
}

fn within_pixel(left: f32, right: f32) -> bool {
    (left - right).abs() <= 1.0
}

#[gpui::test]
fn every_monitor_tile_has_the_same_size_whatever_its_resolution(cx: &mut TestAppContext) {
    let (_grid, cx) = open(cx, vec![desktop()], Some("a"));
    let tiles: Vec<_> = (0..3).map(|index| drawn(cx, index)).collect();
    for tile in &tiles {
        assert!(within_pixel(
            f32::from(tile.size.width),
            f32::from(tiles[0].size.width)
        ));
        assert!(within_pixel(
            f32::from(tile.size.height),
            f32::from(tiles[0].size.height)
        ));
        assert!(within_pixel(
            f32::from(tile.size.height),
            f32::from(tile.size.width) * 9.0 / 16.0 + qol_theme::HEIGHT_INLINE
        ));
    }
}

#[gpui::test]
fn monitors_sit_in_one_row_in_physical_left_to_right_order(cx: &mut TestAppContext) {
    let shuffled = group(
        GroupLayout::Arranged,
        vec![
            tile("c", monitor(4480.0, 2560.0, 1440.0)),
            tile("a", monitor(0.0, 1920.0, 1080.0)),
            tile("b", monitor(1920.0, 2560.0, 1440.0)),
        ],
    );
    let (grid, cx) = open(cx, vec![shuffled], Some("a"));
    let (c, a, b) = (drawn(cx, 0), drawn(cx, 1), drawn(cx, 2));
    assert!(a.origin.x < b.origin.x && b.origin.x < c.origin.x);
    assert!(within_pixel(f32::from(a.origin.y), f32::from(b.origin.y)));
    assert!(within_pixel(f32::from(b.origin.y), f32::from(c.origin.y)));
    cx.simulate_keystrokes("right right");
    assert_eq!(chosen(&grid, cx), Some(id("c")));
    cx.simulate_keystrokes("left");
    assert_eq!(chosen(&grid, cx), Some(id("b")));
}

#[gpui::test]
fn the_monitor_row_fills_the_content_width_with_even_gutters(cx: &mut TestAppContext) {
    let (_grid, cx) = open(cx, vec![desktop()], Some("a"));
    let viewport = cx.update(|window, _| f32::from(window.viewport_size().width));
    let content = viewport - 2.0 * qol_theme::LINE - 2.0 * qol_theme::SPACE_PAD;
    let (first, second, third) = (drawn(cx, 0), drawn(cx, 1), drawn(cx, 2));
    let left = f32::from(first.origin.x);
    let right = f32::from(third.origin.x + third.size.width);
    assert!(
        within_pixel(right - left, content),
        "{left} {right} {content}"
    );
    let first_gap = f32::from(second.origin.x - first.origin.x - first.size.width);
    let second_gap = f32::from(third.origin.x - second.origin.x - second.size.width);
    assert!(within_pixel(first_gap, qol_theme::SPACE_CELL));
    assert!(within_pixel(second_gap, qol_theme::SPACE_CELL));
}

#[gpui::test]
fn open_windows_use_the_monitor_tile_size_in_a_wrapped_grid(cx: &mut TestAppContext) {
    let (grid, cx) = open(cx, vec![desktop(), windows_group(5)], Some("a"));
    let monitor_tile = drawn(cx, 0);
    cx.simulate_keystrokes("tab");
    assert_eq!(chosen(&grid, cx), Some(id("w1")));
    let tiles: Vec<_> = (0..5).map(|index| drawn(cx, index)).collect();
    for tile in &tiles {
        assert!(within_pixel(
            f32::from(tile.size.width),
            f32::from(monitor_tile.size.width)
        ));
        assert!(within_pixel(
            f32::from(tile.size.height),
            f32::from(monitor_tile.size.height)
        ));
    }
    assert!(within_pixel(
        f32::from(tiles[3].origin.x),
        f32::from(tiles[0].origin.x)
    ));
    assert!(tiles[3].origin.y > tiles[0].origin.y);
}

#[gpui::test]
fn arrows_move_through_the_wrapped_windows_and_between_groups(cx: &mut TestAppContext) {
    let (grid, cx) = open(cx, vec![desktop(), windows_group(5)], Some("b"));
    cx.simulate_keystrokes("down");
    assert_eq!(chosen(&grid, cx), Some(id("w1")));
    cx.simulate_keystrokes("right down");
    assert_eq!(chosen(&grid, cx), Some(id("w5")));
    cx.simulate_keystrokes("up left");
    assert_eq!(chosen(&grid, cx), Some(id("w1")));
    cx.simulate_keystrokes("up");
    assert_eq!(chosen(&grid, cx), Some(id("a")));
    cx.simulate_keystrokes("up");
    assert_eq!(chosen(&grid, cx), Some(id("a")));
}
