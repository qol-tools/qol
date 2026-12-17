use x11rb::connection::Connection;
use x11rb::protocol::xproto::{AtomEnum, ClientMessageEvent, ConnectionExt as _, EventMask};

const SOURCE_PAGER: u32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ActiveWindow {
    atom: u32,
}

pub fn activation_payload(time: u32) -> [u32; 5] {
    [SOURCE_PAGER, time, 0, 0, 0]
}

impl ActiveWindow {
    pub fn on(conn: &impl Connection) -> Option<Self> {
        let atom = conn
            .intern_atom(false, b"_NET_ACTIVE_WINDOW")
            .ok()?
            .reply()
            .ok()?
            .atom;
        Some(Self { atom })
    }

    pub fn read(self, conn: &impl Connection, root: u32) -> Option<u32> {
        let reply = conn
            .get_property(false, root, self.atom, AtomEnum::WINDOW, 0, 1)
            .ok()?
            .reply()
            .ok()?;
        let window = reply.value32()?.next()?;
        (window != 0).then_some(window)
    }

    pub fn post_activation_request(
        self,
        conn: &impl Connection,
        root: u32,
        window: u32,
        time: u32,
    ) -> bool {
        let event = ClientMessageEvent::new(32, window, self.atom, activation_payload(time));
        let mask = EventMask::SUBSTRUCTURE_NOTIFY | EventMask::SUBSTRUCTURE_REDIRECT;
        conn.send_event(false, root, mask, event)
            .is_ok_and(|cookie| cookie.check().is_ok())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_activation_names_a_pager_source_and_the_given_time() {
        let cases = [(77, [2, 77, 0, 0, 0]), (0, [2, 0, 0, 0, 0])];
        for (time, expected) in cases {
            assert_eq!(activation_payload(time), expected);
        }
    }
}
