use anyhow::{Context, Result};
use qol_windowing::platform::linux::active_window::ActiveWindow;
use x11rb::connection::Connection;
use x11rb::protocol::xinput::{self, ConnectionExt as _, EventMask as XISelection, XIEventMask};
use x11rb::protocol::xproto::{
    ChangeWindowAttributesAux, ConnectionExt as _, EventMask, KeyButMask, KeyPressEvent, Window,
    KEY_PRESS_EVENT, KEY_RELEASE_EVENT,
};
use x11rb::protocol::Event;

use super::chromium::Programs;
use super::{dots::existing, Display};

struct Repeater<'a> {
    display: &'a Display,
    keyboard: u16,
    active: ActiveWindow,
    programs: Programs,
    seen: Option<Window>,
    typed: Option<Window>,
}

impl<'a> Repeater<'a> {
    fn new(display: &'a Display, keyboard: u16) -> Result<Self> {
        let attributes = ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE);
        display
            .conn
            .change_window_attributes(display.root, &attributes)?
            .check()?;
        Ok(Self {
            display,
            keyboard,
            active: ActiveWindow::on(&display.conn).context("no active window to follow")?,
            programs: Programs::default(),
            seen: None,
            typed: None,
        })
    }

    fn run(&mut self, control: Window) -> Result<()> {
        let conn = &self.display.conn;
        self.follow_active()?;
        loop {
            conn.flush()?;
            match conn.wait_for_event()? {
                Event::ClientMessage(event) if event.window == control => return Ok(()),
                Event::PropertyNotify(_) => self.follow_active()?,
                Event::XinputKeyPress(event) => self.repeat(KEY_PRESS_EVENT, &event)?,
                Event::XinputKeyRelease(event) => self.repeat(KEY_RELEASE_EVENT, &event)?,
                _ => (),
            }
        }
    }

    fn follow_active(&mut self) -> Result<()> {
        let active = self.active.read(&self.display.conn, self.display.root);
        if active == std::mem::replace(&mut self.seen, active) {
            return Ok(());
        }
        if let Some(left) = self.typed.take() {
            self.listen(left, Vec::new())?;
        }
        if let Some(window) = active.filter(|&window| self.misses_keys(window)) {
            let keys = XIEventMask::KEY_PRESS | XIEventMask::KEY_RELEASE;
            self.listen(window, vec![keys])?;
            self.typed = Some(window);
        }
        Ok(())
    }

    fn misses_keys(&mut self, window: Window) -> bool {
        self.asks_chromium(window).unwrap_or_else(|error| {
            log::warn!("cannot tell whether window {window:#x} takes the keyboard: {error:#}");
            false
        })
    }

    fn asks_chromium(&mut self, window: Window) -> Result<bool> {
        let attributes = existing(self.display.conn.get_window_attributes(window)?.reply())?;
        let takes_core_keys =
            attributes.is_some_and(|found| found.all_event_masks.contains(EventMask::KEY_PRESS));
        if !takes_core_keys {
            return Ok(false);
        }
        let Some(process) = self.display.process(window)? else {
            return Ok(false);
        };
        Ok(self.programs.hears_one_keyboard(process)?)
    }

    fn listen(&self, window: Window, mask: Vec<XIEventMask>) -> Result<()> {
        let selection = XISelection {
            deviceid: self.keyboard,
            mask,
        };
        self.display
            .conn
            .xinput_xi_select_events(window, &[selection])?
            .ignore_error();
        Ok(())
    }

    fn repeat(&self, kind: u8, event: &xinput::KeyPressEvent) -> Result<()> {
        self.display
            .conn
            .send_event(
                false,
                event.event,
                EventMask::NO_EVENT,
                as_core(kind, event),
            )?
            .ignore_error();
        Ok(())
    }
}

fn as_core(kind: u8, event: &xinput::KeyPressEvent) -> KeyPressEvent {
    let pixel = |position: i32| (position >> 16) as i16;
    KeyPressEvent {
        response_type: kind,
        detail: event.detail as u8,
        sequence: 0,
        time: event.time,
        root: event.root,
        event: event.event,
        child: event.child,
        root_x: pixel(event.root_x),
        root_y: pixel(event.root_y),
        event_x: pixel(event.event_x),
        event_y: pixel(event.event_y),
        state: state(event.mods.effective, event.group.effective),
        same_screen: true,
    }
}

fn state(modifiers: u32, layout: u8) -> KeyButMask {
    KeyButMask::from(u16::from(modifiers as u8) | (u16::from(layout & 3) << 13))
}

struct Stop<'a> {
    display: &'a Display,
    control: Window,
}

impl Drop for Stop<'_> {
    fn drop(&mut self) {
        if let Err(error) = self.display.wake(self.control) {
            log::warn!("cannot stop repeating keys: {error:#}");
        }
    }
}

pub(super) fn repeating<T>(keyboard: u16, session: impl FnOnce() -> Result<T>) -> Result<T> {
    let display = Display::open()?;
    let control = display.message_window()?;
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("qol-key-repeat".into())
            .spawn_scoped(scope, || {
                let repeated = Repeater::new(&display, keyboard)
                    .and_then(|mut repeater| repeater.run(control));
                if let Err(error) = repeated {
                    log::warn!("keys no longer reach older Chromium apps: {error:#}");
                }
            })?;
        let _stop = Stop {
            display: &display,
            control,
        };
        session()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_core_key_names_the_held_modifiers_and_the_layout() {
        let cases = [
            ("nothing held", 0, 0, 0),
            ("shift", 1, 0, 0x1),
            ("AltGr on the second layout", 0x80, 1, 0x2080),
            ("a virtual modifier", 0x1_0004, 0, 0x4),
            ("the fourth layout", 0, 3, 0x6000),
        ];
        for (case, modifiers, layout, expected) in cases {
            assert_eq!(
                u16::from(state(modifiers, layout)),
                expected,
                "case: {case}"
            );
        }
    }
}
