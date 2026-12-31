use std::rc::Rc;

use gpui::{
    point, px, Entity, Modifiers, MouseExitEvent, Pixels, Point, SharedString, TestAppContext,
    VisualTestContext,
};

use super::tests::{rows, source_section};
use super::{SettingsPanelState, SettingsPanelView};
use crate::kit::NOTHING_MATCHES;
use crate::settings_panel::{
    section_pointer, PanelSource, PanelSourceGroup, SettingsPanel, SettingsRuntime, SourceState,
};
use crate::surface::SurfaceDismisser;

const FIRST: &str = "section appearance";
const SECOND: &str = "section testing";
const CORE: &str = "rail section core";
const PLUGINS: &str = "rail section plugins";

fn source(plugin_id: &str) -> SourceState {
    SourceState {
        plugin_id: plugin_id.to_string(),
        values: serde_json::json!({}),
        path: None,
        runtime: SettingsRuntime::empty(),
        daemon_port: None,
        copy: Default::default(),
        pages: None,
        devices: None,
    }
}

pub(super) fn state() -> SettingsPanelState {
    SettingsPanelState {
        rows: rows(&[false, false, false, false]),
        sections: vec![
            source_section("Appearance", 0, vec![0]),
            source_section("Testing", 0, vec![1, 2, 3]),
        ],
        sources: vec![source("beta")],
        query_states: Default::default(),
        opening_answers: Default::default(),
        height_cap: 800.0,
        screen_aspect: 1.6,
        min_size: gpui::size(px(400.0), px(300.0)),
        width_room: 1200.0,
    }
}

pub(super) fn opened_with(
    state: SettingsPanelState,
    cx: &mut TestAppContext,
) -> (Entity<SettingsPanelView>, &mut VisualTestContext) {
    let panel = SettingsPanel::single("beta".to_string(), String::new(), "beta".to_string());
    opened_panel(panel, state, cx)
}

fn opened_panel(
    panel: SettingsPanel,
    state: SettingsPanelState,
    cx: &mut TestAppContext,
) -> (Entity<SettingsPanelView>, &mut VisualTestContext) {
    let (view, cx) = cx.add_window_view(|_, cx| {
        SettingsPanelView::new(
            panel,
            state,
            SurfaceDismisser::detached(),
            Vec::new(),
            Rc::new(|_, _, _| {}),
            cx,
        )
    });
    cx.update(|window, cx| view.read(cx).take_focus(window));
    cx.run_until_parked();
    (view, cx)
}

fn opened(cx: &mut TestAppContext) -> &mut VisualTestContext {
    opened_with(state(), cx).1
}

fn opened_menu(cx: &mut TestAppContext) -> &mut VisualTestContext {
    let mut panel = SettingsPanel::single("beta".to_string(), String::new(), "beta".to_string());
    let plugin = panel.sources[0].clone();
    panel.sources = vec![
        PanelSource {
            plugin_id: "alpha".to_string(),
            group: PanelSourceGroup::Core,
            ..plugin.clone()
        },
        plugin,
    ];
    let state = SettingsPanelState {
        sources: vec![source("alpha"), source("beta")],
        ..state()
    };
    opened_panel(panel, state, cx).1
}

fn lit(cx: &mut VisualTestContext) -> Vec<SharedString> {
    cx.update(|_, cx| section_pointer::lit_sections(cx))
}

fn header(cx: &mut VisualTestContext, selector: &'static str) -> Point<Pixels> {
    cx.debug_bounds(selector)
        .expect("the header is drawn")
        .center()
}

fn below(at: Point<Pixels>) -> Point<Pixels> {
    at + point(px(0.0), px(qol_theme::HEIGHT_BAND))
}

fn use_mouse_at(cx: &mut VisualTestContext, at: Point<Pixels>) {
    for at in [at + point(px(3.0), px(0.0)), at] {
        cx.simulate_mouse_move(at, None, Modifiers::default());
    }
    cx.run_until_parked();
}

#[gpui::test]
fn the_section_under_the_mouse_is_lit_while_the_mouse_is_used(cx: &mut TestAppContext) {
    let cx = opened(cx);
    assert_eq!(lit(cx), ["appearance"], "the selected row's section");

    let (first, second) = (header(cx, FIRST), header(cx, SECOND));
    for (at, expected) in [
        (second, ["testing"]),
        (first, ["appearance"]),
        (below(second), ["testing"]),
        (below(first), ["appearance"]),
    ] {
        use_mouse_at(cx, at);
        assert_eq!(lit(cx), expected, "{at:?}");
    }
}

#[gpui::test]
fn a_key_lights_the_selected_rows_section_again(cx: &mut TestAppContext) {
    let cx = opened(cx);
    let first = header(cx, FIRST);
    use_mouse_at(cx, first);
    assert_eq!(lit(cx), ["appearance"]);

    cx.simulate_keystrokes("down");
    assert_eq!(lit(cx), ["testing"], "the second row is selected");

    cx.simulate_mouse_move(first, None, Modifiers::default());
    assert_eq!(lit(cx), ["testing"], "one report is not a movement");
    use_mouse_at(cx, first);
    assert_eq!(lit(cx), ["appearance"]);
}

#[gpui::test]
fn the_selected_rows_section_is_lit_once_the_mouse_is_over_none(cx: &mut TestAppContext) {
    let cx = opened(cx);
    let second = header(cx, SECOND);
    use_mouse_at(cx, second);
    use_mouse_at(cx, point(second.x, px(1.0)));
    assert_eq!(lit(cx), ["appearance"], "over the window's top");

    use_mouse_at(cx, second);
    assert_eq!(lit(cx), ["testing"]);
    cx.simulate_event(MouseExitEvent {
        position: second,
        pressed_button: None,
        modifiers: Modifiers::default(),
    });
    assert_eq!(lit(cx), ["appearance"], "out of the window");
}

#[gpui::test]
fn the_main_menu_lights_the_section_under_the_mouse(cx: &mut TestAppContext) {
    let cx = opened_menu(cx);
    assert_eq!(lit(cx), ["core"], "the selected page's section");

    let (core, plugins, page) = (header(cx, CORE), header(cx, PLUGINS), header(cx, SECOND));
    for (at, expected) in [
        (plugins, ["plugins"]),
        (below(plugins), ["plugins"]),
        (page, ["testing"]),
        (below(core), ["core"]),
        (core, ["core"]),
    ] {
        use_mouse_at(cx, at);
        assert_eq!(lit(cx), expected, "{at:?}");
    }

    cx.simulate_keystrokes("down");
    assert_eq!(lit(cx), ["plugins"], "a plugin's page is selected");
}

#[gpui::test]
fn the_main_menu_lights_beside_a_page_the_mouse_opened(cx: &mut TestAppContext) {
    let cx = opened_menu(cx);
    let (core, plugins) = (header(cx, CORE), header(cx, PLUGINS));
    use_mouse_at(cx, below(core));
    cx.simulate_click(below(core), Modifiers::default());
    use_mouse_at(cx, plugins);
    assert_eq!(lit(cx), ["plugins"]);

    use_mouse_at(cx, point(plugins.x, px(1.0)));
    assert_eq!(lit(cx), ["appearance"], "the page holds the selected row");
}

#[gpui::test]
fn the_main_menu_behind_a_page_never_lights(cx: &mut TestAppContext) {
    let cx = opened_menu(cx);
    let core = cx.debug_bounds(CORE).expect("the header is drawn");
    let edge = core.origin + point(px(qol_theme::SPACE_PAD), px(qol_theme::SPACE_PAD));
    cx.simulate_keystrokes("enter");
    use_mouse_at(cx, edge);
    assert_eq!(lit(cx), ["appearance"]);
}

#[gpui::test]
fn a_search_that_finds_no_row_says_so(cx: &mut TestAppContext) {
    let (view, cx) = opened_with(state(), cx);
    assert!(cx.debug_bounds(NOTHING_MATCHES).is_none());

    cx.simulate_keystrokes("z z q");
    cx.run_until_parked();
    let told = view.read_with(cx, |view, _| view.unmatched_search().map(str::to_owned));
    assert_eq!(told.as_deref(), Some("zzq"));
    let told = cx.debug_bounds(NOTHING_MATCHES).expect("the text is drawn");
    assert!(
        told.size.width > px(200.0) && told.size.height > px(100.0),
        "{told:?}"
    );

    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    let told = view.read_with(cx, |view, _| view.unmatched_search().map(str::to_owned));
    assert_eq!(told, None);
}
