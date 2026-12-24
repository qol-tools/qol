use std::collections::BTreeMap;

use anyhow::Result;
use x11rb::connection::Connection;
use x11rb::protocol::xinput::{ConnectionExt as _, EventMask as XISelection, XIEventMask};
use x11rb::protocol::Event;

use super::{hierarchy, Display};
use crate::pointers::Device;

const ALL_DEVICES: u16 = 0;

#[derive(Default)]
struct Moved(BTreeMap<u16, String>);

impl Moved {
    fn update(&mut self, found: &[Device]) {
        self.0.retain(|id, name| {
            found
                .iter()
                .any(|device| device.id == *id && device.name == *name)
        });
        for device in found.iter().filter(|device| device.moved) {
            self.0.insert(device.id, device.name.clone());
        }
    }

    fn holds(&self, device: &Device) -> bool {
        self.0.contains_key(&device.id)
    }
}

impl Display {
    fn listen_to(&self, device: u16, mask: XIEventMask) -> Result<()> {
        let selection = XISelection {
            deviceid: device,
            mask: vec![mask],
        };
        self.conn
            .xinput_xi_select_events(self.root, &[selection])?
            .ignore_error();
        Ok(())
    }

    fn until_a_mouse_changes(&self, found: &[Device], moved: &mut Moved) -> Result<()> {
        loop {
            match self.conn.wait_for_event()? {
                Event::XinputHierarchy(_) => return Ok(()),
                Event::XinputRawMotion(event) => {
                    let ids = [event.deviceid, event.sourceid];
                    let still = |device: &&Device| !moved.holds(device);
                    let mut unmoved = found.iter().filter(still);
                    if let Some(device) = unmoved.find(|device| ids.contains(&device.id)) {
                        moved.0.insert(device.id, device.name.clone());
                        return Ok(());
                    }
                }
                _ => (),
            }
        }
    }
}

pub(super) fn watch(display: &Display, changed: impl Fn(Vec<Device>)) -> Result<()> {
    display.listen_to(ALL_DEVICES, XIEventMask::HIERARCHY)?;
    let mut moved = Moved::default();
    let mut told: Option<Vec<(u16, String)>> = None;
    loop {
        let found = hierarchy::devices(&display.devices()?);
        moved.update(&found);
        for device in &found {
            let mask = if moved.holds(device) {
                XIEventMask::from(0u32)
            } else {
                XIEventMask::RAW_MOTION
            };
            display.listen_to(device.id, mask)?;
        }
        display.conn.flush()?;
        let mice: Vec<(u16, String)> = moved
            .0
            .iter()
            .map(|(id, name)| (*id, name.clone()))
            .collect();
        if told.as_ref() != Some(&mice) {
            changed(
                found
                    .iter()
                    .filter(|device| moved.holds(device))
                    .cloned()
                    .collect(),
            );
            told = Some(mice);
        }
        display.until_a_mouse_changes(&found, &mut moved)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(id: u16, name: &str, moved: bool) -> Device {
        Device {
            id,
            name: name.into(),
            pointer: 2,
            moved,
        }
    }

    #[test]
    fn a_mouse_that_moved_once_counts_until_it_is_unplugged() {
        let mut moved = Moved::default();
        let steps = [
            (
                "one moved",
                vec![device(8, "A", true), device(9, "B", false)],
                vec![8],
            ),
            (
                "parked in the corner",
                vec![device(8, "A", false), device(9, "B", false)],
                vec![8],
            ),
            (
                "the other moved",
                vec![device(8, "A", true), device(9, "B", true)],
                vec![8, 9],
            ),
            ("unplugged", vec![device(9, "B", true)], vec![9]),
            (
                "its id went to another",
                vec![device(9, "C", false)],
                vec![],
            ),
        ];
        for (case, found, expected) in steps {
            moved.update(&found);
            let kept: Vec<u16> = moved.0.keys().copied().collect();
            assert_eq!(kept, expected, "case: {case}");
        }
    }
}
