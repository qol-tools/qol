use std::sync::OnceLock;
use std::time::{Duration, Instant};

use gpui::{AnyElement, App, Context, ElementId, IntoElement, RenderOnce, Task, Window};

#[derive(IntoElement)]
pub struct ActivityAnimation {
    id: ElementId,
    active: bool,
    interval: Option<Duration>,
    child: AnyElement,
}

impl ActivityAnimation {
    pub fn new(id: impl Into<ElementId>, active: bool, child: impl IntoElement) -> Self {
        Self {
            id: id.into(),
            active,
            interval: None,
            child: child.into_any_element(),
        }
    }

    pub fn interval(mut self, interval: Duration) -> Self {
        self.interval = Some(interval);
        self
    }
}

#[derive(Default)]
struct StepClock {
    pending: bool,
    task: Option<Task<()>>,
}

impl StepClock {
    fn schedule(&mut self, pace: Duration, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        self.pending = true;
        let delay = until_next_slot(origin().elapsed(), pace);
        self.task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |clock, cx| {
                clock.pending = false;
                cx.notify();
            });
        }));
    }
}

impl RenderOnce for ActivityAnimation {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        if self.active {
            let pace = if crate::motion::moving() {
                self.interval
            } else {
                Some(crate::motion::RECHECK)
            };
            match pace {
                None => window.request_animation_frame(),
                Some(pace) => {
                    let clock = window.use_keyed_state(self.id, cx, |_, _| StepClock::default());
                    clock.update(cx, |clock, cx| clock.schedule(pace, cx));
                }
            }
        }
        self.child
    }
}

fn origin() -> Instant {
    static START: OnceLock<Instant> = OnceLock::new();
    *START.get_or_init(Instant::now)
}

fn until_next_slot(elapsed: Duration, pace: Duration) -> Duration {
    let pace = pace.as_nanos().max(1);
    let left = pace - elapsed.as_nanos() % pace;
    Duration::from_nanos(u64::try_from(left).unwrap_or(u64::MAX))
}

pub(crate) fn progress_of(cycle: Duration) -> f32 {
    if !crate::motion::moving() {
        return 0.0;
    }
    cycle_progress(origin().elapsed(), cycle)
}

fn cycle_progress(elapsed: Duration, cycle: Duration) -> f32 {
    (elapsed.as_secs_f64() % cycle.as_secs_f64() / cycle.as_secs_f64()) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activity_phase_wraps_without_depending_on_frame_count() {
        for (millis, expected) in [(0, 0.0), (300, 0.25), (600, 0.5), (1200, 0.0), (1500, 0.25)] {
            assert!(
                (cycle_progress(Duration::from_millis(millis), qol_theme::MOTION_LOOP) - expected)
                    .abs()
                    < 0.001
            );
        }
    }

    #[test]
    fn a_step_waits_until_the_next_slot_boundary() {
        let pace = Duration::from_millis(150);
        for (millis, wait) in [
            (0, 150),
            (1, 149),
            (149, 1),
            (150, 150),
            (299, 1),
            (1205, 145),
        ] {
            assert_eq!(
                until_next_slot(Duration::from_millis(millis), pace),
                Duration::from_millis(wait),
                "at {millis} ms"
            );
        }
    }

    #[test]
    fn a_zero_pace_waits_one_nanosecond() {
        assert_eq!(
            until_next_slot(Duration::from_millis(5), Duration::ZERO),
            Duration::from_nanos(1)
        );
    }
}
