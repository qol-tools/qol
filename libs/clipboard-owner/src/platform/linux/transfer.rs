use std::time::{Duration, Instant};

use anyhow::Result;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ConnectionExt as _, GetPropertyReply, Property, Window,
};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;

use super::holder::wait_readable;

const TRANSFER_PROPERTY: &[u8] = b"QOL_CLIPBOARD_TRANSFER";
const ANSWER_TIMEOUT: Duration = Duration::from_secs(1);

pub struct X11Transfer {
    window: Window,
    clipboard: Atom,
    incr: Atom,
    property: Atom,
    limit: usize,
}

impl X11Transfer {
    pub fn new(conn: &RustConnection, window: Window, limit: usize) -> Result<Self> {
        let intern =
            |name: &[u8]| -> Result<Atom> { Ok(conn.intern_atom(false, name)?.reply()?.atom) };
        Ok(Self {
            window,
            clipboard: intern(b"CLIPBOARD")?,
            incr: intern(b"INCR")?,
            property: intern(TRANSFER_PROPERTY)?,
            limit,
        })
    }

    pub fn read(
        &self,
        conn: &RustConnection,
        target: Atom,
        time: u32,
        mut set_aside: impl FnMut(Event) -> Result<()>,
    ) -> Result<Option<Vec<u8>>> {
        conn.convert_selection(self.window, self.clipboard, target, self.property, time)?;
        conn.flush()?;
        let answer = wait_for(conn, &mut set_aside, |event| {
            matches!(event, Event::SelectionNotify(notify)
                if notify.requestor == self.window
                    && notify.selection == self.clipboard
                    && notify.target == target)
        })?;
        let Some(Event::SelectionNotify(answer)) = answer else {
            return Ok(None);
        };
        if answer.property == x11rb::NONE {
            return Ok(None);
        }
        let first = self.take(conn)?;
        if first.type_ != self.incr {
            return Ok(Some(first.value));
        }
        self.read_in_parts(conn, &mut set_aside)
    }

    fn read_in_parts(
        &self,
        conn: &RustConnection,
        set_aside: &mut impl FnMut(Event) -> Result<()>,
    ) -> Result<Option<Vec<u8>>> {
        let mut data = Vec::new();
        loop {
            let part = wait_for(conn, set_aside, |event| {
                matches!(event, Event::PropertyNotify(change)
                    if change.window == self.window
                        && change.atom == self.property
                        && change.state == Property::NEW_VALUE)
            })?;
            if part.is_none() {
                return Ok(None);
            }
            let value = self.take(conn)?.value;
            if value.is_empty() {
                return Ok(Some(data));
            }
            data.extend_from_slice(&value);
            if data.len() > self.limit {
                log::debug!("clipboard transfer exceeds {} bytes; skipped", self.limit);
                return Ok(None);
            }
        }
    }

    fn take(&self, conn: &RustConnection) -> Result<GetPropertyReply> {
        Ok(conn
            .get_property(
                true,
                self.window,
                self.property,
                AtomEnum::ANY,
                0,
                (self.limit / 4) as u32,
            )?
            .reply()?)
    }
}

fn wait_for(
    conn: &RustConnection,
    set_aside: &mut impl FnMut(Event) -> Result<()>,
    wanted: impl Fn(&Event) -> bool,
) -> Result<Option<Event>> {
    let deadline = Instant::now() + ANSWER_TIMEOUT;
    loop {
        match conn.poll_for_event()? {
            Some(event) if wanted(&event) => return Ok(Some(event)),
            Some(event) => set_aside(event)?,
            None if Instant::now() >= deadline => return Ok(None),
            None => wait_readable(conn, Some(deadline))?,
        }
    }
}
