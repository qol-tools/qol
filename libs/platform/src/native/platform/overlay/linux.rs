use x11rb::protocol::xproto::CreateWindowAux;

pub fn configure_overlay_window(color: u32) -> CreateWindowAux {
    CreateWindowAux::new()
        .override_redirect(1)
        .background_pixel(color)
}
