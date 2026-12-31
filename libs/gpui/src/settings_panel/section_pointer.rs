use gpui::prelude::*;
use gpui::{
    canvas, px, App, Bounds, Canvas, ContentMask, DispatchPhase, EntityId, Global, MouseExitEvent,
    MouseMoveEvent, Pixels, Point, ScrollWheelEvent, SharedString, Window,
};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Pointer {
    #[default]
    Idle,
    Seen(Point<Pixels>),
    Used(Point<Pixels>),
}

impl Pointer {
    fn moved(self, at: Point<Pixels>) -> Self {
        match self {
            Self::Idle => Self::Seen(at),
            Self::Seen(from) | Self::Used(from) if from == at => self,
            Self::Seen(_) | Self::Used(_) => Self::Used(at),
        }
    }

    fn used_at(self) -> Option<Point<Pixels>> {
        match self {
            Self::Used(at) => Some(at),
            Self::Idle | Self::Seen(_) => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SectionKey {
    Rail(SharedString),
    Page { place: usize, title: SharedString },
}

impl SectionKey {
    #[cfg(test)]
    fn title(&self) -> &SharedString {
        match self {
            Self::Rail(title) | Self::Page { title, .. } => title,
        }
    }
}

struct Section {
    key: SectionKey,
    header: Bounds<Pixels>,
    mask: Bounds<Pixels>,
}

impl Section {
    fn reaches(&self, at: Point<Pixels>) -> bool {
        let side = px(qol_theme::SPACE_PAD);
        self.mask.contains(&at)
            && at.y >= self.header.top()
            && at.x >= self.header.left() - side
            && at.x < self.header.right() + side
    }
}

#[derive(Default)]
struct SectionPointer {
    pointer: Pointer,
    entered: usize,
    sections: Vec<Section>,
    pointed: Option<SectionKey>,
    #[cfg(test)]
    lit: Vec<SharedString>,
}

impl Global for SectionPointer {}

impl SectionPointer {
    fn under_pointer(&self) -> Option<SectionKey> {
        let at = self.pointer.used_at()?;
        self.sections
            .iter()
            .filter(|section| section.reaches(at))
            .max_by_key(|section| section.header.top())
            .map(|section| section.key.clone())
    }

    fn settle(&mut self) -> bool {
        let pointed = self.under_pointer();
        let changed = self.pointed != pointed;
        self.pointed = pointed;
        changed
    }

    fn point(&mut self, pointer: Pointer) -> bool {
        self.pointer = pointer;
        self.settle()
    }
}

pub(super) fn begin_frame(cx: &mut App) {
    let state = cx.default_global::<SectionPointer>();
    state.entered = 0;
    state.sections.clear();
    #[cfg(test)]
    state.lit.clear();
}

pub(super) fn enter(title: &SharedString, cx: &mut App) -> SectionKey {
    let state = cx.default_global::<SectionPointer>();
    let place = state.entered;
    state.entered += 1;
    SectionKey::Page {
        place,
        title: title.clone(),
    }
}

pub(super) fn lit(key: &SectionKey, holds_selection: bool, cx: &mut App) -> bool {
    let state = cx.default_global::<SectionPointer>();
    let lit = match &state.pointed {
        Some(pointed) => pointed == key,
        None => holds_selection,
    };
    #[cfg(test)]
    if lit {
        state.lit.push(key.title().clone());
    }
    lit
}

#[cfg(test)]
pub(super) fn lit_sections(cx: &mut App) -> Vec<SharedString> {
    cx.default_global::<SectionPointer>().lit.clone()
}

pub(super) fn key_pressed(cx: &mut App) -> bool {
    cx.default_global::<SectionPointer>().point(Pointer::Idle)
}

pub(super) fn record(key: SectionKey) -> Canvas<()> {
    canvas(
        move |header, window, cx| {
            let ContentMask { bounds: mask } = window.content_mask();
            cx.default_global::<SectionPointer>()
                .sections
                .push(Section { key, header, mask });
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

pub(super) fn watch(view: EntityId) -> Canvas<()> {
    canvas(
        |_, _, _| (),
        move |_, _, window, cx| {
            if cx.default_global::<SectionPointer>().settle() {
                window.request_animation_frame();
            }
            on_pointer(window, view, |pointer, event: &MouseMoveEvent| {
                pointer.moved(event.position)
            });
            on_pointer(window, view, |_, event: &ScrollWheelEvent| {
                Pointer::Used(event.position)
            });
            on_pointer(window, view, |_, _: &MouseExitEvent| Pointer::Idle);
        },
    )
    .absolute()
    .inset_0()
}

fn on_pointer<E: gpui::MouseEvent>(
    window: &mut Window,
    view: EntityId,
    next: impl Fn(Pointer, &E) -> Pointer + 'static,
) {
    window.on_mouse_event(move |event: &E, phase, _, cx| {
        if phase != DispatchPhase::Capture {
            return;
        }
        let state = cx.default_global::<SectionPointer>();
        let pointer = next(state.pointer, event);
        if state.point(pointer) {
            cx.notify(view);
        }
    });
}
