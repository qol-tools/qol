use super::model::TileRect;
use qol_theme::HEIGHT_INLINE;

pub const CELL_RATIO: f32 = 9.0 / 16.0;

#[derive(Debug, Clone, PartialEq)]
pub struct GridLayout {
    pub columns: usize,
    pub cell_width: f32,
    pub cell_height: f32,
}

pub fn layout(width: f32, columns: usize, gap: f32) -> GridLayout {
    let width = width.max(0.0);
    let columns = columns.max(1);
    let cell_width = ((width - gap * (columns - 1) as f32) / columns as f32).max(0.0);
    GridLayout {
        columns,
        cell_width,
        cell_height: cell_width * CELL_RATIO + HEIGHT_INLINE,
    }
}

pub fn row_count(count: usize, columns: usize) -> usize {
    count.div_ceil(columns.max(1))
}

pub fn row_of(index: usize, columns: usize) -> usize {
    index / columns.max(1)
}

pub fn content_height(count: usize, grid: &GridLayout, gap: f32) -> f32 {
    let rows = row_count(count, grid.columns);
    if rows == 0 {
        return 0.0;
    }
    rows as f32 * grid.cell_height + (rows - 1) as f32 * gap
}

pub fn cells(count: usize, grid: &GridLayout, gap: f32) -> Vec<TileRect> {
    (0..count)
        .map(|index| TileRect {
            x: (index % grid.columns) as f32 * (grid.cell_width + gap),
            y: row_of(index, grid.columns) as f32 * (grid.cell_height + gap),
            width: grid.cell_width,
            height: grid.cell_height,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{cells, content_height, layout, row_count, row_of, CELL_RATIO, HEIGHT_INLINE};

    #[test]
    fn the_columns_are_the_ones_asked_for_and_never_fewer_than_one() {
        for (asked, columns) in [(0, 1), (1, 1), (3, 3), (5, 5)] {
            assert_eq!(layout(900.0, asked, 12.0).columns, columns, "{asked}");
        }
    }

    #[test]
    fn cells_share_the_width_and_keep_sixteen_by_nine_pictures() {
        let grid = layout(984.0, 3, 12.0);
        assert!((grid.cell_width * 3.0 + 24.0 - 984.0).abs() < 0.01);
        assert!((grid.cell_width - 320.0).abs() < 0.01);
        assert!((grid.cell_height - HEIGHT_INLINE - grid.cell_width * CELL_RATIO).abs() < 0.01);
        assert!((grid.cell_height - HEIGHT_INLINE - 180.0).abs() < 0.01);
    }

    #[test]
    fn cells_fill_rows_left_to_right() {
        let grid = layout(984.0, 3, 12.0);
        let placed = cells(5, &grid, 12.0);
        assert_eq!(placed.len(), 5);
        assert_eq!((placed[0].x, placed[0].y), (0.0, 0.0));
        assert!((placed[1].x - (grid.cell_width + 12.0)).abs() < 0.01);
        assert_eq!(placed[1].y, 0.0);
        assert_eq!(placed[3].x, 0.0);
        assert!((placed[3].y - (grid.cell_height + 12.0)).abs() < 0.01);
        assert!(placed
            .iter()
            .all(|cell| cell.width == grid.cell_width && cell.height == grid.cell_height));
    }

    #[test]
    fn rows_are_counted_and_found_by_index() {
        let cases = [
            (0, 3, 0),
            (1, 3, 1),
            (3, 3, 1),
            (4, 3, 2),
            (7, 1, 7),
            (5, 0, 5),
        ];
        for (count, columns, rows) in cases {
            assert_eq!(row_count(count, columns), rows, "{count}/{columns}");
        }
        let by_index = [(0, 3, 0), (2, 3, 0), (3, 3, 1), (8, 3, 2), (4, 1, 4)];
        for (index, columns, row) in by_index {
            assert_eq!(row_of(index, columns), row, "{index}/{columns}");
        }
    }

    #[test]
    fn the_content_height_adds_a_gap_between_rows_only() {
        let grid = layout(984.0, 3, 12.0);
        assert_eq!(content_height(0, &grid, 12.0), 0.0);
        assert!((content_height(2, &grid, 12.0) - grid.cell_height).abs() < 0.01);
        assert!((content_height(4, &grid, 12.0) - (2.0 * grid.cell_height + 12.0)).abs() < 0.01);
    }

    #[test]
    fn a_width_too_narrow_for_the_gaps_still_yields_finite_cells() {
        let grid = layout(0.0, 3, 12.0);
        assert_eq!(grid.columns, 3);
        assert_eq!(grid.cell_width, 0.0);
        assert!(grid.cell_height.is_finite());
    }
}
