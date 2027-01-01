use gpui::prelude::*;
use gpui::{
    div, px, relative, rgb, rgba, App, ClickEvent, Div, MouseButton, ScrollHandle, SharedString,
    Window,
};
use qol_theme::{translucent, Alpha, TextStyle};

use crate::key::Key;
use crate::kit::Kit;
use crate::list_keys::ListStep;
use crate::scrollbar::ScrollSource;
use crate::settings_panel::{intent, Intent};
use crate::text::TextStyled;

const CARD_WIDTH: f32 = 460.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfirmationAnswer {
    Cancel,
    Confirm,
}

pub struct SettingsConfirmation {
    pub title: SharedString,
    pub detail: SharedString,
    pub action: SharedString,
    selected: ConfirmationAnswer,
    scroll: ScrollHandle,
}

impl SettingsConfirmation {
    pub fn new(
        title: impl Into<SharedString>,
        detail: impl Into<SharedString>,
        action: impl Into<SharedString>,
    ) -> Self {
        Self {
            title: title.into(),
            detail: detail.into(),
            action: action.into(),
            selected: ConfirmationAnswer::Confirm,
            scroll: ScrollHandle::new(),
        }
    }

    pub fn on_key(&mut self, key: &str, held: bool) -> Option<ConfirmationAnswer> {
        use ConfirmationAnswer::{Cancel, Confirm};

        if held {
            return None;
        }
        match intent(key) {
            Some(Intent::Activate) => return Some(self.selected),
            Some(Intent::Close) => return Some(Cancel),
            Some(Intent::Tab) => {
                self.selected = if self.selected == Confirm {
                    Cancel
                } else {
                    Confirm
                }
            }
            _ if key == "left" => self.selected = Cancel,
            _ if key == "right" => self.selected = Confirm,
            None => {
                if let Some(step) = ListStep::named(key) {
                    self.selected = if step.back() { Confirm } else { Cancel };
                }
            }
        }
        None
    }

    pub fn render<H>(&self, kit: Kit, click: impl Fn(ConfirmationAnswer) -> H) -> Div
    where
        H: Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    {
        let backdrop = div()
            .id("confirmation-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .bg(rgba(translucent(kit.washes.cast.rgb, Alpha::Veil)))
            .on_click(click(ConfirmationAnswer::Cancel));
        let actions = div()
            .flex_none()
            .flex()
            .flex_wrap()
            .justify_end()
            .gap(px(qol_theme::SPACE_CELL))
            .children(
                [ConfirmationAnswer::Cancel, ConfirmationAnswer::Confirm].map(|answer| {
                    let id = match answer {
                        ConfirmationAnswer::Cancel => "confirmation-cancel",
                        ConfirmationAnswer::Confirm => "confirmation-action",
                    };
                    self.button(answer, kit)
                        .id(id)
                        .debug_selector(|| id.into())
                        .on_click(click(answer))
                }),
            );
        let card = kit
            .menu(CARD_WIDTH)
            .debug_selector(|| "confirmation-card".into())
            .max_w(relative(1.0))
            .max_h(relative(1.0))
            .rounded(px(qol_theme::RADIUS_CARD))
            .p(px(qol_theme::SPACE_GUTTER))
            .gap(px(qol_theme::SPACE_GUTTER))
            .child(self.message(kit))
            .child(actions);
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .p(px(qol_theme::SPACE_PAD))
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .child(backdrop)
            .child(card)
    }

    fn message(&self, kit: Kit) -> Div {
        let message = div()
            .id("confirmation-message")
            .debug_selector(|| "confirmation-message".into())
            .track_scroll(&self.scroll)
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(qol_theme::SPACE_INSET))
            .child(
                div()
                    .flex_none()
                    .text(TextStyle::Title)
                    .wraps()
                    .text_color(rgb(kit.grounds.menu.ink))
                    .child(self.title.clone()),
            )
            .when(!self.detail.is_empty(), |message| {
                message.child(
                    div()
                        .flex_none()
                        .text(TextStyle::Value)
                        .wraps()
                        .text_color(rgb(kit.grounds.menu.soft))
                        .child(self.detail.clone()),
                )
            });
        div()
            .relative()
            .min_h_0()
            .flex()
            .flex_col()
            .child(message)
            .child(kit.scroll_cue(
                "confirmation-scroll",
                ScrollSource::Handle {
                    handle: self.scroll.clone(),
                    children: if self.detail.is_empty() { 1 } else { 2 },
                },
                kit.grounds.menu,
            ))
    }

    fn button(&self, answer: ConfirmationAnswer, kit: Kit) -> Div {
        let label = match answer {
            ConfirmationAnswer::Confirm => self.action.clone(),
            ConfirmationAnswer::Cancel => SharedString::from("Cancel"),
        };
        let (button, key) = if answer == self.selected {
            (
                kit.button_solid(label),
                kit.key_name(&[Key::ENTER], kit.palette.solid_soft()),
            )
        } else if answer == ConfirmationAnswer::Cancel {
            (
                kit.button_ghost(label),
                kit.key_name(&[Key::ESC], kit.grounds.menu.soft),
            )
        } else {
            (kit.button_ghost(label), div())
        };
        button
            .h(px(qol_theme::HEIGHT_CONTROL))
            .gap(px(qol_theme::SPACE_INSET))
            .child(key.w(px(qol_theme::HEIGHT_INLINE)).justify_center())
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use gpui::prelude::*;
    use gpui::{div, point, px, ClickEvent, Context, Modifiers, TestAppContext, Window};
    use qol_theme::{ThemeMode, LIGHT_SYSTEM};

    use super::{ConfirmationAnswer, ConfirmationAnswer::*, SettingsConfirmation, CARD_WIDTH};
    use crate::kit::Kit;

    struct Example(Rc<Cell<Option<ConfirmationAnswer>>>);

    impl Render for Example {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let kit = Kit::new(ThemeMode::Light, LIGHT_SYSTEM);
            let prompt = SettingsConfirmation::new("Turn off?", "Requires a password.", "Turn off");
            div()
                .relative()
                .size_full()
                .child(
                    div()
                        .id("underlay")
                        .size_full()
                        .on_click(|_, _, _| panic!("click reached the underlying setting")),
                )
                .child(prompt.render(kit, |answer| {
                    cx.listener(move |this, _: &ClickEvent, _, _| this.0.set(Some(answer)))
                }))
        }
    }

    #[gpui::test]
    fn only_the_action_button_confirms(cx: &mut TestAppContext) {
        let answer = Rc::new(Cell::new(None));
        let (_, cx) = cx.add_window_view(|_, _| Example(answer.clone()));
        let card = cx.debug_bounds("confirmation-card").unwrap();
        assert!(card.size.width <= px(CARD_WIDTH));
        for (selector, expected) in [
            ("confirmation-message", None),
            ("confirmation-cancel", Some(Cancel)),
            ("confirmation-action", Some(Confirm)),
        ] {
            let bounds = cx.debug_bounds(selector).unwrap();
            assert!(card.contains(&bounds.center()));
            cx.simulate_click(bounds.center(), Modifiers::default());
            assert_eq!(answer.take(), expected, "{selector}");
        }
        cx.simulate_click(point(px(3.), px(3.)), Modifiers::default());
        assert_eq!(answer.take(), Some(Cancel));
    }

    #[test]
    fn confirmation_needs_a_fresh_keypress_and_escape_always_cancels() {
        for key in ["enter", "return", "space"] {
            let mut prompt = SettingsConfirmation::new("Continue?", "", "Continue");
            assert_eq!(prompt.on_key(key, true), None);
            assert_eq!(prompt.on_key(key, false), Some(Confirm));
            assert_eq!(prompt.on_key("escape", false), Some(Cancel));
        }
    }

    #[test]
    fn moving_focus_does_not_submit_and_enter_uses_the_selected_action() {
        for (cancel, confirm) in [("left", "right"), ("tab", "tab"), ("down", "up")] {
            let mut prompt =
                SettingsConfirmation::new("Turn off?", "Requires a password.", "Turn off");
            assert_eq!(prompt.on_key(cancel, false), None);
            assert_eq!(prompt.on_key("enter", false), Some(Cancel));
            assert_eq!(prompt.on_key(confirm, false), None);
            assert_eq!(prompt.on_key("return", false), Some(Confirm));
        }
    }
}
