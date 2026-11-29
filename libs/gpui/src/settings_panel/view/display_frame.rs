use gpui::*;

use super::super::display_layout::monitor_bounds_of;
use super::SettingsPanelView;
use crate::monitor_frame::MonitorFrame;
use crate::MonitorBounds;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum FrameStep {
    Keep,
    Drop,
    Show(MonitorBounds),
}

pub(super) fn frame_step(wanted: Option<MonitorBounds>, asked: Option<MonitorBounds>) -> FrameStep {
    match (wanted, asked) {
        (None, None) => FrameStep::Keep,
        (None, Some(_)) => FrameStep::Drop,
        (Some(wanted), asked) if Some(wanted) == asked => FrameStep::Keep,
        (Some(wanted), _) => FrameStep::Show(wanted),
    }
}

impl SettingsPanelView {
    fn monitor_frame_target(&self) -> Option<MonitorBounds> {
        if !self.dismisser.is_visible() {
            return None;
        }
        let state = self.stack.last()?.display_layout.as_ref()?;
        state.selected_on_host().map(monitor_bounds_of)
    }

    pub(super) fn reconcile_monitor_frame(&mut self, cx: &mut Context<Self>) {
        match frame_step(self.monitor_frame_target(), self.frame_asked) {
            FrameStep::Keep => {}
            FrameStep::Drop => self.drop_monitor_frame(),
            FrameStep::Show(bounds) => {
                self.frame_asked = Some(bounds);
                let view = cx.weak_entity();
                cx.defer(move |cx| {
                    let _ = view.update(cx, |view, cx| view.show_monitor_frame(bounds, cx));
                });
            }
        }
    }

    pub(super) fn drop_monitor_frame(&mut self) {
        self.frame_asked = None;
        self.monitor_frame = None;
    }

    fn show_monitor_frame(&mut self, bounds: MonitorBounds, cx: &mut Context<Self>) {
        if self.frame_asked != Some(bounds) {
            return;
        }
        if let Some(frame) = self.monitor_frame.as_mut() {
            match frame.move_to(bounds, cx) {
                Ok(()) => return,
                Err(error) => {
                    self.monitor_frame = None;
                    self.warn_about_monitor_frame(&error);
                    return;
                }
            }
        }
        match MonitorFrame::show(bounds, cx) {
            Ok(frame) => self.monitor_frame = Some(frame),
            Err(error) => self.warn_about_monitor_frame(&error),
        }
    }

    fn warn_about_monitor_frame(&mut self, error: &anyhow::Error) {
        if self.frame_warned {
            return;
        }
        self.frame_warned = true;
        log::warn!("the display card works without its monitor frame: {error:#}");
    }
}

#[cfg(test)]
mod tests {
    use super::{frame_step, FrameStep};
    use crate::MonitorBounds;

    fn bounds(x: f32) -> MonitorBounds {
        MonitorBounds {
            x,
            y: 0.0,
            width: 1920.0,
            height: 1080.0,
        }
    }

    #[test]
    fn the_frame_follows_the_selected_display_and_leaves_with_the_card() {
        let cases = [
            ("nothing wanted, nothing shown", None, None, FrameStep::Keep),
            (
                "a card opens on a display",
                Some(bounds(0.0)),
                None,
                FrameStep::Show(bounds(0.0)),
            ),
            (
                "the same display keeps its frame",
                Some(bounds(0.0)),
                Some(bounds(0.0)),
                FrameStep::Keep,
            ),
            (
                "another display moves the frame",
                Some(bounds(1920.0)),
                Some(bounds(0.0)),
                FrameStep::Show(bounds(1920.0)),
            ),
            (
                "the card leaving drops the frame",
                None,
                Some(bounds(0.0)),
                FrameStep::Drop,
            ),
            (
                "a read back arrangement moves the frame",
                Some(bounds(3840.0)),
                Some(bounds(1920.0)),
                FrameStep::Show(bounds(3840.0)),
            ),
        ];
        for (name, wanted, asked, expected) in cases {
            assert_eq!(frame_step(wanted, asked), expected, "case: {name}");
        }
    }
}
