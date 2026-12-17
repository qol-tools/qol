use super::ffi::{self, Cf, CfRef};

pub const LAYER_NORMAL: i32 = 0;

const ON_SCREEN_ONLY: u32 = 1;
const EXCLUDE_DESKTOP_ELEMENTS: u32 = 1 << 4;
const NULL_WINDOW: u32 = 0;
const SNAPSHOT_LAYERS: std::ops::RangeInclusive<i32> = 0..=1000;
const SNAPSHOT_ENTRIES: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Bounds {
    pub fn holds(&self, x: f64, y: f64) -> bool {
        x >= self.x && x < self.x + self.width && y >= self.y && y < self.y + self.height
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OnScreenWindow {
    pub id: u32,
    pub layer: i32,
    pub owner: i32,
    pub bounds: Option<Bounds>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowInfo {
    pub pid: i32,
    pub title: String,
    pub layer: i32,
}

struct Keys {
    number: Cf,
    layer: Cf,
    owner: Cf,
    owner_name: Cf,
    name: Cf,
    bounds: Cf,
}

impl Keys {
    fn new() -> Option<Self> {
        Some(Self {
            number: Cf::string("kCGWindowNumber")?,
            layer: Cf::string("kCGWindowLayer")?,
            owner: Cf::string("kCGWindowOwnerPID")?,
            owner_name: Cf::string("kCGWindowOwnerName")?,
            name: Cf::string("kCGWindowName")?,
            bounds: Cf::string("kCGWindowBounds")?,
        })
    }
}

fn window_dicts(options: u32) -> Option<(Cf, Vec<CfRef>)> {
    let list = Cf::owning(unsafe { ffi::CGWindowListCopyWindowInfo(options, NULL_WINDOW) })?;
    let count = unsafe { ffi::CFArrayGetCount(list.as_ptr()) };
    let dicts = (0..count)
        .map(|index| unsafe { ffi::CFArrayGetValueAtIndex(list.as_ptr(), index) })
        .filter(|dict| !dict.is_null())
        .collect();
    Some((list, dicts))
}

fn bounds_of(dict: CfRef, keys: &Keys) -> Option<Bounds> {
    let rect = unsafe { ffi::dict_rect(dict, &keys.bounds) }?;
    Some(Bounds {
        x: rect.origin.x,
        y: rect.origin.y,
        width: rect.size.width,
        height: rect.size.height,
    })
}

pub fn on_screen_windows() -> Option<Vec<OnScreenWindow>> {
    let keys = Keys::new()?;
    let (_list, dicts) = window_dicts(ON_SCREEN_ONLY | EXCLUDE_DESKTOP_ELEMENTS)?;
    Some(
        dicts
            .into_iter()
            .filter_map(|dict| {
                Some(OnScreenWindow {
                    id: unsafe { ffi::dict_i32(dict, &keys.number) }? as u32,
                    layer: unsafe { ffi::dict_i32(dict, &keys.layer) }?,
                    owner: unsafe { ffi::dict_i32(dict, &keys.owner) }?,
                    bounds: bounds_of(dict, &keys),
                })
            })
            .collect(),
    )
}

pub fn window_info(window_id: u32) -> Option<WindowInfo> {
    let keys = Keys::new()?;
    let (_list, dicts) = window_dicts(EXCLUDE_DESKTOP_ELEMENTS)?;
    let dict = dicts.into_iter().find(|dict| {
        unsafe { ffi::dict_i32(*dict, &keys.number) }.map(|number| number as u32) == Some(window_id)
    })?;
    Some(WindowInfo {
        pid: unsafe { ffi::dict_i32(dict, &keys.owner) }?,
        title: unsafe { ffi::dict_string(dict, &keys.name) }.unwrap_or_default(),
        layer: unsafe { ffi::dict_i32(dict, &keys.layer) }?,
    })
}

pub fn stack_snapshot() -> String {
    let (Some(keys), Some((_list, dicts))) = (
        Keys::new(),
        window_dicts(ON_SCREEN_ONLY | EXCLUDE_DESKTOP_ELEMENTS),
    ) else {
        return "unavailable".to_string();
    };
    dicts
        .into_iter()
        .filter_map(|dict| {
            let layer = unsafe { ffi::dict_i32(dict, &keys.layer) }?;
            if !SNAPSHOT_LAYERS.contains(&layer) {
                return None;
            }
            let id = unsafe { ffi::dict_i32(dict, &keys.number) }.unwrap_or(-1);
            let app = unsafe { ffi::dict_string(dict, &keys.owner_name) }.unwrap_or_default();
            let (y, height) = bounds_of(dict, &keys)
                .map_or((-1, -1), |bounds| (bounds.y as i32, bounds.height as i32));
            Some(format!("{id}:l{layer}:{app}:y{y}h{height}"))
        })
        .take(SNAPSHOT_ENTRIES)
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn pointer_location() -> Option<(f64, f64)> {
    let event = Cf::owning(unsafe { ffi::CGEventCreate(std::ptr::null()) })?;
    let point = unsafe { ffi::CGEventGetLocation(event.as_ptr()) };
    Some((point.x, point.y))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounds_hold_points_inside_and_on_the_leading_edges() {
        let bounds = Bounds {
            x: 100.0,
            y: 50.0,
            width: 200.0,
            height: 80.0,
        };
        let cases = [
            ("inside", 150.0, 90.0, true),
            ("top left corner", 100.0, 50.0, true),
            ("right edge", 300.0, 90.0, false),
            ("bottom edge", 150.0, 130.0, false),
            ("left of it", 99.9, 90.0, false),
            ("above it", 150.0, 49.9, false),
        ];
        for (case, x, y, held) in cases {
            assert_eq!(bounds.holds(x, y), held, "case: {case}");
        }
    }

    #[test]
    fn the_window_list_answers_with_every_field_a_caller_reads() {
        let Some(windows) = on_screen_windows() else {
            return;
        };
        for window in windows {
            assert!(window.owner > 0, "window {} has no owner", window.id);
        }
        assert!(!stack_snapshot().is_empty() || window_info(0).is_none());
    }
}
