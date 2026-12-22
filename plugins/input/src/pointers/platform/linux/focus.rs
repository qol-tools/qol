use std::time::Duration;

use anyhow::{anyhow, Result};
use qol_platform::{PressEvent, PressSubscription, PressedButton};
use qol_windowing::foreground::{self, Event, Hazard, Lead, Request, Target};
use qol_windowing::WindowId;
use x11rb::protocol::xproto::{Atom, AtomEnum, ConnectionExt as _, Window};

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
    let focus = ClickFocus::new(&display)?;
    let (subscription, presses) = qol_platform::watch_presses()
        .map_err(|refusal| anyhow!("mouse clicks cannot be observed: {refusal:?}"))?;
    let follow = move |PressEvent { button, .. }| -> Result<()> {
        let Some(button) = button.filter(|&button| takes_focus(button, &pointers)) else {
            return Ok(());
        };
        focus.clicked(&display, &display.windows_below(button.pointer)?)
    };
    std::thread::Builder::new()
        .name("qol-click-focus".into())
        .spawn(move || {
            if let Err(error) = presses.into_iter().try_for_each(follow) {
                log::warn!("clicks of added mice no longer focus windows: {error:#}");
            }
        })?;
    Ok(Some(subscription))
}

struct ClickFocus {
    managed: Atom,
    kind: Atom,
    dock: Atom,
}

impl ClickFocus {
    fn new(display: &Display) -> Result<Self> {
        let atom = |name: &[u8]| -> Result<Atom> {
            Ok(display.conn.intern_atom(false, name)?.reply()?.atom)
        };
        Ok(Self {
            managed: atom(b"WM_STATE")?,
            kind: atom(b"_NET_WM_WINDOW_TYPE")?,
            dock: atom(b"_NET_WM_WINDOW_TYPE_DOCK")?,
        })
    }

    fn clicked(&self, display: &Display, below: &[Window]) -> Result<()> {
        let Some(window) = self.application(display, below)? else {
            return Ok(());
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
        Ok(())
    }

    fn application(&self, display: &Display, below: &[Window]) -> Result<Option<Window>> {
        for &window in below {
            if self.property(display, window, self.managed)?.is_empty() {
                continue;
            }
            let docked = self
                .property(display, window, self.kind)?
                .contains(&self.dock);
            return Ok((!docked).then_some(window));
        }
        Ok(None)
    }

    fn property(&self, display: &Display, window: Window, name: Atom) -> Result<Vec<u32>> {
        let property = display
            .conn
            .get_property(false, window, name, AtomEnum::ANY, 0, 16)?;
        let reply = super::dots::existing(property.reply())?;
        Ok(reply
            .and_then(|reply| Some(reply.value32()?.collect()))
            .unwrap_or_default())
    }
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
