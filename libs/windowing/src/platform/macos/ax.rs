use std::ffi::c_void;
use std::time::{Duration, Instant};

use super::ffi::{self, Cf, CfRef};

const MESSAGING_TIMEOUT_SECONDS: f32 = 0.05;
const BRUTE_FORCE_BUDGET: Duration = Duration::from_millis(100);
const BRUTE_FORCE_ELEMENT_IDS: std::ops::Range<i64> = 0..1000;
const REMOTE_TOKEN_LENGTH: usize = 20;
const REMOTE_TOKEN_MARK: i32 = 0x636f_636f;
const AX_SUCCESS: i32 = 0;

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXUIElementCreateApplication(pid: i32) -> CfRef;
    fn AXUIElementCopyAttributeValue(element: CfRef, attribute: CfRef, value: *mut CfRef) -> i32;
    fn AXUIElementSetAttributeValue(element: CfRef, attribute: CfRef, value: CfRef) -> i32;
    fn AXUIElementPerformAction(element: CfRef, action: CfRef) -> i32;
    fn AXUIElementSetMessagingTimeout(element: CfRef, timeout: f32) -> i32;
    fn _AXUIElementCreateWithRemoteToken(token: CfRef) -> CfRef;
    fn _AXUIElementGetWindow(element: CfRef, window_id: *mut u32) -> i32;
}

pub fn is_normal_window_subrole(subrole: Option<&str>) -> bool {
    matches!(subrole, None | Some("AXStandardWindow" | "AXDialog"))
}

#[derive(Debug)]
pub struct AxElement(Cf);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BruteForceScan {
    pub scanned: u32,
    pub readable: u32,
    pub windowish: u32,
    pub elapsed: Duration,
    pub hit: bool,
}

impl AxElement {
    fn capped(element: Cf) -> Self {
        unsafe { AXUIElementSetMessagingTimeout(element.as_ptr(), MESSAGING_TIMEOUT_SECONDS) };
        Self(element)
    }

    pub fn app(pid: i32) -> Option<Self> {
        Cf::owning(unsafe { AXUIElementCreateApplication(pid) }).map(Self::capped)
    }

    pub fn as_ptr(&self) -> *const c_void {
        self.0.as_ptr()
    }

    fn value_of(&self, attribute: &str) -> Option<Cf> {
        let attribute = Cf::string(attribute)?;
        let mut value: CfRef = std::ptr::null();
        let status =
            unsafe { AXUIElementCopyAttributeValue(self.as_ptr(), attribute.as_ptr(), &mut value) };
        let value = Cf::owning(value)?;
        (status == AX_SUCCESS).then_some(value)
    }

    pub fn child(&self, attribute: &str) -> Option<AxElement> {
        self.value_of(attribute).map(Self::capped)
    }

    pub fn set_bool(&self, attribute: &str, value: bool) -> bool {
        let Some(attribute) = Cf::string(attribute) else {
            return false;
        };
        let value = unsafe {
            if value {
                ffi::kCFBooleanTrue
            } else {
                ffi::kCFBooleanFalse
            }
        };
        let status =
            unsafe { AXUIElementSetAttributeValue(self.as_ptr(), attribute.as_ptr(), value) };
        status == AX_SUCCESS
    }

    pub fn perform(&self, action: &str) -> bool {
        let Some(action) = Cf::string(action) else {
            return false;
        };
        let status = unsafe { AXUIElementPerformAction(self.as_ptr(), action.as_ptr()) };
        status == AX_SUCCESS
    }

    pub fn window_id(&self) -> Option<u32> {
        let mut id = 0;
        if unsafe { _AXUIElementGetWindow(self.as_ptr(), &mut id) } == AX_SUCCESS && id > 0 {
            return Some(id);
        }
        let number = self.value_of("_AXWindowID")?;
        unsafe { ffi::number_u32(number.as_ptr()) }
    }

    pub fn title(&self) -> String {
        self.value_of("AXTitle")
            .and_then(|title| unsafe { ffi::string(title.as_ptr()) })
            .unwrap_or_default()
    }

    fn is_normal_window(&self) -> bool {
        let subrole = self
            .value_of("AXSubrole")
            .and_then(|subrole| unsafe { ffi::string(subrole.as_ptr()) });
        is_normal_window_subrole(subrole.as_deref())
    }

    fn windows(&self) -> Vec<AxElement> {
        let Some(list) = self.value_of("AXWindows") else {
            return Vec::new();
        };
        let count = unsafe { ffi::CFArrayGetCount(list.as_ptr()) };
        (0..count)
            .filter_map(|index| {
                Cf::retaining(unsafe { ffi::CFArrayGetValueAtIndex(list.as_ptr(), index) })
            })
            .map(Self::capped)
            .collect()
    }

    fn from_remote_token(pid: i32, element_id: i64) -> Option<Self> {
        let token = remote_token(pid, element_id);
        let data = Cf::owning(unsafe {
            ffi::CFDataCreate(std::ptr::null(), token.as_ptr(), token.len() as isize)
        })?;
        Cf::owning(unsafe { _AXUIElementCreateWithRemoteToken(data.as_ptr()) }).map(Self::capped)
    }
}

fn remote_token(pid: i32, element_id: i64) -> [u8; REMOTE_TOKEN_LENGTH] {
    let mut token = [0u8; REMOTE_TOKEN_LENGTH];
    token[0..4].copy_from_slice(&pid.to_le_bytes());
    token[8..12].copy_from_slice(&REMOTE_TOKEN_MARK.to_le_bytes());
    token[12..20].copy_from_slice(&element_id.to_le_bytes());
    token
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Candidate {
    id_matches: bool,
    title_matches: bool,
}

fn best_match(candidates: &[Candidate]) -> Option<usize> {
    candidates
        .iter()
        .position(|candidate| candidate.id_matches)
        .or_else(|| {
            candidates
                .iter()
                .position(|candidate| candidate.title_matches)
        })
        .or((candidates.len() == 1).then_some(0))
}

pub fn focused_window_id(pid: i32) -> Option<u32> {
    let focused = AxElement::app(pid)?.value_of("AXFocusedWindow")?;
    AxElement::capped(focused).window_id()
}

pub fn find_window(pid: i32, window_id: u32, title_hint: &str) -> Option<AxElement> {
    let mut windows = AxElement::app(pid)?.windows();
    let candidates: Vec<Candidate> = windows
        .iter()
        .map(|window| Candidate {
            id_matches: window.window_id() == Some(window_id),
            title_matches: !title_hint.is_empty() && window.title() == title_hint,
        })
        .collect();
    best_match(&candidates).map(|index| windows.swap_remove(index))
}

pub fn find_window_on_any_space(pid: i32, window_id: u32, title_hint: &str) -> Option<AxElement> {
    find_window(pid, window_id, title_hint).or_else(|| find_window_brute_force(pid, window_id).0)
}

pub fn find_window_brute_force(pid: i32, window_id: u32) -> (Option<AxElement>, BruteForceScan) {
    let started = Instant::now();
    let mut scan = BruteForceScan::default();
    let mut found = None;
    for element_id in BRUTE_FORCE_ELEMENT_IDS {
        if started.elapsed() >= BRUTE_FORCE_BUDGET {
            break;
        }
        scan.scanned += 1;
        let Some(element) = AxElement::from_remote_token(pid, element_id) else {
            continue;
        };
        let id = element.window_id();
        scan.readable += u32::from(id.is_some());
        if id != Some(window_id) || !element.is_normal_window() {
            continue;
        }
        scan.windowish += 1;
        found = Some(element);
        break;
    }
    scan.elapsed = started.elapsed();
    scan.hit = found.is_some();
    (found, scan)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normal_subroles_are_accepted() {
        assert!(is_normal_window_subrole(Some("AXStandardWindow")));
        assert!(is_normal_window_subrole(Some("AXDialog")));
    }

    #[test]
    fn unreadable_or_missing_subrole_is_normal() {
        assert!(is_normal_window_subrole(None));
    }

    #[test]
    fn floating_and_overlay_subroles_are_not_normal() {
        for subrole in ["AXFloatingWindow", "AXUnknown", "AXSheet", "", "AXPanel"] {
            assert!(!is_normal_window_subrole(Some(subrole)), "{subrole:?}");
        }
    }

    #[test]
    fn a_window_is_picked_by_id_then_title_then_being_the_only_one() {
        let plain = Candidate {
            id_matches: false,
            title_matches: false,
        };
        let by_id = Candidate {
            id_matches: true,
            title_matches: false,
        };
        let by_title = Candidate {
            id_matches: false,
            title_matches: true,
        };
        let cases: [(&str, &[Candidate], Option<usize>); 7] = [
            ("no windows", &[], None),
            ("the only window", &[plain], Some(0)),
            ("two unknown windows", &[plain, plain], None),
            ("id beats an earlier title", &[by_title, by_id], Some(1)),
            ("title beats being first", &[plain, by_title], Some(1)),
            ("first id wins", &[by_id, by_id], Some(0)),
            ("first title wins", &[plain, by_title, by_title], Some(1)),
        ];
        for (case, candidates, expected) in cases {
            assert_eq!(best_match(candidates), expected, "case: {case}");
        }
    }

    #[test]
    fn a_remote_token_carries_pid_mark_and_element_id_little_endian() {
        let token = remote_token(0x0102_0304, 0x1122_3344_5566_7788);
        assert_eq!(token[0..4], [0x04, 0x03, 0x02, 0x01]);
        assert_eq!(token[4..8], [0, 0, 0, 0]);
        assert_eq!(token[8..12], [0x6f, 0x63, 0x6f, 0x63]);
        assert_eq!(
            token[12..20],
            [0x88, 0x77, 0x66, 0x55, 0x44, 0x33, 0x22, 0x11]
        );
    }
}
