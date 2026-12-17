use crate::focus::{Front, Rival};
use crate::platform::macos::cg::{OnScreenWindow, LAYER_NORMAL};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Parties {
    pub(super) target: i32,
    pub(super) requester: i32,
    pub(super) displaced: Option<i32>,
}

impl Parties {
    fn rival(&self, owner: i32) -> Rival {
        if owner == self.requester {
            Rival::Requester
        } else if Some(owner) == self.displaced {
            Rival::Displaced
        } else {
            Rival::Third
        }
    }
}

pub(super) fn displaced(
    requester: i32,
    target: Option<i32>,
    stack: &[OnScreenWindow],
) -> Option<i32> {
    stack
        .iter()
        .filter(|window| window.layer == LAYER_NORMAL)
        .map(|window| window.owner)
        .find(|owner| *owner != requester && Some(*owner) != target)
}

pub(super) fn windows_of(pid: i32, stack: &[OnScreenWindow]) -> Vec<u32> {
    stack
        .iter()
        .filter(|window| window.layer == LAYER_NORMAL && window.owner == pid)
        .map(|window| window.id)
        .collect()
}

pub(super) fn window_front(window_id: u32, parties: Parties, stack: &[OnScreenWindow]) -> Front {
    if !stack.iter().any(|window| window.id == window_id) {
        return Front::Gone;
    }
    let ahead = stack
        .iter()
        .filter(|window| window.id == window_id || window.layer == LAYER_NORMAL)
        .take_while(|window| window.id != window_id)
        .find(|window| window.owner != parties.target);
    match ahead {
        Some(foreign) => Front::Other(parties.rival(foreign.owner)),
        None => Front::Target,
    }
}

pub(super) fn app_front(parties: Parties, stack: &[OnScreenWindow]) -> Front {
    let mut normal = stack.iter().filter(|window| window.layer == LAYER_NORMAL);
    match normal.next() {
        Some(first) if first.owner == parties.target => Front::Target,
        Some(first) if normal.any(|window| window.owner == parties.target) => {
            Front::Other(parties.rival(first.owner))
        }
        Some(_) | None => Front::Gone,
    }
}

pub(super) fn pointer_on(
    pid: i32,
    window_id: Option<u32>,
    x: f64,
    y: f64,
    stack: &[OnScreenWindow],
) -> bool {
    stack
        .iter()
        .filter(|window| window.layer == LAYER_NORMAL || Some(window.id) == window_id)
        .find(|window| window.bounds.is_some_and(|bounds| bounds.holds(x, y)))
        .is_some_and(|window| window.owner == pid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::macos::cg::Bounds;

    const TARGET: i32 = 10;
    const REQUESTER: i32 = 20;
    const DISPLACED: i32 = 30;
    const THIRD: i32 = 40;
    const PARTIES: Parties = Parties {
        target: TARGET,
        requester: REQUESTER,
        displaced: Some(DISPLACED),
    };
    const POPUP_LAYER: i32 = 3;

    fn window(id: u32, layer: i32, owner: i32) -> OnScreenWindow {
        OnScreenWindow {
            id,
            layer,
            owner,
            bounds: None,
        }
    }

    fn placed(id: u32, owner: i32, x: f64, width: f64) -> OnScreenWindow {
        OnScreenWindow {
            id,
            layer: LAYER_NORMAL,
            owner,
            bounds: Some(Bounds {
                x,
                y: 0.0,
                width,
                height: 100.0,
            }),
        }
    }

    #[test]
    fn a_window_is_front_until_another_app_has_a_normal_window_ahead_of_it() {
        let cases: [(&str, u32, &[OnScreenWindow], Front); 10] = [
            ("empty screen", 1, &[], Front::Gone),
            ("target alone", 1, &[window(1, 0, TARGET)], Front::Target),
            (
                "target not on screen",
                1,
                &[window(2, 0, THIRD)],
                Front::Gone,
            ),
            (
                "own sibling window ahead",
                1,
                &[window(5, 0, TARGET), window(1, 0, TARGET)],
                Front::Target,
            ),
            (
                "an overlay of another app ahead is not a normal window",
                1,
                &[window(9, 25, THIRD), window(1, 0, TARGET)],
                Front::Target,
            ),
            (
                "the displaced app ahead",
                1,
                &[window(3, 0, DISPLACED), window(1, 0, TARGET)],
                Front::Other(Rival::Displaced),
            ),
            (
                "the requester ahead",
                1,
                &[window(4, 0, REQUESTER), window(1, 0, TARGET)],
                Front::Other(Rival::Requester),
            ),
            (
                "a third app ahead",
                1,
                &[window(6, 0, THIRD), window(1, 0, TARGET)],
                Front::Other(Rival::Third),
            ),
            (
                "a popup target counts at its own layer",
                1,
                &[window(1, POPUP_LAYER, TARGET), window(6, 0, THIRD)],
                Front::Target,
            ),
            (
                "a popup target behind a normal window of another app",
                1,
                &[window(6, 0, THIRD), window(1, POPUP_LAYER, TARGET)],
                Front::Other(Rival::Third),
            ),
        ];
        for (case, window_id, stack, expected) in cases {
            assert_eq!(
                window_front(window_id, PARTIES, stack),
                expected,
                "case: {case}"
            );
        }
    }

    #[test]
    fn an_app_is_front_when_it_owns_the_first_normal_window() {
        let cases: [(&str, &[OnScreenWindow], Front); 6] = [
            ("empty screen", &[], Front::Gone),
            (
                "app first",
                &[window(1, 0, TARGET), window(2, 0, THIRD)],
                Front::Target,
            ),
            (
                "app has no window on screen",
                &[window(2, 0, THIRD)],
                Front::Gone,
            ),
            (
                "app behind the displaced app",
                &[window(3, 0, DISPLACED), window(1, 0, TARGET)],
                Front::Other(Rival::Displaced),
            ),
            (
                "app behind a third app",
                &[window(6, 0, THIRD), window(1, 0, TARGET)],
                Front::Other(Rival::Third),
            ),
            (
                "overlays do not count as the first window",
                &[window(9, 25, THIRD), window(1, 0, TARGET)],
                Front::Target,
            ),
        ];
        for (case, stack, expected) in cases {
            assert_eq!(app_front(PARTIES, stack), expected, "case: {case}");
        }
    }

    #[test]
    fn the_displaced_app_is_the_first_normal_owner_that_is_neither_party() {
        let cases: [(&str, &[OnScreenWindow], Option<i32>); 4] = [
            ("empty screen", &[], None),
            (
                "skips requester and target",
                &[
                    window(4, 0, REQUESTER),
                    window(1, 0, TARGET),
                    window(3, 0, DISPLACED),
                ],
                Some(DISPLACED),
            ),
            (
                "skips overlays",
                &[window(9, 25, THIRD), window(3, 0, DISPLACED)],
                Some(DISPLACED),
            ),
            ("only the parties", &[window(1, 0, TARGET)], None),
        ];
        for (case, stack, expected) in cases {
            assert_eq!(
                displaced(REQUESTER, Some(TARGET), stack),
                expected,
                "case: {case}"
            );
        }
    }

    #[test]
    fn an_app_owns_its_normal_windows_front_to_back() {
        let stack = [
            window(9, 25, TARGET),
            window(5, 0, TARGET),
            window(6, 0, THIRD),
            window(1, 0, TARGET),
        ];
        assert_eq!(windows_of(TARGET, &stack), vec![5, 1]);
    }

    #[test]
    fn the_pointer_is_on_the_app_whose_window_is_topmost_under_it() {
        let popup = OnScreenWindow {
            layer: POPUP_LAYER,
            ..placed(7, TARGET, 500.0, 100.0)
        };
        let overlay = OnScreenWindow {
            layer: POPUP_LAYER,
            ..placed(8, THIRD, 0.0, 1000.0)
        };
        let stack = [
            overlay,
            popup,
            placed(6, THIRD, 0.0, 100.0),
            placed(1, TARGET, 50.0, 200.0),
            placed(2, TARGET, 700.0, 100.0),
        ];
        let cases = [
            (
                "over the other app where both overlap",
                Some(1),
                75.0,
                false,
            ),
            ("over the target only", Some(1), 150.0, true),
            ("over a sibling window of the target", Some(1), 750.0, true),
            ("over nothing", Some(1), 400.0, false),
            ("over a popup that is the target", Some(7), 550.0, true),
            ("over a popup that is not the target", Some(1), 550.0, false),
            (
                "over an app target with no chosen window",
                None,
                150.0,
                true,
            ),
        ];
        for (case, window_id, x, expected) in cases {
            assert_eq!(
                pointer_on(TARGET, window_id, x, 10.0, &stack),
                expected,
                "case: {case}"
            );
        }
    }
}
