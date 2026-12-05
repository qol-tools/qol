use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

pub const SURFACE_REBUILD_RETRY: Duration = Duration::from_secs(1);

static UNPRESENTED_FRAMES: AtomicU64 = AtomicU64::new(0);

pub fn note_unpresented_frame() {
    UNPRESENTED_FRAMES.fetch_add(1, Ordering::Relaxed);
}

pub fn unpresented_frames() -> u64 {
    UNPRESENTED_FRAMES.load(Ordering::Relaxed)
}

const FRAME_WITHOUT_IMAGE: &str = "image_index: None";

pub fn names_out_of_date_frame(frame_debug: &str) -> bool {
    frame_debug.contains(FRAME_WITHOUT_IMAGE)
}

#[derive(Debug, Default)]
pub struct SurfaceRebuild {
    first_failed_at: Option<Instant>,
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
        if !still_out_of_date {
            self.clear();
            return;
        }
        self.first_failed_at.get_or_insert(now);
        self.failed_at = Some(now);
    }

    pub fn stuck(&self, now: Instant) -> bool {
        self.first_failed_at
            .is_some_and(|first| now.duration_since(first) >= SURFACE_REBUILD_RETRY)
    }

    pub fn clear(&mut self) {
        self.first_failed_at = None;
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

    #[test]
    fn each_unpresented_frame_is_counted() {
        let before = unpresented_frames();
        note_unpresented_frame();
        note_unpresented_frame();
        assert!(unpresented_frames() >= before + 2);
    }

    #[derive(Clone, Copy, Debug)]
    enum Step {
        Rebuilt { still_out_of_date: bool },
        Clear,
        Wait(Duration),
    }

    fn due_and_stuck_after(steps: &[Step]) -> (bool, bool) {
        let mut rebuild = SurfaceRebuild::new();
        let mut now = Instant::now();
        for step in steps {
            match *step {
                Step::Rebuilt { still_out_of_date } => rebuild.rebuilt(still_out_of_date, now),
                Step::Clear => rebuild.clear(),
                Step::Wait(time) => now += time,
            }
        }
        (rebuild.due(now), rebuild.stuck(now))
    }

    #[test]
    fn a_failed_rebuild_waits_out_the_retry_period_and_is_stuck_once_it_fails_again() {
        let failed = Step::Rebuilt {
            still_out_of_date: true,
        };
        let cured = Step::Rebuilt {
            still_out_of_date: false,
        };
        let almost = Step::Wait(SURFACE_REBUILD_RETRY - Duration::from_millis(1));
        let retry = Step::Wait(SURFACE_REBUILD_RETRY);
        let cases: &[(&[Step], (bool, bool))] = &[
            (&[], (true, false)),
            (&[cured], (true, false)),
            (&[failed], (false, false)),
            (&[failed, almost], (false, false)),
            (&[failed, retry], (true, true)),
            (&[failed, retry, failed], (false, true)),
            (&[failed, retry, failed, almost], (false, true)),
            (&[failed, almost, failed, almost], (false, true)),
            (
                &[failed, Step::Wait(Duration::from_secs(3600)), failed],
                (false, true),
            ),
            (&[failed, Step::Clear], (true, false)),
            (&[failed, retry, failed, Step::Clear], (true, false)),
            (&[failed, retry, cured], (true, false)),
            (&[failed, retry, cured, failed], (false, false)),
        ];
        for (steps, expected) in cases {
            assert_eq!(due_and_stuck_after(steps), *expected, "{steps:?}");
        }
    }
}
