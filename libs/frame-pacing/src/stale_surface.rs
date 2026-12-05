use std::time::{Duration, Instant};

pub const SURFACE_REBUILD_RETRY: Duration = Duration::from_secs(1);

const FRAME_WITHOUT_IMAGE: &str = "image_index: None";

pub fn names_out_of_date_frame(frame_debug: &str) -> bool {
    frame_debug.contains(FRAME_WITHOUT_IMAGE)
}

#[derive(Debug, Default)]
pub struct SurfaceRebuild {
    failed_at: Option<Instant>,
}

impl SurfaceRebuild {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn due(&self, now: Instant) -> bool {
        self.failed_at
            .is_none_or(|failed_at| now.duration_since(failed_at) >= SURFACE_REBUILD_RETRY)
    }

    pub fn rebuilt(&mut self, still_out_of_date: bool, now: Instant) {
        self.failed_at = still_out_of_date.then_some(now);
    }

    pub fn clear(&mut self) {
        self.failed_at = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_frame_without_a_swapchain_image_is_out_of_date() {
        let cases = [
            (
                "Frame { swapchain: Swapchain { raw: 0x1 }, image_index: None, internal: InternalFrame { image: 0x2 } }",
                true,
            ),
            (
                "Frame { swapchain: Swapchain { raw: 0x1 }, image_index: Some(0), internal: InternalFrame { image: 0x2 } }",
                false,
            ),
            ("Frame { drawable: 0x1, texture: 0x2 }", false),
            ("", false),
        ];
        for (frame_debug, expected) in cases {
            assert_eq!(
                names_out_of_date_frame(frame_debug),
                expected,
                "{frame_debug}"
            );
        }
    }

    #[derive(Clone, Copy, Debug)]
    enum Step {
        Rebuilt { still_out_of_date: bool },
        Clear,
        Wait(Duration),
    }

    fn due_after(steps: &[Step]) -> bool {
        let mut rebuild = SurfaceRebuild::new();
        let mut now = Instant::now();
        for step in steps {
            match *step {
                Step::Rebuilt { still_out_of_date } => rebuild.rebuilt(still_out_of_date, now),
                Step::Clear => rebuild.clear(),
                Step::Wait(time) => now += time,
            }
        }
        rebuild.due(now)
    }

    #[test]
    fn a_failed_rebuild_waits_out_the_retry_period_and_a_cured_one_does_not() {
        let failed = Step::Rebuilt {
            still_out_of_date: true,
        };
        let cured = Step::Rebuilt {
            still_out_of_date: false,
        };
        let almost = SURFACE_REBUILD_RETRY - Duration::from_millis(1);
        let cases: &[(&[Step], bool)] = &[
            (&[], true),
            (&[cured], true),
            (&[failed], false),
            (&[failed, Step::Wait(almost)], false),
            (&[failed, Step::Wait(SURFACE_REBUILD_RETRY)], true),
            (
                &[failed, Step::Wait(almost), failed, Step::Wait(almost)],
                false,
            ),
            (&[failed, Step::Clear], true),
            (&[failed, cured], true),
        ];
        for (steps, due) in cases {
            assert_eq!(due_after(steps), *due, "{steps:?}");
        }
    }
}
