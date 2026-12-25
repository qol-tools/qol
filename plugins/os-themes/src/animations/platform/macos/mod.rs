use anyhow::{bail, Result};

use crate::animations::{AnimationHost, Switch};

const UNSUPPORTED: &str = "this system has no supported way to turn its animations off";

pub struct Platform;

impl AnimationHost for Platform {
    fn switches() -> Result<&'static [Switch]> {
        bail!(UNSUPPORTED)
    }

    fn read(_group: &str, _name: &str) -> Result<String> {
        bail!(UNSUPPORTED)
    }

    fn write(_group: &str, _name: &str, _value: &str) -> Result<()> {
        bail!(UNSUPPORTED)
    }
}
