pub(crate) mod cursors;
mod platform;

use std::ops::RangeInclusive;
use std::str::FromStr;

use anyhow::{bail, ensure, Result};
use serde::Serialize;

pub(crate) use platform::{inventory, recover, supported};

#[derive(Clone, Debug, Serialize)]
pub struct Device {
    pub id: u16,
    pub name: String,
    pub pointer: u16,
    pub moved: bool,
}

#[derive(Debug, Serialize)]
pub struct Inventory {
    pub backend: &'static str,
    pub devices: Vec<Device>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mouse {
    pub id: u16,
    pub focus: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Dot {
    pub color: u32,
    pub size: u16,
}

impl Dot {
    pub const SIZES: RangeInclusive<u16> = 8..=32;
    const SIZE: u16 = 12;
    const COLORS: [u32; 6] = [0x205ed2, 0xc53559, 0x087763, 0x7738c6, 0xa14b10, 0x26526e];

    pub fn of_cursor(cursor: usize) -> Self {
        Self {
            color: Self::COLORS[cursor % Self::COLORS.len()],
            size: Self::SIZE,
        }
    }
}

impl FromStr for Mouse {
    type Err = anyhow::Error;

    fn from_str(text: &str) -> Result<Self> {
        let (id, focus) = match text.split_once(':') {
            None => (text, true),
            Some((id, "no-focus")) => (id, false),
            Some((_, option)) => bail!("unknown mouse option {option}"),
        };
        Ok(Self {
            id: id.parse()?,
            focus,
        })
    }
}

pub fn run(mice: &[Mouse]) -> Result<()> {
    ensure!(!mice.is_empty(), "choose at least one device from pointers");
    for (index, mouse) in mice.iter().enumerate() {
        ensure!(
            mice[..index].iter().all(|other| other.id != mouse.id),
            "device {} was selected twice",
            mouse.id
        );
    }
    platform::run(mice)
}

#[cfg(test)]
mod tests {
    use super::Mouse;

    #[test]
    fn rejects_empty_or_duplicate_selections_before_contacting_the_desktop() {
        assert!(super::run(&[])
            .unwrap_err()
            .to_string()
            .contains("at least one device"));
        let mice = ["4", "8", "4:no-focus"].map(|text| text.parse::<Mouse>().unwrap());
        assert!(super::run(&mice).unwrap_err().to_string().contains("twice"));
    }

    #[test]
    fn a_mouse_focuses_what_it_clicks_unless_told_not_to() {
        for (text, id, focus) in [("8", 8, true), ("16:no-focus", 16, false)] {
            assert_eq!(text.parse::<Mouse>().unwrap(), Mouse { id, focus });
        }
        for text in ["", ":no-focus", "8:", "8:focus", "8:no-focus:", "mouse"] {
            assert!(text.parse::<Mouse>().is_err(), "{text}");
        }
    }
}
