use std::sync::OnceLock;
use std::time::{Duration, Instant};

use gpui::{AnyElement, App, ElementId, Entity, EntityId, IntoElement, RenderOnce, Window};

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
struct Watch {
    armed: bool,
}

impl Watch {
    fn arm(&mut self) -> bool {
        !std::mem::replace(&mut self.armed, true)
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
                    let watch = window.use_keyed_state(self.id, cx, |_, _| Watch::default());
                    if watch.update(cx, |watch, _| watch.arm()) {
                        let slot = slot_of(origin().elapsed(), pace);
                        wait_for_next_slot(window, watch, window.current_view(), pace, slot);
                    }
                }
            }
        }
        self.child
    }
}

fn wait_for_next_slot(
    window: &Window,
    watch: Entity<Watch>,
    view: EntityId,
    pace: Duration,
    slot: u128,
) {
    window.on_next_frame(move |window, cx| {
        if slot_of(origin().elapsed(), pace) == slot {
            wait_for_next_slot(window, watch, view, pace, slot);
            return;
        }
        watch.update(cx, |watch, _| watch.armed = false);
        cx.notify(view);
    });
}

fn origin() -> Instant {
    static START: OnceLock<Instant> = OnceLock::new();
    *START.get_or_init(Instant::now)
}

fn slot_of(elapsed: Duration, pace: Duration) -> u128 {
    elapsed.as_nanos() / pace.as_nanos().max(1)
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
    fn slot_changes_only_when_a_full_interval_has_passed() {
        let pace = Duration::from_millis(150);
        for (millis, expected) in [(0, 0), (149, 0), (150, 1), (299, 1), (300, 2), (1200, 8)] {
            assert_eq!(slot_of(Duration::from_millis(millis), pace), expected);
        }
    }

    #[test]
    fn slot_of_a_zero_interval_does_not_divide_by_zero() {
        assert_eq!(slot_of(Duration::from_millis(5), Duration::ZERO), 5_000_000);
    }
}
