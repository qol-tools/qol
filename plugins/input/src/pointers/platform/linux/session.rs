use std::sync::{Arc, Weak};
use std::time::SystemTime;

use anyhow::{ensure, Context, Result};
use qol_platform::native::cursor::CursorInUse;
use serde::{de::DeserializeOwned, Serialize};
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use signal_hook::iterator::Signals;
use x11rb::connection::Connection;
use x11rb::protocol::xinput::{ConnectionExt as _, EventMask as XISelection, XIEventMask};
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ClientMessageEvent, ConnectionExt as _, CreateWindowAux, EventMask, PropMode,
    Window, WindowClass,
};
use x11rb::wrapper::ConnectionExt as _;
use x11rb::CURRENT_TIME;

use super::hierarchy::{unnoticed, Plan};
use super::{dots, focus, handover, keys, Display};
use crate::pointers::{Dot, Mouse};

const SESSION: &[u8] = b"_QOL_INPUT_POINTER_SESSION_V1";
const REMOVED: &[u8] = b"_QOL_INPUT_POINTERS_REMOVED_V1";

pub(crate) struct Remote {
    display: Weak<Display>,
    window: Window,
}

impl Remote {
    pub(crate) fn stop(&self) {
        let Some(display) = self.display.upgrade() else {
            return;
        };
        if let Err(error) = display.wake(self.window) {
            log::warn!("could not ask the cursors to stop: {error:#}");
        }
    }

    pub(crate) fn paint(&self, cursor: usize, dot: Dot) {
        let Some(display) = self.display.upgrade() else {
            return;
        };
        if let Err(error) = display.tell(self.window, Order::Paint(cursor, dot)) {
            log::warn!("could not repaint a cursor dot: {error:#}");
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Order {
    Stop,
    Paint(usize, Dot),
}

impl Order {
    const PAINT: u32 = 1;

    fn message(self) -> [u32; 5] {
        match self {
            Self::Stop => [0; 5],
            Self::Paint(cursor, dot) => [
                Self::PAINT,
                cursor as u32,
                dot.color,
                u32::from(dot.size),
                0,
            ],
        }
    }

    pub(super) fn read(message: [u32; 5]) -> Self {
        let [Self::PAINT, cursor, color, size, _] = message else {
            return Self::Stop;
        };
        let size = size as u16;
        Self::Paint(cursor as usize, Dot { color, size })
    }
}

impl Display {
    fn atom(&self, existing: bool, name: &[u8]) -> Result<Atom> {
        Ok(self.conn.intern_atom(existing, name)?.reply()?.atom)
    }

    fn owner(&self, atom: Atom) -> Result<Window> {
        Ok(self.conn.get_selection_owner(atom)?.reply()?.owner)
    }

    fn saved<T: DeserializeOwned>(&self, atom: Atom) -> Result<Option<T>> {
        let saved = self
            .conn
            .get_property(false, self.root, atom, AtomEnum::STRING, 0, 4096)?
            .reply()?;
        if saved.type_ == x11rb::NONE {
            return Ok(None);
        }
        ensure!(
            saved.bytes_after == 0 && saved.format == 8,
            "invalid cursor recovery record"
        );
        Ok(Some(serde_json::from_slice(&saved.value)?))
    }

    fn save(&self, atom: Atom, value: &impl Serialize) -> Result<()> {
        let value = serde_json::to_vec(value)?;
        self.conn
            .change_property8(PropMode::REPLACE, self.root, atom, AtomEnum::STRING, &value)?
            .check()?;
        Ok(())
    }

    fn restore(&self, atom: Atom, plan: &Plan) -> Result<()> {
        let restored = plan.restore(self);
        self.save(self.atom(false, REMOVED)?, &SystemTime::now())?;
        CursorInUse::on(&self.conn).withdraw(&self.conn, self.root)?;
        restored?;
        self.conn.delete_property(self.root, atom)?.check()?;
        Ok(())
    }

    fn wait_until_removal_is_noticed(&self) -> Result<()> {
        let removed: Option<SystemTime> = self.saved(self.atom(false, REMOVED)?)?;
        if let Some(removed) = removed {
            std::thread::sleep(unnoticed(removed, SystemTime::now()));
        }
        Ok(())
    }

    fn claim(&self, atom: Atom, window: Window, selected: &[u16]) -> Result<Plan> {
        ensure!(
            self.owner(atom)? == x11rb::NONE,
            "another multi-cursor session is active"
        );
        ensure!(
            self.saved::<Plan>(atom)?.is_none(),
            "cursors of an earlier session are left, try again"
        );
        let token = Plan::token(SystemTime::now())?;
        let plan = Plan::new(&self.devices()?, selected, token)?;
        self.conn
            .set_selection_owner(window, atom, CURRENT_TIME)?
            .check()?;
        ensure!(
            self.owner(atom)? == window,
            "cannot claim multi-cursor session"
        );
        self.save(atom, &plan)?;
        Ok(plan)
    }

    pub(super) fn message_window(&self) -> Result<Window> {
        let window = self.conn.generate_id()?;
        self.conn
            .create_window(
                0,
                window,
                self.root,
                0,
                0,
                1,
                1,
                0,
                WindowClass::INPUT_ONLY,
                0,
                &CreateWindowAux::new(),
            )?
            .check()?;
        Ok(window)
    }

    pub(super) fn wake(&self, window: Window) -> Result<()> {
        self.tell(window, Order::Stop)
    }

    fn tell(&self, window: Window, order: Order) -> Result<()> {
        let event = ClientMessageEvent::new(32, window, AtomEnum::NONE, order.message());
        self.conn
            .send_event(false, window, EventMask::NO_EVENT, event)?
            .check()?;
        Ok(())
    }

    fn control_window(&self) -> Result<Window> {
        let window = self.message_window()?;
        self.conn
            .xinput_xi_select_events(
                self.root,
                &[
                    XISelection {
                        deviceid: 0,
                        mask: vec![XIEventMask::HIERARCHY],
                    },
                    XISelection {
                        deviceid: 1,
                        mask: vec![XIEventMask::RAW_MOTION | XIEventMask::RAW_BUTTON_RELEASE],
                    },
                ],
            )?
            .check()?;
        Ok(window)
    }
}

pub(super) fn recover(display: &Display) -> Result<()> {
    let atom = display.atom(true, SESSION)?;
    if atom == x11rb::NONE {
        return Ok(());
    }
    if display.owner(atom)? != x11rb::NONE {
        return Ok(());
    }
    let Some(plan) = display.saved::<Plan>(atom)? else {
        return Ok(());
    };
    std::thread::sleep(unnoticed(plan.created(), SystemTime::now()));
    display.exclusive(|| {
        if display.owner(atom)? != x11rb::NONE {
            return Ok(());
        }
        display.restore(atom, &plan)?;
        for button in 1..=3 {
            display.press(plan.core, button, false)?;
        }
        display.set_cursor_everywhere(plan.core, x11rb::NONE)
    })
}

pub(super) fn stop_on_signal(remote: Remote) -> Result<()> {
    let mut signals = Signals::new([SIGINT, SIGTERM, SIGHUP])?;
    std::thread::Builder::new()
        .name("pointer-stop".into())
        .spawn(move || {
            if signals.forever().next().is_some() {
                remote.stop();
            }
        })?;
    Ok(())
}

pub(super) fn run(
    display: Display,
    mice: &[Mouse],
    dots: &[Dot],
    started: impl FnOnce(Remote) -> Result<()>,
) -> Result<()> {
    let display = Arc::new(display);
    let selected: Vec<u16> = mice.iter().map(|mouse| mouse.id).collect();
    let window = display.control_window()?;
    let atom = display.atom(false, SESSION)?;
    started(Remote {
        display: Arc::downgrade(&display),
        window,
    })?;
    recover(&display)?;
    display.wait_until_removal_is_noticed()?;
    let (plan, pointers) = display.exclusive(|| {
        let plan = display.claim(atom, window, &selected)?;
        let pointers = plan.start(&display);
        Ok((plan, pointers))
    })?;
    let session =
        pointers.and_then(|pointers| follow(&display, &plan, &pointers, mice, dots, window));
    std::thread::sleep(unnoticed(plan.created(), SystemTime::now()));
    display
        .exclusive(|| {
            ensure!(
                display.owner(atom)? == window,
                "multi-cursor ownership changed"
            );
            display.restore(atom, &plan)?;
            display
                .conn
                .set_selection_owner(x11rb::NONE, atom, CURRENT_TIME)?
                .check()?;
            Ok(())
        })
        .with_context(|| match &session {
            Ok(()) => "could not restore the pointer assignments".to_owned(),
            Err(error) => format!("could not restore the pointer assignments after {error:#}"),
        })?;
    session
}

fn follow(
    display: &Display,
    plan: &Plan,
    pointers: &[u16],
    mice: &[Mouse],
    dots: &[Dot],
    window: Window,
) -> Result<()> {
    let focusing = pointers.iter().zip(mice).filter(|(_, mouse)| mouse.focus);
    let _clicks = focus::follow_clicks(focusing.map(|(&pointer, _)| pointer).collect())?;
    let added: Vec<_> = pointers
        .iter()
        .zip(mice)
        .map(|(&pointer, mouse)| handover::Added {
            pointer,
            focuses: mouse.focus,
        })
        .collect();
    let _holds = handover::follow_holds(plan, &added)?;
    keys::repeating(plan.keyboard, || {
        dots::track(display, plan, pointers, dots, window)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_order_arrives_as_it_was_sent() {
        let dot = Dot {
            color: 0xffffff,
            size: 32,
        };
        for order in [Order::Stop, Order::Paint(0, dot), Order::Paint(5, dot)] {
            assert_eq!(Order::read(order.message()), order);
        }
    }
}
