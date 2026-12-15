use super::model::TileRect;

pub fn display_order(bounds: &[Option<TileRect>]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..bounds.len()).collect();
    order.sort_by(|left, right| {
        let key = |index: usize| {
            bounds[index].map_or((f32::INFINITY, f32::INFINITY), |rect| (rect.x, rect.y))
        };
        let (left_x, left_y) = key(*left);
        let (right_x, right_y) = key(*right);
        left_x
            .total_cmp(&right_x)
            .then(left_y.total_cmp(&right_y))
            .then(left.cmp(right))
    });
    order
}

#[cfg(test)]
mod tests {
    use super::display_order;
    use crate::source_grid::model::TileRect;

    fn at(x: f32, y: f32) -> Option<TileRect> {
        Some(TileRect {
            x,
            y,
            width: 1920.0,
            height: 1080.0,
        })
    }

    #[test]
    fn nothing_is_ordered_as_nothing() {
        assert!(display_order(&[]).is_empty());
    }

    #[test]
    fn screens_go_left_to_right() {
        let bounds = [at(2560.0, 0.0), at(0.0, 0.0), at(5120.0, 0.0)];
        assert_eq!(display_order(&bounds), vec![1, 0, 2]);
    }

    #[test]
    fn screens_at_the_same_x_go_top_to_bottom() {
        let bounds = [at(0.0, 1080.0), at(0.0, 0.0), at(1920.0, 0.0)];
        assert_eq!(display_order(&bounds), vec![1, 0, 2]);
    }

    #[test]
    fn a_screen_without_bounds_goes_last_in_its_own_order() {
        let bounds = [None, at(1920.0, 0.0), None, at(0.0, 0.0)];
        assert_eq!(display_order(&bounds), vec![3, 1, 0, 2]);
    }
}
