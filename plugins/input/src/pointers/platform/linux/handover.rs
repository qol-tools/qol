use std::collections::BTreeMap;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use anyhow::Result;
use qol_platform::{PressEvent, PressSubscription};
use x11rb::connection::Connection;
use x11rb::protocol::res::{ClientIdMask, ClientIdSpec, ClientIdValue, ConnectionExt as _};
use x11rb::protocol::xinput::ConnectionExt as _;
use x11rb::protocol::xproto::Window;

use super::clicks::{listen, Applications};
use super::Display;

const CHECK: Duration = Duration::from_millis(50);
const LINGER: Duration = Duration::from_millis(250);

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

    fn lead(&self, client: u32, pointer: u16) -> Result<()> {
        self.conn
            .xinput_xi_set_client_pointer(client, pointer)?
            .ignore_error();
        Ok(())
    }

    fn pressed(&self, pointer: u16) -> Result<bool> {
        let position = self.conn.xinput_xi_query_pointer(self.root, pointer)?;
        let position = super::dots::existing(position.reply())?;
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

pub(super) fn follow_holds(pointers: Vec<u16>) -> Result<PressSubscription> {
    let display = Display::open()?;
    let applications = Applications::new(&display)?;
    listen("qol-pointer-handover", move |presses| {
        lend(&display, &applications, &pointers, &presses)
    })
}

fn lend(
    display: &Display,
    applications: &Applications,
    pointers: &[u16],
    presses: &Receiver<PressEvent>,
) -> Result<()> {
    let main = display
        .conn
        .xinput_xi_get_client_pointer(x11rb::NONE)?
        .reply()?
        .deviceid;
    let mut holds = Holds::default();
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
        if let Some(button) = button.filter(|button| pointers.contains(&button.pointer)) {
            if let Some(window) = applications.below(display, button.pointer)? {
                for client in display.clients_beside(window)? {
                    display.lead(client, button.pointer)?;
                    holds.take(client, button.pointer, Instant::now());
                }
            }
        }
        let mut pressed = Vec::new();
        for pointer in holds.pointers() {
            if display.pressed(pointer)? {
                pressed.push(pointer);
            }
        }
        for client in holds.finished(&pressed, Instant::now()) {
            display.lead(client, main)?;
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
