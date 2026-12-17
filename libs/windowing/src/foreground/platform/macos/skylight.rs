use std::ffi::{c_char, c_void};
use std::sync::OnceLock;

extern "C" {
    fn dlopen(path: *const c_char, mode: i32) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

const RTLD_NOW: i32 = 2;
const USER_GENERATED: u32 = 0x200;
const KEY_RECORD_LENGTH: usize = 0xf8;
const KEY_RECORD_PHASES: [u8; 2] = [0x01, 0x02];

#[repr(C)]
#[derive(Clone, Copy)]
struct ProcessSerialNumber {
    high: u32,
    low: u32,
}

type SetFrontFn = unsafe extern "C" fn(*const ProcessSerialNumber, u32, u32) -> i32;
type PostEventFn = unsafe extern "C" fn(*const ProcessSerialNumber, *const u8) -> i32;

struct SkyLight {
    set_front: SetFrontFn,
    post_event: PostEventFn,
}

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn GetProcessForPID(pid: i32, psn: *mut ProcessSerialNumber) -> i32;
}

fn skylight() -> Option<&'static SkyLight> {
    static RESOLVED: OnceLock<Option<SkyLight>> = OnceLock::new();
    RESOLVED
        .get_or_init(|| unsafe {
            let path = c"/System/Library/PrivateFrameworks/SkyLight.framework/SkyLight";
            let handle = dlopen(path.as_ptr(), RTLD_NOW);
            if handle.is_null() {
                return None;
            }
            let set_front = dlsym(handle, c"_SLPSSetFrontProcessWithOptions".as_ptr());
            let post_event = dlsym(handle, c"SLPSPostEventRecordTo".as_ptr());
            if set_front.is_null() || post_event.is_null() {
                return None;
            }
            Some(SkyLight {
                set_front: std::mem::transmute::<*mut c_void, SetFrontFn>(set_front),
                post_event: std::mem::transmute::<*mut c_void, PostEventFn>(post_event),
            })
        })
        .as_ref()
}

pub(super) fn set_front(pid: i32, window_id: u32) -> bool {
    let Some(skylight) = skylight() else {
        return false;
    };
    let mut psn = ProcessSerialNumber { high: 0, low: 0 };
    if unsafe { GetProcessForPID(pid, &mut psn) } != 0 {
        return false;
    }
    unsafe { (skylight.set_front)(&psn, window_id, USER_GENERATED) };
    for record in key_window_records(window_id) {
        unsafe { (skylight.post_event)(&psn, record.as_ptr()) };
    }
    true
}

fn key_window_records(window_id: u32) -> [[u8; KEY_RECORD_LENGTH]; 2] {
    KEY_RECORD_PHASES.map(|phase| {
        let mut record = [0u8; KEY_RECORD_LENGTH];
        record[0x04] = KEY_RECORD_LENGTH as u8;
        record[0x08] = phase;
        record[0x3a] = 0x10;
        record[0x3c..0x40].copy_from_slice(&window_id.to_ne_bytes());
        record[0x20..0x30].fill(0xff);
        record
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_window_records_differ_only_in_their_phase_byte() {
        let window_id = 0x0a0b_0c0d;
        let [down, up] = key_window_records(window_id);
        for record in [down, up] {
            assert_eq!(record.len(), 0xf8);
            assert_eq!(record[0x04], 0xf8);
            assert_eq!(record[0x3a], 0x10);
            assert_eq!(record[0x3c..0x40], window_id.to_ne_bytes());
            assert!(record[0x20..0x30].iter().all(|byte| *byte == 0xff));
        }
        assert_eq!(down[0x08], 0x01);
        assert_eq!(up[0x08], 0x02);
        let differing = (0..KEY_RECORD_LENGTH)
            .filter(|index| down[*index] != up[*index])
            .collect::<Vec<_>>();
        assert_eq!(differing, vec![0x08]);
    }

    #[test]
    fn every_other_byte_of_a_key_window_record_is_zero() {
        let [record, _] = key_window_records(7);
        let set = [0x04usize, 0x08, 0x3a, 0x3c, 0x3d, 0x3e, 0x3f];
        for (index, byte) in record.iter().enumerate() {
            if set.contains(&index) || (0x20..0x30).contains(&index) {
                continue;
            }
            assert_eq!(*byte, 0, "byte {index:#x}");
        }
    }
}
