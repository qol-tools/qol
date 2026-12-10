use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use anyhow::Result;
use gpui::*;
use qol_gpui::image::decode::{decode_file, DecodedImage, MAX_DECODE_EDGE};
use qol_gpui::kit::{kit, Chip, Kit, NoticeTone};
use qol_gpui::picture::{clamp_pan, picture_area, PictureRoom, Zoom};
use qol_gpui::surface::SurfaceDismisser;
use qol_gpui::Key;

use super::keys::{viewer_key, ViewerKey};
use super::pictures::Pictures;
use super::window_title;
use crate::album::Album;

#[derive(Clone, Copy)]
struct PanDrag {
    grabbed_at: Point<Pixels>,
    pan_before: Point<Pixels>,
}

pub(crate) struct ViewerView {
    album: Album,
    pictures: Pictures,
    displayed: Option<PathBuf>,
    zoom: Zoom,
    pan: Point<Pixels>,
    room: PictureRoom,
    drag: Option<PanDrag>,
    opened_at: Option<Instant>,
    dismisser: SurfaceDismisser,
    focus_handle: FocusHandle,
}

impl ViewerView {
    pub(crate) fn new(
        album: Album,
        opened_at: Instant,
        dismisser: SurfaceDismisser,
        cx: &mut Context<Self>,
    ) -> Self {
        let weak = cx.weak_entity();
        dismisser.on_dismiss(move |cx| {
            weak.update(cx, |view, cx| view.release_all(cx)).ok();
        });
        cx.on_release(|view, cx| view.release_all(cx)).detach();
        let mut view = Self {
            album,
            pictures: Pictures::default(),
            displayed: None,
            zoom: Zoom::Fit,
            pan: Point::default(),
            room: Rc::new(Cell::new(Size::default())),
            drag: None,
            opened_at: Some(opened_at),
            dismisser,
            focus_handle: cx.focus_handle(),
        };
        view.ensure_loaded(None, cx);
        view
    }

    pub(crate) fn show_album(
        &mut self,
        album: Album,
        opened_at: Instant,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.album = album;
        self.opened_at = Some(opened_at);
        self.displayed = None;
        self.pictures.release_all(cx, Some(window));
        self.reset_view();
        self.retitle(window);
        self.ensure_loaded(Some(window), cx);
        cx.notify();
    }

    fn release_all(&mut self, cx: &mut App) {
        self.pictures.release_all(cx, None);
        self.displayed = None;
        self.drag = None;
    }

    fn reset_view(&mut self) {
        self.zoom = Zoom::Fit;
        self.pan = Point::default();
        self.drag = None;
    }

    fn retitle(&self, window: &mut Window) {
        self.dismisser
            .retitle(window, window_title(&self.album.file_name()));
    }

    fn ensure_loaded(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        let wanted = self.album.wanted();
        self.pictures.keep_only(&wanted, cx, window);
        let Some(current) = wanted.first() else {
            return;
        };
        if self.pictures.is_missing(current) {
            self.load(current.clone(), cx);
            return;
        }
        if self.pictures.is_pending(current) {
            return;
        }
        for path in wanted.iter().skip(1) {
            if self.pictures.is_missing(path) {
                self.load(path.clone(), cx);
            }
        }
    }

    fn load(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let task_path = path.clone();
        let task = cx.spawn(async move |this, cx| {
            let decode_path = task_path.clone();
            let (result, took) = cx
                .background_spawn(async move {
                    let started = Instant::now();
                    let result = decode_file(&decode_path, Some(MAX_DECODE_EDGE));
                    (result, started.elapsed())
                })
                .await;
            this.update(cx, |view, cx| {
                view.decode_finished(task_path, result, took, cx)
            })
            .ok();
        });
        self.pictures.start(path, task);
    }

    fn decode_finished(
        &mut self,
        path: PathBuf,
        result: Result<DecodedImage>,
        took: Duration,
        cx: &mut Context<Self>,
    ) {
        if !self.pictures.is_pending(&path) {
            return;
        }
        let decoded = match result {
            Ok(decoded) => {
                qol_runtime::probe!(
                    "IMAGE_VIEWER_DECODE",
                    "ms={} size={}x{} source={}x{}",
                    took.as_millis(),
                    decoded.width,
                    decoded.height,
                    decoded.source_width,
                    decoded.source_height
                );
                Some(decoded)
            }
            Err(error) => {
                log::warn!("a picture could not be decoded: {error:#}");
                qol_runtime::probe!("IMAGE_VIEWER_DECODE", "ms={} failed=true", took.as_millis());
                None
            }
        };
        self.pictures.finish(path, decoded);
        self.ensure_loaded(None, cx);
        cx.notify();
    }

    fn step(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let moved = if forward {
            self.album.step_next()
        } else {
            self.album.step_previous()
        };
        if !moved {
            return;
        }
        self.pictures.forget_failure(self.album.current());
        self.reset_view();
        self.retitle(window);
        self.ensure_loaded(Some(window), cx);
        cx.notify();
    }

    fn zoom_by(&mut self, zoom_in: bool, cx: &mut Context<Self>) {
        let Some(source) = self.displayed_source() else {
            return;
        };
        let room = self.room_extent();
        self.zoom = if zoom_in {
            self.zoom.zoomed_in(source, room)
        } else {
            self.zoom.zoomed_out(source, room)
        };
        self.pan = Point::default();
        cx.notify();
    }

    fn toggle_fit(&mut self, cx: &mut Context<Self>) {
        self.zoom = self.zoom.toggled_actual();
        self.pan = Point::default();
        cx.notify();
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = viewer_key(&event.keystroke.key, &event.keystroke.modifiers) else {
            return;
        };
        cx.stop_propagation();
        match key {
            ViewerKey::Previous => self.step(false, window, cx),
            ViewerKey::Next => self.step(true, window, cx),
            ViewerKey::ZoomIn => self.zoom_by(true, cx),
            ViewerKey::ZoomOut => self.zoom_by(false, cx),
            ViewerKey::ToggleFit => self.toggle_fit(cx),
            ViewerKey::Close => self.dismisser.dismiss(cx),
        }
    }

    fn grab(&mut self, event: &MouseDownEvent, _window: &mut Window, _cx: &mut Context<Self>) {
        self.drag = Some(PanDrag {
            grabbed_at: event.position,
            pan_before: self.pan,
        });
    }

    fn drag_to(&mut self, event: &MouseMoveEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.drag else {
            return;
        };
        if !event.dragging() {
            self.drag = None;
            return;
        }
        let Some(source) = self.displayed_source() else {
            return;
        };
        let wanted = drag.pan_before + (event.position - drag.grabbed_at);
        let pan = clamp_pan(source, self.room.get(), self.zoom, wanted);
        if pan != self.pan {
            self.pan = pan;
            cx.notify();
        }
    }

    fn release(&mut self, _event: &MouseUpEvent, _window: &mut Window, _cx: &mut Context<Self>) {
        self.drag = None;
    }

    fn displayed_source(&self) -> Option<(f32, f32)> {
        self.displayed
            .as_deref()
            .and_then(|path| self.pictures.ready(path))
            .map(source_of)
    }

    fn room_extent(&self) -> (f32, f32) {
        let room = self.room.get();
        (f32::from(room.width), f32::from(room.height))
    }

    fn failure(&self, kit: &Kit) -> AnyElement {
        kit.picture_ground()
            .flex()
            .items_center()
            .justify_center()
            .child(kit.notice(NoticeTone::Quiet, "This picture could not be opened", None))
            .into_any_element()
    }

    fn picture(
        &self,
        shown: Option<DecodedImage>,
        kit: &Kit,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let current = self.album.current();
        let body = if self.pictures.failed(current) {
            self.failure(kit)
        } else if let Some(decoded) = shown {
            let source = source_of(&decoded);
            picture_area(
                decoded.image,
                source,
                self.zoom,
                self.pan,
                decoded.see_through,
                self.room.clone(),
            )
            .into_any_element()
        } else {
            kit.picture_ground().into_any_element()
        };
        div()
            .id("picture")
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .on_mouse_down(MouseButton::Left, cx.listener(Self::grab))
            .on_mouse_move(cx.listener(Self::drag_to))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::release))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::release))
            .child(body)
    }

    fn hint_bar(&self, shown: Option<&DecodedImage>, kit: &Kit) -> Div {
        let room = self.room_extent();
        let mut readout = kit.hint_readout().child(kit.chip(
            Chip::Tag(self.album.position_label().into()),
            kit.grounds.pane,
        ));
        if let Some(decoded) = shown.filter(|_| room.0 > 0.0 && room.1 > 0.0) {
            readout = readout.child(kit.readout_value(self.zoom.readout(source_of(decoded), room)));
        }
        kit.hint_bar()
            .child(kit.hint_keys(&[Key::LEFT, Key::RIGHT], "step"))
            .child(kit.hint_keys(&[Key::symbol('+'), Key::symbol('-')], "zoom"))
            .child(kit.hint(Key::symbol('0'), "fit"))
            .child(kit.hint(Key::ESC, "close"))
            .child(readout)
    }
}

fn source_of(decoded: &DecodedImage) -> (f32, f32) {
    (decoded.source_width as f32, decoded.source_height as f32)
}

impl Focusable for ViewerView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ViewerView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let kit = kit();
        let current = self.album.current().to_path_buf();
        let current_ready = self.pictures.ready(&current).is_some();
        if current_ready {
            self.displayed = Some(current);
            if let Some(opened_at) = self.opened_at.take() {
                qol_runtime::probe!(
                    "IMAGE_VIEWER_OPEN",
                    "stage=first-present ms={}",
                    opened_at.elapsed().as_millis()
                );
            }
        }
        let shown = self
            .displayed
            .as_deref()
            .and_then(|path| self.pictures.ready(path))
            .cloned();
        let hint_bar = self.hint_bar(shown.as_ref(), &kit);
        kit.window()
            .id("image-viewer")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key))
            .flex()
            .flex_col()
            .child(self.picture(shown, &kit, cx))
            .child(hint_bar)
    }
}
