use std::time::{Duration, Instant};

use x11rb::connection::Connection;
use x11rb::errors::ReplyOrIdError;
use x11rb::protocol::xfixes::{ConnectionExt as _, SelectionEventMask, SelectionNotifyEvent};
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ConnectionExt as _, CreateWindowAux, PropMode, Window, WindowClass,
};
use x11rb::wrapper::ConnectionExt as _;
use x11rb::{COPY_DEPTH_FROM_PARENT, COPY_FROM_PARENT, CURRENT_TIME, NONE};

const PICTURE_TAKEN: &[u8] = b"_QOL_SCREEN_PICTURE";
const CURSORS_DRAWN: &[u8] = b"_QOL_CURSORS_DRAWN";
const OPACITY: &[u8] = b"_NET_WM_WINDOW_OPACITY";
const ANSWER_LIMIT: Duration = Duration::from_millis(150);
const ANSWER_POLL: Duration = Duration::from_millis(2);
const SCREEN_REDRAW: Duration = Duration::from_millis(48);

fn atom(conn: &impl Connection, name: &[u8]) -> Result<Atom, ReplyOrIdError> {
    Ok(conn.intern_atom(false, name)?.reply()?.atom)
}

fn owner(conn: &impl Connection, selection: Atom) -> Result<Window, ReplyOrIdError> {
    Ok(conn.get_selection_owner(selection)?.reply()?.owner)
}

fn holder(conn: &impl Connection, root: Window) -> Result<Window, ReplyOrIdError> {
    let window = conn.generate_id()?;
    conn.create_window(
        COPY_DEPTH_FROM_PARENT,
        window,
        root,
        -1,
        -1,
        1,
        1,
        0,
        WindowClass::INPUT_ONLY,
        COPY_FROM_PARENT,
        &CreateWindowAux::new(),
    )?
    .check()?;
    Ok(window)
}

pub struct ScreenPicture<'c, C: Connection> {
    conn: &'c C,
    window: Window,
}

impl<'c, C: Connection> ScreenPicture<'c, C> {
    pub fn without_drawn_cursors(
        conn: &'c C,
        root: Window,
    ) -> Result<Option<Self>, ReplyOrIdError> {
        let drawn = atom(conn, CURSORS_DRAWN)?;
        if owner(conn, drawn)? == NONE {
            return Ok(None);
        }
        let taken = atom(conn, PICTURE_TAKEN)?;
        let picture = Self {
            conn,
            window: holder(conn, root)?,
        };
        conn.set_selection_owner(picture.window, taken, CURRENT_TIME)?
            .check()?;
        let asked = Instant::now();
        while owner(conn, drawn)? != NONE && asked.elapsed() < ANSWER_LIMIT {
            std::thread::sleep(ANSWER_POLL);
        }
        std::thread::sleep(SCREEN_REDRAW);
        Ok(Some(picture))
    }
}

impl<C: Connection> Drop for ScreenPicture<'_, C> {
    fn drop(&mut self) {
        let released = self
            .conn
            .destroy_window(self.window)
            .and_then(|_| self.conn.flush());
        if let Err(error) = released {
            log::debug!("the X11 connection closed before the screen picture ended: {error}");
        }
    }
}

pub struct DrawnCursors {
    window: Window,
    taken: Atom,
    drawn: Atom,
    opacity: Atom,
    overlays: Vec<Window>,
}

impl DrawnCursors {
    pub fn on(
        conn: &impl Connection,
        root: Window,
        overlays: Vec<Window>,
    ) -> Result<Self, ReplyOrIdError> {
        let cursors = Self {
            window: holder(conn, root)?,
            taken: atom(conn, PICTURE_TAKEN)?,
            drawn: atom(conn, CURSORS_DRAWN)?,
            opacity: atom(conn, OPACITY)?,
            overlays,
        };
        let changes = SelectionEventMask::SET_SELECTION_OWNER
            | SelectionEventMask::SELECTION_WINDOW_DESTROY
            | SelectionEventMask::SELECTION_CLIENT_CLOSE;
        conn.xfixes_select_selection_input(cursors.window, cursors.taken, changes)?
            .check()?;
        cursors.show(conn, owner(conn, cursors.taken)? == NONE)?;
        Ok(cursors)
    }

    pub fn follow(
        &self,
        conn: &impl Connection,
        event: &SelectionNotifyEvent,
    ) -> Result<(), ReplyOrIdError> {
        if event.selection == self.taken {
            self.show(conn, event.owner == NONE)?;
        }
        Ok(())
    }

    fn show(&self, conn: &impl Connection, visible: bool) -> Result<(), ReplyOrIdError> {
        for &overlay in &self.overlays {
            if visible {
                conn.delete_property(overlay, self.opacity)?;
            } else {
                conn.change_property32(
                    PropMode::REPLACE,
                    overlay,
                    self.opacity,
                    AtomEnum::CARDINAL,
                    &[0],
                )?;
            }
        }
        let shown = if visible { self.window } else { NONE };
        conn.set_selection_owner(shown, self.drawn, CURRENT_TIME)?
            .check()?;
        Ok(())
    }
}
