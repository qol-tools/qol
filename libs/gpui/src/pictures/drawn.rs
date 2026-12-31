use gpui::prelude::*;
use gpui::{div, img, px, AnyElement, App, RenderOnce, Window};

use super::{fitted_image, PictureContext, Tone};

#[derive(IntoElement)]
pub struct DrawnPicture {
    spec: String,
    line: u32,
    size: f32,
    unknown: AnyElement,
}

impl DrawnPicture {
    pub fn new(spec: &str, line: u32, size: f32, unknown: impl IntoElement) -> Self {
        Self {
            spec: spec.to_owned(),
            line,
            size,
            unknown: unknown.into_any_element(),
        }
    }
}

impl RenderOnce for DrawnPicture {
    fn render(self, window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let context = PictureContext::for_accent(
            qol_theme::runtime_theme().mode,
            qol_theme::runtime_accent_key(),
        );
        let drawn = fitted_image(
            &self.spec,
            self.line,
            Tone::Awake,
            self.size,
            self.size,
            window.scale_factor(),
            &context,
        );
        let Some(image) = drawn else {
            return self.unknown;
        };
        div()
            .flex_none()
            .child(img(image).size(px(self.size)))
            .into_any_element()
    }
}
