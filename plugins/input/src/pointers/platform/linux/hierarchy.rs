use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use x11rb::protocol::xinput::{
    ChangeMode, ConnectionExt as _, DeviceClassData, DeviceType, HierarchyChange,
    HierarchyChangeData as Change, HierarchyChangeDataAddMaster as Add,
    HierarchyChangeDataAttachSlave as Attach, HierarchyChangeDataRemoveMaster as Remove,
    ValuatorMode, XIDeviceInfo as Info,
};
use x11rb::x11_utils::Serialize as _;

use super::{layout, Display};
use crate::pointers::Device;

const NOTICED_BY_PROGRAMS: Duration = Duration::from_secs(2);

pub(super) fn unnoticed(change: SystemTime, now: SystemTime) -> Duration {
    now.duration_since(change)
        .map_or(NOTICED_BY_PROGRAMS, |age| {
            NOTICED_BY_PROGRAMS.saturating_sub(age)
        })
}

pub(super) fn synthetic(info: &Info) -> bool {
    info.name.ends_with(b" XTEST pointer")
}

pub(super) fn synthetic_mice(all: &[Info]) -> Vec<u16> {
    all.iter()
        .filter(|info| synthetic(info))
        .map(|info| info.deviceid)
        .collect()
}

fn mouse(info: &Info) -> bool {
    info.enabled && info.type_ == DeviceType::SLAVE_POINTER
        && !synthetic(info)
        && (0..2).all(|axis| info.classes.iter().any(|class| {
            matches!(&class.data, DeviceClassData::Valuator(v) if v.number == axis && v.mode == ValuatorMode::RELATIVE)
        }))
}

fn moved(info: &Info) -> bool {
    info.classes.iter().any(|class| {
        matches!(&class.data, DeviceClassData::Valuator(axis) if (axis.value.integral, axis.value.frac) != (0, 0))
    })
}

pub(super) fn devices(all: &[Info]) -> Vec<Device> {
    all.iter()
        .filter(|info| mouse(info))
        .map(|info| Device {
            id: info.deviceid,
            name: String::from_utf8_lossy(&info.name).into_owned(),
            pointer: info.attachment,
            moved: moved(info),
        })
        .collect()
}

#[derive(Serialize, Deserialize)]
pub(super) struct Plan {
    pub core: u16,
    pub keyboard: u16,
    token: u64,
    selected: Vec<u16>,
}

impl Plan {
    pub fn token(now: SystemTime) -> Result<u64> {
        Ok(now.duration_since(UNIX_EPOCH)?.as_nanos().try_into()?)
    }

    pub fn new(all: &[Info], selected: &[u16], token: u64) -> Result<Self> {
        let core = all
            .iter()
            .find(|d| {
                d.type_ == DeviceType::MASTER_POINTER
                    && d.name.as_slice() == b"Virtual core pointer"
            })
            .context("cannot identify the primary X11 pointer")?;
        let plan = Self {
            core: core.deviceid,
            keyboard: core.attachment,
            token,
            selected: selected.to_vec(),
        };
        plan.validate(all)?;
        for id in selected {
            ensure!(
                all.iter()
                    .any(|d| d.deviceid == *id && mouse(d) && d.attachment == plan.core),
                "device {id} is not an available primary pointer device, check pointers"
            );
            ensure!(
                plan.master(all, *id).is_none(),
                "cursor name already in use"
            );
        }
        ensure!(
            all.iter()
                .any(|d| mouse(d) && d.attachment == plan.core && !selected.contains(&d.deviceid)),
            "leave at least one mouse or touchpad on the primary pointer"
        );
        Ok(plan)
    }

    fn validate(&self, all: &[Info]) -> Result<()> {
        ensure!(
            all.iter().any(|d| d.deviceid == self.core
                && d.type_ == DeviceType::MASTER_POINTER
                && d.name.as_slice() == b"Virtual core pointer"
                && d.attachment == self.keyboard)
                && all.iter().any(|d| d.deviceid == self.keyboard
                    && d.type_ == DeviceType::MASTER_KEYBOARD
                    && d.name.as_slice() == b"Virtual core keyboard"
                    && d.attachment == self.core),
            "primary X11 device pair changed"
        );
        Ok(())
    }

    fn name(&self, device: u16) -> String {
        format!("qol-input-{:x}-{device}", self.token)
    }

    fn master<'a>(&self, all: &'a [Info], device: u16) -> Option<&'a Info> {
        let name = format!("{} pointer", self.name(device));
        all.iter()
            .find(|d| d.type_ == DeviceType::MASTER_POINTER && d.name == name.as_bytes())
    }

    pub fn start(&self, display: &Display) -> Result<Vec<u16>> {
        let mut pointers = Vec::new();
        for &device in &self.selected {
            display.change(Change::AddMaster(Add {
                name: self.name(device).into_bytes(),
                send_core: true,
                enable: true,
            }))?;
            let all = display.devices()?;
            let master = self
                .master(&all, device)
                .context("X11 did not create a pointer")?;
            if let Err(error) = layout::share(display, self.keyboard, master.attachment) {
                log::warn!("device {device} keeps the default keyboard layout: {error:#}");
            }
            let master = master.deviceid;
            ensure!(
                all.iter()
                    .any(|d| d.deviceid == device && mouse(d) && d.attachment == self.core),
                "device {device} changed during setup"
            );
            display.change(Change::AttachSlave(Attach {
                deviceid: device,
                master,
            }))?;
            pointers.push(master);
        }
        ensure!(
            self.intact(&display.devices()?),
            "X11 did not attach every mouse"
        );
        Ok(pointers)
    }

    pub fn created(&self) -> SystemTime {
        UNIX_EPOCH + Duration::from_nanos(self.token)
    }

    pub fn intact(&self, all: &[Info]) -> bool {
        all.iter().any(|d| mouse(d) && d.attachment == self.core)
            && self.selected.iter().all(|&id| {
                self.master(all, id).is_some_and(|p| {
                    all.iter()
                        .any(|d| d.deviceid == id && mouse(d) && d.attachment == p.deviceid)
                })
            })
    }

    fn removal(&self, all: &[Info], id: u16) -> Result<Option<Remove>> {
        let Some(master) = self.master(all, id) else {
            return Ok(None);
        };
        let name = self.name(id);
        ensure!(
            all.iter().any(|d| d.deviceid == master.attachment
                && d.type_ == DeviceType::MASTER_KEYBOARD
                && d.attachment == master.deviceid
                && d.name == format!("{name} keyboard").as_bytes()),
            "cursor {id} lost its keyboard pair"
        );
        for d in all {
            if d.type_ == DeviceType::SLAVE_POINTER && d.attachment == master.deviceid {
                ensure!(
                    self.selected.contains(&d.deviceid)
                        || d.name == format!("{name} XTEST pointer").as_bytes(),
                    "another device is using cursor {id}"
                );
            }
            if d.type_ == DeviceType::SLAVE_KEYBOARD && d.attachment == master.attachment {
                ensure!(
                    d.name == format!("{name} XTEST keyboard").as_bytes(),
                    "another keyboard is using cursor {id}"
                );
            }
        }
        Ok(Some(Remove {
            deviceid: master.deviceid,
            return_mode: ChangeMode::ATTACH,
            return_pointer: self.core,
            return_keyboard: self.keyboard,
        }))
    }

    pub fn restore(&self, display: &Display) -> Result<()> {
        let all = display.devices()?;
        self.validate(&all)?;
        let mut failures = Vec::new();
        for &id in &self.selected {
            if let Err(error) = self.removal(&all, id).and_then(|change| match change {
                Some(change) => {
                    display.set_cursor_everywhere(change.deviceid, x11rb::NONE)?;
                    display.change(Change::RemoveMaster(change))
                }
                None => Ok(()),
            }) {
                failures.push(error.to_string());
            }
        }
        ensure!(
            failures.is_empty(),
            "could not restore cursors: {}",
            failures.join(", ")
        );
        Ok(())
    }
}

impl Display {
    fn change(&self, data: Change) -> Result<()> {
        let mut change = HierarchyChange { len: 0, data };
        change.len = (change.serialize().len() / 4).try_into()?;
        self.conn.xinput_xi_change_hierarchy(&[change])?.check()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use x11rb::protocol::xinput::{DeviceClass, DeviceClassDataValuator};

    fn info(id: u16, kind: DeviceType, attachment: u16, name: &str) -> Info {
        let classes = (0..2)
            .map(|number| DeviceClass {
                len: 11,
                sourceid: id,
                data: DeviceClassData::Valuator(DeviceClassDataValuator {
                    number,
                    label: 0,
                    min: Default::default(),
                    max: Default::default(),
                    value: Default::default(),
                    resolution: 1,
                    mode: ValuatorMode::RELATIVE,
                }),
            })
            .collect();
        Info {
            deviceid: id,
            type_: kind,
            attachment,
            enabled: true,
            name: name.as_bytes().to_vec(),
            classes,
        }
    }

    fn desktop() -> Vec<Info> {
        vec![
            info(2, DeviceType::MASTER_POINTER, 3, "Virtual core pointer"),
            info(3, DeviceType::MASTER_KEYBOARD, 2, "Virtual core keyboard"),
            info(
                4,
                DeviceType::SLAVE_POINTER,
                2,
                "Virtual core XTEST pointer",
            ),
            info(7, DeviceType::SLAVE_POINTER, 2, "Mouse"),
            info(8, DeviceType::SLAVE_POINTER, 2, "Mouse"),
            info(9, DeviceType::SLAVE_POINTER, 18, "Other seat"),
        ]
    }

    #[test]
    fn only_enabled_relative_devices_on_the_core_can_split() {
        let mut all = desktop();
        assert_eq!(
            devices(&all).iter().map(|d| d.id).collect::<Vec<_>>(),
            [7, 8, 9]
        );
        for id in [2, 3, 4, 9, 99] {
            assert!(Plan::new(&all, &[id], 1).is_err());
        }
        assert!(Plan::new(&all, &[7, 8], 1).is_err());
        all[3].enabled = false;
        assert!(Plan::new(&all, &[8], 1).is_err());
        all[3].enabled = true;
        all[3].classes.clear();
        assert!(Plan::new(&all, &[7], 1).is_err());
    }

    #[test]
    fn a_mouse_that_never_moved_is_told_apart() {
        let mut all = desktop();
        let DeviceClassData::Valuator(axis) = &mut all[4].classes[1].data else {
            panic!("the fixture has only axes")
        };
        axis.value.integral = 130;
        let moved: Vec<_> = devices(&all).iter().map(|d| (d.id, d.moved)).collect();
        assert_eq!(moved, [(7, false), (8, true), (9, false)]);
    }

    #[test]
    fn a_device_with_absolute_axes_cannot_split() {
        let mut all = desktop();
        for class in &mut all[4].classes {
            let DeviceClassData::Valuator(axis) = &mut class.data else {
                panic!("the fixture has only axes")
            };
            axis.mode = ValuatorMode::ABSOLUTE;
        }
        assert_eq!(
            devices(&all).iter().map(|d| d.id).collect::<Vec<_>>(),
            [7, 9]
        );
        assert!(Plan::new(&all, &[8], 1).is_err());
    }

    fn cursor(plan: &Plan, device: u16, pointer: u16) -> [Info; 2] {
        let name = plan.name(device);
        [
            info(
                pointer,
                DeviceType::MASTER_POINTER,
                pointer + 1,
                &format!("{name} pointer"),
            ),
            info(
                pointer + 1,
                DeviceType::MASTER_KEYBOARD,
                pointer,
                &format!("{name} keyboard"),
            ),
        ]
    }

    #[test]
    fn a_cursor_change_is_kept_until_programs_have_noticed_it() {
        let created = UNIX_EPOCH + Duration::from_secs(1_000);
        let token = Plan::token(created).unwrap();
        let plan = Plan::new(&desktop(), &[8], token).unwrap();
        assert_eq!(plan.created(), created);
        let half = NOTICED_BY_PROGRAMS / 2;
        assert_eq!(unnoticed(created, created), NOTICED_BY_PROGRAMS);
        assert_eq!(unnoticed(created, created + half), half);
        assert_eq!(unnoticed(created, created + half * 4), Duration::ZERO);
        assert_eq!(unnoticed(created, created - half), NOTICED_BY_PROGRAMS);
    }

    #[test]
    fn a_session_ends_when_the_primary_pointer_loses_its_last_mouse() {
        let mut all = desktop();
        let plan = Plan::new(&all, &[8], 42).unwrap();
        all.extend(cursor(&plan, 8, 11));
        all[4].attachment = 11;
        assert!(plan.intact(&all));
        all[3].attachment = 18;
        assert!(!plan.intact(&all));
    }

    #[test]
    fn a_selected_mouse_moved_to_another_session_cursor_is_still_restored() {
        let mut all = desktop();
        all.push(info(10, DeviceType::SLAVE_POINTER, 2, "Mouse"));
        let plan = Plan::new(&all, &[8, 10], 42).unwrap();
        all.extend(cursor(&plan, 8, 11));
        all.extend(cursor(&plan, 10, 14));
        all[4].attachment = 14;
        all[6].attachment = 14;
        for id in [8, 10] {
            assert!(plan.removal(&all, id).unwrap().is_some());
        }
        all[5].attachment = 14;
        assert!(plan.removal(&all, 10).is_err());
    }

    #[test]
    fn a_pair_holding_a_foreign_keyboard_is_kept() {
        let mut all = desktop();
        let plan = Plan::new(&all, &[8], 42).unwrap();
        all.extend(cursor(&plan, 8, 11));
        let name = plan.name(8);
        all.push(info(
            13,
            DeviceType::SLAVE_KEYBOARD,
            12,
            &format!("{name} XTEST keyboard"),
        ));
        assert!(plan.removal(&all, 8).unwrap().is_some());
        all.push(info(14, DeviceType::SLAVE_KEYBOARD, 12, "Keyboard"));
        assert!(plan.removal(&all, 8).is_err());
    }

    #[test]
    fn recovery_matches_the_pair_and_preserves_foreign_devices() {
        let mut all = desktop();
        let original = Plan::new(&all, &[8], 42).unwrap();
        let plan: Plan = serde_json::from_slice(&serde_json::to_vec(&original).unwrap()).unwrap();
        assert!(plan.removal(&all, 8).unwrap().is_none());
        let name = plan.name(8);
        all.push(info(
            11,
            DeviceType::MASTER_POINTER,
            12,
            &format!("{name} pointer"),
        ));
        assert!(plan.removal(&all, 8).is_err());
        all.push(info(
            12,
            DeviceType::MASTER_KEYBOARD,
            11,
            &format!("{name} keyboard"),
        ));
        all.push(info(
            13,
            DeviceType::SLAVE_POINTER,
            11,
            &format!("{name} XTEST pointer"),
        ));
        all[4].attachment = 11;
        assert!(plan.intact(&all));
        let Some(remove) = plan.removal(&all, 8).unwrap() else {
            panic!("missing removal")
        };
        assert_eq!(
            (
                remove.deviceid,
                remove.return_pointer,
                remove.return_keyboard
            ),
            (11, 2, 3)
        );
        all[4].attachment = 18;
        assert!(!plan.intact(&all));
        assert!(plan.removal(&all, 8).unwrap().is_some());
        all[5].attachment = 11;
        assert!(plan.removal(&all, 8).is_err());
    }
}
