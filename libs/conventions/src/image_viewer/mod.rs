use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const VIEW_ACTION: &str = "view";
pub const MAX_OPEN_REQUEST_BYTES: usize = 48 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MonitorArea {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenRequest {
    pub path: PathBuf,
    #[serde(default)]
    pub images: Vec<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitor: Option<MonitorArea>,
}

impl OpenRequest {
    pub fn new(path: PathBuf, images: Vec<PathBuf>, monitor: Option<MonitorArea>) -> Self {
        let mut images = images;
        if !images.contains(&path) {
            images.push(path.clone());
        }
        let entries: Vec<(PathBuf, usize)> = images
            .into_iter()
            .filter_map(|image| entry_len(&image).map(|len| (image, len)))
            .collect();
        let Some(center) = entries.iter().position(|(image, _)| *image == path) else {
            return Self {
                path,
                images: Vec::new(),
                monitor,
            };
        };
        let fixed = Self {
            path: path.clone(),
            images: Vec::new(),
            monitor,
        };
        let mut used = serialized_len(&fixed) + entries[center].1;
        let (mut low, mut high) = (center, center);
        loop {
            let mut grew = false;
            if let Some(next) = low.checked_sub(1) {
                let cost = entries[next].1 + 1;
                if used + cost <= MAX_OPEN_REQUEST_BYTES {
                    used += cost;
                    low = next;
                    grew = true;
                }
            }
            if let Some((_, len)) = entries.get(high + 1) {
                let cost = len + 1;
                if used + cost <= MAX_OPEN_REQUEST_BYTES {
                    used += cost;
                    high += 1;
                    grew = true;
                }
            }
            if !grew {
                break;
            }
        }
        let images = entries[low..=high]
            .iter()
            .map(|(image, _)| image.clone())
            .collect();
        Self {
            path,
            images,
            monitor,
        }
    }
}

fn entry_len(path: &Path) -> Option<usize> {
    let text = path.to_str()?;
    Some(serde_json::to_string(text).map_or(text.len() + 2, |json| json.len()))
}

fn serialized_len(request: &OpenRequest) -> usize {
    serde_json::to_vec(request).map_or(0, |bytes| bytes.len())
}

#[cfg(test)]
mod tests {
    use super::{serialized_len, MonitorArea, OpenRequest, MAX_OPEN_REQUEST_BYTES, VIEW_ACTION};
    use std::path::PathBuf;

    fn photo(index: usize) -> PathBuf {
        PathBuf::from(format!(
            "/home/someone/Pictures/2026/holiday-in-the-mountains/IMG_{index:06}.jpg"
        ))
    }

    fn photos(count: usize) -> Vec<PathBuf> {
        (0..count).map(photo).collect()
    }

    fn monitor() -> MonitorArea {
        MonitorArea {
            x: -1920,
            y: 0,
            width: 1920,
            height: 1080,
        }
    }

    #[test]
    fn the_action_name_is_view() {
        assert_eq!(VIEW_ACTION, "view");
    }

    #[test]
    fn a_path_missing_from_the_list_is_inserted() {
        let request = OpenRequest::new(photo(99), photos(3), None);
        assert_eq!(request.path, photo(99));
        assert_eq!(request.images.len(), 4);
        assert!(request.images.contains(&photo(99)));
        assert_eq!(&request.images[..3], &photos(3)[..]);
    }

    #[test]
    fn an_empty_list_becomes_just_the_path() {
        let request = OpenRequest::new(photo(1), Vec::new(), None);
        assert_eq!(request.images, vec![photo(1)]);
    }

    #[test]
    fn a_short_list_is_kept_whole_and_in_order() {
        let request = OpenRequest::new(photo(2), photos(5), Some(monitor()));
        assert_eq!(request.images, photos(5));
        assert_eq!(request.monitor, Some(monitor()));
    }

    #[test]
    fn a_huge_list_is_trimmed_around_the_path_under_the_cap() {
        let all = photos(5000);
        for center in [0usize, 1, 2500, 4998, 4999] {
            let request = OpenRequest::new(photo(center), all.clone(), Some(monitor()));
            let size = serde_json::to_vec(&request).expect("serialize").len();
            assert!(size <= MAX_OPEN_REQUEST_BYTES, "center {center}: {size}");
            assert!(
                size + 200 > MAX_OPEN_REQUEST_BYTES,
                "center {center}: window left room, {size}"
            );
            let at = request
                .images
                .iter()
                .position(|image| *image == photo(center))
                .expect("path stays in the list");
            let start = center - at;
            assert_eq!(request.images, all[start..start + request.images.len()]);
            let before = at;
            let after = request.images.len() - 1 - at;
            match center {
                0 => assert_eq!(before, 0),
                4999 => assert_eq!(after, 0),
                2500 => assert!(before.abs_diff(after) <= 1, "{before} {after}"),
                _ => {}
            }
            assert!(request.images.len() > 100, "center {center}");
        }
    }

    #[test]
    fn a_trimmed_request_serializes_at_most_the_cap_without_a_monitor_too() {
        let request = OpenRequest::new(photo(3000), photos(8000), None);
        assert!(serialized_len(&request) <= MAX_OPEN_REQUEST_BYTES);
        assert!(request.images.contains(&photo(3000)));
    }

    #[test]
    fn requests_round_trip_with_and_without_a_monitor() {
        let cases = [
            OpenRequest::new(photo(1), photos(3), None),
            OpenRequest::new(photo(1), photos(3), Some(monitor())),
        ];
        for request in cases {
            let bytes = serde_json::to_vec(&request).expect("serialize");
            let back: OpenRequest = serde_json::from_slice(&bytes).expect("deserialize");
            assert_eq!(back, request);
        }
    }

    #[test]
    fn an_absent_monitor_is_left_out_and_the_list_is_optional_on_the_wire() {
        let request = OpenRequest::new(photo(1), photos(2), None);
        let text = serde_json::to_string(&request).expect("serialize");
        assert!(!text.contains("monitor"));
        let bare: OpenRequest = serde_json::from_str(r#"{"path":"/a/b.png"}"#).expect("parse");
        assert_eq!(bare.path, PathBuf::from("/a/b.png"));
        assert!(bare.images.is_empty());
        assert_eq!(bare.monitor, None);
    }
}
