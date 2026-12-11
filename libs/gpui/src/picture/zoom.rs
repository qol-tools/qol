use super::fit::fit_scale;

pub const ZOOM_STEPS: [f32; 13] = [
    0.05, 0.1, 0.25, 0.33, 0.5, 0.67, 1.0, 1.5, 2.0, 3.0, 4.0, 6.0, 8.0,
];

const STEP_EPSILON: f32 = 1e-3;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Zoom {
    Fit,
    Scale(f32),
}

impl Zoom {
    pub fn scale(self, source: (f32, f32), room: (f32, f32)) -> f32 {
        match self {
            Self::Fit => fit_scale(source, room, false),
            Self::Scale(scale) => scale,
        }
    }

    pub fn zoomed_in(self, source: (f32, f32), room: (f32, f32)) -> Zoom {
        let current = self.scale(source, room);
        let next = ZOOM_STEPS
            .iter()
            .copied()
            .find(|step| *step > current + STEP_EPSILON)
            .unwrap_or(ZOOM_STEPS[ZOOM_STEPS.len() - 1]);
        Zoom::Scale(next)
    }

    pub fn zoomed_out(self, source: (f32, f32), room: (f32, f32)) -> Zoom {
        let current = self.scale(source, room);
        let next = ZOOM_STEPS
            .iter()
            .copied()
            .rev()
            .find(|step| *step < current - STEP_EPSILON)
            .unwrap_or(ZOOM_STEPS[0]);
        Zoom::Scale(next)
    }

    pub fn toggled_actual(self) -> Zoom {
        match self {
            Self::Fit => Zoom::Scale(1.0),
            Self::Scale(_) => Zoom::Fit,
        }
    }

    pub fn readout(self, source: (f32, f32), room: (f32, f32)) -> String {
        let scale = self.scale(source, room);
        let percent = (scale * 100.0).round() as i64;
        match self {
            Self::Fit if scale < 1.0 - STEP_EPSILON => format!("fit \u{b7} {percent}%"),
            Self::Fit | Self::Scale(_) => format!("{percent}%"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Zoom, ZOOM_STEPS};

    const SOURCE: (f32, f32) = (1000.0, 500.0);
    const ROOM: (f32, f32) = (120.0, 120.0);

    #[test]
    fn the_steps_rise_in_order() {
        assert!(ZOOM_STEPS.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(ZOOM_STEPS.contains(&1.0));
    }

    #[test]
    fn fit_scales_down_but_never_up() {
        assert_eq!(Zoom::Fit.scale(SOURCE, ROOM), 0.12);
        assert_eq!(Zoom::Fit.scale((50.0, 50.0), ROOM), 1.0);
        assert_eq!(Zoom::Scale(2.0).scale(SOURCE, ROOM), 2.0);
    }

    #[test]
    fn zooming_in_from_fit_takes_the_next_step_up() {
        assert_eq!(Zoom::Fit.zoomed_in(SOURCE, ROOM), Zoom::Scale(0.25));
        assert_eq!(Zoom::Fit.zoomed_in((50.0, 50.0), ROOM), Zoom::Scale(1.5));
    }

    #[test]
    fn zooming_out_from_fit_takes_the_next_step_down() {
        assert_eq!(Zoom::Fit.zoomed_out(SOURCE, ROOM), Zoom::Scale(0.1));
        assert_eq!(Zoom::Fit.zoomed_out((50.0, 50.0), ROOM), Zoom::Scale(0.67));
    }

    #[test]
    fn a_step_moves_to_its_neighbour() {
        for pair in ZOOM_STEPS.windows(2) {
            assert_eq!(
                Zoom::Scale(pair[0]).zoomed_in(SOURCE, ROOM),
                Zoom::Scale(pair[1])
            );
            assert_eq!(
                Zoom::Scale(pair[1]).zoomed_out(SOURCE, ROOM),
                Zoom::Scale(pair[0])
            );
        }
    }

    #[test]
    fn the_ends_stay_put() {
        assert_eq!(Zoom::Scale(8.0).zoomed_in(SOURCE, ROOM), Zoom::Scale(8.0));
        assert_eq!(
            Zoom::Scale(0.05).zoomed_out(SOURCE, ROOM),
            Zoom::Scale(0.05)
        );
        assert_eq!(Zoom::Scale(20.0).zoomed_in(SOURCE, ROOM), Zoom::Scale(8.0));
        assert_eq!(
            Zoom::Scale(0.01).zoomed_out(SOURCE, ROOM),
            Zoom::Scale(0.05)
        );
    }

    #[test]
    fn a_third_does_not_stick_to_the_third_step() {
        let third = 1.0 / 3.0;
        assert_eq!(Zoom::Scale(third).zoomed_in(SOURCE, ROOM), Zoom::Scale(0.5));
        assert_eq!(
            Zoom::Scale(0.3305).zoomed_in(SOURCE, ROOM),
            Zoom::Scale(0.5)
        );
        assert_eq!(
            Zoom::Scale(0.3305).zoomed_out(SOURCE, ROOM),
            Zoom::Scale(0.25)
        );
    }

    #[test]
    fn actual_size_toggles_with_fit() {
        assert_eq!(Zoom::Fit.toggled_actual(), Zoom::Scale(1.0));
        assert_eq!(Zoom::Scale(1.0).toggled_actual(), Zoom::Fit);
        assert_eq!(Zoom::Scale(3.0).toggled_actual(), Zoom::Fit);
    }

    #[test]
    fn the_readout_names_fit_only_while_shrunk() {
        assert_eq!(Zoom::Fit.readout(SOURCE, ROOM), "fit \u{b7} 12%");
        assert_eq!(Zoom::Fit.readout((50.0, 50.0), ROOM), "100%");
        assert_eq!(Zoom::Scale(1.0).readout(SOURCE, ROOM), "100%");
        assert_eq!(Zoom::Scale(0.33).readout(SOURCE, ROOM), "33%");
        assert_eq!(Zoom::Scale(0.67).readout(SOURCE, ROOM), "67%");
        assert_eq!(Zoom::Scale(8.0).readout(SOURCE, ROOM), "800%");
        assert_eq!(Zoom::Scale(1.5).readout(SOURCE, ROOM), "150%");
    }
}
