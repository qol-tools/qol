use gpui::prelude::*;
use gpui::{div, px, rgb, rgba, App, RenderOnce, Window};

use crate::kit::Kit;

use super::{ground_bg, RowGround};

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
        let hover = self.row.hover(self.kit);
        let (track, track_hover) = if self.active {
            (rgb(ground.mark), hover.map(|hover| rgb(hover.mark)))
        } else {
            (
                rgba(ground.well.packed()),
                hover.map(|hover| rgba(hover.well.packed())),
            )
        };
        let on = hover.unwrap_or(ground);
        let lift = if self.active {
            rgb(qol_theme::lift(on.mark, on.on_mark))
        } else {
            rgba(on.well_lift.packed())
        };
        let (knob, knob_hover) = if self.active {
            (rgb(ground.on_mark), hover.map(|hover| rgb(hover.on_mark)))
        } else {
            (rgb(ground.faint), Some(rgb(hover.unwrap_or(ground).soft)))
        };
        div().flex().flex_row().items_center().child(
            ground_bg(
                div()
                    .flex()
                    .items_center()
                    .when(self.active, |track| track.justify_end())
                    .when(!self.active, |track| track.justify_start())
                    .w(px(TOGGLE_TRACK_WIDTH))
                    .h(px(TOGGLE_TRACK_HEIGHT))
                    .p(px(qol_theme::SPACE_STACK))
                    .rounded_full(),
                track,
                track_hover,
            )
            .when(self.pointable, |track| self.kit.pointable(track, lift))
            .child(ground_bg(
                div()
                    .w(px(TOGGLE_TRACK_HEIGHT - 2.0 * qol_theme::SPACE_STACK))
                    .h(px(TOGGLE_TRACK_HEIGHT - 2.0 * qol_theme::SPACE_STACK))
                    .rounded_full(),
                knob,
                knob_hover,
            )),
        )
    }
}
