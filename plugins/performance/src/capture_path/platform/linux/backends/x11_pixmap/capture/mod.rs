use std::ffi::c_void;
use std::fmt;
use std::os::fd::{AsRawFd, RawFd};
use std::ptr::NonNull;

use connection::Connection;
use cursor::EmbeddedCursor;
use egl::{DmaBufExport, Egl};
use monitor::Area;
use pool::{Claim, Pool};
use window::WindowFeed;
use xlib::{Gc, Xid};

use crate::capture_path::Source;

pub(crate) use library::{Library, LoadError};
pub(crate) use pool::MAX_FRAMES;

mod connection;
mod cursor;
mod egl;
mod library;
mod monitor;
mod pool;
mod window;
mod xlib;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CursorMode {
    Hidden,
    Embedded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FrameLayout {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) stride: u32,
    pub(crate) modifier: u64,
}

impl FrameLayout {
    pub(crate) fn size(&self) -> u32 {
        self.stride.saturating_mul(self.height)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FrameSlot {
    pub(crate) index: usize,
    pub(crate) fd: RawFd,
    pub(crate) offset: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CaptureError {
    Load(LoadError),
    NoDisplay,
    CursorAllocation,
    MonitorNotFound {
        connector: String,
        connected: Vec<String>,
    },
    WindowNotFound {
        xid: u32,
    },
    WindowGone {
        xid: u32,
    },
    ExtensionMissing(&'static str),
    Egl {
        call: &'static str,
        code: i32,
    },
    ExportUnsupported,
    UnexpectedExport {
        fourcc: u32,
        planes: i32,
    },
    ExportChanged {
        stride: u32,
        modifier: u64,
    },
    X {
        error_code: u8,
        request_code: u8,
    },
    PoolFull,
    UnknownSlot(usize),
}

impl From<LoadError> for CaptureError {
    fn from(error: LoadError) -> Self {
        Self::Load(error)
    }
}

impl fmt::Display for CaptureError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Load(error) => write!(formatter, "{error}"),
            Self::CursorAllocation => formatter.write_str("the X cursor image could not be allocated"),
            Self::NoDisplay => formatter.write_str("the X display cannot be opened"),
            Self::MonitorNotFound {
                connector,
                connected,
            } if connected.is_empty() => {
                write!(formatter, "monitor `{connector}` is not connected; none is")
            }
            Self::MonitorNotFound {
                connector,
                connected,
            } => write!(
                formatter,
                "monitor `{connector}` is not connected; connected: {}",
                connected.join(", ")
            ),
            Self::WindowNotFound { xid } => {
                write!(formatter, "window {xid} is not on screen")
            }
            Self::WindowGone { xid } => {
                write!(formatter, "window {xid} was closed or hidden")
            }
            Self::ExtensionMissing(name) => {
                write!(formatter, "the X server lacks the {name} extension")
            }
            Self::Egl { call, code } => {
                write!(formatter, "{call} failed with EGL error 0x{code:04x}")
            }
            Self::ExportUnsupported => {
                formatter.write_str("EGL cannot export DMA-BUFs: EGL_MESA_image_dma_buf_export is missing")
            }
            Self::UnexpectedExport { fourcc, planes } => write!(
                formatter,
                "EGL exported format 0x{fourcc:08x} in {planes} planes, not one XRGB8888 plane"
            ),
            Self::ExportChanged { stride, modifier } => write!(
                formatter,
                "a new pixmap exported stride {stride} and modifier 0x{modifier:016x}, unlike the first"
            ),
            Self::X {
                error_code,
                request_code,
            } => write!(formatter, "X error {error_code} on request {request_code}"),
            Self::PoolFull => write!(formatter, "all {MAX_FRAMES} frame buffers are in use"),
            Self::UnknownSlot(index) => write!(formatter, "frame buffer {index} is not handed out"),
        }
    }
}

impl std::error::Error for CaptureError {}

struct Frame {
    pixmap: Xid,
    picture: Xid,
    image: NonNull<c_void>,
    dmabuf: DmaBufExport,
}

enum Subject {
    Screen(Area),
    Window(WindowFeed),
}

pub(crate) struct Capture {
    pool: Pool<Frame>,
    cursor: Option<EmbeddedCursor>,
    layout: FrameLayout,
    subject: Subject,
    gc: Gc,
    egl: Egl,
    connection: Connection,
}

impl Capture {
    pub(crate) fn open(source: &Source, cursor: CursorMode) -> Result<Self, CaptureError> {
        let mut connection = Connection::open()?;
        let (subject, size) = match source {
            Source::Monitor(connector) => {
                let area = monitor::find(&connection.monitors(), connector)?;
                (Subject::Screen(area), (area.width, area.height))
            }
            Source::Window(xid) => {
                let (feed, size) = WindowFeed::open(&mut connection, *xid)?;
                (Subject::Window(feed), size)
            }
        };
        let egl = Egl::open(connection.raw())?;
        let cursor = match cursor {
            CursorMode::Hidden => None,
            CursorMode::Embedded => Some(EmbeddedCursor::watch(&connection)?),
        };
        let gc = connection.copy_gc();
        let mut capture = Self {
            pool: Pool::new(),
            cursor,
            layout: FrameLayout {
                width: size.0,
                height: size.1,
                stride: 0,
                modifier: 0,
            },
            subject,
            gc,
            egl,
            connection,
        };
        let first = capture.create_frame()?;
        capture.layout.stride = first.dmabuf.stride;
        capture.layout.modifier = first.dmabuf.modifier;
        capture.pool.seed(first);
        capture.connection.sync()?;
        Ok(capture)
    }

    pub(crate) fn layout(&self) -> FrameLayout {
        self.layout
    }

    pub(crate) fn connection_fd(&self) -> RawFd {
        self.connection.fd()
    }

    pub(crate) fn attach(&mut self) -> Result<FrameSlot, CaptureError> {
        let index = match self.pool.claim() {
            None => return Err(CaptureError::PoolFull),
            Some(Claim::Ready(index)) => index,
            Some(Claim::Empty(index)) => {
                if let Err(error) = self.build_into(index) {
                    self.pool.release(index);
                    return Err(error);
                }
                index
            }
        };
        self.slot(index)
    }

    pub(crate) fn detach(&mut self, index: usize) {
        self.pool.release(index);
    }

    pub(crate) fn fill(&mut self, index: usize) -> Result<FrameSlot, CaptureError> {
        let (pixmap, picture) = self
            .pool
            .attached(index)
            .map(|frame| (frame.pixmap, frame.picture))
            .ok_or(CaptureError::UnknownSlot(index))?;
        self.paint(pixmap, picture)?;
        self.connection.wait_for_pixmap(pixmap);
        self.connection.take_error()?;
        self.slot(index)
    }

    fn paint(&mut self, pixmap: Xid, picture: Xid) -> Result<(), CaptureError> {
        let bounded = matches!(self.subject, Subject::Window(_));
        let area = match &mut self.subject {
            Subject::Screen(area) => {
                self.connection.copy_root(self.gc, *area, pixmap);
                Some(*area)
            }
            Subject::Window(feed) => {
                feed.copy(&self.connection, self.gc, pixmap, picture)?;
                match self.cursor {
                    Some(_) => Some(feed.area(&self.connection)?),
                    None => None,
                }
            }
        };
        if let (Some(cursor), Some(area)) = (self.cursor.as_mut(), area) {
            cursor.draw(&self.connection, area, bounded, picture)?;
        }
        Ok(())
    }

    pub(crate) fn drain_events(&mut self) {
        let event = self.cursor.as_ref().map(EmbeddedCursor::event);
        if self.connection.drain(event) {
            if let Some(cursor) = self.cursor.as_mut() {
                cursor.mark_stale();
            }
        }
    }

    fn slot(&self, index: usize) -> Result<FrameSlot, CaptureError> {
        self.pool
            .attached(index)
            .map(|frame| FrameSlot {
                index,
                fd: frame.dmabuf.fd.as_raw_fd(),
                offset: frame.dmabuf.offset,
            })
            .ok_or(CaptureError::UnknownSlot(index))
    }

    fn build_into(&mut self, index: usize) -> Result<(), CaptureError> {
        let frame = self.create_frame()?;
        let (stride, modifier) = (frame.dmabuf.stride, frame.dmabuf.modifier);
        if (stride, modifier) != (self.layout.stride, self.layout.modifier) {
            self.free_frame(frame);
            return Err(CaptureError::ExportChanged { stride, modifier });
        }
        if let Some(frame) = self.pool.fill(index, frame) {
            self.free_frame(frame);
            return Err(CaptureError::UnknownSlot(index));
        }
        Ok(())
    }

    fn create_frame(&self) -> Result<Frame, CaptureError> {
        let pixmap = self.connection.create_pixmap(
            self.layout.width,
            self.layout.height,
            xlib::SCREEN_DEPTH,
        );
        let image = match self
            .connection
            .sync()
            .and_then(|()| self.egl.image_from_pixmap(pixmap))
        {
            Ok(image) => image,
            Err(error) => {
                self.connection.free_pixmap(pixmap);
                return Err(error);
            }
        };
        let built = self.egl.export(image).and_then(|dmabuf| {
            self.connection
                .rgb_picture(pixmap)
                .map(|picture| (dmabuf, picture))
        });
        match built {
            Ok((dmabuf, picture)) => Ok(Frame {
                pixmap,
                picture,
                image,
                dmabuf,
            }),
            Err(error) => {
                self.egl.destroy_image(image);
                self.connection.free_pixmap(pixmap);
                Err(error)
            }
        }
    }

    fn free_frame(&self, frame: Frame) {
        self.connection.free_picture(frame.picture);
        self.egl.destroy_image(frame.image);
        self.connection.free_pixmap(frame.pixmap);
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        for frame in self.pool.items() {
            self.connection.free_picture(frame.picture);
            self.egl.destroy_image(frame.image);
            self.connection.free_pixmap(frame.pixmap);
        }
        if let Some(cursor) = self.cursor.as_mut() {
            cursor.release(&self.connection);
        }
        if let Subject::Window(feed) = &mut self.subject {
            feed.release(&self.connection);
        }
        self.connection.free_gc(self.gc);
        if let Err(error) = self.connection.sync() {
            log::debug!("the X server reported {error} while the capture closed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_fault_reads_as_one_line() {
        let cases = [
            (
                CaptureError::Load(LoadError::Missing(c"libEGL.so.1")),
                "libEGL.so.1 is not installed",
            ),
            (CaptureError::CursorAllocation, "the X cursor image could not be allocated"),
            (CaptureError::NoDisplay, "the X display cannot be opened"),
            (
                CaptureError::MonitorNotFound {
                    connector: "DP-9".into(),
                    connected: vec!["DP-2".into(), "HDMI-0".into()],
                },
                "monitor `DP-9` is not connected; connected: DP-2, HDMI-0",
            ),
            (
                CaptureError::MonitorNotFound {
                    connector: "DP-9".into(),
                    connected: Vec::new(),
                },
                "monitor `DP-9` is not connected; none is",
            ),
            (
                CaptureError::WindowNotFound { xid: 77_594_631 },
                "window 77594631 is not on screen",
            ),
            (
                CaptureError::WindowGone { xid: 77_594_631 },
                "window 77594631 was closed or hidden",
            ),
            (
                CaptureError::ExtensionMissing("XFIXES"),
                "the X server lacks the XFIXES extension",
            ),
            (
                CaptureError::Egl {
                    call: "eglCreateImage",
                    code: 0x300c,
                },
                "eglCreateImage failed with EGL error 0x300c",
            ),
            (
                CaptureError::ExportUnsupported,
                "EGL cannot export DMA-BUFs: EGL_MESA_image_dma_buf_export is missing",
            ),
            (
                CaptureError::UnexpectedExport {
                    fourcc: 0x3432_5241,
                    planes: 2,
                },
                "EGL exported format 0x34325241 in 2 planes, not one XRGB8888 plane",
            ),
            (
                CaptureError::ExportChanged {
                    stride: 10240,
                    modifier: 0x0300_0000_0060_6014,
                },
                "a new pixmap exported stride 10240 and modifier 0x0300000000606014, unlike the first",
            ),
            (
                CaptureError::X {
                    error_code: 9,
                    request_code: 62,
                },
                "X error 9 on request 62",
            ),
            (CaptureError::PoolFull, "all 16 frame buffers are in use"),
            (
                CaptureError::UnknownSlot(3),
                "frame buffer 3 is not handed out",
            ),
        ];
        for (error, expected) in cases {
            let text = error.to_string();
            assert_eq!(text, expected, "error: {error:?}");
            assert!(!text.contains('\n'), "error: {error:?}");
        }
    }

    #[test]
    fn a_frame_is_its_stride_times_its_height() {
        let cases = [
            (2560, 1440, 10240, 14_745_600),
            (1918, 1082, 7680, 8_309_760),
            (1, 1, 64, 64),
            (0, 0, 0, 0),
            (u32::MAX, u32::MAX, u32::MAX, u32::MAX),
        ];
        for (width, height, stride, size) in cases {
            let layout = FrameLayout {
                width,
                height,
                stride,
                modifier: 0,
            };
            assert_eq!(layout.size(), size, "layout: {layout:?}");
        }
    }
}
