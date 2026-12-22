use anyhow::Result;
use x11rb::connection::Connection;
use x11rb::protocol::xinput::{ConnectionExt as _, GrabOwner};
use x11rb::protocol::xproto::{
    AtomEnum, ConnectionExt as _, GrabMode, GrabStatus, MapState, Window, WindowClass,
};
use x11rb::CURRENT_TIME;

use super::{dots::existing, Display};

impl Display {
    pub(super) fn release_confined(&self, pointer: u16) -> Result<()> {
        for window in self.confinements(pointer)? {
            if !self.grabbed(pointer)? {
                return Ok(());
            }
            self.conn.unmap_window(window)?.ignore_error();
            self.conn.map_window(window)?.ignore_error();
        }
        Ok(())
    }

    fn grabbed(&self, pointer: u16) -> Result<bool> {
        let grab = self.conn.xinput_xi_grab_device(
            self.root,
            CURRENT_TIME,
            x11rb::NONE,
            pointer,
            GrabMode::ASYNC,
            GrabMode::ASYNC,
            GrabOwner::OWNER,
            &[],
        )?;
        let Some(grab) = existing(grab.reply())? else {
            return Ok(false);
        };
        if grab.status == GrabStatus::SUCCESS {
            self.conn
                .xinput_xi_ungrab_device(CURRENT_TIME, pointer)?
                .ignore_error();
        }
        Ok(grab.status == GrabStatus::ALREADY_GRABBED)
    }

    fn confinements(&self, pointer: u16) -> Result<Vec<Window>> {
        let conn = &self.conn;
        let position = conn.xinput_xi_query_pointer(self.root, pointer)?;
        let Some(position) = existing(position.reply())? else {
            return Ok(Vec::new());
        };
        let (x, y) = (position.root_x >> 16, position.root_y >> 16);
        let base = !conn.setup().resource_id_mask;
        let manager = self.window_manager()?;
        let mut asked = Vec::new();
        for window in conn.query_tree(self.root)?.reply()?.children {
            if manager.is_some_and(|manager| window & base == manager & base) {
                continue;
            }
            let attributes = conn.get_window_attributes(window)?;
            asked.push((window, attributes, conn.get_geometry(window)?));
        }
        let mut confinements = Vec::new();
        for (window, attributes, geometry) in asked.into_iter().rev() {
            let (Some(attributes), Some(geometry)) =
                (existing(attributes.reply())?, existing(geometry.reply())?)
            else {
                continue;
            };
            if attributes.class == WindowClass::INPUT_ONLY
                && attributes.map_state == MapState::VIEWABLE
                && covers(geometry.x, geometry.width, x)
                && covers(geometry.y, geometry.height, y)
            {
                confinements.push(window);
            }
        }
        Ok(confinements)
    }

    fn window_manager(&self) -> Result<Option<Window>> {
        let conn = &self.conn;
        let check = conn
            .intern_atom(false, b"_NET_SUPPORTING_WM_CHECK")?
            .reply()?
            .atom;
        let window = conn
            .get_property(false, self.root, check, AtomEnum::WINDOW, 0, 1)?
            .reply()?;
        Ok(window.value32().and_then(|mut windows| windows.next()))
    }
}

fn covers(start: i16, size: u16, at: i32) -> bool {
    let start = i32::from(start);
    (start..start + i32::from(size)).contains(&at)
}
