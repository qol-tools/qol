use gpui::{Context, IntoElement};
use qol_gpui::settings_panel::number_slider::{
    compact_width, stop_number, CompactField, CompactSlider, SliderChange,
};

use super::ExplorerView;
use crate::config::ViewSize;

pub(super) fn width() -> f32 {
    compact_width()
}

fn size_slider(view: &mut ExplorerView) -> &mut CompactSlider {
    &mut view.size_slider
}

fn resize(view: &mut ExplorerView, change: SliderChange, _cx: &mut Context<ExplorerView>) {
    let (SliderChange::Preview(value) | SliderChange::Commit(value)) = change;
    view.resize(ViewSize::at(value.round() as usize));
}

pub(super) fn render(view: &ExplorerView, cx: &mut Context<ExplorerView>) -> impl IntoElement {
    let names = ViewSize::ALL.map(ViewSize::name);
    let number = stop_number(view.stop.index(), ViewSize::ALL.len());
    view.size_slider.render(
        CompactField::new("explorer-size-slider", (), number)
            .stops(&names)
            .typing(false),
        size_slider,
        resize,
        cx,
    )
}
