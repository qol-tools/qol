use anyhow::{ensure, Result};
use x11rb::protocol::xkb::{ConnectionExt as _, EventType, Group, MapPart, SelectEventsAux};
use x11rb::protocol::xproto::ModMask;

use super::Display;

const EVERY: u8 = 0xff;

pub(super) struct Modifiers {
    keyboard: u16,
    added: Vec<u16>,
}

impl Modifiers {
    pub fn share(display: &Display, keyboard: u16, pointers: &[u16]) -> Result<Self> {
        let mut added = Vec::new();
        for &pointer in pointers {
            added.push(display.keyboard_of(pointer)?);
        }
        let conn = &display.conn;
        ensure!(
            conn.xkb_use_extension(1, 0)?.reply()?.supported,
            "multi-cursor needs XKB 1.0"
        );
        conn.xkb_select_events(
            keyboard,
            EventType::default(),
            EventType::STATE_NOTIFY,
            MapPart::default(),
            MapPart::default(),
            &SelectEventsAux::new(),
        )?
        .check()?;
        let modifiers = Self { keyboard, added };
        let held = conn.xkb_get_state(keyboard)?.reply()?.mods;
        modifiers.pass_on(display, held)?;
        Ok(modifiers)
    }

    pub fn changed(&self, display: &Display, device: u8, held: ModMask) -> Result<()> {
        if u16::from(device) == self.keyboard {
            self.pass_on(display, held)?;
        }
        Ok(())
    }

    fn pass_on(&self, display: &Display, held: ModMask) -> Result<()> {
        for &keyboard in &self.added {
            display
                .conn
                .xkb_latch_lock_state(
                    keyboard,
                    ModMask::from(EVERY),
                    held,
                    false,
                    Group::M1,
                    ModMask::from(0u8),
                    false,
                    0,
                )?
                .ignore_error();
        }
        Ok(())
    }
}
