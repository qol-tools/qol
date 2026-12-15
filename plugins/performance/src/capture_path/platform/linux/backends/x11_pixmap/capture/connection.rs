use std::ffi::{c_int, c_uint, c_void, CStr};
use std::os::fd::RawFd;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU32, Ordering};

use super::cursor::CursorPixels;
use super::monitor::{Area, Monitor};
use super::xlib::{self, ErrorEvent, ErrorHandler, Event, Gc, Xid, Xlib};
use super::CaptureError;

static FIRST_X_ERROR: AtomicU32 = AtomicU32::new(0);
const ERROR_SEEN: u8 = 1;

extern "C" fn record_x_error(_display: *mut xlib::Display, event: *mut ErrorEvent) -> c_int {
    // SAFETY: Xlib passes a valid error event for the length of this call.
    if let Some(event) = unsafe { event.as_ref() } {
        let packed = pack_x_error(event.error_code, event.request_code);
        let _ = FIRST_X_ERROR.compare_exchange(0, packed, Ordering::Relaxed, Ordering::Relaxed);
    }
    0
}

fn pack_x_error(error_code: u8, request_code: u8) -> u32 {
    u32::from_be_bytes([0, ERROR_SEEN, error_code, request_code])
}

fn unpack_x_error(packed: u32) -> Option<CaptureError> {
    match packed.to_be_bytes() {
        [0, ERROR_SEEN, error_code, request_code] => Some(CaptureError::X {
            error_code,
            request_code,
        }),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Sprite {
    pub(super) pixmap: Xid,
    pub(super) picture: Xid,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) hotspot: (i32, i32),
}

#[derive(Debug, Clone, Copy)]
pub(super) struct WindowState {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) border: u32,
    pub(super) viewable: bool,
    pub(super) visual: *mut xlib::Visual,
}

pub(super) struct Connection {
    xlib: Xlib,
    composite: Option<xlib::Composite>,
    display: NonNull<xlib::Display>,
    root: Xid,
}

impl Connection {
    pub(super) fn open() -> Result<Self, CaptureError> {
        let xlib = Xlib::load()?;
        // SAFETY: a null name opens the display named by DISPLAY.
        let display = unsafe { (xlib.open_display)(std::ptr::null()) };
        let display = NonNull::new(display).ok_or(CaptureError::NoDisplay)?;
        // SAFETY: the handler only records the first error in an atomic and never calls back into Xlib.
        unsafe { (xlib.set_error_handler)(Some(record_x_error as ErrorHandler)) };
        FIRST_X_ERROR.store(0, Ordering::Relaxed);
        // SAFETY: the display is open.
        let root = unsafe { (xlib.default_root_window)(display.as_ptr()) };
        Ok(Self {
            xlib,
            composite: None,
            display,
            root,
        })
    }

    fn display(&self) -> *mut xlib::Display {
        self.display.as_ptr()
    }

    pub(super) fn raw(&self) -> *mut c_void {
        self.display()
    }

    pub(super) fn fd(&self) -> RawFd {
        // SAFETY: the display is open.
        unsafe { (self.xlib.connection_number)(self.display()) }
    }

    pub(super) fn take_error(&self) -> Result<(), CaptureError> {
        match unpack_x_error(FIRST_X_ERROR.swap(0, Ordering::Relaxed)) {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    pub(super) fn sync(&self) -> Result<(), CaptureError> {
        // SAFETY: the display is open; False keeps queued events.
        unsafe { (self.xlib.sync)(self.display(), xlib::FALSE) };
        self.take_error()
    }

    pub(super) fn monitors(&self) -> Vec<Monitor> {
        let mut count: c_int = 0;
        // SAFETY: the display is open and count is a valid out pointer.
        let list =
            unsafe { (self.xlib.get_monitors)(self.display(), self.root, xlib::TRUE, &mut count) };
        if list.is_null() {
            return Vec::new();
        }
        // SAFETY: XRRGetMonitors returned an array of count entries that lives until XRRFreeMonitors.
        let infos = unsafe { std::slice::from_raw_parts(list, count.max(0) as usize) };
        let monitors = infos
            .iter()
            .map(|info| Monitor {
                name: self.atom_name(info.name),
                area: Area {
                    x: info.x,
                    y: info.y,
                    width: u32::try_from(info.width).unwrap_or(0),
                    height: u32::try_from(info.height).unwrap_or(0),
                },
            })
            .collect();
        // SAFETY: the list came from XRRGetMonitors and is freed exactly once.
        unsafe { (self.xlib.free_monitors)(list) };
        monitors
    }

    fn atom_name(&self, atom: Xid) -> String {
        // SAFETY: the display is open; Xlib returns a NUL-terminated name it allocated, or null.
        let name = unsafe { (self.xlib.get_atom_name)(self.display(), atom) };
        if name.is_null() {
            return String::new();
        }
        // SAFETY: the name is non-null and NUL-terminated.
        let text = unsafe { CStr::from_ptr(name) }
            .to_string_lossy()
            .into_owned();
        // SAFETY: the name was allocated by Xlib and is freed exactly once.
        unsafe { (self.xlib.free)(name.cast()) };
        text
    }

    pub(super) fn load_composite(&mut self) -> Result<(), CaptureError> {
        let composite = xlib::Composite::load()?;
        let (mut event_base, mut error_base): (c_int, c_int) = (0, 0);
        // SAFETY: the display is open and both out pointers are valid.
        let present = unsafe {
            (composite.query_extension)(self.display(), &mut event_base, &mut error_base)
        };
        if present == xlib::FALSE {
            return Err(CaptureError::ExtensionMissing("Composite"));
        }
        self.composite = Some(composite);
        Ok(())
    }

    fn composite(&self) -> Result<&xlib::Composite, CaptureError> {
        self.composite
            .as_ref()
            .ok_or(CaptureError::ExtensionMissing("Composite"))
    }

    pub(super) fn window_state(&self, window: Xid) -> Option<WindowState> {
        let mut attributes = xlib::WindowAttributes::empty();
        // SAFETY: the display is open and attributes is a valid out struct laid out as XWindowAttributes.
        let read =
            unsafe { (self.xlib.get_window_attributes)(self.display(), window, &mut attributes) };
        if read == 0 {
            return None;
        }
        Some(WindowState {
            width: u32::try_from(attributes.width).unwrap_or(0),
            height: u32::try_from(attributes.height).unwrap_or(0),
            border: u32::try_from(attributes.border_width).unwrap_or(0),
            viewable: attributes.map_state == xlib::IS_VIEWABLE,
            visual: attributes.visual,
        })
    }

    pub(super) fn window_origin(&self, window: Xid) -> Option<(i32, i32)> {
        let (mut x, mut y): (c_int, c_int) = (0, 0);
        let mut child: Xid = 0;
        // SAFETY: the display is open and every out pointer is valid.
        let on_screen = unsafe {
            (self.xlib.translate_coordinates)(
                self.display(),
                window,
                self.root,
                0,
                0,
                &mut x,
                &mut y,
                &mut child,
            )
        };
        (on_screen != xlib::FALSE).then_some((x, y))
    }

    pub(super) fn redirect_window(&self, window: Xid) -> Result<(), CaptureError> {
        let composite = self.composite()?;
        // SAFETY: the display is open and Composite was queried.
        unsafe {
            (composite.redirect_window)(self.display(), window, xlib::COMPOSITE_REDIRECT_AUTOMATIC)
        };
        Ok(())
    }

    pub(super) fn name_window_pixmap(&self, window: Xid) -> Result<Xid, CaptureError> {
        let composite = self.composite()?;
        // SAFETY: the display is open, Composite was queried, and the window is redirected.
        Ok(unsafe { (composite.name_window_pixmap)(self.display(), window) })
    }

    pub(super) fn window_picture(
        &self,
        pixmap: Xid,
        visual: *mut xlib::Visual,
    ) -> Result<Xid, CaptureError> {
        // SAFETY: the display is open and the visual came from the window's attributes.
        let format = unsafe { (self.xlib.render_find_visual_format)(self.display(), visual) };
        if format.is_null() {
            return Err(CaptureError::ExtensionMissing("RENDER"));
        }
        // SAFETY: the pixmap and format belong to this display, and no attributes are passed with a zero mask.
        Ok(unsafe {
            (self.xlib.render_create_picture)(self.display(), pixmap, format, 0, std::ptr::null())
        })
    }

    pub(super) fn copy_picture(&self, from: Xid, to: Xid, origin: (i32, i32), extent: (u32, u32)) {
        // SAFETY: both pictures belong to this display.
        unsafe {
            (self.xlib.render_composite)(
                self.display(),
                xlib::PICT_OP_SRC,
                from,
                xlib::NONE,
                to,
                origin.0,
                origin.1,
                0,
                0,
                0,
                0,
                extent.0,
                extent.1,
            )
        };
    }

    pub(super) fn clear_pixmap(&self, gc: Gc, pixmap: Xid, size: (u32, u32)) {
        // SAFETY: the pixmap and gc belong to this display, and the gc paints pixel zero.
        unsafe { (self.xlib.fill_rectangle)(self.display(), pixmap, gc, 0, 0, size.0, size.1) };
    }

    pub(super) fn copy_gc(&self) -> Gc {
        // SAFETY: the display is open; no values are passed with a zero mask.
        let gc =
            unsafe { (self.xlib.create_gc)(self.display(), self.root, 0, std::ptr::null_mut()) };
        // SAFETY: gc was just created on this display.
        unsafe { (self.xlib.set_subwindow_mode)(self.display(), gc, xlib::INCLUDE_INFERIORS) };
        // SAFETY: gc was just created on this display.
        unsafe { (self.xlib.set_graphics_exposures)(self.display(), gc, xlib::FALSE) };
        gc
    }

    pub(super) fn free_gc(&self, gc: Gc) {
        // SAFETY: gc was created on this display and is freed exactly once.
        unsafe { (self.xlib.free_gc)(self.display(), gc) };
    }

    pub(super) fn create_pixmap(&self, width: u32, height: u32, depth: c_uint) -> Xid {
        // SAFETY: the display is open and the root window is a valid drawable.
        unsafe { (self.xlib.create_pixmap)(self.display(), self.root, width, height, depth) }
    }

    pub(super) fn free_pixmap(&self, pixmap: Xid) {
        // SAFETY: the pixmap was created on this display and is freed exactly once.
        unsafe { (self.xlib.free_pixmap)(self.display(), pixmap) };
    }

    pub(super) fn rgb_picture(&self, pixmap: Xid) -> Result<Xid, CaptureError> {
        self.picture(pixmap, xlib::PICT_STANDARD_RGB24)
    }

    fn argb_picture(&self, pixmap: Xid) -> Result<Xid, CaptureError> {
        self.picture(pixmap, xlib::PICT_STANDARD_ARGB32)
    }

    fn picture(&self, pixmap: Xid, standard: c_int) -> Result<Xid, CaptureError> {
        // SAFETY: the display is open.
        let format = unsafe { (self.xlib.render_find_standard_format)(self.display(), standard) };
        if format.is_null() {
            return Err(CaptureError::ExtensionMissing("RENDER"));
        }
        // SAFETY: the pixmap and format belong to this display, and no attributes are passed with a zero mask.
        Ok(unsafe {
            (self.xlib.render_create_picture)(self.display(), pixmap, format, 0, std::ptr::null())
        })
    }

    pub(super) fn free_picture(&self, picture: Xid) {
        // SAFETY: the picture was created on this display and is freed exactly once.
        unsafe { (self.xlib.render_free_picture)(self.display(), picture) };
    }

    pub(super) fn copy_root(&self, gc: Gc, area: Area, pixmap: Xid) {
        // SAFETY: the root window, gc and pixmap belong to this display, and the pixmap is the size of the area.
        unsafe {
            (self.xlib.copy_area)(
                self.display(),
                self.root,
                pixmap,
                gc,
                area.x,
                area.y,
                area.width,
                area.height,
                0,
                0,
            )
        };
    }

    pub(super) fn composite_over(&self, sprite: &Sprite, picture: Xid, at: (i32, i32)) {
        // SAFETY: both pictures belong to this display.
        unsafe {
            (self.xlib.render_composite)(
                self.display(),
                xlib::PICT_OP_OVER,
                sprite.picture,
                xlib::NONE,
                picture,
                0,
                0,
                0,
                0,
                at.0,
                at.1,
                sprite.width,
                sprite.height,
            )
        };
    }

    pub(super) fn wait_for_pixmap(&self, pixmap: Xid) {
        // SAFETY: the pixmap belongs to this display and is at least one pixel large.
        let pixel = unsafe {
            (self.xlib.get_image)(
                self.display(),
                pixmap,
                0,
                0,
                1,
                1,
                xlib::ALL_PLANES,
                xlib::Z_PIXMAP,
            )
        };
        if !pixel.is_null() {
            // SAFETY: the image came from XGetImage and is destroyed exactly once.
            unsafe { (self.xlib.destroy_image)(pixel) };
        }
    }

    pub(super) fn pointer(&self) -> Option<(i32, i32)> {
        let (mut root, mut child): (Xid, Xid) = (0, 0);
        let (mut x, mut y, mut window_x, mut window_y): (c_int, c_int, c_int, c_int) = (0, 0, 0, 0);
        let mut mask: c_uint = 0;
        // SAFETY: the display is open and every out pointer is valid.
        let on_screen = unsafe {
            (self.xlib.query_pointer)(
                self.display(),
                self.root,
                &mut root,
                &mut child,
                &mut x,
                &mut y,
                &mut window_x,
                &mut window_y,
                &mut mask,
            )
        };
        (on_screen != xlib::FALSE).then_some((x, y))
    }

    pub(super) fn watch_cursor(&self) -> Result<c_int, CaptureError> {
        let (mut event_base, mut error_base): (c_int, c_int) = (0, 0);
        // SAFETY: the display is open and both out pointers are valid.
        let present = unsafe {
            (self.xlib.fixes_query_extension)(self.display(), &mut event_base, &mut error_base)
        };
        if present == xlib::FALSE {
            return Err(CaptureError::ExtensionMissing("XFIXES"));
        }
        // SAFETY: the display is open and the root window is valid.
        unsafe {
            (self.xlib.fixes_select_cursor_input)(
                self.display(),
                self.root,
                xlib::FIXES_DISPLAY_CURSOR_NOTIFY_MASK,
            )
        };
        Ok(event_base + xlib::FIXES_CURSOR_NOTIFY)
    }

    pub(super) fn drain(&self, cursor_event: Option<c_int>) -> bool {
        let mut cursor_changed = false;
        // SAFETY: the display is open.
        while unsafe { (self.xlib.pending)(self.display()) } > 0 {
            let mut event = Event::empty();
            // SAFETY: an event is pending, and the buffer has the size of the XEvent union.
            unsafe { (self.xlib.next_event)(self.display(), &mut event) };
            cursor_changed |= Some(event.kind) == cursor_event;
        }
        cursor_changed
    }

    pub(super) fn cursor_pixels(&self) -> Option<CursorPixels> {
        // SAFETY: the display is open and XFixes was queried.
        let image = unsafe { (self.xlib.fixes_get_cursor_image)(self.display()) };
        // SAFETY: XFixes returns a cursor image it allocated, or null.
        let pixels = unsafe { image.as_ref() }.and_then(|cursor| {
            let count = usize::from(cursor.width) * usize::from(cursor.height);
            let words = if cursor.pixels.is_null() {
                &[][..]
            } else {
                // SAFETY: XFixes stores width times height pixels behind the pointer.
                unsafe { std::slice::from_raw_parts(cursor.pixels, count) }
            };
            CursorPixels::from_words(
                u32::from(cursor.width),
                u32::from(cursor.height),
                (i32::from(cursor.xhot), i32::from(cursor.yhot)),
                words,
            )
        });
        if !image.is_null() {
            // SAFETY: the image was allocated by XFixes and is freed exactly once.
            unsafe { (self.xlib.free)(image.cast()) };
        }
        pixels
    }

    pub(super) fn upload_sprite(&self, cursor: &CursorPixels) -> Result<Sprite, CaptureError> {
        let pixmap = self.create_pixmap(cursor.width, cursor.height, xlib::ARGB_DEPTH);
        // SAFETY: the pixmap was just created on this display; no values are passed with a zero mask.
        let gc = unsafe { (self.xlib.create_gc)(self.display(), pixmap, 0, std::ptr::null_mut()) };
        if gc.is_null() {
            self.free_pixmap(pixmap);
            return Err(CaptureError::CursorAllocation);
        }
        // SAFETY: the display is open.
        let screen = unsafe { (self.xlib.default_screen)(self.display()) };
        // SAFETY: the screen number came from this display.
        let visual = unsafe { (self.xlib.default_visual)(self.display(), screen) };
        let mut words = cursor.pixels.clone();
        // SAFETY: the buffer holds width times height 32-bit pixels and outlives the image, whose header alone is freed below.
        let image = unsafe {
            (self.xlib.create_image)(
                self.display(),
                visual,
                xlib::ARGB_DEPTH,
                xlib::Z_PIXMAP,
                0,
                words.as_mut_ptr().cast(),
                cursor.width,
                cursor.height,
                32,
                0,
            )
        };
        if image.is_null() {
            self.free_gc(gc);
            self.free_pixmap(pixmap);
            return Err(CaptureError::CursorAllocation);
        }
        // SAFETY: the image describes the buffer above, and pixmap and gc belong to this display.
        unsafe {
            (self.xlib.put_image)(
                self.display(),
                pixmap,
                gc,
                image,
                0,
                0,
                0,
                0,
                cursor.width,
                cursor.height,
            )
        };
        // SAFETY: XFree releases only the image header, leaving the Rust-owned pixels alone.
        unsafe { (self.xlib.free)(image) };
        self.free_gc(gc);
        let picture = match self.argb_picture(pixmap) {
            Ok(picture) => picture,
            Err(error) => {
                self.free_pixmap(pixmap);
                return Err(error);
            }
        };
        Ok(Sprite {
            pixmap,
            picture,
            width: cursor.width,
            height: cursor.height,
            hotspot: cursor.hotspot,
        })
    }

    pub(super) fn free_sprite(&self, sprite: Sprite) {
        self.free_picture(sprite.picture);
        self.free_pixmap(sprite.pixmap);
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        // SAFETY: the display is open and is closed exactly once.
        unsafe { (self.xlib.close_display)(self.display()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x_errors_round_trip_through_their_packed_form() {
        let cases = [(1u8, 62u8), (9, 53), (255, 255), (0, 0), (8, 1)];
        for (error_code, request_code) in cases {
            assert_eq!(
                unpack_x_error(pack_x_error(error_code, request_code)),
                Some(CaptureError::X {
                    error_code,
                    request_code
                }),
                "error {error_code} request {request_code}"
            );
        }
        assert_eq!(unpack_x_error(0), None);
    }
}
