use super::model::TileRect;

const CROSS_WEIGHT: f32 = 2.0;
const EPSILON: f32 = 0.5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

struct Candidate {
    index: usize,
    along: f32,
    across: f32,
    overlaps: bool,
}

pub fn step(
    rects: &[TileRect],
    from: usize,
    direction: Direction,
    sideways_diagonals: bool,
) -> Option<usize> {
    let origin = rects.get(from)?;
    let candidates: Vec<Candidate> = rects
        .iter()
        .enumerate()
        .filter(|(index, _)| *index != from)
        .map(|(index, rect)| measure(origin, rect, index, direction))
        .filter(|candidate| candidate.along > EPSILON)
        .collect();
    nearest(candidates.iter().filter(|candidate| candidate.overlaps)).or_else(|| {
        if sideways_diagonals || matches!(direction, Direction::Up | Direction::Down) {
            nearest(candidates.iter())
        } else {
            None
        }
    })
}

fn measure(origin: &TileRect, rect: &TileRect, index: usize, direction: Direction) -> Candidate {
    let (from_x, from_y) = origin.center();
    let (to_x, to_y) = rect.center();
    let (dx, dy) = (to_x - from_x, to_y - from_y);
    let horizontal = overlap(origin.x, origin.right(), rect.x, rect.right());
    let vertical = overlap(origin.y, origin.bottom(), rect.y, rect.bottom());
    let (along, across, overlaps) = match direction {
        Direction::Left => (-dx, dy.abs(), vertical),
        Direction::Right => (dx, dy.abs(), vertical),
        Direction::Up => (-dy, dx.abs(), horizontal),
        Direction::Down => (dy, dx.abs(), horizontal),
    };
    Candidate {
        index,
        along,
        across,
        overlaps,
    }
}

fn overlap(start: f32, end: f32, other_start: f32, other_end: f32) -> bool {
    end.min(other_end) - start.max(other_start) > EPSILON
}

fn nearest<'a>(candidates: impl Iterator<Item = &'a Candidate>) -> Option<usize> {
    candidates
        .map(|candidate| {
            let cross = candidate.across * CROSS_WEIGHT;
            (
                candidate.index,
                candidate.along * candidate.along + cross * cross,
            )
        })
        .min_by(|left, right| left.1.total_cmp(&right.1).then(left.0.cmp(&right.0)))
        .map(|(index, _)| index)
}

#[cfg(test)]
mod tests {
    use super::{step, Direction, Direction::*};
    use crate::source_grid::model::TileRect;

    fn rect(x: f32, y: f32, width: f32, height: f32) -> TileRect {
        TileRect {
            x,
            y,
            width,
            height,
        }
    }

    fn grid_of(columns: usize, count: usize) -> Vec<TileRect> {
        (0..count)
            .map(|index| {
                rect(
                    (index % columns) as f32 * 112.0,
                    (index / columns) as f32 * 72.0,
                    100.0,
                    60.0,
                )
            })
            .collect()
    }

    #[test]
    fn a_grid_moves_to_the_neighbour_in_that_direction() {
        let tiles = grid_of(3, 8);
        let cases = [
            (4, Left, Some(3)),
            (4, Right, Some(5)),
            (4, Up, Some(1)),
            (4, Down, Some(7)),
            (0, Left, None),
            (0, Up, None),
            (2, Right, None),
            (3, Left, None),
            (6, Down, None),
            (7, Right, None),
        ];
        for (from, direction, want) in cases {
            assert_eq!(
                step(&tiles, from, direction, false),
                want,
                "{from} {direction:?}"
            );
        }
    }

    #[test]
    fn the_end_of_a_short_last_row_does_not_jump_to_the_row_above() {
        let tiles = grid_of(3, 5);
        assert_eq!(step(&tiles, 2, Down, false), Some(4));
        assert_eq!(step(&tiles, 4, Up, false), Some(1));
        assert_eq!(step(&tiles, 4, Right, false), None);
    }

    #[test]
    fn a_wide_screen_over_two_narrow_ones_goes_to_the_nearer_centre() {
        let tiles = [
            rect(0.0, 0.0, 400.0, 100.0),
            rect(0.0, 110.0, 190.0, 100.0),
            rect(210.0, 110.0, 190.0, 100.0),
        ];
        assert_eq!(step(&tiles, 0, Down, true), Some(1));
        assert_eq!(step(&tiles, 1, Up, true), Some(0));
        assert_eq!(step(&tiles, 2, Up, true), Some(0));
        assert_eq!(step(&tiles, 1, Right, true), Some(2));
        assert_eq!(step(&tiles, 2, Left, true), Some(1));
    }

    #[test]
    fn a_stacked_pair_moves_only_vertically() {
        let tiles = [rect(0.0, 0.0, 192.0, 108.0), rect(0.0, 118.0, 192.0, 108.0)];
        assert_eq!(step(&tiles, 0, Down, true), Some(1));
        assert_eq!(step(&tiles, 1, Up, true), Some(0));
        assert_eq!(step(&tiles, 0, Left, true), None);
        assert_eq!(step(&tiles, 0, Right, true), None);
    }

    #[test]
    fn a_portrait_screen_beside_a_landscape_one_is_reached_sideways() {
        let tiles = [
            rect(0.0, 40.0, 256.0, 144.0),
            rect(266.0, 0.0, 144.0, 256.0),
        ];
        assert_eq!(step(&tiles, 0, Right, false), Some(1));
        assert_eq!(step(&tiles, 1, Left, false), Some(0));
    }

    #[test]
    fn a_corner_screen_is_reached_sideways_only_with_sideways_diagonals() {
        let tiles = [
            rect(0.0, 0.0, 100.0, 100.0),
            rect(110.0, 110.0, 100.0, 100.0),
        ];
        let cases = [(0, Right, 1), (0, Down, 1), (1, Left, 0), (1, Up, 0)];
        for (from, direction, to) in cases {
            assert_eq!(step(&tiles, from, direction, true), Some(to));
        }
        let rows = [
            (0, Right, None),
            (1, Left, None),
            (0, Down, Some(1)),
            (1, Up, Some(0)),
        ];
        for (from, direction, want) in rows {
            assert_eq!(
                step(&tiles, from, direction, false),
                want,
                "{from} {direction:?}"
            );
        }
        assert_eq!(step(&tiles, 0, Left, true), None);
        assert_eq!(step(&tiles, 0, Up, true), None);
    }

    #[test]
    fn a_lone_tile_and_a_missing_origin_go_nowhere() {
        let tiles = [rect(0.0, 0.0, 100.0, 100.0)];
        for direction in [Left, Right, Up, Down] {
            for diagonals in [false, true] {
                assert_eq!(step(&tiles, 0, direction, diagonals), None);
                assert_eq!(step(&tiles, 3, direction, diagonals), None);
                assert_eq!(step(&[], 0, direction, diagonals), None);
            }
        }
    }

    #[test]
    fn ties_go_to_the_earlier_tile() {
        let tiles = [
            rect(50.0, 100.0, 100.0, 100.0),
            rect(0.0, 0.0, 100.0, 100.0),
            rect(100.0, 0.0, 100.0, 100.0),
        ];
        assert_eq!(step(&tiles, 0, Up, false), Some(1));
    }

    #[test]
    fn every_move_on_a_grid_can_be_undone_by_the_opposite_key() {
        let tiles = grid_of(4, 12);
        let pairs: [(Direction, Direction); 2] = [(Left, Right), (Up, Down)];
        for from in 0..tiles.len() {
            for (back, forth) in pairs {
                if let Some(to) = step(&tiles, from, forth, false) {
                    assert_eq!(
                        step(&tiles, to, back, false),
                        Some(from),
                        "{from} {forth:?}"
                    );
                }
            }
        }
    }
}
