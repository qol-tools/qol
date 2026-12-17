use std::ffi::{c_char, c_int, c_ulong, c_void, CStr};
use std::os::fd::{FromRawFd, OwnedFd};
use std::ptr::NonNull;

use super::library::{function_from, Library};
use super::CaptureError;

type EglDisplay = *mut c_void;
type EglImage = *mut c_void;
type EglBoolean = u32;

const NATIVE_PIXMAP: u32 = 0x30b0;
const MAX_PLANES: usize = 4;
pub(super) const XRGB8888: u32 = 0x3432_5258;

type GetDisplay = unsafe extern "C" fn(*mut c_void) -> EglDisplay;
type Initialize = unsafe extern "C" fn(EglDisplay, *mut i32, *mut i32) -> EglBoolean;
type Terminate = unsafe extern "C" fn(EglDisplay) -> EglBoolean;
type GetError = unsafe extern "C" fn() -> i32;
type GetProcAddress = unsafe extern "C" fn(*const c_char) -> *mut c_void;
type CreateImage =
    unsafe extern "C" fn(EglDisplay, *mut c_void, u32, *mut c_void, *const isize) -> EglImage;
type DestroyImage = unsafe extern "C" fn(EglDisplay, EglImage) -> EglBoolean;
type ExportQuery =
    unsafe extern "C" fn(EglDisplay, EglImage, *mut c_int, *mut c_int, *mut u64) -> EglBoolean;
type Export =
    unsafe extern "C" fn(EglDisplay, EglImage, *mut c_int, *mut i32, *mut i32) -> EglBoolean;

#[derive(Debug)]
pub(super) struct DmaBufExport {
    pub(super) fd: OwnedFd,
    pub(super) stride: u32,
    pub(super) offset: u32,
    pub(super) modifier: u64,
}

pub(super) struct Egl {
    display: EglDisplay,
    terminate: Terminate,
    get_error: GetError,
    create_image: CreateImage,
    destroy_image: DestroyImage,
    export_query: ExportQuery,
    export: Export,
}

impl Egl {
    pub(super) fn open(x_display: *mut c_void) -> Result<Self, CaptureError> {
        let library = Library::open(c"libEGL.so.1")?;
        let get_display: GetDisplay = library.function(c"eglGetDisplay")?;
        let initialize: Initialize = library.function(c"eglInitialize")?;
        let get_proc_address: GetProcAddress = library.function(c"eglGetProcAddress")?;
        let get_error: GetError = library.function(c"eglGetError")?;
        // SAFETY: the X display is open and stays open for the life of this EGL display.
        let display = unsafe { get_display(x_display) };
        if display.is_null() {
            return Err(CaptureError::Egl {
                call: "eglGetDisplay",
                code: 0,
            });
        }
        // SAFETY: display is an EGL display, and null version pointers are allowed.
        if unsafe { initialize(display, std::ptr::null_mut(), std::ptr::null_mut()) } == 0 {
            return Err(CaptureError::Egl {
                call: "eglInitialize",
                // SAFETY: eglGetError takes no arguments and reads this thread's last EGL error.
                code: unsafe { get_error() },
            });
        }
        Ok(Self {
            display,
            terminate: library.function(c"eglTerminate")?,
            get_error,
            create_image: library.function(c"eglCreateImage")?,
            destroy_image: library.function(c"eglDestroyImage")?,
            export_query: extension(get_proc_address, c"eglExportDMABUFImageQueryMESA")?,
            export: extension(get_proc_address, c"eglExportDMABUFImageMESA")?,
        })
    }

    pub(super) fn image_from_pixmap(
        &self,
        pixmap: c_ulong,
    ) -> Result<NonNull<c_void>, CaptureError> {
        // SAFETY: the pixmap was created and round-tripped on the X display this EGL display wraps, and no attributes are passed.
        let image = unsafe {
            (self.create_image)(
                self.display,
                std::ptr::null_mut(),
                NATIVE_PIXMAP,
                pixmap as usize as *mut c_void,
                std::ptr::null(),
            )
        };
        NonNull::new(image).ok_or_else(|| self.error("eglCreateImage"))
    }

    pub(super) fn export(&self, image: NonNull<c_void>) -> Result<DmaBufExport, CaptureError> {
        let mut fourcc: c_int = 0;
        let mut planes: c_int = 0;
        let mut modifiers = [0u64; MAX_PLANES];
        // SAFETY: the image is live, and the modifier array holds the most planes a DRM format has.
        let queried = unsafe {
            (self.export_query)(
                self.display,
                image.as_ptr(),
                &mut fourcc,
                &mut planes,
                modifiers.as_mut_ptr(),
            )
        };
        if queried == 0 {
            return Err(self.error("eglExportDMABUFImageQueryMESA"));
        }
        let shape = ExportShape {
            fourcc: fourcc as u32,
            planes,
        };
        shape.check()?;
        let mut fds: [c_int; MAX_PLANES] = [-1; MAX_PLANES];
        let mut strides = [0i32; MAX_PLANES];
        let mut offsets = [0i32; MAX_PLANES];
        // SAFETY: the image is live and each array holds more entries than the one plane checked above.
        let exported = unsafe {
            (self.export)(
                self.display,
                image.as_ptr(),
                fds.as_mut_ptr(),
                strides.as_mut_ptr(),
                offsets.as_mut_ptr(),
            )
        };
        if exported == 0 || fds[0] < 0 {
            return Err(self.error("eglExportDMABUFImageMESA"));
        }
        // SAFETY: EGL handed this new DMA-BUF descriptor to the caller, which now owns it.
        let fd = unsafe { OwnedFd::from_raw_fd(fds[0]) };
        Ok(DmaBufExport {
            fd,
            stride: strides[0] as u32,
            offset: offsets[0] as u32,
            modifier: modifiers[0],
        })
    }

    pub(super) fn destroy_image(&self, image: NonNull<c_void>) {
        // SAFETY: the image was created on this display and is destroyed exactly once.
        unsafe { (self.destroy_image)(self.display, image.as_ptr()) };
    }

    fn error(&self, call: &'static str) -> CaptureError {
        CaptureError::Egl {
            call,
            // SAFETY: eglGetError takes no arguments and reads this thread's last EGL error.
            code: unsafe { (self.get_error)() },
        }
    }
}

impl Drop for Egl {
    fn drop(&mut self) {
        // SAFETY: the display was initialized in open and is terminated exactly once.
        unsafe { (self.terminate)(self.display) };
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ExportShape {
    pub(super) fourcc: u32,
    pub(super) planes: c_int,
}

impl ExportShape {
    pub(super) fn check(self) -> Result<(), CaptureError> {
        if self.fourcc == XRGB8888 && self.planes == 1 {
            return Ok(());
        }
        Err(CaptureError::UnexpectedExport {
            fourcc: self.fourcc,
            planes: self.planes,
        })
    }
}

fn extension<F: Copy>(
    get_proc_address: GetProcAddress,
    name: &'static CStr,
) -> Result<F, CaptureError> {
    // SAFETY: eglGetProcAddress takes a NUL-terminated name and returns the extension entry point or null.
    let address = unsafe { get_proc_address(name.as_ptr()) };
    NonNull::new(address)
        .map(function_from)
        .ok_or(CaptureError::ExportUnsupported)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_single_plane_xrgb_export_is_streamed() {
        let cases = [
            (XRGB8888, 1, true),
            (XRGB8888, 2, false),
            (XRGB8888, 0, false),
            (0x3432_5241, 1, false),
            (0, 0, false),
        ];
        for (fourcc, planes, accepted) in cases {
            let shape = ExportShape { fourcc, planes };
            assert_eq!(shape.check().is_ok(), accepted, "shape: {shape:?}");
        }
    }
}
