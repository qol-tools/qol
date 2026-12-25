use std::path::PathBuf;

use anyhow::Result;
use x11rb::protocol::res::{ClientIdMask, ClientIdSpec, ConnectionExt as _};
use x11rb::protocol::xinput::{ConnectionExt as _, GrabOwner};
use x11rb::protocol::xproto::{
    ConnectionExt as _, Cursor, GrabMode, GrabStatus, MapState, Window, WindowClass,
};
use x11rb::CURRENT_TIME;

use super::{dots::existing, Display};

impl Display {
    pub(super) fn release_confined(&self, pointer: u16, application: Window) -> Result<()> {
        let Some(program) = self.program(application)? else {
            return Ok(());
        };
        for window in self.confinements(pointer)? {
            if self.program(window)?.as_ref() != Some(&program) {
                continue;
            }
            if !self.grabbed(pointer)? {
                return Ok(());
            }
            self.conn.unmap_window(window)?.ignore_error();
            self.conn.map_window(window)?.ignore_error();
        }
        Ok(())
    }

    pub(super) fn grab(&self, device: u16, cursor: Cursor) -> Result<Option<GrabStatus>> {
        let grab = self.conn.xinput_xi_grab_device(
            self.root,
            CURRENT_TIME,
            cursor,
            device,
            GrabMode::ASYNC,
            GrabMode::ASYNC,
            GrabOwner::NO_OWNER,
            &[],
        )?;
        Ok(existing(grab.reply())?.map(|grab| grab.status))
    }

    fn grabbed(&self, pointer: u16) -> Result<bool> {
        let status = self.grab(pointer, x11rb::NONE)?;
        if status == Some(GrabStatus::SUCCESS) {
            self.conn
                .xinput_xi_ungrab_device(CURRENT_TIME, pointer)?
                .ignore_error();
        }
        Ok(status == Some(GrabStatus::ALREADY_GRABBED))
    }

    fn confinements(&self, pointer: u16) -> Result<Vec<Window>> {
        let conn = &self.conn;
        let position = conn.xinput_xi_query_pointer(self.root, pointer)?;
        let Some(position) = existing(position.reply())? else {
            return Ok(Vec::new());
        };
        let (x, y) = (position.root_x >> 16, position.root_y >> 16);
        let mut asked = Vec::new();
        for window in conn.query_tree(self.root)?.reply()?.children {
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

    pub(super) fn process(&self, resource: u32) -> Result<Option<u32>> {
        let owner = ClientIdSpec {
            client: resource,
            mask: ClientIdMask::LOCAL_CLIENT_PID,
        };
        let found = existing(self.conn.res_query_client_ids(&[owner])?.reply())?;
        Ok(found.and_then(|found| found.ids.first()?.value.first().copied()))
    }

    fn program(&self, resource: u32) -> Result<Option<PathBuf>> {
        let process = self.process(resource)?;
        Ok(process.and_then(|process| qol_process::process_image_path(process).ok()))
    }
}

fn covers(start: i16, size: u16, at: i32) -> bool {
    let start = i32::from(start);
    (start..start + i32::from(size)).contains(&at)
}
