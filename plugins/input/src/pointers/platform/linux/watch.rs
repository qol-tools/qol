use std::collections::BTreeMap;

use anyhow::Result;
use x11rb::connection::Connection;
use x11rb::protocol::xinput::{
    ConnectionExt as _, EventMask as XISelection, RawMotionEvent, XIEventMask,
};
use x11rb::protocol::Event;

use super::{hierarchy, Display};
use crate::pointers::Device;

const ALL_DEVICES: u16 = 0;
const X_AND_Y: u32 = 0b11;

fn travels(motion: &RawMotionEvent) -> bool {
    motion
        .valuator_mask
        .first()
        .is_some_and(|axes| axes & X_AND_Y != 0)
}

#[derive(Default)]
struct Moved(BTreeMap<u16, String>);

impl Moved {
    fn forget_unplugged(&mut self, found: &[Device]) {
        self.0.retain(|id, name| {
            found
                .iter()
                .any(|device| device.id == *id && device.name == *name)
        });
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
                Event::XinputRawMotion(event) if travels(&event) => {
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
        moved.forget_unplugged(&found);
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

    fn device(id: u16, name: &str) -> Device {
        Device {
            id,
            name: name.into(),
            pointer: 2,
            moved: true,
        }
    }

    #[test]
    fn only_a_mouse_seen_moving_counts_until_it_is_unplugged() {
        let mut moved = Moved::default();
        let (a, b) = (device(8, "A"), device(9, "B"));
        let mut kept = |seen: Option<&Device>, found: &[Device]| -> Vec<u16> {
            if let Some(device) = seen {
                moved.0.insert(device.id, device.name.clone());
            }
            moved.forget_unplugged(found);
            moved.0.keys().copied().collect()
        };
        let both = [a.clone(), b.clone()];
        assert!(kept(None, &both).is_empty(), "a copied position is no move");
        assert_eq!(kept(Some(&a), &both), [8]);
        assert_eq!(kept(Some(&b), &both), [8, 9]);
        assert_eq!(kept(None, std::slice::from_ref(&b)), [9], "unplugged");
        assert!(kept(None, &[device(9, "C")]).is_empty(), "its id moved on");
    }

    #[test]
    fn turning_a_wheel_is_not_moving_a_mouse() {
        for (axes, expected) in [
            (vec![0b01], true),
            (vec![0b10], true),
            (vec![0b1101], true),
            (vec![0b1100], false),
            (vec![], false),
        ] {
            let motion = RawMotionEvent {
                valuator_mask: axes.clone(),
                ..Default::default()
            };
            assert_eq!(travels(&motion), expected, "axes: {axes:?}");
        }
    }
}
