use std::ffi::c_void;

use anyhow::{bail, Result};
use windows_sys::Win32::Foundation::BOOL;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    SystemParametersInfoW, ANIMATIONINFO, SPIF_SENDCHANGE, SPIF_UPDATEINIFILE, SPI_GETANIMATION,
    SPI_GETCLIENTAREAANIMATION, SPI_SETANIMATION, SPI_SETCLIENTAREAANIMATION,
    SYSTEM_PARAMETERS_INFO_ACTION,
};

use crate::animations::{AnimationHost, Switch};

const GROUP: &str = "system-parameters";
const CLIENT_AREA: &str = "client-area-animation";
const MINIMIZE: &str = "minimize-animation";
const OFF: &str = "0";
const ON: &str = "1";

const SWITCHES: &[Switch] = &[
    Switch {
        group: GROUP,
        name: CLIENT_AREA,
        off: OFF,
    },
    Switch {
        group: GROUP,
        name: MINIMIZE,
        off: OFF,
    },
];

#[derive(Clone, Copy)]
enum Parameter {
    ClientArea,
    Minimize,
}

pub struct Platform;

impl AnimationHost for Platform {
    fn switches() -> Result<&'static [Switch]> {
        Ok(SWITCHES)
    }

    fn read(_group: &str, name: &str) -> Result<String> {
        let on = match parameter(name)? {
            Parameter::ClientArea => client_area_animates()?,
            Parameter::Minimize => minimize_animates()?,
        };
        Ok(if on { ON } else { OFF }.to_string())
    }

    fn write(_group: &str, name: &str, value: &str) -> Result<()> {
        let on = value != OFF;
        match parameter(name)? {
            Parameter::ClientArea => animate_client_area(on),
            Parameter::Minimize => animate_minimize(on),
        }
    }
}

fn parameter(name: &str) -> Result<Parameter> {
    match name {
        CLIENT_AREA => Ok(Parameter::ClientArea),
        MINIMIZE => Ok(Parameter::Minimize),
        other => bail!("unknown Windows animation setting {other:?}"),
    }
}

fn client_area_animates() -> Result<bool> {
    let mut on: BOOL = 0;
    system_parameter(
        SPI_GETCLIENTAREAANIMATION,
        0,
        std::ptr::from_mut(&mut on).cast(),
        0,
    )?;
    Ok(on != 0)
}

fn animate_client_area(on: bool) -> Result<()> {
    system_parameter(
        SPI_SETCLIENTAREAANIMATION,
        0,
        std::ptr::without_provenance_mut(usize::from(on)),
        SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
    )
}

fn animation_info(on: bool) -> ANIMATIONINFO {
    ANIMATIONINFO {
        cbSize: std::mem::size_of::<ANIMATIONINFO>() as u32,
        iMinAnimate: i32::from(on),
    }
}

fn minimize_animates() -> Result<bool> {
    let mut info = animation_info(false);
    system_parameter(
        SPI_GETANIMATION,
        info.cbSize,
        std::ptr::from_mut(&mut info).cast(),
        0,
    )?;
    Ok(info.iMinAnimate != 0)
}

fn animate_minimize(on: bool) -> Result<()> {
    let mut info = animation_info(on);
    system_parameter(
        SPI_SETANIMATION,
        info.cbSize,
        std::ptr::from_mut(&mut info).cast(),
        SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
    )
}

fn system_parameter(
    action: SYSTEM_PARAMETERS_INFO_ACTION,
    ui_param: u32,
    pv_param: *mut c_void,
    flags: u32,
) -> Result<()> {
    if unsafe { SystemParametersInfoW(action, ui_param, pv_param, flags) } == 0 {
        bail!(
            "SystemParametersInfoW {action:#06x} failed: {}",
            std::io::Error::last_os_error()
        );
    }
    Ok(())
}
