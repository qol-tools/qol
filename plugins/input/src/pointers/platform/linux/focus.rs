use std::time::Duration;

use anyhow::Result;
use qol_platform::{PressSubscription, PressedButton};
use qol_runtime::{MonitorBounds, PlatformStateClient};
use qol_windowing::foreground::{self, Event, Hazard, Lead, Request, Target};
use qol_windowing::WindowId;
use x11rb::protocol::xinput::ConnectionExt as _;

use super::clicks::{listen, Applications};
use super::{dots::existing, Display};

const PATIENCE: Duration = Duration::from_millis(500);

fn takes_focus(button: PressedButton, pointers: &[u16]) -> bool {
    (1..=3).contains(&button.number) && pointers.contains(&button.pointer)
}

fn monitor_at(monitors: &[MonitorBounds], x: f32, y: f32) -> Option<usize> {
    monitors.iter().position(|monitor| {
        (monitor.x..monitor.x + monitor.width).contains(&x)
            && (monitor.y..monitor.y + monitor.height).contains(&y)
    })
}

fn activate_screen(display: &Display, pointer: u16) -> Result<()> {
    let at = display
        .conn
        .xinput_xi_query_pointer(display.root, pointer)?;
    let Some(at) = existing(at.reply())? else {
        return Ok(());
    };
    let (x, y) = ((at.root_x >> 16) as f32, (at.root_y >> 16) as f32);
    let tray = PlatformStateClient::from_env();
    let clicked = tray
        .get_state()
        .and_then(|state| monitor_at(&state.monitors, x, y));
    if let Some(monitor) = clicked {
        tray.set_focus(monitor);
    }
    Ok(())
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
            if applications
                .fullscreen_below(&display, button.pointer)?
                .is_some()
            {
                continue;
            }
            activate_screen(&display, button.pointer)?;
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
    fn a_click_belongs_to_the_screen_under_it() {
        let screen = |x, width| MonitorBounds {
            x,
            y: 0.0,
            width,
            height: 800.0,
        };
        let screens = [screen(0.0, 640.0), screen(640.0, 640.0)];
        for (x, y, expected) in [
            (0.0, 0.0, Some(0)),
            (639.0, 799.0, Some(0)),
            (640.0, 0.0, Some(1)),
            (1280.0, 0.0, None),
            (10.0, 800.0, None),
        ] {
            assert_eq!(monitor_at(&screens, x, y), expected, "at {x},{y}");
        }
    }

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
