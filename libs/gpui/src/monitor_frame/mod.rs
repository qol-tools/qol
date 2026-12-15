use anyhow::{anyhow, Result};
use gpui::{App, AsyncApp};

use crate::monitor::ActiveMonitor;
use crate::popup_window::{prepare_monitor_outline, NativeOutline};
use crate::surface::{Surface, SurfaceDismisser, SurfaceKind};
use crate::MonitorBounds;

mod strips;
mod view;

use self::view::StripView;

const TITLE_PREFIX: &str = "qol-monitor-frame";

pub struct MonitorOutline {
    native: Option<Box<dyn NativeOutline>>,
    fallback: Option<MonitorFrame>,
}

impl MonitorOutline {
    pub fn prepare() -> Self {
        let native = prepare_monitor_outline().unwrap_or_else(|error| {
            log::warn!("using the GPUI monitor frame: {error:#}");
            None
        });
        Self {
            native,
            fallback: None,
        }
    }

    pub fn show(&mut self, bounds: MonitorBounds, cx: &mut App) -> Result<()> {
        if let Some(native) = &mut self.native {
            match native.show(bounds) {
                Ok(()) => return Ok(()),
                Err(error) => {
                    log::warn!("switching to the GPUI monitor frame: {error:#}");
                    self.native = None;
                }
            }
        }
        match &mut self.fallback {
            Some(frame) => frame.move_to(bounds, cx),
            None => {
                self.fallback = Some(MonitorFrame::show(bounds, cx)?);
                Ok(())
            }
        }
    }

    pub fn hide(&mut self, cx: &mut App) {
        if let Some(frame) = self.fallback.take() {
            frame.dismiss(cx);
        }
        if let Some(native) = &mut self.native {
            if let Err(error) = native.hide() {
                log::warn!("closing the monitor outline after hide failed: {error:#}");
                self.native = None;
            }
        }
    }
}

pub struct MonitorFrame {
    cx: AsyncApp,
    bounds: MonitorBounds,
    strips: Vec<SurfaceDismisser>,
}

impl MonitorFrame {
    pub fn show(bounds: MonitorBounds, cx: &mut App) -> Result<Self> {
        let strips = open_strips(bounds, cx)?;
        Ok(Self {
            cx: cx.to_async(),
            bounds,
            strips,
        })
    }

    pub fn move_to(&mut self, bounds: MonitorBounds, cx: &mut App) -> Result<()> {
        if bounds == self.bounds {
            return Ok(());
        }
        let moved = open_strips(bounds, cx)?;
        let left = std::mem::replace(&mut self.strips, moved);
        self.bounds = bounds;
        dismiss_all(&left, cx);
        Ok(())
    }

    pub fn dismiss(mut self, cx: &mut App) {
        dismiss_all(&std::mem::take(&mut self.strips), cx);
    }

    pub fn bounds(&self) -> MonitorBounds {
        self.bounds
    }
}

impl Drop for MonitorFrame {
    fn drop(&mut self) {
        let strips = std::mem::take(&mut self.strips);
        if strips.is_empty() {
            return;
        }
        let cx = self.cx.clone();
        self.cx
            .foreground_executor()
            .spawn(async move {
                let _ = cx.update(|cx| dismiss_all(&strips, cx));
            })
            .detach();
    }
}

fn open_strips(bounds: MonitorBounds, cx: &mut App) -> Result<Vec<SurfaceDismisser>> {
    let monitor = ActiveMonitor::named(bounds)
        .ok_or_else(|| anyhow!("a monitor frame needs a display with an area"))?;
    let display = monitor.logical_bounds().size;
    let strips = strips::strips(display);
    if strips.is_empty() {
        return Err(anyhow!("the display is too small to draw a frame on"));
    }
    let mut opened = Vec::with_capacity(strips.len());
    for strip in strips {
        let frame = strip.frame(display);
        let surface = Surface::new(SurfaceKind::MonitorFrame)
            .title(format!("{TITLE_PREFIX}-{}", strip.edge.name()))
            .placement(strip.placement)
            .size(strip.size)
            .open_on(Some(&monitor), cx, move |_dismisser, _window, _cx| {
                StripView::new(frame)
            });
        match surface {
            Ok(surface) => opened.push(surface.dismisser),
            Err(error) => {
                dismiss_all(&opened, cx);
                return Err(error);
            }
        }
    }
    Ok(opened)
}

fn dismiss_all(strips: &[SurfaceDismisser], cx: &mut App) {
    for strip in strips {
        strip.dismiss(cx);
    }
}
