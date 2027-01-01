use std::time::Instant;

use anyhow::Result;
use x11rb::connection::Connection;
use x11rb::protocol::xinput::ConnectionExt as _;
use x11rb::protocol::xproto::{ConnectionExt as _, Cursor, Visualid, Window};

use super::dots::{Known, Marker, Overlay};
use super::motion::{Motion, Seat};
use super::shape::{Area, Shape};
use super::Display;
use crate::pointers::Dot;

pub(super) struct Primary {
    pub pointer: u16,
    pub motion: Motion,
    pub dot: Marker,
    picture: Overlay,
    bounds: Option<Area>,
    window: Option<Window>,
    shape: Option<Shape>,
    pin: Option<(Window, Cursor)>,
    read_at: Instant,
}

impl Primary {
    pub fn new(display: &Display, visual: Visualid, pointer: u16, dot: Dot) -> Result<Self> {
        let now = Instant::now();
        Ok(Self {
            pointer,
            motion: Motion::starting(now),
            picture: Overlay::create(display, visual)?,
            dot: Marker::create(display, visual, dot)?,
            bounds: None,
            window: None,
            shape: None,
            pin: None,
            read_at: now,
        })
    }

    pub fn due(&self, seats: &[Seat]) -> Option<Instant> {
        self.seat().due(seats, self.read_at)
    }

    pub fn seat(&self) -> Seat {
        Seat {
            pointer: self.pointer,
            motion: self.motion.clone(),
        }
    }

    pub fn read(
        &mut self,
        display: &Display,
        known: &Known,
        window: Option<Window>,
        seats: &[Seat],
        shaken: bool,
        now: Instant,
    ) -> Result<()> {
        self.read_at = now;
        let stayed = window == self.window;
        self.window = window;
        if self.pin.is_some() {
            if stayed && !self.motion.answered(now) {
                return Ok(());
            }
            self.unpin(display)?;
        }
        let conn = &display.conn;
        conn.xinput_xi_set_client_pointer(x11rb::NONE, self.pointer)?
            .ignore_error();
        conn.grab_server()?;
        let shape = display.shape_or_arrow(known, self.pointer, window)?;
        conn.ungrab_server()?;
        let Some(shape) = shape else {
            return Ok(());
        };
        if known.ours(shape.name) {
            return Ok(());
        }
        let enlarged = known.enlarged(shape.name);
        if enlarged && shaken {
            return self.outline(display, shape.bounds());
        }
        let kept = self
            .shape
            .as_ref()
            .filter(|kept| kept.serial != shape.serial && kept.bounds().is_some());
        if let (Some(kept), Some(window)) = (kept, window) {
            if enlarged || (stayed && !self.seat().caused_change(seats, now)) {
                let cursor = display.copied_cursor(kept)?;
                display.set_cursor(self.pointer, window, cursor)?;
                let bounds = kept.bounds();
                self.pin = Some((window, cursor));
                return self.outline(display, bounds);
            }
        }
        if enlarged {
            return self.outline(display, shape.bounds());
        }
        let bounds = shape.bounds();
        self.shape = Some(shape);
        self.outline(display, bounds)
    }

    fn outline(&mut self, display: &Display, bounds: Option<Area>) -> Result<()> {
        if bounds.is_some() != self.bounds.is_some() {
            self.dot.show(display, bounds.is_some())?;
        }
        self.bounds = bounds;
        Ok(())
    }

    pub fn follow(&self, display: &Display, monitors: &[Area]) -> Result<()> {
        let Some(bounds) = self.bounds else {
            return Ok(());
        };
        let point = display.position(self.pointer)?;
        self.dot.place_beside(display, point, bounds, monitors)
    }

    pub fn stay(&self, display: &Display, (x, y): (i32, i32)) -> Result<()> {
        let shown = self.shape.as_ref().filter(|_| self.bounds.is_some());
        let Some(shape) = shown else {
            return Ok(());
        };
        self.picture.paint(display, shape)?;
        self.picture
            .place(display, (x - shape.hotspot.0, y - shape.hotspot.1))?;
        self.picture.show(display, true)
    }

    pub fn leave(&self, display: &Display) -> Result<()> {
        self.picture.show(display, false)
    }

    pub fn overlays(&self) -> [Window; 2] {
        [self.picture.0, self.dot.window()]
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
