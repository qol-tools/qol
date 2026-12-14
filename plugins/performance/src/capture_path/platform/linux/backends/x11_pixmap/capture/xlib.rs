#![allow(
    dead_code,
    reason = "these structs mirror the X11 headers, and Xlib reads and writes their fields through raw pointers"
)]

use std::ffi::{c_char, c_int, c_long, c_short, c_uchar, c_uint, c_ulong, c_ushort, c_void};

use super::library::{Library, LoadError};

pub(super) type Display = c_void;
pub(super) type Visual = c_void;
pub(super) type XImage = c_void;
pub(super) type PictFormat = c_void;
pub(super) type Gc = *mut c_void;
pub(super) type Xid = c_ulong;
pub(super) type Bool = c_int;
pub(super) type ErrorHandler = unsafe extern "C" fn(*mut Display, *mut ErrorEvent) -> c_int;

pub(super) const FALSE: Bool = 0;
pub(super) const TRUE: Bool = 1;
pub(super) const NONE: Xid = 0;
pub(super) const INCLUDE_INFERIORS: c_int = 1;
pub(super) const Z_PIXMAP: c_int = 2;
pub(super) const ALL_PLANES: c_ulong = !0;
pub(super) const SCREEN_DEPTH: c_uint = 24;
pub(super) const ARGB_DEPTH: c_uint = 32;
pub(super) const PICT_STANDARD_ARGB32: c_int = 0;
pub(super) const PICT_STANDARD_RGB24: c_int = 1;
pub(super) const PICT_OP_SRC: c_int = 1;
pub(super) const PICT_OP_OVER: c_int = 3;
pub(super) const IS_VIEWABLE: c_int = 2;
pub(super) const COMPOSITE_REDIRECT_AUTOMATIC: c_int = 0;
pub(super) const FIXES_CURSOR_NOTIFY: c_int = 1;
pub(super) const FIXES_DISPLAY_CURSOR_NOTIFY_MASK: c_ulong = 1;

#[repr(C)]
pub(super) struct MonitorInfo {
    pub(super) name: Xid,
    pub(super) primary: Bool,
    pub(super) automatic: Bool,
    pub(super) noutput: c_int,
    pub(super) x: c_int,
    pub(super) y: c_int,
    pub(super) width: c_int,
    pub(super) height: c_int,
    pub(super) mwidth: c_int,
    pub(super) mheight: c_int,
    pub(super) outputs: *mut Xid,
}

#[repr(C)]
pub(super) struct WindowAttributes {
    pub(super) x: c_int,
    pub(super) y: c_int,
    pub(super) width: c_int,
    pub(super) height: c_int,
    pub(super) border_width: c_int,
    pub(super) depth: c_int,
    pub(super) visual: *mut Visual,
    pub(super) root: Xid,
    pub(super) class: c_int,
    pub(super) bit_gravity: c_int,
    pub(super) win_gravity: c_int,
    pub(super) backing_store: c_int,
    pub(super) backing_planes: c_ulong,
    pub(super) backing_pixel: c_ulong,
    pub(super) save_under: Bool,
    pub(super) colormap: Xid,
    pub(super) map_installed: Bool,
    pub(super) map_state: c_int,
    pub(super) all_event_masks: c_long,
    pub(super) your_event_mask: c_long,
    pub(super) do_not_propagate_mask: c_long,
    pub(super) override_redirect: Bool,
    pub(super) screen: *mut c_void,
}

impl WindowAttributes {
    pub(super) fn empty() -> Self {
        Self {
            x: 0,
            y: 0,
            width: 0,
            height: 0,
            border_width: 0,
            depth: 0,
            visual: std::ptr::null_mut(),
            root: NONE,
            class: 0,
            bit_gravity: 0,
            win_gravity: 0,
            backing_store: 0,
            backing_planes: 0,
            backing_pixel: 0,
            save_under: FALSE,
            colormap: NONE,
            map_installed: FALSE,
            map_state: 0,
            all_event_masks: 0,
            your_event_mask: 0,
            do_not_propagate_mask: 0,
            override_redirect: FALSE,
            screen: std::ptr::null_mut(),
        }
    }
}

#[repr(C)]
pub(super) struct CursorImage {
    pub(super) x: c_short,
    pub(super) y: c_short,
    pub(super) width: c_ushort,
    pub(super) height: c_ushort,
    pub(super) xhot: c_ushort,
    pub(super) yhot: c_ushort,
    pub(super) cursor_serial: c_ulong,
    pub(super) pixels: *mut c_ulong,
    pub(super) atom: Xid,
    pub(super) name: *const c_char,
}

#[repr(C)]
pub(super) struct ErrorEvent {
    pub(super) kind: c_int,
    pub(super) display: *mut Display,
    pub(super) resourceid: Xid,
    pub(super) serial: c_ulong,
    pub(super) error_code: c_uchar,
    pub(super) request_code: c_uchar,
    pub(super) minor_code: c_uchar,
}

#[repr(C)]
pub(super) struct Event {
    pub(super) kind: c_int,
    pad: [c_int; 1],
    rest: [c_long; 23],
}

impl Event {
    pub(super) fn empty() -> Self {
        Self {
            kind: 0,
            pad: [0],
            rest: [0; 23],
        }
    }
}

type OpenDisplay = unsafe extern "C" fn(*const c_char) -> *mut Display;
type CloseDisplay = unsafe extern "C" fn(*mut Display) -> c_int;
type DefaultRootWindow = unsafe extern "C" fn(*mut Display) -> Xid;
type DefaultScreen = unsafe extern "C" fn(*mut Display) -> c_int;
type DefaultVisual = unsafe extern "C" fn(*mut Display, c_int) -> *mut Visual;
type ConnectionNumber = unsafe extern "C" fn(*mut Display) -> c_int;
type SetErrorHandler = unsafe extern "C" fn(Option<ErrorHandler>) -> Option<ErrorHandler>;
type SyncDisplay = unsafe extern "C" fn(*mut Display, Bool) -> c_int;
type CreatePixmap = unsafe extern "C" fn(*mut Display, Xid, c_uint, c_uint, c_uint) -> Xid;
type FreePixmap = unsafe extern "C" fn(*mut Display, Xid) -> c_int;
type CreateGc = unsafe extern "C" fn(*mut Display, Xid, c_ulong, *mut c_void) -> Gc;
type FreeGc = unsafe extern "C" fn(*mut Display, Gc) -> c_int;
type FillRectangle =
    unsafe extern "C" fn(*mut Display, Xid, Gc, c_int, c_int, c_uint, c_uint) -> c_int;
type GetWindowAttributes = unsafe extern "C" fn(*mut Display, Xid, *mut WindowAttributes) -> c_int;
type TranslateCoordinates = unsafe extern "C" fn(
    *mut Display,
    Xid,
    Xid,
    c_int,
    c_int,
    *mut c_int,
    *mut c_int,
    *mut Xid,
) -> Bool;
type SetSubwindowMode = unsafe extern "C" fn(*mut Display, Gc, c_int) -> c_int;
type SetGraphicsExposures = unsafe extern "C" fn(*mut Display, Gc, Bool) -> c_int;
type CopyArea = unsafe extern "C" fn(
    *mut Display,
    Xid,
    Xid,
    Gc,
    c_int,
    c_int,
    c_uint,
    c_uint,
    c_int,
    c_int,
) -> c_int;
type GetImage = unsafe extern "C" fn(
    *mut Display,
    Xid,
    c_int,
    c_int,
    c_uint,
    c_uint,
    c_ulong,
    c_int,
) -> *mut XImage;
type DestroyImage = unsafe extern "C" fn(*mut XImage) -> c_int;
type CreateImage = unsafe extern "C" fn(
    *mut Display,
    *mut Visual,
    c_uint,
    c_int,
    c_int,
    *mut c_char,
    c_uint,
    c_uint,
    c_int,
    c_int,
) -> *mut XImage;
type PutImage = unsafe extern "C" fn(
    *mut Display,
    Xid,
    Gc,
    *mut XImage,
    c_int,
    c_int,
    c_int,
    c_int,
    c_uint,
    c_uint,
) -> c_int;
type Free = unsafe extern "C" fn(*mut c_void) -> c_int;
type GetAtomName = unsafe extern "C" fn(*mut Display, Xid) -> *mut c_char;
type QueryPointer = unsafe extern "C" fn(
    *mut Display,
    Xid,
    *mut Xid,
    *mut Xid,
    *mut c_int,
    *mut c_int,
    *mut c_int,
    *mut c_int,
    *mut c_uint,
) -> Bool;
type Pending = unsafe extern "C" fn(*mut Display) -> c_int;
type NextEvent = unsafe extern "C" fn(*mut Display, *mut Event) -> c_int;
type GetMonitors = unsafe extern "C" fn(*mut Display, Xid, Bool, *mut c_int) -> *mut MonitorInfo;
type FreeMonitors = unsafe extern "C" fn(*mut MonitorInfo);
type FixesQueryExtension = unsafe extern "C" fn(*mut Display, *mut c_int, *mut c_int) -> Bool;
type FixesSelectCursorInput = unsafe extern "C" fn(*mut Display, Xid, c_ulong);
type FixesGetCursorImage = unsafe extern "C" fn(*mut Display) -> *mut CursorImage;
type RenderFindStandardFormat = unsafe extern "C" fn(*mut Display, c_int) -> *mut PictFormat;
type RenderCreatePicture =
    unsafe extern "C" fn(*mut Display, Xid, *const PictFormat, c_ulong, *const c_void) -> Xid;
type RenderFindVisualFormat = unsafe extern "C" fn(*mut Display, *const Visual) -> *mut PictFormat;
type RenderFreePicture = unsafe extern "C" fn(*mut Display, Xid);
type CompositeQueryExtension = unsafe extern "C" fn(*mut Display, *mut c_int, *mut c_int) -> Bool;
type CompositeRedirectWindow = unsafe extern "C" fn(*mut Display, Xid, c_int);
type CompositeNameWindowPixmap = unsafe extern "C" fn(*mut Display, Xid) -> Xid;
type RenderComposite = unsafe extern "C" fn(
    *mut Display,
    c_int,
    Xid,
    Xid,
    Xid,
    c_int,
    c_int,
    c_int,
    c_int,
    c_int,
    c_int,
    c_uint,
    c_uint,
);

pub(super) struct Xlib {
    pub(super) open_display: OpenDisplay,
    pub(super) close_display: CloseDisplay,
    pub(super) default_root_window: DefaultRootWindow,
    pub(super) default_screen: DefaultScreen,
    pub(super) default_visual: DefaultVisual,
    pub(super) connection_number: ConnectionNumber,
    pub(super) set_error_handler: SetErrorHandler,
    pub(super) sync: SyncDisplay,
    pub(super) create_pixmap: CreatePixmap,
    pub(super) free_pixmap: FreePixmap,
    pub(super) create_gc: CreateGc,
    pub(super) free_gc: FreeGc,
    pub(super) fill_rectangle: FillRectangle,
    pub(super) get_window_attributes: GetWindowAttributes,
    pub(super) translate_coordinates: TranslateCoordinates,
    pub(super) set_subwindow_mode: SetSubwindowMode,
    pub(super) set_graphics_exposures: SetGraphicsExposures,
    pub(super) copy_area: CopyArea,
    pub(super) get_image: GetImage,
    pub(super) destroy_image: DestroyImage,
    pub(super) create_image: CreateImage,
    pub(super) put_image: PutImage,
    pub(super) free: Free,
    pub(super) get_atom_name: GetAtomName,
    pub(super) query_pointer: QueryPointer,
    pub(super) pending: Pending,
    pub(super) next_event: NextEvent,
    pub(super) get_monitors: GetMonitors,
    pub(super) free_monitors: FreeMonitors,
    pub(super) fixes_query_extension: FixesQueryExtension,
    pub(super) fixes_select_cursor_input: FixesSelectCursorInput,
    pub(super) fixes_get_cursor_image: FixesGetCursorImage,
    pub(super) render_find_standard_format: RenderFindStandardFormat,
    pub(super) render_create_picture: RenderCreatePicture,
    pub(super) render_find_visual_format: RenderFindVisualFormat,
    pub(super) render_free_picture: RenderFreePicture,
    pub(super) render_composite: RenderComposite,
}

pub(super) struct Composite {
    pub(super) query_extension: CompositeQueryExtension,
    pub(super) redirect_window: CompositeRedirectWindow,
    pub(super) name_window_pixmap: CompositeNameWindowPixmap,
}

impl Composite {
    pub(super) fn load() -> Result<Self, LoadError> {
        let composite = Library::open(c"libXcomposite.so.1")?;
        Ok(Self {
            query_extension: composite.function(c"XCompositeQueryExtension")?,
            redirect_window: composite.function(c"XCompositeRedirectWindow")?,
            name_window_pixmap: composite.function(c"XCompositeNameWindowPixmap")?,
        })
    }
}

impl Xlib {
    pub(super) fn load() -> Result<Self, LoadError> {
        let x11 = Library::open(c"libX11.so.6")?;
        let randr = Library::open(c"libXrandr.so.2")?;
        let fixes = Library::open(c"libXfixes.so.3")?;
        let render = Library::open(c"libXrender.so.1")?;
        Ok(Self {
            open_display: x11.function(c"XOpenDisplay")?,
            close_display: x11.function(c"XCloseDisplay")?,
            default_root_window: x11.function(c"XDefaultRootWindow")?,
            default_screen: x11.function(c"XDefaultScreen")?,
            default_visual: x11.function(c"XDefaultVisual")?,
            connection_number: x11.function(c"XConnectionNumber")?,
            set_error_handler: x11.function(c"XSetErrorHandler")?,
            sync: x11.function(c"XSync")?,
            create_pixmap: x11.function(c"XCreatePixmap")?,
            free_pixmap: x11.function(c"XFreePixmap")?,
            create_gc: x11.function(c"XCreateGC")?,
            free_gc: x11.function(c"XFreeGC")?,
            fill_rectangle: x11.function(c"XFillRectangle")?,
            get_window_attributes: x11.function(c"XGetWindowAttributes")?,
            translate_coordinates: x11.function(c"XTranslateCoordinates")?,
            set_subwindow_mode: x11.function(c"XSetSubwindowMode")?,
            set_graphics_exposures: x11.function(c"XSetGraphicsExposures")?,
            copy_area: x11.function(c"XCopyArea")?,
            get_image: x11.function(c"XGetImage")?,
            destroy_image: x11.function(c"XDestroyImage")?,
            create_image: x11.function(c"XCreateImage")?,
            put_image: x11.function(c"XPutImage")?,
            free: x11.function(c"XFree")?,
            get_atom_name: x11.function(c"XGetAtomName")?,
            query_pointer: x11.function(c"XQueryPointer")?,
            pending: x11.function(c"XPending")?,
            next_event: x11.function(c"XNextEvent")?,
            get_monitors: randr.function(c"XRRGetMonitors")?,
            free_monitors: randr.function(c"XRRFreeMonitors")?,
            fixes_query_extension: fixes.function(c"XFixesQueryExtension")?,
            fixes_select_cursor_input: fixes.function(c"XFixesSelectCursorInput")?,
            fixes_get_cursor_image: fixes.function(c"XFixesGetCursorImage")?,
            render_find_standard_format: render.function(c"XRenderFindStandardFormat")?,
            render_create_picture: render.function(c"XRenderCreatePicture")?,
            render_find_visual_format: render.function(c"XRenderFindVisualFormat")?,
            render_free_picture: render.function(c"XRenderFreePicture")?,
            render_composite: render.function(c"XRenderComposite")?,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::mem::{align_of, offset_of, size_of};

    use super::*;

    #[test]
    fn bound_structs_match_the_x11_headers() {
        let sizes = [
            ("XRRMonitorInfo", size_of::<MonitorInfo>(), 56),
            ("XFixesCursorImage", size_of::<CursorImage>(), 48),
            ("XErrorEvent", size_of::<ErrorEvent>(), 40),
            ("XWindowAttributes", size_of::<WindowAttributes>(), 136),
            ("XEvent", size_of::<Event>(), 192),
            ("XEvent align", align_of::<Event>(), 8),
        ];
        for (name, actual, expected) in sizes {
            assert_eq!(actual, expected, "{name}");
        }
        let fields = [
            ("XRRMonitorInfo.name", offset_of!(MonitorInfo, name), 0),
            (
                "XRRMonitorInfo.primary",
                offset_of!(MonitorInfo, primary),
                8,
            ),
            (
                "XRRMonitorInfo.automatic",
                offset_of!(MonitorInfo, automatic),
                12,
            ),
            (
                "XRRMonitorInfo.noutput",
                offset_of!(MonitorInfo, noutput),
                16,
            ),
            ("XRRMonitorInfo.x", offset_of!(MonitorInfo, x), 20),
            ("XRRMonitorInfo.y", offset_of!(MonitorInfo, y), 24),
            ("XRRMonitorInfo.width", offset_of!(MonitorInfo, width), 28),
            ("XRRMonitorInfo.height", offset_of!(MonitorInfo, height), 32),
            ("XRRMonitorInfo.mwidth", offset_of!(MonitorInfo, mwidth), 36),
            (
                "XRRMonitorInfo.mheight",
                offset_of!(MonitorInfo, mheight),
                40,
            ),
            (
                "XRRMonitorInfo.outputs",
                offset_of!(MonitorInfo, outputs),
                48,
            ),
            ("XFixesCursorImage.x", offset_of!(CursorImage, x), 0),
            ("XFixesCursorImage.y", offset_of!(CursorImage, y), 2),
            ("XFixesCursorImage.width", offset_of!(CursorImage, width), 4),
            (
                "XFixesCursorImage.height",
                offset_of!(CursorImage, height),
                6,
            ),
            ("XFixesCursorImage.xhot", offset_of!(CursorImage, xhot), 8),
            ("XFixesCursorImage.yhot", offset_of!(CursorImage, yhot), 10),
            (
                "XFixesCursorImage.cursor_serial",
                offset_of!(CursorImage, cursor_serial),
                16,
            ),
            (
                "XFixesCursorImage.pixels",
                offset_of!(CursorImage, pixels),
                24,
            ),
            ("XFixesCursorImage.atom", offset_of!(CursorImage, atom), 32),
            ("XFixesCursorImage.name", offset_of!(CursorImage, name), 40),
            ("XErrorEvent.type", offset_of!(ErrorEvent, kind), 0),
            ("XErrorEvent.display", offset_of!(ErrorEvent, display), 8),
            (
                "XErrorEvent.resourceid",
                offset_of!(ErrorEvent, resourceid),
                16,
            ),
            ("XErrorEvent.serial", offset_of!(ErrorEvent, serial), 24),
            (
                "XErrorEvent.error_code",
                offset_of!(ErrorEvent, error_code),
                32,
            ),
            (
                "XErrorEvent.request_code",
                offset_of!(ErrorEvent, request_code),
                33,
            ),
            (
                "XErrorEvent.minor_code",
                offset_of!(ErrorEvent, minor_code),
                34,
            ),
            ("XWindowAttributes.x", offset_of!(WindowAttributes, x), 0),
            ("XWindowAttributes.y", offset_of!(WindowAttributes, y), 4),
            (
                "XWindowAttributes.width",
                offset_of!(WindowAttributes, width),
                8,
            ),
            (
                "XWindowAttributes.height",
                offset_of!(WindowAttributes, height),
                12,
            ),
            (
                "XWindowAttributes.depth",
                offset_of!(WindowAttributes, depth),
                20,
            ),
            (
                "XWindowAttributes.visual",
                offset_of!(WindowAttributes, visual),
                24,
            ),
            (
                "XWindowAttributes.root",
                offset_of!(WindowAttributes, root),
                32,
            ),
            (
                "XWindowAttributes.save_under",
                offset_of!(WindowAttributes, save_under),
                72,
            ),
            (
                "XWindowAttributes.colormap",
                offset_of!(WindowAttributes, colormap),
                80,
            ),
            (
                "XWindowAttributes.map_state",
                offset_of!(WindowAttributes, map_state),
                92,
            ),
            (
                "XWindowAttributes.override_redirect",
                offset_of!(WindowAttributes, override_redirect),
                120,
            ),
            (
                "XWindowAttributes.screen",
                offset_of!(WindowAttributes, screen),
                128,
            ),
            ("XEvent.type", offset_of!(Event, kind), 0),
        ];
        for (name, actual, expected) in fields {
            assert_eq!(actual, expected, "{name}");
        }
    }
}
