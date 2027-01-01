use x11rb::connection::Connection;
use x11rb::errors::ReplyError;
use x11rb::protocol::xproto::{ClientMessageEvent, ConnectionExt as _, EventMask};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeState {
    Normal = 1,
    Iconic = 3,
}

impl ChangeState {
    pub fn request(self, conn: &impl Connection, root: u32, window: u32) -> Result<(), ReplyError> {
        let atom = conn.intern_atom(false, b"WM_CHANGE_STATE")?.reply()?.atom;
        let mask = EventMask::SUBSTRUCTURE_NOTIFY | EventMask::SUBSTRUCTURE_REDIRECT;
        conn.send_event(false, root, mask, self.message(window, atom))?
            .check()
    }

    fn message(self, window: u32, atom: u32) -> ClientMessageEvent {
        ClientMessageEvent::new(32, window, atom, [self as u32, 0, 0, 0, 0])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_names_the_window_and_the_wanted_state() {
        for (state, wanted) in [(ChangeState::Normal, 1), (ChangeState::Iconic, 3)] {
            let message = state.message(0x0d40_0001, 77);
            assert_eq!(message.format, 32);
            assert_eq!(message.window, 0x0d40_0001);
            assert_eq!(message.type_, 77);
            assert_eq!(message.data.as_data32(), [wanted, 0, 0, 0, 0]);
        }
    }
}
