use gpui::prelude::*;
use gpui::{
    div, px, rgba, AnyElement, App, ClickEvent, CursorStyle, ElementId, MouseButton, RenderOnce,
    Window,
};

use crate::kit::Kit;

use super::choice_value::SettingsChevron;
use super::{ChoiceArt, RowGround, SettingsToggle, SettingsWell};

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct SettingsFeature {
    on: bool,
    art: Option<ChoiceArt>,
    row: RowGround,
    kit: Kit,
    opens: bool,
    on_toggle: Option<(ElementId, ClickHandler)>,
}

impl SettingsFeature {
    pub fn new(on: bool, art: Option<ChoiceArt>, row: RowGround, kit: Kit) -> Self {
        Self {
            on,
            art,
            row,
            kit,
            opens: true,
            on_toggle: None,
        }
    }

    pub fn opens(mut self, opens: bool) -> Self {
        self.opens = opens;
        self
    }

    pub fn on_toggle(
        mut self,
        id: impl Into<ElementId>,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_toggle = Some((id.into(), Box::new(handler)));
        self
    }
}

impl RenderOnce for SettingsFeature {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let ground = self.row.rest(self.kit);
        let line = match self.row {
            RowGround::Pane => self.kit.washes.hairline_strong.packed(),
            RowGround::Band => ground.edge.packed(),
        };
        let switch = SettingsToggle::new(self.on, self.row, self.kit);
        let toggle: AnyElement = match self.on_toggle {
            Some((id, handler)) => div()
                .id(id)
                .flex_none()
                .cursor(CursorStyle::PointingHand)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |event, window, cx| {
                    if event.standard_click() {
                        handler(event, window, cx);
                    }
                })
                .child(switch)
                .into_any_element(),
            None => switch.into_any_element(),
        };
        let trails = self.opens || self.art.is_some();
        div()
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(qol_theme::SPACE_CELL))
            .child(toggle)
            .when(trails, |row| {
                row.child(
                    div()
                        .flex_none()
                        .mx(px(qol_theme::SPACE_TIGHT))
                        .w(px(qol_theme::LINE))
                        .h(px(qol_theme::HEIGHT_INLINE))
                        .bg(rgba(line)),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(qol_theme::SPACE_INSET))
                        .children(
                            self.art
                                .map(|art| SettingsWell::new(art, self.row, self.kit)),
                        )
                        .when(self.opens, |group| {
                            group.child(SettingsChevron::new(self.row, self.kit))
                        }),
                )
            })
    }
}
