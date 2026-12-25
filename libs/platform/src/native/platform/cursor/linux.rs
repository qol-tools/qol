use x11rb::connection::Connection;
use x11rb::errors::ReplyError;
use x11rb::protocol::xinput::{ConnectionExt as _, XIQueryPointerReply};
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ConnectionExt as _, KeyButMask, PropMode, QueryPointerReply, Window,
};
use x11rb::wrapper::ConnectionExt as _;

const CURSOR_IN_USE: &[u8] = b"_QOL_CURSOR_IN_USE";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pointer {
    pub root: (i32, i32),
    pub window: (i32, i32),
    buttons: u32,
}

impl Pointer {
    pub fn of(conn: &impl Connection, pointer: u16, window: Window) -> Option<Self> {
        let reply = conn.xinput_xi_query_pointer(window, pointer).ok()?;
        Some(reply.reply().ok()?.into())
    }

    pub fn pressed(&self, button: u8) -> bool {
        self.buttons & 1u32.checked_shl(button.into()).unwrap_or_default() != 0
    }
}

impl From<QueryPointerReply> for Pointer {
    fn from(reply: QueryPointerReply) -> Self {
        let held = u16::from(reply.mask);
        let buttons = [
            KeyButMask::BUTTON1,
            KeyButMask::BUTTON2,
            KeyButMask::BUTTON3,
            KeyButMask::BUTTON4,
            KeyButMask::BUTTON5,
        ];
        Self {
            root: (reply.root_x.into(), reply.root_y.into()),
            window: (reply.win_x.into(), reply.win_y.into()),
            buttons: (1..)
                .zip(buttons)
                .filter(|&(_, mask)| held & u16::from(mask) != 0)
                .fold(0, |bits, (button, _)| bits | 1 << button),
        }
    }
}

impl From<XIQueryPointerReply> for Pointer {
    fn from(reply: XIQueryPointerReply) -> Self {
        Self {
            root: (reply.root_x >> 16, reply.root_y >> 16),
            window: (reply.win_x >> 16, reply.win_y >> 16),
            buttons: reply.buttons.first().copied().unwrap_or_default(),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct CursorInUse(Atom);

impl CursorInUse {
    pub fn on(conn: &impl Connection) -> Self {
        let atom = conn
            .intern_atom(false, CURSOR_IN_USE)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .map_or(x11rb::NONE, |reply| reply.atom);
        Self(atom)
    }

    pub fn read(self, conn: &impl Connection, root: Window, window: Window) -> Option<Pointer> {
        self.published(conn, root)
            .and_then(|id| Pointer::of(conn, id, window))
            .or_else(|| {
                let reply = conn.query_pointer(window).ok()?.reply().ok()?;
                Some(reply.into())
            })
    }

    pub fn warp(
        self,
        conn: &impl Connection,
        root: Window,
        (x, y): (i16, i16),
    ) -> Result<(), ReplyError> {
        if let Some(id) = self.published(conn, root) {
            let (x, y) = (i32::from(x) << 16, i32::from(y) << 16);
            let warped = conn
                .xinput_xi_warp_pointer(x11rb::NONE, root, 0, 0, 0, 0, x, y, id)?
                .check();
            if warped.is_ok() {
                return Ok(());
            }
        }
        conn.warp_pointer(x11rb::NONE, root, 0, 0, 0, 0, x, y)?
            .check()
    }

    pub fn publish(
        self,
        conn: &impl Connection,
        root: Window,
        pointer: u16,
    ) -> Result<(), ReplyError> {
        conn.change_property32(
            PropMode::REPLACE,
            root,
            self.0,
            AtomEnum::CARDINAL,
            &[pointer.into()],
        )?
        .check()
    }

    pub fn withdraw(self, conn: &impl Connection, root: Window) -> Result<(), ReplyError> {
        conn.delete_property(root, self.0)?.check()
    }

    fn published(self, conn: &impl Connection, root: Window) -> Option<u16> {
        if self.0 == x11rb::NONE {
            return None;
        }
        let property = conn
            .get_property(false, root, self.0, AtomEnum::CARDINAL, 0, 1)
            .ok()?
            .reply()
            .ok()?;
        let id = property.value32()?.next()?;
        u16::try_from(id).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_replies_name_the_same_button_and_place() {
        for (button, mask) in [
            (1, KeyButMask::BUTTON1),
            (2, KeyButMask::BUTTON2),
            (3, KeyButMask::BUTTON3),
            (5, KeyButMask::BUTTON5),
        ] {
            let core = Pointer::from(QueryPointerReply {
                root_x: 1921,
                root_y: -4,
                win_x: 3,
                win_y: 7,
                mask: mask | KeyButMask::SHIFT,
                ..Default::default()
            });
            let added = Pointer::from(XIQueryPointerReply {
                root_x: (1921 << 16) + 9,
                root_y: -4 << 16,
                win_x: 3 << 16,
                win_y: 7 << 16,
                buttons: vec![1 << button],
                ..Default::default()
            });
            assert_eq!(core, added, "button {button}");
            assert!(core.pressed(button));
            assert!(!core.pressed(button + 1));
        }
    }
}
