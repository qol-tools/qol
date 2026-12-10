use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    canvas, fill, rgba, Bounds, ContentMask, Corners, Div, Pixels, Point, RenderImage, Size,
};

use super::checker::checker_squares;
use super::layout::picture_layout;
use super::zoom::Zoom;
use crate::kit::kit;

pub type PictureRoom = std::rc::Rc<std::cell::Cell<Size<Pixels>>>;

pub fn picture_area(
    image: Arc<RenderImage>,
    source: (f32, f32),
    zoom: Zoom,
    pan: Point<Pixels>,
    see_through: bool,
    room: PictureRoom,
) -> Div {
    let kit = kit();
    let well = rgba(kit.grounds.pane.well.packed());
    kit.picture_ground().child(
        canvas(
            move |bounds, window, _| {
                if room.get() != bounds.size {
                    room.set(bounds.size);
                    window.on_next_frame(|window, _| window.refresh());
                }
            },
            move |bounds, _, window, _| {
                let layout = picture_layout(source, bounds.size, zoom, pan);
                let rect = Bounds {
                    origin: bounds.origin + layout.rect.origin,
                    size: layout.rect.size,
                };
                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                    if see_through {
                        for square in checker_squares(rect, bounds) {
                            window.paint_quad(fill(square, well));
                        }
                    }
                    if let Err(error) =
                        window.paint_image(rect, Corners::default(), image, 0, false)
                    {
                        log::warn!("the picture could not be painted: {error}");
                    }
                });
            },
        )
        .size_full(),
    )
}
