use std::rc::Rc;

use gpui::{Context, Div, ParentElement, SharedString};

use super::super::components::{RowGround, SliderStyle};
use super::super::number_slider::{
    compact_track, FieldLook, NumberSlider, NumberSpec, Scrub, SliderField,
};
use super::{panel_slider_drag, SettingsPanelView};

pub(super) struct CardSlider {
    pub(super) key: (usize, String),
    pub(super) value: f64,
    pub(super) min: f64,
    pub(super) max: f64,
    pub(super) step: f64,
    pub(super) row: RowGround,
}

fn panel_card_slider(panel: &mut SettingsPanelView) -> &mut NumberSlider<(usize, String)> {
    &mut panel.card_slider
}

pub(super) fn range_percent(min: f64, max: f64, value: f64) -> String {
    let fraction = if max > min {
        (value - min) / (max - min)
    } else {
        0.0
    };
    format!("{:.0}", fraction * 100.0)
}

impl SettingsPanelView {
    pub(super) fn render_card_slider<S, P>(
        &self,
        slider: CardSlider,
        select: P,
        set: S,
        cx: &mut Context<Self>,
    ) -> Div
    where
        P: Fn(&mut SettingsPanelView) + 'static,
        S: Fn(&mut SettingsPanelView, f64, &mut Context<SettingsPanelView>) + 'static,
    {
        let CardSlider {
            key,
            value,
            min,
            max,
            step,
            row,
        } = slider;
        let number = NumberSpec {
            value,
            min: Some(min),
            max: Some(max),
            step: Some(step),
        };
        let dragging = self.slider_drag.as_ref() == Some(&key);
        let select = Rc::new(select);
        let select_on_release = select.clone();
        let scrub_key = key.clone();
        let track_key = key.clone();
        let hover_id: SharedString = format!("settings-card-slider-{}-{}", key.0, key.1).into();
        let interact = move |element: Div| {
            element.child(compact_track(
                cx,
                track_key,
                hover_id,
                panel_slider_drag,
                panel_card_slider,
                move |panel: &mut SettingsPanelView,
                      fraction: f32,
                      coarse: bool,
                      cx: &mut Context<SettingsPanelView>| {
                    let Some((scrub, value)) =
                        panel
                            .card_slider
                            .drag(scrub_key.clone(), fraction, coarse, &number)
                    else {
                        return;
                    };
                    if scrub == Scrub::Began {
                        select(panel);
                    }
                    set(panel, value, cx);
                    cx.notify();
                },
                move |panel: &mut SettingsPanelView, cx: &mut Context<SettingsPanelView>| {
                    panel.card_slider.release(0, 0, false);
                    panel.card_slider.take_drag_start();
                    select_on_release(panel);
                    cx.notify();
                },
            ))
        };
        self.card_slider.draw(
            SliderField {
                key,
                number,
                edit: None,
                dragging,
                unit: Some("%".into()),
                zero: None,
                stops: None,
            },
            FieldLook {
                style: Some(SliderStyle::Compact),
                level: 0.0,
                display: range_percent(min, max, value),
            },
            interact,
            row,
            self.kit,
        )
    }
}
