use gtk::gio::prelude::SettingsExt;
use gtk::gio::{Settings, SettingsSchemaSource};
use serde_json::Value;

const SCHEMA: &str = "org.cinnamon";
const APPLETS: &str = "enabled-applets";
const HEIGHTS: &str = "panels-height";
const COLOR_SIZES: &str = "panel-zone-icon-sizes";
const SYMBOLIC_SIZES: &str = "panel-zone-symbolic-icon-sizes";
const KEYS: [&str; 4] = [APPLETS, HEIGHTS, COLOR_SIZES, SYMBOLIC_SIZES];

const STATUS_APPLET: &str = "xapp-status@cinnamon.org";
const DEFAULT_HEIGHT: f64 = 40.0;
const FIT_PANEL: f64 = 0.0;
const FILL_PANEL: f64 = -1.0;
const DEFAULT_SYMBOLIC: f64 = 28.0;
const SMALLEST_SYMBOLIC: f64 = 10.0;
const LARGEST_SYMBOLIC: f64 = 50.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct SlotSizes {
    pub(super) color: f64,
    pub(super) symbolic: f64,
}

struct PanelSettings {
    applets: Vec<String>,
    heights: Vec<String>,
    color_sizes: String,
    symbolic_sizes: String,
}

thread_local! {
    static CINNAMON: Option<Settings> = open();
}

pub(super) fn slot_sizes() -> Option<SlotSizes> {
    CINNAMON.with(|settings| read(settings.as_ref()?)?.slot_sizes())
}

fn open() -> Option<Settings> {
    let schema = SettingsSchemaSource::default()?.lookup(SCHEMA, true)?;
    KEYS.iter()
        .all(|key| schema.has_key(key))
        .then(|| Settings::new(SCHEMA))
}

fn read(settings: &Settings) -> Option<PanelSettings> {
    Some(PanelSettings {
        applets: settings.value(APPLETS).get()?,
        heights: settings.value(HEIGHTS).get()?,
        color_sizes: settings.value(COLOR_SIZES).get()?,
        symbolic_sizes: settings.value(SYMBOLIC_SIZES).get()?,
    })
}

impl PanelSettings {
    fn slot_sizes(&self) -> Option<SlotSizes> {
        let (panel, zone) = self.applets.iter().find_map(|applet| status_slot(applet))?;
        let height = self.height(panel);
        Some(SlotSizes {
            color: color_size(zone_size(&self.color_sizes, panel, zone), height),
            symbolic: symbolic_size(zone_size(&self.symbolic_sizes, panel, zone), height),
        })
    }

    fn height(&self, panel: u32) -> f64 {
        self.heights
            .iter()
            .filter_map(|entry| entry.split_once(':'))
            .find(|(id, _)| id.parse() == Ok(panel))
            .and_then(|(_, height)| height.parse().ok())
            .filter(|height| *height > 0.0)
            .unwrap_or(DEFAULT_HEIGHT)
    }
}

fn status_slot(applet: &str) -> Option<(u32, &str)> {
    let mut parts = applet.split(':');
    let panel = parts.next()?.strip_prefix("panel")?.parse().ok()?;
    let zone = parts.next()?;
    (parts.nth(1)? == STATUS_APPLET).then_some((panel, zone))
}

fn zone_size(sizes: &str, panel: u32, zone: &str) -> Option<f64> {
    serde_json::from_str::<Vec<Value>>(sizes)
        .ok()?
        .iter()
        .find(|sizes| sizes["panelId"] == panel)?[zone]
        .as_f64()
}

fn color_size(set: Option<f64>, height: f64) -> f64 {
    match set.unwrap_or(FIT_PANEL) {
        FILL_PANEL => height,
        size if size > 0.0 && size <= height => size,
        _ => standard_size(height),
    }
}

fn standard_size(height: f64) -> f64 {
    match height {
        height if height < 22.0 => 16.0,
        height if height < 24.0 => 22.0,
        height if height < 32.0 => 24.0,
        height if height < 48.0 => 32.0,
        _ => 48.0,
    }
}

fn symbolic_size(set: Option<f64>, height: f64) -> f64 {
    set.unwrap_or(DEFAULT_SYMBOLIC)
        .min(LARGEST_SYMBOLIC.min(height))
        .max(SMALLEST_SYMBOLIC)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn panel(applet: &str, height: &str, color: &str, symbolic: &str) -> PanelSettings {
        PanelSettings {
            applets: vec![
                "panel1:left:0:menu@cinnamon.org:0".to_string(),
                applet.to_string(),
            ],
            heights: vec![height.to_string()],
            color_sizes: color.to_string(),
            symbolic_sizes: symbolic.to_string(),
        }
    }

    #[test]
    fn slot_sizes_follow_the_panel_that_holds_the_status_icons() {
        let right = "panel1:right:1:xapp-status@cinnamon.org:4";
        let second = "panel2:right:1:xapp-status@cinnamon.org:4";
        let left = "panel1:left:1:xapp-status@cinnamon.org:4";
        let color = r#"[{"panelId": 1, "left": 0, "center": 0, "right": 24}]"#;
        let symbolic = r#"[{"panelId": 1, "left": 28, "center": 28, "right": 16}]"#;
        let fill = r#"[{"panelId": 1, "left": 0, "center": 0, "right": -1}]"#;
        let large = r#"[{"panelId": 1, "left": 28, "center": 28, "right": 64}]"#;
        let cases = [
            (
                "shipped defaults",
                right,
                "1:40",
                color,
                symbolic,
                24.0,
                16.0,
            ),
            ("left zone", left, "1:40", color, symbolic, 32.0, 28.0),
            (
                "panel without sizes",
                second,
                "2:40",
                color,
                symbolic,
                32.0,
                28.0,
            ),
            (
                "height of another panel",
                second,
                "1:60",
                color,
                symbolic,
                32.0,
                28.0,
            ),
            ("tall panel", left, "1:60", color, symbolic, 48.0, 28.0),
            (
                "panel lower than the size",
                right,
                "1:22",
                color,
                symbolic,
                22.0,
                16.0,
            ),
            (
                "scaled to the panel",
                right,
                "1:36",
                fill,
                symbolic,
                36.0,
                16.0,
            ),
            (
                "symbolic above the panel",
                right,
                "1:30",
                color,
                large,
                24.0,
                30.0,
            ),
            ("unreadable sizes", right, "1:40", "", "", 32.0, 28.0),
        ];
        for (name, applet, height, color, symbolic, expected_color, expected_symbolic) in cases {
            assert_eq!(
                panel(applet, height, color, symbolic).slot_sizes(),
                Some(SlotSizes {
                    color: expected_color,
                    symbolic: expected_symbolic
                }),
                "{name}"
            );
        }
    }

    #[test]
    fn a_panel_without_the_status_applet_has_no_slot() {
        for applet in ["panel1:right:0:systray@cinnamon.org:3", "", "panel1"] {
            assert_eq!(panel(applet, "1:40", "[]", "[]").slot_sizes(), None);
        }
    }
}
