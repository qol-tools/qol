use std::time::Duration;

use anyhow::Result;
use qol_platform::{PressSubscription, PressedButton};
use qol_windowing::foreground::{self, Event, Hazard, Lead, Request, Target};
use qol_windowing::WindowId;

use super::clicks::{listen, Applications};
use super::Display;

const PATIENCE: Duration = Duration::from_millis(500);

fn takes_focus(button: PressedButton, pointers: &[u16]) -> bool {
    (1..=3).contains(&button.number) && pointers.contains(&button.pointer)
}

pub(super) fn follow_clicks(pointers: Vec<u16>) -> Result<Option<PressSubscription>> {
    if pointers.is_empty() {
        return Ok(None);
    }
    let display = Display::open()?;
    let applications = Applications::new(&display)?;
    let subscription = listen("qol-click-focus", move |presses| {
        for button in presses.into_iter().filter_map(|press| press.button) {
            if !takes_focus(button, &pointers) {
                continue;
            }
            let Some(window) = applications.below(&display, button.pointer)? else {
                continue;
            };
            foreground::request(
                Request {
                    target: Target::Window(WindowId::from_u32(window)),
                    lead: Lead::Assert,
                    hazard: Hazard::None,
                    patience: PATIENCE,
                },
                |_: &Event| {},
            );
        }
        Ok(())
    })?;
    Ok(Some(subscription))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_main_button_of_a_focusing_mouse_takes_the_focus() {
        let cases = [
            ("left", 20, 1, true),
            ("right", 20, 3, true),
            ("wheel", 20, 4, false),
            ("side button", 20, 8, false),
            ("another mouse", 2, 1, false),
        ];
        for (case, pointer, number, expected) in cases {
            let button = PressedButton { pointer, number };
            assert_eq!(takes_focus(button, &[20, 22]), expected, "case: {case}");
        }
    }
}
