use gpui::{Context, Div, IntoElement, ParentElement};
use qol_gpui::kit::kit;
use qol_gpui::settings_panel::components::RowGround;
use qol_gpui::settings_panel::number_slider::{
    compact_track, compact_width, stop_number, NumberSlider, SliderField,
};

use super::ExplorerView;
use crate::config::ViewSize;

pub(super) fn width() -> f32 {
    compact_width()
}

fn size_slider(view: &mut ExplorerView) -> &mut NumberSlider<()> {
    &mut view.size_slider
}

fn size_drag(view: &mut ExplorerView) -> &mut Option<()> {
    &mut view.size_drag
}

fn scrub(view: &mut ExplorerView, fraction: f32, coarse: bool, cx: &mut Context<ExplorerView>) {
    let number = stop_number(view.stop.index(), ViewSize::ALL.len());
    let Some((_, value)) = view.size_slider.drag((), fraction, coarse, &number) else {
        return;
    };
    view.resize(ViewSize::at(value.round() as usize));
    cx.notify();
}

fn release(view: &mut ExplorerView, cx: &mut Context<ExplorerView>) {
    view.size_slider.release(0, 0, false);
    view.size_slider.take_drag_start();
    cx.notify();
}

pub(super) fn render(view: &ExplorerView, cx: &mut Context<ExplorerView>) -> impl IntoElement {
    let names = ViewSize::ALL.map(ViewSize::name);
    let interact = move |field: Div| {
        field.child(compact_track(
            cx,
            (),
            "explorer-size-slider",
            size_drag,
            size_slider,
            scrub,
            release,
        ))
    };
    view.size_slider.compact(
        SliderField {
            key: (),
            number: stop_number(view.stop.index(), ViewSize::ALL.len()),
            edit: None,
            dragging: view.size_drag.is_some(),
            unit: None,
            zero: None,
            stops: Some(&names),
        },
        interact,
        RowGround::Pane,
        kit(),
    )
}
