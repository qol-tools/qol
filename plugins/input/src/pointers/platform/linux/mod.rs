mod chromium;
mod clicks;
mod confinement;
mod dots;
mod drag;
mod focus;
mod handover;
mod hierarchy;
mod in_use;
mod keys;
mod layout;
mod modifiers;
mod motion;
mod primary;
mod session;
mod shape;
mod watch;

use anyhow::{bail, ensure, Context, Result};
use qol_platform::{linux_display_backend, LinuxDisplayBackend};
use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::res::ConnectionExt as _;
use x11rb::protocol::shape::ConnectionExt as _;
use x11rb::protocol::xfixes::ConnectionExt as _;
use x11rb::protocol::xinput;
use x11rb::protocol::xinput::ConnectionExt as _;
use x11rb::protocol::xkb::ConnectionExt as _;
use x11rb::protocol::xproto::{ConnectionExt as _, Window};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

use crate::pointers::{Device, Dot, Inventory, Mouse};

pub(crate) use session::Remote;

struct Display {
    conn: RustConnection,
    root: Window,
}

impl Display {
    fn open() -> Result<Self> {
        match linux_display_backend() {
            LinuxDisplayBackend::X11 => (),
            LinuxDisplayBackend::Wayland => {
                bail!("Needs an X11 desktop. This one runs Wayland.")
            }
            LinuxDisplayBackend::Unknown => bail!("no X11 desktop detected"),
        }
        let (conn, screen) = RustConnection::connect(None).context("cannot connect to X11")?;
        ensure!(
            conn.extension_information("XWAYLAND")?.is_none(),
            "Xwayland cannot manage desktop pointers"
        );
        let root = conn.setup().roots[screen].root;
        let version = conn.xinput_xi_query_version(2, 1)?.reply()?;
        ensure!(
            (version.major_version, version.minor_version) >= (2, 1),
            "multi-cursor needs XInput 2.1"
        );
        Ok(Self { conn, root })
    }

    fn check_dots(&self) -> Result<()> {
        let version = self.conn.shape_query_version()?.reply()?;
        ensure!(
            (version.major_version, version.minor_version) >= (1, 1),
            "cursor dots need X Shape 1.1"
        );
        let version = self.conn.xfixes_query_version(2, 0)?.reply()?;
        ensure!(version.major_version >= 2, "cursor dots need XFixes 2");
        let version = self.conn.randr_query_version(1, 5)?.reply()?;
        ensure!(
            (version.major_version, version.minor_version) >= (1, 5),
            "cursor dots need RandR 1.5"
        );
        let version = self.conn.res_query_version(1, 2)?.reply()?;
        ensure!(
            (version.server_major, version.server_minor) >= (1, 2),
            "multi-cursor needs X-Resource 1.2"
        );
        ensure!(
            self.conn.xkb_use_extension(1, 0)?.reply()?.supported,
            "multi-cursor needs XKB 1.0"
        );
        self.conn.xtest_get_version(2, 2)?.reply()?;
        self.transparent_visual()?;
        Ok(())
    }

    fn exclusive<T>(&self, operation: impl FnOnce() -> Result<T>) -> Result<T> {
        self.conn.grab_server()?.check()?;
        let result = operation();
        self.conn.ungrab_server()?.check()?;
        result
    }

    fn devices(&self) -> Result<Vec<xinput::XIDeviceInfo>> {
        Ok(self.conn.xinput_xi_query_device(0u16)?.reply()?.infos)
    }
}

pub(crate) fn supported() -> bool {
    linux_display_backend() == LinuxDisplayBackend::X11
}

pub(crate) fn inventory() -> Result<Inventory> {
    let display = Display::open()?;
    display.check_dots()?;
    Ok(Inventory {
        backend: "X11 MPX",
        devices: hierarchy::devices(&display.devices()?),
    })
}

pub(crate) fn run(mice: &[Mouse]) -> Result<()> {
    let dots: Vec<_> = (0..=mice.len()).map(Dot::of_cursor).collect();
    run_until(mice, &dots, session::stop_on_signal)
}

pub(crate) fn run_until(
    mice: &[Mouse],
    dots: &[Dot],
    started: impl FnOnce(Remote) -> Result<()>,
) -> Result<()> {
    let display = Display::open()?;
    display.check_dots()?;
    session::run(display, mice, dots, started)
}

pub(crate) fn watch(changed: impl Fn(Vec<Device>)) -> Result<()> {
    watch::watch(&Display::open()?, changed)
}

pub(crate) fn recover() -> Result<()> {
    session::recover(&Display::open()?)
}
