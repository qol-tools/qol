use gpui::*;
use qol_gpui::text::TextStyled;
use qol_gpui::theme::{translucent, Alpha, TextStyle, RADIUS_TIGHT, SPACE_SNUG};

pub const HEIGHT: f32 = 20.0;
pub const PAD: f32 = SPACE_SNUG;

pub fn tag(text: impl Into<SharedString>, hue: u32, alpha: Alpha, ink: u32) -> Div {
    div()
        .flex_none()
        .h(px(HEIGHT))
        .px(px(PAD))
        .flex()
        .items_center()
        .rounded(px(RADIUS_TIGHT))
        .bg(rgba(translucent(hue, alpha)))
        .text(TextStyle::Detail)
        .text_color(rgb(ink))
        .child(text.into())
}
