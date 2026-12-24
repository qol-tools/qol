use std::collections::BTreeMap;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use qol_platform::{PressEvent, PressSubscription};
use x11rb::connection::Connection;
use x11rb::protocol::res::{ClientIdMask, ClientIdSpec, ClientIdValue, ConnectionExt as _};
use x11rb::protocol::xinput::ConnectionExt as _;
use x11rb::protocol::xproto::{ConnectionExt as _, EventMask, InputFocus, Window};
use x11rb::CURRENT_TIME;

use super::clicks::{listen, Applications};
use super::{dots::existing, hierarchy::Plan, Display};

const CHECK: Duration = Duration::from_millis(50);
const LINGER: Duration = Duration::from_millis(250);

pub(super) struct Added {
    pub pointer: u16,
    pub focuses: bool,
}

struct Borrower {
    pointer: u16,
    keyboard: u16,
    focuses: bool,
    given: Window,
    application: Window,
}

struct Hold {
    pointer: u16,
    until: Instant,
}

#[derive(Default)]
struct Holds(BTreeMap<u32, Hold>);

impl Holds {
    fn take(&mut self, client: u32, pointer: u16, now: Instant) {
        let until = now + LINGER;
        self.0.insert(client, Hold { pointer, until });
    }

    fn pointers(&self) -> Vec<u16> {
        let mut pointers: Vec<u16> = self.0.values().map(|hold| hold.pointer).collect();
        pointers.sort_unstable();
        pointers.dedup();
        pointers
    }

    fn finished(&mut self, pressed: &[u16], now: Instant) -> Vec<u32> {
        let mut finished = Vec::new();
        self.0.retain(|&client, hold| {
            if pressed.contains(&hold.pointer) {
                hold.until = now + LINGER;
            }
            let kept = now < hold.until;
            if !kept {
                finished.push(client);
            }
            kept
        });
        finished
    }
}

impl Display {
    fn clients_beside(&self, window: Window) -> Result<Vec<u32>> {
        let every = ClientIdSpec {
            client: x11rb::NONE,
            mask: ClientIdMask::LOCAL_CLIENT_PID,
        };
        let clients = self.conn.res_query_client_ids(&[every])?.reply()?.ids;
        let base = !self.conn.setup().resource_id_mask;
        Ok(same_process(&clients, window & base, base))
    }

    fn takes_core_clicks(&self, pointer: u16, application: Window) -> Result<bool> {
        let windows = self.windows_below(pointer)?;
        for window in windows
            .into_iter()
            .skip_while(|&below| below != application)
        {
            let attributes = existing(self.conn.get_window_attributes(window)?.reply())?;
            if attributes
                .is_some_and(|found| found.all_event_masks.contains(EventMask::BUTTON_PRESS))
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn lead(&self, client: u32, pointer: u16) -> Result<()> {
        self.conn
            .xinput_xi_set_client_pointer(client, pointer)?
            .ignore_error();
        Ok(())
    }

    pub(super) fn keyboard_of(&self, pointer: u16) -> Result<u16> {
        self.devices()?
            .iter()
            .find(|device| device.deviceid == pointer)
            .map(|device| device.attachment)
            .context("a pointer has no keyboard")
    }

    fn focus_of(&self, keyboard: u16) -> Result<Window> {
        Ok(self.conn.xinput_xi_get_focus(keyboard)?.reply()?.focus)
    }

    fn focus(&self, keyboard: u16, window: Window) -> Result<()> {
        self.conn
            .xinput_xi_set_focus(window, CURRENT_TIME, keyboard)?
            .ignore_error();
        Ok(())
    }

    fn forget_focus(&self, keyboard: u16) -> Result<()> {
        self.focus(keyboard, InputFocus::POINTER_ROOT.into())
    }

    fn pass_focus_on(&self, borrower: &mut Borrower, keyboard: u16) -> Result<()> {
        let wanted = self.focus_of(borrower.keyboard)?;
        let asked = wanted != std::mem::replace(&mut borrower.given, wanted);
        if asked && borrower.focuses && is_window(wanted, self.root) {
            self.focus(keyboard, wanted)?;
        }
        Ok(())
    }

    pub(super) fn pressed(&self, pointer: u16) -> Result<bool> {
        let position = self.conn.xinput_xi_query_pointer(self.root, pointer)?;
        let position = existing(position.reply())?;
        Ok(position.is_some_and(|position| position.buttons.iter().any(|&bits| bits != 0)))
    }
}

fn same_process(clients: &[ClientIdValue], owner: u32, base: u32) -> Vec<u32> {
    let process = |client: &ClientIdValue| client.value.first().copied();
    let found = clients
        .iter()
        .find(|client| client.spec.client & base == owner)
        .and_then(process);
    let Some(found) = found else {
        return vec![owner];
    };
    clients
        .iter()
        .filter(|&client| process(client) == Some(found))
        .map(|client| client.spec.client)
        .collect()
}

fn is_window(focus: Window, root: Window) -> bool {
    let nowhere = [InputFocus::NONE, InputFocus::POINTER_ROOT].map(u32::from);
    focus != root && !nowhere.contains(&focus)
}

pub(super) fn follow_holds(plan: &Plan, added: &[Added]) -> Result<PressSubscription> {
    let (main, keyboard) = (plan.core, plan.keyboard);
    let display = Display::open()?;
    let applications = Applications::new(&display)?;
    let mut borrowers = Vec::new();
    for mouse in added {
        borrowers.push(Borrower {
            pointer: mouse.pointer,
            keyboard: display.keyboard_of(mouse.pointer)?,
            focuses: mouse.focuses,
            given: x11rb::NONE,
            application: x11rb::NONE,
        });
    }
    listen("qol-pointer-handover", move |presses| {
        let mut holds = Holds::default();
        let lent = lend(
            &display,
            &applications,
            (main, keyboard),
            &mut borrowers,
            &mut holds,
            &presses,
        );
        for &client in holds.0.keys() {
            display.lead(client, main)?;
        }
        display.conn.flush()?;
        lent
    })
}

fn lend(
    display: &Display,
    applications: &Applications,
    (main, keyboard): (u16, u16),
    borrowers: &mut [Borrower],
    holds: &mut Holds,
    presses: &Receiver<PressEvent>,
) -> Result<()> {
    loop {
        let press = if holds.0.is_empty() {
            presses.recv().map_err(RecvTimeoutError::from)
        } else {
            presses.recv_timeout(CHECK)
        };
        let button = match press {
            Ok(press) => press.button,
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        };
        let borrower = button.and_then(|button| {
            borrowers
                .iter_mut()
                .find(|borrower| borrower.pointer == button.pointer)
        });
        if let Some(borrower) = borrower {
            let window = match applications.below(display, borrower.pointer)? {
                Some(window) if display.takes_core_clicks(borrower.pointer, window)? => {
                    Some(window)
                }
                _ => None,
            };
            if let Some(window) = window {
                borrower.application = window;
                borrower.given = display.focus_of(keyboard)?;
                if !borrower.focuses {
                    display.forget_focus(borrower.keyboard)?;
                }
                display.focus(borrower.keyboard, borrower.given)?;
                for client in display.clients_beside(window)? {
                    display.lead(client, borrower.pointer)?;
                    holds.take(client, borrower.pointer, Instant::now());
                }
            }
        }
        let mut pressed = Vec::new();
        let held = holds.pointers();
        for borrower in borrowers.iter_mut() {
            if !held.contains(&borrower.pointer) {
                continue;
            }
            display.pass_focus_on(borrower, keyboard)?;
            if display.pressed(borrower.pointer)? {
                pressed.push(borrower.pointer);
            }
        }
        for client in holds.finished(&pressed, Instant::now()) {
            display.lead(client, main)?;
        }
        let still_held = holds.pointers();
        for borrower in borrowers.iter() {
            let pointer = borrower.pointer;
            if held.contains(&pointer) && !still_held.contains(&pointer) {
                display.release_confined(pointer, borrower.application)?;
                if !borrower.focuses {
                    display.forget_focus(borrower.keyboard)?;
                }
            }
        }
        display.conn.flush()?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_application_goes_back_to_the_main_mouse_shortly_after_the_release() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut holds = Holds::default();
        holds.take(7, 20, start);
        holds.take(8, 22, start);
        assert_eq!(holds.pointers(), [20, 22]);
        let steps: [(&str, u64, &[u16], &[u32]); 5] = [
            ("both held", 200, &[20, 22], &[]),
            ("one released", 400, &[20], &[]),
            ("the released one lingered", 450, &[20], &[8]),
            ("just released", 500, &[], &[]),
            ("lingered", 700, &[], &[7]),
        ];
        for (case, ms, pressed, expected) in steps {
            assert_eq!(holds.finished(pressed, at(ms)), expected, "case: {case}");
        }
        assert!(holds.0.is_empty());
    }

    #[test]
    fn only_a_window_of_an_application_is_worth_the_keyboard() {
        let cases = [
            ("nothing", 0, false),
            ("the pointer", 1, false),
            ("the desktop", 0x238, false),
            ("a window", 0x60_0003, true),
        ];
        for (case, focus, expected) in cases {
            assert_eq!(is_window(focus, 0x238), expected, "case: {case}");
        }
    }

    #[test]
    fn a_second_press_keeps_the_application() {
        let start = Instant::now();
        let mut holds = Holds::default();
        holds.take(7, 20, start);
        holds.take(7, 22, start + LINGER / 2);
        assert!(holds.finished(&[], start + LINGER).is_empty());
        assert_eq!(holds.pointers(), [22]);
    }

    #[test]
    fn every_connection_of_the_process_follows() {
        let client = |client: u32, value: &[u32]| ClientIdValue {
            spec: ClientIdSpec {
                client,
                mask: ClientIdMask::LOCAL_CLIENT_PID,
            },
            value: value.to_vec(),
        };
        let clients = [
            client(0x20_0000, &[50]),
            client(0x40_0000, &[60]),
            client(0x60_0000, &[50]),
            client(0x80_0000, &[]),
        ];
        let base = !0x1f_ffff;
        let cases: [(&str, u32, &[u32]); 3] = [
            ("two connections", 0x60_0000, &[0x20_0000, 0x60_0000]),
            ("no process known", 0x80_0000, &[0x80_0000]),
            ("not listed", 0xa0_0000, &[0xa0_0000]),
        ];
        for (case, owner, expected) in cases {
            assert_eq!(
                same_process(&clients, owner, base),
                expected,
                "case: {case}"
            );
        }
    }
}
