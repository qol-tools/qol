use std::ffi::c_void;

pub(crate) type CfRef = *const c_void;

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct CGPoint {
    pub(crate) x: f64,
    pub(crate) y: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct CGSize {
    pub(crate) width: f64,
    pub(crate) height: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct CGRect {
    pub(crate) origin: CGPoint,
    pub(crate) size: CGSize,
}

const K_CF_NUMBER_INT32_TYPE: isize = 3;
const K_CF_NUMBER_SINT64_TYPE: isize = 4;
const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    pub(crate) fn CGWindowListCopyWindowInfo(option: u32, relative_to: u32) -> CfRef;
    pub(crate) fn CGEventCreate(source: CfRef) -> CfRef;
    pub(crate) fn CGEventGetLocation(event: CfRef) -> CGPoint;
    fn CGRectMakeWithDictionaryRepresentation(dict: CfRef, rect: *mut CGRect) -> bool;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    pub(crate) fn CFArrayGetCount(array: CfRef) -> isize;
    pub(crate) fn CFArrayGetValueAtIndex(array: CfRef, index: isize) -> CfRef;
    pub(crate) fn CFDataCreate(allocator: CfRef, bytes: *const u8, length: isize) -> CfRef;
    pub(crate) fn CFRetain(cf: CfRef) -> CfRef;
    pub(crate) static kCFBooleanTrue: CfRef;
    pub(crate) static kCFBooleanFalse: CfRef;
    fn CFRelease(cf: CfRef);
    fn CFDictionaryGetValue(dict: CfRef, key: CfRef) -> CfRef;
    fn CFNumberGetValue(number: CfRef, number_type: isize, value: *mut c_void) -> bool;
    fn CFStringCreateWithBytes(
        allocator: CfRef,
        bytes: *const u8,
        length: isize,
        encoding: u32,
        is_external: bool,
    ) -> CfRef;
    fn CFStringGetLength(string: CfRef) -> isize;
    fn CFStringGetMaximumSizeForEncoding(length: isize, encoding: u32) -> isize;
    fn CFStringGetCString(string: CfRef, buffer: *mut u8, size: isize, encoding: u32) -> bool;
}

#[derive(Debug)]
pub(crate) struct Cf(CfRef);

impl Cf {
    pub(crate) fn owning(created: CfRef) -> Option<Self> {
        (!created.is_null()).then(|| Self(created))
    }

    pub(crate) fn retaining(borrowed: CfRef) -> Option<Self> {
        if borrowed.is_null() {
            return None;
        }
        Self::owning(unsafe { CFRetain(borrowed) })
    }

    pub(crate) fn string(text: &str) -> Option<Self> {
        Self::owning(unsafe {
            CFStringCreateWithBytes(
                std::ptr::null(),
                text.as_ptr(),
                text.len() as isize,
                K_CF_STRING_ENCODING_UTF8,
                false,
            )
        })
    }

    pub(crate) fn as_ptr(&self) -> CfRef {
        self.0
    }
}

impl Drop for Cf {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) }
    }
}

pub(crate) unsafe fn dict_value(dict: CfRef, key: &Cf) -> Option<CfRef> {
    let value = CFDictionaryGetValue(dict, key.as_ptr());
    (!value.is_null()).then_some(value)
}

pub(crate) unsafe fn dict_i32(dict: CfRef, key: &Cf) -> Option<i32> {
    let value = dict_value(dict, key)?;
    let mut number: i32 = 0;
    CFNumberGetValue(
        value,
        K_CF_NUMBER_INT32_TYPE,
        &mut number as *mut i32 as *mut c_void,
    )
    .then_some(number)
}

pub(crate) unsafe fn dict_rect(dict: CfRef, key: &Cf) -> Option<CGRect> {
    let value = dict_value(dict, key)?;
    let mut rect = CGRect {
        origin: CGPoint { x: 0.0, y: 0.0 },
        size: CGSize {
            width: 0.0,
            height: 0.0,
        },
    };
    CGRectMakeWithDictionaryRepresentation(value, &mut rect).then_some(rect)
}

pub(crate) unsafe fn dict_string(dict: CfRef, key: &Cf) -> Option<String> {
    string(dict_value(dict, key)?)
}

pub(crate) unsafe fn string(text: CfRef) -> Option<String> {
    if text.is_null() {
        return None;
    }
    let length = CFStringGetLength(text);
    if length <= 0 {
        return Some(String::new());
    }
    let capacity = CFStringGetMaximumSizeForEncoding(length, K_CF_STRING_ENCODING_UTF8);
    if capacity <= 0 {
        return None;
    }
    let mut buffer = vec![0u8; capacity as usize + 1];
    if !CFStringGetCString(
        text,
        buffer.as_mut_ptr(),
        buffer.len() as isize,
        K_CF_STRING_ENCODING_UTF8,
    ) {
        return None;
    }
    let end = buffer
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(buffer.len());
    buffer.truncate(end);
    String::from_utf8(buffer).ok()
}

pub(crate) unsafe fn number_u32(number: CfRef) -> Option<u32> {
    if number.is_null() {
        return None;
    }
    let mut value: i64 = 0;
    CFNumberGetValue(
        number,
        K_CF_NUMBER_SINT64_TYPE,
        &mut value as *mut i64 as *mut c_void,
    )
    .then_some(value as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_null_reference_is_never_owned_or_released() {
        assert!(Cf::owning(std::ptr::null()).is_none());
        assert!(Cf::retaining(std::ptr::null()).is_none());
    }

    #[test]
    fn an_absent_attribute_reads_as_none() {
        let app = super::super::ax::AxElement::app(std::process::id() as i32);
        assert!(app.is_some());
        assert_eq!(super::super::ax::focused_window_id(-1), None);
    }
}
