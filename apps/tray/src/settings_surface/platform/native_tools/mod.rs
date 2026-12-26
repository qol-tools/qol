pub(super) mod data;
mod keys;
mod linked_devices;
mod model;
mod plugins;
mod profiles;
mod updates;
mod view;

use std::rc::Rc;

use gpui::AppContext;
use qol_gpui::settings_panel::{CustomPanelContext, CustomPanelFactory, CustomPanelView};

use crate::settings_surface::CoreTool;

use model::ToolKind;
use view::NativeToolsView;

pub(super) fn check_updates() {
    if let Err(error) = updates::data::action("check_updates", None) {
        log::warn!("Settings could not start an update check: {error:#}");
    }
}

pub(super) fn factories(target: CoreTool) -> Vec<(String, CustomPanelFactory)> {
    vec![
        (
            CoreTool::Shortcuts.wire_id().to_string(),
            factory(ToolKind::Shortcuts, target == CoreTool::AddShortcut),
        ),
        (
            CoreTool::Hotkeys.wire_id().to_string(),
            factory(ToolKind::Hotkeys, target == CoreTool::AddHotkey),
        ),
        (CoreTool::Updates.wire_id().to_string(), updates::factory()),
        (
            CoreTool::LinkedDevices.wire_id().to_string(),
            linked_devices::factory(),
        ),
        (
            CoreTool::Profiles.wire_id().to_string(),
            profiles::factory(),
        ),
        (CoreTool::Plugins.wire_id().to_string(), plugins::factory()),
    ]
}

fn factory(tool: ToolKind, initial_editor: bool) -> CustomPanelFactory {
    Rc::new(move |context: CustomPanelContext, cx| {
        let CustomPanelContext {
            dismisser,
            on_back,
            notify,
            on_change,
        } = context;
        let view = cx.new(|cx| {
            NativeToolsView::new(tool, initial_editor, dismisser, Some(on_back), notify, cx)
        });
        CustomPanelView::new(view, on_change, cx)
    })
}
