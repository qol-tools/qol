use std::time::Instant;

use anyhow::Result;
use x11rb::connection::Connection;
use x11rb::protocol::xfixes::ConnectionExt as _;
use x11rb::protocol::xinput::ConnectionExt as _;
use x11rb::protocol::xproto::{ConnectionExt as _, Cursor, Window};

use super::dots::{existing, Known};
use super::motion::{Motion, Seat};
use super::shape::Shape;
use super::Display;

pub(super) struct Primary {
    pub pointer: u16,
    pub motion: Motion,
    window: Option<Window>,
    shape: Option<Shape>,
    pin: Option<(Window, Cursor)>,
    read_at: Instant,
}

impl Primary {
    pub fn new(pointer: u16, now: Instant) -> Self {
        Self {
            pointer,
            motion: Motion::starting(now),
            window: None,
            shape: None,
            pin: None,
            read_at: now,
        }
    }

    pub fn due(&self) -> Option<Instant> {
        self.motion.due(self.read_at)
    }

    pub fn read(
        &mut self,
        display: &Display,
        known: &Known,
        seat: &Seat,
        seats: &[Seat],
        now: Instant,
    ) -> Result<()> {
        self.read_at = now;
        let stayed = seat.window == self.window;
        self.window = seat.window;
        if self.pin.is_some() {
            if stayed && !self.motion.answered(now) {
                return Ok(());
            }
            self.unpin(display)?;
        }
        let conn = &display.conn;
        conn.xinput_xi_set_client_pointer(x11rb::NONE, self.pointer)?
            .ignore_error();
        let shape = conn.xfixes_get_cursor_image_and_name()?.reply();
        let Some(shape) = existing(shape)?.map(Shape::from) else {
            return Ok(());
        };
        if known.drawn_by_qol(shape.name) {
            return Ok(());
        }
        let kept = self
            .shape
            .as_ref()
            .filter(|kept| stayed && kept.serial != shape.serial);
        if let (Some(kept), Some(window)) = (kept, seat.window) {
            if !seat.caused_change(seats, now) {
                let cursor = display.copied_cursor(kept)?;
                display.set_cursor(self.pointer, window, cursor)?;
                self.pin = Some((window, cursor));
                return Ok(());
            }
        }
        self.shape = Some(shape);
        Ok(())
    }

    pub fn unpin(&mut self, display: &Display) -> Result<()> {
        if let Some((window, cursor)) = self.pin.take() {
            display.set_cursor(self.pointer, window, x11rb::NONE)?;
            display.conn.free_cursor(cursor)?;
            display.conn.flush()?;
        }
        Ok(())
    }
}
