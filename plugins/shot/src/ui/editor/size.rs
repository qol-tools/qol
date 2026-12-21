use gpui::{Context, Div, ParentElement, SharedString, Styled};
use qol_gpui::keymap::Command;
use qol_gpui::kit::kit;
use qol_gpui::settings_panel::components::RowGround;
use qol_gpui::settings_panel::number_slider::{
    compact_track, NumberSlider, NumberSpec, SliderField,
};

use super::keys::EditorCommand;
use super::{EditorView, STROKE_SIZE};

fn size_slider(view: &mut EditorView) -> &mut NumberSlider<()> {
    &mut view.size_slider
}

fn size_drag(view: &mut EditorView) -> &mut Option<()> {
    &mut view.size_drag
}

fn size_number(view: &EditorView) -> NumberSpec {
    let range = view.tool.size_range().unwrap_or(STROKE_SIZE);
    let value = view.tool_size().unwrap_or(range.default);
    NumberSpec {
        value: f64::from(value),
        min: Some(f64::from(range.min)),
        max: Some(f64::from(range.max)),
        step: Some(f64::from(range.step)),
    }
}

fn scrub(view: &mut EditorView, fraction: f32, coarse: bool, cx: &mut Context<EditorView>) {
    let number = size_number(view);
    let Some((_, value)) = view.size_slider.drag((), fraction, coarse, &number) else {
        return;
    };
    view.set_tool_size(value as f32, cx);
    cx.notify();
}

fn release(view: &mut EditorView, cx: &mut Context<EditorView>) {
    view.size_slider.release(0, 0, false);
    view.size_slider.take_drag_start();
    cx.notify();
}

pub(super) fn render(view: &EditorView, cx: &mut Context<EditorView>) -> Div {
    let interact = move |field: Div| {
        field.child(compact_track(
            cx,
            (),
            "shot-editor-size",
            size_drag,
            size_slider,
            scrub,
            release,
        ))
    };
    let slider = view.size_slider.compact(
        SliderField {
            key: (),
            number: size_number(view),
            edit: None,
            dragging: view.size_drag.is_some(),
            unit: Some(SharedString::from("px")),
            zero: None,
            stops: None,
        },
        interact,
        RowGround::Pane,
        kit(),
    );
    if EditorCommand::Larger.enabled(&view.mode()) {
        slider
    } else {
        slider.invisible()
    }
}
