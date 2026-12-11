pub fn fit_scale(source: (f32, f32), room: (f32, f32), upscale: bool) -> f32 {
    if source.0 <= 0.0 || source.1 <= 0.0 {
        return 1.0;
    }
    let scale = (room.0 / source.0).min(room.1 / source.1);
    if upscale {
        scale
    } else {
        scale.min(1.0)
    }
}

pub fn fit_within(source: (f32, f32), room: (f32, f32), upscale: bool) -> (f32, f32) {
    if source.0 <= 0.0 || source.1 <= 0.0 {
        return room;
    }
    let scale = fit_scale(source, room, upscale);
    (source.0 * scale, source.1 * scale)
}

#[cfg(test)]
mod tests {
    use super::{fit_scale, fit_within};
    use proptest::prelude::*;

    #[test]
    fn a_wide_picture_fits_the_width() {
        assert_eq!(fit_scale((200.0, 100.0), (100.0, 100.0), true), 0.5);
        assert_eq!(
            fit_within((200.0, 100.0), (100.0, 100.0), true),
            (100.0, 50.0)
        );
    }

    #[test]
    fn a_tall_picture_fits_the_height() {
        assert_eq!(fit_scale((100.0, 400.0), (200.0, 200.0), false), 0.5);
        assert_eq!(
            fit_within((100.0, 400.0), (200.0, 200.0), false),
            (50.0, 200.0)
        );
    }

    #[test]
    fn a_small_picture_grows_only_when_upscaling() {
        assert_eq!(fit_scale((50.0, 50.0), (200.0, 100.0), true), 2.0);
        assert_eq!(fit_scale((50.0, 50.0), (200.0, 100.0), false), 1.0);
        assert_eq!(
            fit_within((50.0, 50.0), (200.0, 100.0), true),
            (100.0, 100.0)
        );
        assert_eq!(
            fit_within((50.0, 50.0), (200.0, 100.0), false),
            (50.0, 50.0)
        );
    }

    #[test]
    fn an_empty_source_gives_the_room_back() {
        for source in [(0.0, 10.0), (10.0, 0.0), (-1.0, 5.0), (0.0, 0.0)] {
            assert_eq!(fit_scale(source, (30.0, 20.0), true), 1.0);
            assert_eq!(fit_within(source, (30.0, 20.0), true), (30.0, 20.0));
            assert_eq!(fit_within(source, (30.0, 20.0), false), (30.0, 20.0));
        }
    }

    proptest! {
        #[test]
        fn a_fitted_picture_stays_inside_the_room(
            width in 1.0f32..8000.0,
            height in 1.0f32..8000.0,
            room_width in 1.0f32..4000.0,
            room_height in 1.0f32..4000.0,
            upscale in any::<bool>(),
        ) {
            let (w, h) = fit_within((width, height), (room_width, room_height), upscale);
            prop_assert!(w <= room_width * 1.0001);
            prop_assert!(h <= room_height * 1.0001);
            if !upscale {
                prop_assert!(w <= width * 1.0001);
                prop_assert!(h <= height * 1.0001);
            }
            prop_assert!((w / h - width / height).abs() <= (width / height) * 0.001);
        }
    }
}
