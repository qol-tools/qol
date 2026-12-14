use super::model::TileRect;

pub const FALLBACK_WIDTH: f32 = 1920.0;
pub const FALLBACK_HEIGHT: f32 = 1080.0;

pub fn placed(bounds: &[Option<TileRect>]) -> Vec<TileRect> {
    let mut right_edge = 0.0_f32;
    bounds
        .iter()
        .map(|slot| {
            let rect = match slot {
                Some(rect) if rect.width > 0.0 && rect.height > 0.0 => *rect,
                Some(rect) => TileRect {
                    x: rect.x,
                    y: rect.y,
                    width: FALLBACK_WIDTH,
                    height: FALLBACK_HEIGHT,
                },
                None => TileRect {
                    x: right_edge,
                    y: 0.0,
                    width: FALLBACK_WIDTH,
                    height: FALLBACK_HEIGHT,
                },
            };
            right_edge = right_edge.max(rect.right());
            rect
        })
        .collect()
}

pub fn fit(bounds: &[Option<TileRect>], width: f32, height: f32, gap: f32) -> Vec<TileRect> {
    let rects = placed(bounds);
    let Some(first) = rects.first() else {
        return Vec::new();
    };
    let (mut left, mut top, mut right, mut bottom) =
        (first.x, first.y, first.right(), first.bottom());
    for rect in &rects {
        left = left.min(rect.x);
        top = top.min(rect.y);
        right = right.max(rect.right());
        bottom = bottom.max(rect.bottom());
    }
    let room_width = width.max(0.0);
    let room_height = height.max(0.0);
    let scale = (room_width / (right - left)).min(room_height / (bottom - top));
    let shift_x = (room_width - (right - left) * scale) / 2.0;
    let shift_y = (room_height - (bottom - top) * scale) / 2.0;
    rects
        .iter()
        .map(|rect| {
            let scaled_width = rect.width * scale;
            let scaled_height = rect.height * scale;
            let longest = scaled_width.max(scaled_height);
            let inset = (gap / 2.0)
                .min(scaled_width / 4.0)
                .min(scaled_height / 4.0)
                .max(0.0);
            let shrink = if longest > 0.0 {
                1.0 - 2.0 * inset / longest
            } else {
                1.0
            };
            let width = scaled_width * shrink;
            let height = scaled_height * shrink;
            TileRect {
                x: shift_x + (rect.x - left) * scale + (scaled_width - width) / 2.0,
                y: shift_y + (rect.y - top) * scale + (scaled_height - height) / 2.0,
                width,
                height,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{fit, placed, FALLBACK_HEIGHT, FALLBACK_WIDTH};
    use crate::source_grid::model::TileRect;

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Option<TileRect> {
        Some(TileRect {
            x,
            y,
            width,
            height,
        })
    }

    fn near(left: f32, right: f32) -> bool {
        (left - right).abs() < 0.01
    }

    #[test]
    fn fitting_nothing_places_nothing() {
        assert!(fit(&[], 600.0, 300.0, 12.0).is_empty());
    }

    #[test]
    fn one_screen_fills_the_room_it_fits_in() {
        let cases = [
            (rect(0.0, 0.0, 1920.0, 1080.0), 640.0, 360.0, 640.0, 360.0),
            (rect(0.0, 0.0, 1920.0, 1080.0), 640.0, 180.0, 320.0, 180.0),
            (rect(0.0, 0.0, 1080.0, 1920.0), 640.0, 360.0, 202.5, 360.0),
        ];
        for (bounds, room_width, room_height, want_width, want_height) in cases {
            let placed = fit(&[bounds], room_width, room_height, 0.0);
            assert!(near(placed[0].width, want_width), "{placed:?}");
            assert!(near(placed[0].height, want_height), "{placed:?}");
            assert!(near(placed[0].x, (room_width - want_width) / 2.0));
            assert!(near(placed[0].y, (room_height - want_height) / 2.0));
        }
    }

    #[test]
    fn side_by_side_screens_keep_their_order_and_one_scale() {
        let bounds = [
            rect(0.0, 0.0, 1920.0, 1080.0),
            rect(1920.0, 0.0, 2560.0, 1440.0),
        ];
        let placed = fit(&bounds, 896.0, 500.0, 0.0);
        assert!(near(placed[0].width / placed[1].width, 1920.0 / 2560.0));
        assert!(near(placed[0].right(), placed[1].x));
        assert!(near(placed[1].right(), 896.0));
        assert!(near(placed[0].width + placed[1].width, 896.0));
    }

    #[test]
    fn a_stacked_pair_stays_stacked_and_centred() {
        let bounds = [
            rect(0.0, 0.0, 1920.0, 1080.0),
            rect(0.0, 1080.0, 1920.0, 1080.0),
        ];
        let placed = fit(&bounds, 800.0, 300.0, 0.0);
        assert!(near(placed[0].x, placed[1].x));
        assert!(near(placed[0].bottom(), placed[1].y));
        assert!(near(placed[0].height, 150.0));
        assert!(near(placed[0].x, (800.0 - placed[0].width) / 2.0));
    }

    #[test]
    fn a_portrait_screen_beside_a_landscape_one_keeps_its_place() {
        let bounds = [
            rect(0.0, 0.0, 2560.0, 1440.0),
            rect(2560.0, -400.0, 1080.0, 1920.0),
        ];
        let placed = fit(&bounds, 720.0, 300.0, 0.0);
        assert!(placed[1].x >= placed[0].right() - 0.01);
        assert!(placed[1].y < placed[0].y);
        assert!(placed[1].bottom() > placed[0].bottom());
        assert!(placed[1].height > placed[1].width);
    }

    #[test]
    fn every_tile_stays_inside_the_room_and_keeps_its_aspect() {
        let bounds = [
            rect(-1920.0, 200.0, 1920.0, 1080.0),
            rect(0.0, 0.0, 3840.0, 2160.0),
            rect(3840.0, -300.0, 1080.0, 1920.0),
        ];
        for (room_width, room_height) in [(900.0, 300.0), (300.0, 900.0), (50.0, 50.0)] {
            let tiles = fit(&bounds, room_width, room_height, 12.0);
            for (tile, source) in tiles.iter().zip(placed(&bounds)) {
                assert!(tile.x >= -0.01 && tile.y >= -0.01, "{tile:?}");
                assert!(tile.right() <= room_width + 0.01, "{tile:?}");
                assert!(tile.bottom() <= room_height + 0.01, "{tile:?}");
                assert!(tile.width > 0.0 && tile.height > 0.0, "{tile:?}");
                let squeeze = (tile.width / tile.height) / (source.width / source.height);
                assert!(squeeze > 0.9 && squeeze < 1.1, "{tile:?} {source:?}");
            }
        }
    }

    #[test]
    fn a_gap_separates_screens_that_touch() {
        let bounds = [
            rect(0.0, 0.0, 1920.0, 1080.0),
            rect(1920.0, 0.0, 1920.0, 1080.0),
        ];
        let touching = fit(&bounds, 800.0, 400.0, 0.0);
        let spaced = fit(&bounds, 800.0, 400.0, 12.0);
        assert!(near(touching[0].right(), touching[1].x));
        assert!(near(spaced[1].x - spaced[0].right(), 12.0));
    }

    #[test]
    fn a_screen_without_bounds_is_placed_after_the_others() {
        let bounds = [rect(0.0, 0.0, 1000.0, 500.0), None, None];
        let tiles = placed(&bounds);
        assert_eq!(tiles[1].x, 1000.0);
        assert_eq!(tiles[1].width, FALLBACK_WIDTH);
        assert_eq!(tiles[1].height, FALLBACK_HEIGHT);
        assert_eq!(tiles[2].x, 1000.0 + FALLBACK_WIDTH);
    }

    #[test]
    fn a_screen_with_no_area_gets_the_fallback_size_where_it_stands() {
        let tiles = placed(&[rect(40.0, 60.0, 0.0, 0.0)]);
        assert_eq!(tiles[0].x, 40.0);
        assert_eq!(tiles[0].y, 60.0);
        assert_eq!(tiles[0].width, FALLBACK_WIDTH);
    }

    #[test]
    fn an_empty_room_collapses_every_tile_without_non_finite_values() {
        let tiles = fit(&[rect(0.0, 0.0, 1920.0, 1080.0)], 0.0, 0.0, 12.0);
        for value in [tiles[0].x, tiles[0].y, tiles[0].width, tiles[0].height] {
            assert!(value.is_finite());
        }
    }
}
