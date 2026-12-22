use x11rb::connection::Connection;
use x11rb::cookie::VoidCookie;
use x11rb::errors::ConnectionError;
use x11rb::protocol::shape::{self, SK, SO};
use x11rb::protocol::xproto::{ClipOrdering, CreateWindowAux, Window};

pub fn configure_overlay_window(color: u32) -> CreateWindowAux {
    CreateWindowAux::new()
        .override_redirect(1)
        .background_pixel(color)
}

pub fn pass_clicks_through<C: Connection>(
    conn: &C,
    window: Window,
) -> Result<VoidCookie<'_, C>, ConnectionError> {
    shape::rectangles(
        conn,
        SO::SET,
        SK::INPUT,
        ClipOrdering::UNSORTED,
        window,
        0,
        0,
        &[],
    )
}
