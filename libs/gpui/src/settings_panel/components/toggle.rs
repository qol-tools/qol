use gpui::prelude::*;
use gpui::{div, px, rgb, rgba, App, RenderOnce, Window};

use crate::kit::Kit;

use super::RowGround;

const TOGGLE_TRACK_WIDTH: f32 = 40.0;
const TOGGLE_TRACK_HEIGHT: f32 = qol_theme::HEIGHT_INLINE - 4.0;

#[derive(IntoElement)]
pub struct SettingsToggle {
    active: bool,
    row: RowGround,
    kit: Kit,
    pointable: bool,
}

impl SettingsToggle {
    pub fn new(active: bool, row: RowGround, kit: Kit) -> Self {
        Self {
            active,
            row,
            kit,
            pointable: false,
        }
    }

    pub fn pointable(mut self) -> Self {
        self.pointable = true;
        self
    }
}

impl RenderOnce for SettingsToggle {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let ground = self.row.rest(self.kit);
        let (track, knob) = if self.active {
            (rgb(ground.mark), rgb(ground.on_mark))
        } else {
            (rgba(ground.well.packed()), rgb(ground.faint))
        };
        div().flex().flex_row().items_center().child(
            div()
                .flex()
                .items_center()
                .when(self.active, |track| track.justify_end())
                .when(!self.active, |track| track.justify_start())
                .w(px(TOGGLE_TRACK_WIDTH))
                .h(px(TOGGLE_TRACK_HEIGHT))
                .p(px(qol_theme::SPACE_STACK))
                .rounded_full()
                .bg(track)
                .when(self.pointable, |track| self.kit.pointable(track))
                .child(
                    div()
                        .w(px(TOGGLE_TRACK_HEIGHT - 2.0 * qol_theme::SPACE_STACK))
                        .h(px(TOGGLE_TRACK_HEIGHT - 2.0 * qol_theme::SPACE_STACK))
                        .rounded_full()
                        .bg(knob),
                ),
        )
    }
}
