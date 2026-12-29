use gpui::SharedString;

use super::model::{SourceGroup, SourceTile};

pub fn index_of(tiles: &[SourceTile], id: &str) -> Option<usize> {
    tiles.iter().position(|tile| tile.id.as_str() == id)
}

pub fn initial(
    groups: &[SourceGroup],
    wanted: Option<&SharedString>,
) -> (usize, Option<SharedString>) {
    if let Some(wanted) = wanted {
        let named = groups
            .iter()
            .position(|group| index_of(&group.tiles, wanted.as_str()).is_some());
        if let Some(group) = named {
            return (group, Some(wanted.clone()));
        }
    }
    let first = groups
        .first()
        .and_then(|group| group.tiles.first())
        .map(|tile| tile.id.clone());
    (0, first)
}

pub fn reconcile(selected: Option<&SharedString>, tiles: &[SourceTile]) -> Option<SharedString> {
    let id = selected?;
    index_of(tiles, id.as_str()).map(|_| id.clone())
}

pub fn first(tiles: &[SourceTile]) -> Option<SharedString> {
    tiles.first().map(|tile| tile.id.clone())
}

pub fn next_group(current: usize, count: usize, backwards: bool) -> usize {
    if count == 0 {
        return 0;
    }
    if backwards {
        (current + count - 1) % count
    } else {
        (current + 1) % count
    }
}

#[cfg(test)]
mod tests {
    use gpui::SharedString;
    use qol_runtime::no;

    use super::{first, index_of, initial, next_group, reconcile};
    use crate::source_grid::model::{GroupLayout, SourceGroup, SourceTile};

    fn tile(id: &str) -> SourceTile {
        SourceTile {
            id: id.to_owned().into(),
            label: id.to_owned().into(),
            caption: None,
            detail: SharedString::default(),
            bounds: None,
            icon: None,
            preview: None,
        }
    }

    fn group(ids: &[&str]) -> SourceGroup {
        SourceGroup {
            title: "group".into(),
            layout: GroupLayout::Grid,
            tiles: ids.iter().map(|id| tile(id)).collect(),
            empty: no("tiles"),
        }
    }

    fn id(text: &str) -> Option<SharedString> {
        Some(text.to_owned().into())
    }

    #[test]
    fn an_id_is_found_by_its_position() {
        let tiles = [tile("a"), tile("b"), tile("c")];
        assert_eq!(index_of(&tiles, "a"), Some(0));
        assert_eq!(index_of(&tiles, "c"), Some(2));
        assert_eq!(index_of(&tiles, "d"), None);
        assert_eq!(index_of(&[], "a"), None);
    }

    #[test]
    fn the_first_selection_is_the_wanted_tile_else_the_first_of_the_first_group() {
        let groups = [group(&["a", "b"]), group(&["c", "d"])];
        let cases = [
            (None, (0, id("a"))),
            (id("b"), (0, id("b"))),
            (id("d"), (1, id("d"))),
            (id("zzz"), (0, id("a"))),
        ];
        for (wanted, want) in cases {
            assert_eq!(initial(&groups, wanted.as_ref()), want, "{wanted:?}");
        }
    }

    #[test]
    fn nothing_is_selected_when_there_is_nothing_to_select() {
        assert_eq!(initial(&[], None), (0, None));
        assert_eq!(initial(&[group(&[])], id("a").as_ref()), (0, None));
        assert_eq!(initial(&[group(&[]), group(&["x"])], None), (0, None));
    }

    #[test]
    fn a_selection_survives_a_replacement_only_while_its_id_is_still_there() {
        let tiles = [tile("b"), tile("a")];
        let cases = [
            (id("a"), id("a")),
            (id("b"), id("b")),
            (id("c"), None),
            (None, None),
        ];
        for (selected, want) in cases {
            assert_eq!(reconcile(selected.as_ref(), &tiles), want, "{selected:?}");
        }
        assert_eq!(reconcile(id("a").as_ref(), &[]), None);
    }

    #[test]
    fn the_first_tile_is_named_by_its_id() {
        assert_eq!(first(&[tile("x"), tile("y")]), id("x"));
        assert_eq!(first(&[]), None);
    }

    #[test]
    fn groups_cycle_in_both_directions() {
        let cases = [
            (0, 3, false, 1),
            (2, 3, false, 0),
            (0, 3, true, 2),
            (1, 3, true, 0),
            (0, 1, false, 0),
            (0, 1, true, 0),
            (0, 0, false, 0),
        ];
        for (current, count, backwards, want) in cases {
            assert_eq!(
                next_group(current, count, backwards),
                want,
                "{current}/{count} back={backwards}"
            );
        }
    }
}
