mod platform;

use anyhow::{ensure, Result};
use serde::Serialize;

pub(crate) use platform::{inventory, recover, supported};

#[derive(Debug, Serialize)]
pub struct Device {
    pub id: u16,
    pub name: String,
    pub pointer: u16,
}

#[derive(Debug, Serialize)]
pub struct Inventory {
    pub backend: &'static str,
    pub devices: Vec<Device>,
}

pub fn run(devices: &[u16]) -> Result<()> {
    ensure!(
        !devices.is_empty(),
        "choose at least one device from pointers"
    );
    for (index, id) in devices.iter().enumerate() {
        ensure!(
            !devices[..index].contains(id),
            "device {id} was selected twice"
        );
    }
    platform::run(devices)
}

#[cfg(test)]
mod tests {
    #[test]
    fn rejects_empty_or_duplicate_selections_before_contacting_the_desktop() {
        assert!(super::run(&[])
            .unwrap_err()
            .to_string()
            .contains("at least one device"));
        assert!(super::run(&[4, 8, 4])
            .unwrap_err()
            .to_string()
            .contains("twice"));
    }
}
