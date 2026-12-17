use super::connection::{Connection, WindowState};
use super::monitor::Area;
use super::xlib::{Gc, Xid};
use super::CaptureError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
    Copy,
    Rename,
    Gone,
}

pub(super) fn step(viewable: bool, named: (u32, u32), now: (u32, u32)) -> Step {
    if !viewable || now.0 == 0 || now.1 == 0 {
        return Step::Gone;
    }
    if named != now {
        return Step::Rename;
    }
    Step::Copy
}

pub(super) fn copy_extent(stream: (u32, u32), window: (u32, u32)) -> (u32, u32) {
    (stream.0.min(window.0), stream.1.min(window.1))
}

pub(super) fn leaves_gap(stream: (u32, u32), extent: (u32, u32)) -> bool {
    extent.0 < stream.0 || extent.1 < stream.1
}

pub(super) fn pointer_over(area: Area, pointer: (i32, i32)) -> bool {
    let right = i64::from(area.x) + i64::from(area.width);
    let bottom = i64::from(area.y) + i64::from(area.height);
    (i64::from(area.x)..right).contains(&i64::from(pointer.0))
        && (i64::from(area.y)..bottom).contains(&i64::from(pointer.1))
}

struct Named {
    pixmap: Xid,
    picture: Xid,
    size: (u32, u32),
    border: u32,
}

pub(super) struct WindowFeed {
    xid: Xid,
    stream: (u32, u32),
    named: Option<Named>,
}

impl WindowFeed {
    pub(super) fn open(
        connection: &mut Connection,
        window: u32,
    ) -> Result<(Self, (u32, u32)), CaptureError> {
        connection.load_composite()?;
        let xid = Xid::from(window);
        let state = connection
            .window_state(xid)
            .filter(|state| state.viewable && state.width > 0 && state.height > 0)
            .ok_or(CaptureError::WindowNotFound { xid: window })?;
        connection.redirect_window(xid)?;
        let size = (state.width, state.height);
        Ok((
            Self {
                xid,
                stream: size,
                named: None,
            },
            size,
        ))
    }

    pub(super) fn copy(
        &mut self,
        connection: &Connection,
        gc: Gc,
        pixmap: Xid,
        picture: Xid,
    ) -> Result<(), CaptureError> {
        let gone = CaptureError::WindowGone {
            xid: self.xid_u32(),
        };
        let state = connection.window_state(self.xid).ok_or(gone.clone())?;
        let named_size = self.named.as_ref().map_or((0, 0), |named| named.size);
        match step(state.viewable, named_size, (state.width, state.height)) {
            Step::Gone => return Err(gone),
            Step::Rename => self.rename(connection, &state)?,
            Step::Copy => {}
        }
        let Some(named) = self.named.as_ref() else {
            return Err(gone);
        };
        let extent = copy_extent(self.stream, named.size);
        if leaves_gap(self.stream, extent) {
            connection.clear_pixmap(gc, pixmap, self.stream);
        }
        let border = i32::try_from(named.border).unwrap_or(0);
        connection.copy_picture(named.picture, picture, (border, border), extent);
        Ok(())
    }

    pub(super) fn area(&self, connection: &Connection) -> Result<Area, CaptureError> {
        let size = self.named.as_ref().map_or(self.stream, |named| named.size);
        let (x, y) = connection
            .window_origin(self.xid)
            .ok_or(CaptureError::WindowGone {
                xid: self.xid_u32(),
            })?;
        Ok(Area {
            x,
            y,
            width: size.0,
            height: size.1,
        })
    }

    pub(super) fn release(&mut self, connection: &Connection) {
        if let Some(named) = self.named.take() {
            connection.free_picture(named.picture);
            connection.free_pixmap(named.pixmap);
        }
    }

    fn rename(&mut self, connection: &Connection, state: &WindowState) -> Result<(), CaptureError> {
        self.release(connection);
        let pixmap = connection.name_window_pixmap(self.xid)?;
        let picture = match connection.window_picture(pixmap, state.visual) {
            Ok(picture) => picture,
            Err(error) => {
                connection.free_pixmap(pixmap);
                return Err(error);
            }
        };
        self.named = Some(Named {
            pixmap,
            picture,
            size: (state.width, state.height),
            border: state.border,
        });
        Ok(())
    }

    fn xid_u32(&self) -> u32 {
        u32::try_from(self.xid).unwrap_or(u32::MAX)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(x: i32, y: i32, width: u32, height: u32) -> Area {
        Area {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn a_window_is_copied_renamed_or_gone_by_its_state() {
        let cases = [
            (true, (800, 600), (800, 600), Step::Copy),
            (true, (800, 600), (1024, 600), Step::Rename),
            (true, (800, 600), (800, 480), Step::Rename),
            (true, (0, 0), (800, 600), Step::Rename),
            (false, (800, 600), (800, 600), Step::Gone),
            (false, (0, 0), (800, 600), Step::Gone),
            (true, (800, 600), (0, 600), Step::Gone),
            (true, (800, 600), (800, 0), Step::Gone),
            (true, (800, 600), (0, 0), Step::Gone),
        ];
        for (viewable, named, now, expected) in cases {
            assert_eq!(
                step(viewable, named, now),
                expected,
                "viewable {viewable} named {named:?} now {now:?}"
            );
        }
    }

    #[test]
    fn a_resized_window_copies_what_fits_and_leaves_a_gap_only_when_it_shrinks() {
        let cases = [
            ((1280, 720), (1280, 720), (1280, 720), false),
            ((1280, 720), (1920, 1080), (1280, 720), false),
            ((1280, 720), (640, 720), (640, 720), true),
            ((1280, 720), (1280, 360), (1280, 360), true),
            ((1280, 720), (640, 360), (640, 360), true),
            ((1280, 720), (1920, 360), (1280, 360), true),
            ((1280, 720), (640, 1080), (640, 720), true),
            ((1, 1), (1, 1), (1, 1), false),
        ];
        for (stream, window, extent, gap) in cases {
            assert_eq!(
                copy_extent(stream, window),
                extent,
                "stream {stream:?} window {window:?}"
            );
            assert_eq!(
                leaves_gap(stream, extent),
                gap,
                "stream {stream:?} window {window:?}"
            );
        }
    }

    #[test]
    fn the_pointer_is_over_a_window_only_inside_its_rectangle() {
        let window = area(100, 50, 800, 600);
        let cases = [
            ((100, 50), true),
            ((899, 649), true),
            ((500, 300), true),
            ((99, 50), false),
            ((100, 49), false),
            ((900, 300), false),
            ((500, 650), false),
            ((-5, -5), false),
            ((3000, 3000), false),
        ];
        for (pointer, over) in cases {
            assert_eq!(pointer_over(window, pointer), over, "pointer {pointer:?}");
        }
        assert!(pointer_over(area(-1080, 0, 1080, 1920), (-1, 1919)));
        assert!(!pointer_over(area(0, 0, 0, 0), (0, 0)));
        assert!(!pointer_over(area(i32::MAX, 0, u32::MAX, 10), (0, 0)));
    }
}
