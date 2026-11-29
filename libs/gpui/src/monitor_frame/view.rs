use gpui::prelude::*;
use gpui::{div, Bounds, Pixels, Window};

use crate::selection_frame;

pub(super) struct StripView {
    frame: Bounds<Pixels>,
}

impl StripView {
    pub(super) fn new(frame: Bounds<Pixels>) -> Self {
        Self { frame }
    }
}

impl Render for StripView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .relative()
            .size_full()
            .overflow_hidden()
            .child(selection_frame::frame(self.frame))
    }
}
