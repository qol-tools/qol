use gpui::{point, px, size, Bounds, Pixels};

pub const CHECKER_SQUARE: f32 = 16.0;

pub fn checker_squares(rect: Bounds<Pixels>, visible: Bounds<Pixels>) -> Vec<Bounds<Pixels>> {
    let left = f32::from(rect.origin.x);
    let top = f32::from(rect.origin.y);
    let right = left + f32::from(rect.size.width);
    let bottom = top + f32::from(rect.size.height);
    let clip_left = left.max(f32::from(visible.origin.x));
    let clip_top = top.max(f32::from(visible.origin.y));
    let clip_right = right.min(f32::from(visible.origin.x) + f32::from(visible.size.width));
    let clip_bottom = bottom.min(f32::from(visible.origin.y) + f32::from(visible.size.height));
    if clip_right <= clip_left || clip_bottom <= clip_top {
        return Vec::new();
    }
    let first_column = ((clip_left - left) / CHECKER_SQUARE).floor() as i64;
    let last_column = ((clip_right - left) / CHECKER_SQUARE).ceil() as i64;
    let first_row = ((clip_top - top) / CHECKER_SQUARE).floor() as i64;
    let last_row = ((clip_bottom - top) / CHECKER_SQUARE).ceil() as i64;
    let mut squares = Vec::new();
    for row in first_row..last_row {
        for column in first_column..last_column {
            if (row + column).rem_euclid(2) == 0 {
                continue;
            }
            let square_left = (left + column as f32 * CHECKER_SQUARE).max(clip_left);
            let square_top = (top + row as f32 * CHECKER_SQUARE).max(clip_top);
            let square_right = (left + (column + 1) as f32 * CHECKER_SQUARE).min(clip_right);
            let square_bottom = (top + (row + 1) as f32 * CHECKER_SQUARE).min(clip_bottom);
            if square_right <= square_left || square_bottom <= square_top {
                continue;
            }
            squares.push(Bounds {
                origin: point(px(square_left), px(square_top)),
                size: size(
                    px(square_right - square_left),
                    px(square_bottom - square_top),
                ),
            });
        }
    }
    squares
}

#[cfg(test)]
mod tests {
    use super::{checker_squares, CHECKER_SQUARE};
    use gpui::{point, px, size, Bounds, Pixels};

    fn bounds(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
        Bounds {
            origin: point(px(x), px(y)),
            size: size(px(width), px(height)),
        }
    }

    fn extent(square: &Bounds<Pixels>) -> (f32, f32, f32, f32) {
        (
            f32::from(square.origin.x),
            f32::from(square.origin.y),
            f32::from(square.size.width),
            f32::from(square.size.height),
        )
    }

    #[test]
    fn the_first_square_is_plain_and_the_next_is_filled() {
        let rect = bounds(10.0, 20.0, 32.0, 32.0);
        let squares = checker_squares(rect, bounds(0.0, 0.0, 500.0, 500.0));
        let found: Vec<_> = squares.iter().map(extent).collect();
        assert_eq!(found, [(26.0, 20.0, 16.0, 16.0), (10.0, 36.0, 16.0, 16.0)]);
    }

    #[test]
    fn squares_are_clipped_to_the_picture() {
        let rect = bounds(0.0, 0.0, 20.0, 10.0);
        let squares = checker_squares(rect, bounds(-100.0, -100.0, 500.0, 500.0));
        let found: Vec<_> = squares.iter().map(extent).collect();
        assert_eq!(found, [(16.0, 0.0, 4.0, 10.0)]);
    }

    #[test]
    fn squares_are_clipped_to_what_is_visible() {
        let rect = bounds(-1000.0, -1000.0, 4000.0, 4000.0);
        let visible = bounds(0.0, 0.0, 40.0, 40.0);
        let squares = checker_squares(rect, visible);
        assert!(!squares.is_empty());
        for square in &squares {
            let (x, y, width, height) = extent(square);
            assert!(x >= 0.0 && y >= 0.0 && x + width <= 40.0 && y + height <= 40.0);
        }
        assert!(squares.len() <= 9);
    }

    #[test]
    fn a_huge_picture_paints_only_what_the_room_shows() {
        let rect = bounds(-50_000.0, -50_000.0, 100_000.0, 100_000.0);
        let visible = bounds(0.0, 0.0, 1920.0, 1080.0);
        let columns = (1920.0 / CHECKER_SQUARE) as usize + 2;
        let rows = (1080.0 / CHECKER_SQUARE) as usize + 2;
        assert!(checker_squares(rect, visible).len() <= columns * rows / 2 + columns);
    }

    #[test]
    fn a_picture_outside_the_room_paints_nothing() {
        let rect = bounds(600.0, 0.0, 100.0, 100.0);
        assert!(checker_squares(rect, bounds(0.0, 0.0, 500.0, 500.0)).is_empty());
        assert!(checker_squares(bounds(0.0, 0.0, 0.0, 0.0), bounds(0.0, 0.0, 5.0, 5.0)).is_empty());
    }

    #[test]
    fn the_pattern_follows_the_picture_not_the_room() {
        let rect = bounds(-8.0, 0.0, 64.0, 16.0);
        let squares = checker_squares(rect, bounds(0.0, 0.0, 48.0, 16.0));
        let found: Vec<_> = squares.iter().map(extent).collect();
        assert_eq!(found, [(8.0, 0.0, 16.0, 16.0), (40.0, 0.0, 8.0, 16.0)]);
    }
}
