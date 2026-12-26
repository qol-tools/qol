use std::rc::Rc;
use std::time::Instant;

use gpui::prelude::FluentBuilder as _;
use gpui::*;

use super::super::card;
use super::super::shape::InputShape;
use super::super::{pile, RowId, SlabSnapshotRow, Tick, AGE_TICK};
use super::SlabPresenter;
use crate::popup_window::{EscapeGrab, InputEvent, PointerOnWindow};
use crate::surface::SurfaceDismisser;
use crate::text::TextStyled as _;

struct Shown {
    row: SlabSnapshotRow,
    pose: pile::Pose,
    index: usize,
    leaving: bool,
    full_text: Option<f32>,
}

struct Glide {
    start: Instant,
    from: Vec<Shown>,
    strip: Option<(pile::Pose, usize)>,
}

pub(super) struct SlabToastView {
    host: SlabPresenter,
    card: card::Host,
    dismisser: SurfaceDismisser,
    inside: bool,
    hovered: Option<RowId>,
    lit: bool,
    grow: pile::Tween,
    open: pile::Tween,
    focus: Vec<(RowId, pile::Tween)>,
    shape: InputShape,
    touch: [f32; 4],
    shown: Vec<Shown>,
    strip_shown: Option<(pile::Pose, usize)>,
    glide: Option<Glide>,
    closing: bool,
    scroll: pile::Tween,
    scroll_max: f32,
    arriving: bool,
    arrival: Option<Instant>,
    escape: Option<EscapeGrab>,
    escape_armed: bool,
    age: Tick,
    gravity: pile::Gravity,
}

impl SlabToastView {
    pub(super) fn new(
        host: SlabPresenter,
        dismisser: SurfaceDismisser,
        scroll: f32,
        arriving: bool,
        gravity: pile::Gravity,
    ) -> Self {
        let open = if host.state.borrow().expanded {
            1.0
        } else {
            0.0
        };
        Self {
            card: Rc::new(host.clone()),
            host,
            dismisser,
            inside: false,
            hovered: None,
            lit: false,
            grow: pile::Tween::at(0.0),
            open: pile::Tween::at(open),
            focus: Vec::new(),
            shape: InputShape::default(),
            touch: [0.0; 4],
            shown: Vec::new(),
            strip_shown: None,
            glide: None,
            closing: false,
            scroll: pile::Tween::at(scroll),
            scroll_max: 0.0,
            arriving,
            arrival: None,
            escape: None,
            escape_armed: false,
            age: Tick::default(),
            gravity,
        }
    }

    pub(super) fn moving_away(&mut self) -> f32 {
        self.escape = None;
        self.scroll.target()
    }

    fn enter(&mut self, cx: &mut Context<Self>) {
        if self.inside {
            return;
        }
        self.inside = true;
        self.host.set_hovering(true);
        self.ensure_polling(cx);
        cx.notify();
    }

    fn touches(&self, position: Point<Pixels>) -> bool {
        pile::contains(self.touch, f32::from(position.x), f32::from(position.y))
    }

    fn sweep(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if self.touches(position) {
            self.point(None, false, cx);
        } else {
            self.leave(cx);
        }
    }

    fn point(&mut self, hovered: Option<RowId>, lit: bool, cx: &mut Context<Self>) {
        if self.hovered != hovered || self.lit != lit {
            self.hovered = hovered;
            self.lit = lit;
            cx.notify();
        }
        self.enter(cx);
    }

    fn scroll_by(&mut self, event: &ScrollWheelEvent, cx: &mut Context<Self>) {
        let delta = f32::from(event.delta.pixel_delta(px(pile::CARD_HEIGHT / 2.0)).y);
        let delta = if self.gravity.hangs() { -delta } else { delta };
        self.scroll_step(delta, cx);
    }

    fn scroll_step(&mut self, delta: f32, cx: &mut Context<Self>) {
        let target = (self.scroll.target() + delta).clamp(0.0, self.scroll_max);
        if target != self.scroll.target() {
            self.scroll.toward(target, Instant::now());
            cx.notify();
        }
    }

    fn leave(&mut self, cx: &mut Context<Self>) {
        if !self.inside {
            return;
        }
        self.inside = false;
        self.hovered = None;
        self.lit = false;
        self.host.set_hovering(false);
        self.host.restart_timers(cx);
        cx.notify();
    }

    fn ensure_polling(&mut self, cx: &mut Context<Self>) {
        let title = self.dismisser.current_title();
        self.shape.sense(
            title,
            |view: &mut Self| &mut view.shape,
            |view: &Self| view.dismisser.current_title(),
            |view, event, cx| match event {
                Some(InputEvent::Escape) => view.fold(cx),
                Some(InputEvent::Pointer(pointer)) => view.on_pointer(Some(pointer), cx),
                None => view.on_pointer(None, cx),
            },
            cx,
        );
    }

    fn fold(&mut self, cx: &mut Context<Self>) {
        if !self.host.state.borrow().expanded {
            return;
        }
        let host = self.host.clone();
        cx.defer(move |cx| host.set_expanded(false, cx));
    }

    fn on_pointer(&mut self, pointer: Option<PointerOnWindow>, cx: &mut Context<Self>) {
        let Some(pointer) = pointer else {
            self.shape.rest();
            self.leave(cx);
            return;
        };
        if !pointer.inside {
            self.leave(cx);
        }
        let expanded = self.host.state.borrow().expanded;
        if !self.inside && !expanded {
            self.shape.rest();
            return;
        }
        let escaped = self.escape.as_ref().is_some_and(EscapeGrab::take_pressed);
        if escaped || (pointer.pressed && !pointer.inside) {
            self.fold(cx);
        }
    }

    fn reach_input(&mut self, reach: [f32; 4], cx: &mut Context<Self>) {
        let title = self.dismisser.current_title();
        self.shape
            .reach(title, |view: &mut Self| &mut view.shape, reach, cx);
    }

    fn settle_focus(&mut self, rows: &[&SlabSnapshotRow], open: bool, now: Instant) {
        self.focus
            .retain(|(id, _)| rows.iter().any(|row| row.id == *id));
        for row in rows {
            let target = if open && self.hovered == Some(row.id) {
                1.0
            } else {
                0.0
            };
            match self.focus.iter_mut().find(|(id, _)| *id == row.id) {
                Some((_, tween)) => tween.toward(target, now),
                None => {
                    let mut tween = pile::Tween::at(0.0);
                    tween.toward(target, now);
                    self.focus.push((row.id, tween));
                }
            }
        }
    }

    fn focus_of(&self, id: RowId) -> Option<&pile::Tween> {
        self.focus
            .iter()
            .find(|(row, _)| *row == id)
            .map(|(_, tween)| tween)
    }
}

impl Render for SlabToastView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let kit = crate::kit::kit();
        let now = Instant::now();
        let (snapshot, expanded) = self.host.slab_snapshot();
        let rows: Vec<&SlabSnapshotRow> = snapshot.iter().rev().collect();
        let count = rows.len();
        let open = expanded && count >= 2;

        self.grow.toward(if self.inside { 1.0 } else { 0.0 }, now);
        self.open.toward(if open { 1.0 } else { 0.0 }, now);
        self.settle_focus(&rows, open, now);
        let focus_now: Vec<f32> = rows
            .iter()
            .map(|row| self.focus_of(row.id).map_or(0.0, |tween| tween.value(now)))
            .collect();
        let focus_end: Vec<f32> = rows
            .iter()
            .map(|row| self.focus_of(row.id).map_or(0.0, pile::Tween::target))
            .collect();
        let reveal_now = pile::reveals(
            count,
            self.grow.value(now),
            self.open.value(now),
            &focus_now,
        );
        let reveal_end = pile::reveals(count, self.grow.target(), self.open.target(), &focus_end);
        let revealed = |index: usize| reveal_now[index] > 0.0 || reveal_end[index] > 0.0;
        let measures: Vec<card::Measure> = rows
            .iter()
            .enumerate()
            .map(|(index, row)| card::measure(&row.toast, window, revealed(index)))
            .collect();
        let rest: Vec<f32> = measures.iter().map(|measure| measure.height).collect();
        let extras: Vec<f32> = measures.iter().map(|measure| measure.extra).collect();
        let full_text: Vec<Option<f32>> = measures
            .iter()
            .enumerate()
            .map(|(index, measure)| {
                (measure.extra > 0.0 && revealed(index)).then_some(measure.slack)
            })
            .collect();
        let heights = pile::grown_heights(&rest, &extras, &reveal_now);
        let settled_heights = pile::grown_heights(&rest, &extras, &reveal_end);
        let shown = window.bounds().size;
        let width = f32::from(shown.width);
        let height = f32::from(shown.height);
        let gravity = self.gravity;
        let hangs = gravity.hangs();
        let room = gravity.room(height);
        self.scroll_max = if open {
            pile::overflow(&settled_heights, room)
        } else {
            0.0
        };
        let escapable = open && self.inside;
        if escapable != self.escape_armed {
            self.escape_armed = escapable;
            self.escape = escapable.then(crate::popup_window::grab_escape).flatten();
            if escapable && self.escape.is_none() && !self.shape.listening() {
                log::warn!("[toast] Escape cannot fold the open stack: the key grab failed");
            }
        }
        if open {
            self.ensure_polling(cx);
            if self.scroll.target() > self.scroll_max {
                self.scroll.toward(self.scroll_max, now);
            }
        } else if self.open.value(now) <= 0.0 {
            self.scroll = pile::Tween::at(0.0);
        }
        let scroll = self.scroll.value(now);
        let current = pile::layout(
            &heights,
            self.grow.value(now),
            self.open.value(now),
            &focus_now,
            scroll,
        );
        let settled = pile::layout(
            &settled_heights,
            self.grow.target(),
            self.open.target(),
            &focus_end,
            self.scroll.target(),
        );
        let departed = self
            .shown
            .iter()
            .any(|seen| !seen.leaving && rows.iter().all(|row| row.id != seen.row.id));
        if departed {
            self.glide = Some(Glide {
                start: now,
                from: std::mem::take(&mut self.shown),
                strip: self.strip_shown.take(),
            });
        }
        let glide_t = self.glide.as_ref().map_or(1.0, |glide| {
            crate::motion::progress(pile::GLIDE, now.saturating_duration_since(glide.start))
        });
        if self
            .glide
            .as_ref()
            .is_some_and(|glide| now.saturating_duration_since(glide.start) >= pile::GLIDE.duration)
        {
            self.glide = None;
        }
        let poses: Vec<pile::Pose> = (0..count)
            .map(|index| {
                let target = pile::Pose::of(current.cards[index], current.width, current.height);
                self.glide
                    .as_ref()
                    .and_then(|glide| glide.from.iter().find(|seen| seen.row.id == rows[index].id))
                    .map_or(target, |seen| seen.pose.toward(target, glide_t))
            })
            .collect();
        let ghosts: Vec<Shown> = self.glide.as_ref().map_or(Vec::new(), |glide| {
            glide
                .from
                .iter()
                .filter(|seen| rows.iter().all(|row| row.id != seen.row.id))
                .map(|seen| Shown {
                    row: seen.row.clone(),
                    pose: seen.pose.leaving(glide_t),
                    index: seen.index,
                    leaving: true,
                    full_text: seen.full_text,
                })
                .collect()
        });
        let strip_ghost = self
            .glide
            .as_ref()
            .and_then(|glide| glide.strip)
            .filter(|_| current.strip.is_none())
            .map(|(pose, shown_count)| (pose.leaving(glide_t), shown_count));
        let cards: Vec<pile::CardFrame> = poses
            .iter()
            .map(|pose| pose.card(current.width, current.height))
            .collect();
        if std::mem::take(&mut self.arriving) {
            self.arrival = Some(now);
        }
        let arrival = self.arrival.map_or(1.0, |start| {
            crate::motion::progress(
                qol_theme::Motion::TRAVEL,
                now.saturating_duration_since(start),
            )
        });
        let moving = self.grow.moving(now)
            || self.open.moving(now)
            || arrival < 1.0
            || self.focus.iter().any(|(_, tween)| tween.moving(now))
            || self.scroll.moving(now)
            || self.glide.is_some();

        let (reach_width, reach_height) = if moving {
            (
                settled.width.max(self.touch[2]),
                settled.height.max(self.touch[3]),
            )
        } else {
            (settled.width, settled.height)
        };
        let reach_height = reach_height.min(room);
        self.touch = [
            gravity.left(width, reach_width),
            gravity.pile_top(height, reach_height),
            reach_width,
            reach_height,
        ];
        self.reach_input(self.touch, cx);
        if moving {
            window.request_animation_frame();
        }
        let dx = gravity.left(width, current.width);
        let top_of = |at: pile::Frame| gravity.top(height, current.height, at);
        let clipped = self.scroll_max > 0.0 || scroll > 0.0;
        let strip_room = if clipped {
            current.strip.map_or(0.0, |strip| strip.frame.height)
        } else {
            0.0
        };
        let (deck_top, deck_height) = if !clipped {
            (0.0, height)
        } else if hangs {
            let top = gravity.base(height) + strip_room;
            (top, (height - top).max(0.0))
        } else {
            (0.0, (gravity.base(height) - strip_room).max(0.0))
        };
        let placed_from = |element: Stateful<Div>, at: pile::Frame, origin: f32| {
            element
                .absolute()
                .left(px(at.left + dx))
                .top(px(top_of(at) - origin))
                .w(px(at.width))
                .h(px(at.height))
        };
        let place = |element: Stateful<Div>, at: pile::Frame| placed_from(element, at, deck_top);
        let place_on_window =
            |element: Stateful<Div>, at: pile::Frame| placed_from(element, at, 0.0);

        let folded = 1.0 - self.open.value(now);
        let timer_shown = |row: &SlabSnapshotRow, index: usize, content: f32| {
            if index == 0 && row.toast.effective_timeout().is_some() {
                content * folded
            } else {
                0.0
            }
        };
        let mut counting = false;
        let left_of = |row: &SlabSnapshotRow, view: &Self, counting: &mut bool| {
            let left = card::counting(row, view.inside || open, now);
            *counting |= left.is_some();
            left.unwrap_or(1.0)
        };
        let (older, newer) = if clipped {
            (self.scroll_max - scroll, scroll)
        } else {
            (0.0, 0.0)
        };
        let (above, below) = if hangs {
            (newer, older)
        } else {
            (older, newer)
        };
        let edge_fade = |at: pile::Frame| {
            pile::edge_fade(
                top_of(at) - deck_top + at.height / 2.0,
                deck_height,
                above,
                below,
            )
        };
        let ghost_view = |ghost: &Shown, view: &Self| -> AnyElement {
            let frame = ghost.pose.card(current.width, current.height);
            let row = &ghost.row;
            place(div().id(("toast-leaving", row.id.0)), frame.frame)
                .opacity(frame.opacity * edge_fade(frame.frame))
                .child(card::ruled(
                    kit.window()
                        .bg(rgb(card::row_ground(row, kit)))
                        .child(card::content(
                            row,
                            card::CardParts {
                                scale: frame.scale,
                                content: frame.content,
                                interactive: false,
                                age: card::age_label(now.saturating_duration_since(row.created)),
                                full_text: ghost.full_text,
                            },
                            kit,
                            None,
                        )),
                    left_of(row, view, &mut false),
                    timer_shown(row, ghost.index, frame.content),
                    frame.scale,
                    card::row_tone(row, kit).mark,
                ))
                .into_any_element()
        };
        let card_view = |index: usize, view: &Self, counting: &mut bool| -> AnyElement {
            let row = rows[index];
            let frame = cards[index];
            let left = left_of(row, view, counting);
            let id = row.id;
            let interactive = index == 0 || open;
            let ground = if index > 0 && view.lit && !open {
                card::row_lift(row, kit)
            } else {
                rgb(card::row_ground(row, kit))
            };
            let mut window = kit.window().bg(ground);
            if interactive && (row.toast.activation.is_some() || row.toast.preview_action.is_some())
            {
                window = kit.pointable(window, card::row_lift(row, kit));
            }
            let mut element = place(div().id(card::card_id(id)), frame.frame)
                .opacity(frame.opacity * edge_fade(frame.frame))
                .occlude()
                .on_mouse_move(cx.listener(move |view, _: &MouseMoveEvent, _, cx| {
                    view.point(Some(id), index > 0 && !open, cx)
                }))
                .on_scroll_wheel(
                    cx.listener(|view, event: &ScrollWheelEvent, _, cx| view.scroll_by(event, cx)),
                );
            if index > 0 && !open {
                let opener = view.host.clone();
                element = element
                    .cursor_pointer()
                    .on_click(move |_, _, cx| opener.set_expanded(true, cx));
            }
            element
                .child(card::ruled(
                    window.child(card::content(
                        row,
                        card::CardParts {
                            scale: frame.scale,
                            content: frame.content,
                            interactive,
                            age: card::age_label(now.saturating_duration_since(row.created)),
                            full_text: full_text[index],
                        },
                        kit,
                        Some(view.card.clone()),
                    )),
                    left,
                    timer_shown(row, index, frame.content),
                    frame.scale,
                    card::row_tone(row, kit).mark,
                ))
                .into_any_element()
        };
        let strip_of = |shown_count: usize, scale: f32, view: &Self| {
            let host = view.host.clone();
            kit.window()
                .shadow(Vec::new())
                .child(card::strip(shown_count, scale, kit, move |cx| {
                    host.clear_all(cx)
                }))
        };

        let mut layers: Vec<AnyElement> = Vec::new();
        if open {
            let host = self.host.clone();
            layers.push(
                div()
                    .id("toast-fold")
                    .absolute()
                    .size_full()
                    .on_click(move |_, _, cx| host.set_expanded(false, cx))
                    .into_any_element(),
            );
        }
        let mut deck: Vec<AnyElement> = Vec::new();
        let mut strips: Vec<AnyElement> = Vec::new();
        let mut behind: Vec<&Shown> = ghosts.iter().filter(|ghost| ghost.index > 0).collect();
        behind.sort_by_key(|ghost| std::cmp::Reverse(ghost.index));
        for ghost in behind {
            deck.push(ghost_view(ghost, self));
        }
        let focused = rows
            .iter()
            .position(|row| open && self.hovered == Some(row.id));
        for index in (1..count).rev() {
            if focused != Some(index) && cards[index].opacity > 0.01 {
                deck.push(card_view(index, self, &mut counting));
            }
        }
        if let Some((pose, shown_count)) = strip_ghost {
            let strip = pose.card(current.width, current.height);
            strips.push(
                place_on_window(div().id("toast-strip-leaving"), strip.frame)
                    .opacity(strip.opacity)
                    .child(strip_of(shown_count, strip.scale, self))
                    .into_any_element(),
            );
        }
        if let Some(strip) = current.strip {
            let newest = rows[0].id;
            strips.push(
                place_on_window(div().id("toast-strip"), strip.frame)
                    .occlude()
                    .on_mouse_move(cx.listener(move |view, _: &MouseMoveEvent, _, cx| {
                        view.point(Some(newest), false, cx)
                    }))
                    .on_scroll_wheel(cx.listener(|view, event: &ScrollWheelEvent, _, cx| {
                        view.scroll_by(event, cx)
                    }))
                    .child(strip_of(count, strip.scale, self))
                    .into_any_element(),
            );
        }
        if !clipped {
            deck.append(&mut strips);
        }
        if count > 0 {
            deck.push(card_view(0, self, &mut counting));
        }
        if let Some(index) = focused.filter(|index| *index > 0) {
            deck.push(card_view(index, self, &mut counting));
        }
        for ghost in ghosts.iter().filter(|ghost| ghost.index == 0) {
            deck.push(ghost_view(ghost, self));
        }
        layers.push(
            div()
                .absolute()
                .top(px(deck_top))
                .left_0()
                .w_full()
                .h(px(deck_height))
                .overflow_hidden()
                .children(deck)
                .when(clipped, |deck| {
                    let ground = kit.grounds.pane;
                    let veil = qol_theme::translucent(ground.bg, qol_theme::Alpha::Strong);
                    let bar = |edge: crate::scrollbar::OverflowEdge,
                               id: &'static str,
                               hidden: f32,
                               step: f32| {
                        let up = matches!(edge, crate::scrollbar::OverflowEdge::Top);
                        let count = (hidden / pile::LIST_STEP).ceil();
                        let words = if up == hangs { "newer" } else { "older" };
                        let step = if hangs { -step } else { step };
                        div()
                            .id(id)
                            .absolute()
                            .left_0()
                            .w_full()
                            .h(px(qol_theme::HEIGHT_HINT_BAR))
                            .when(up, |bar| bar.top_0())
                            .when(!up, |bar| bar.bottom_0())
                            .occlude()
                            .cursor_pointer()
                            .bg(crate::scrollbar::overflow_fade(
                                edge,
                                veil,
                                qol_theme::clear(ground.bg),
                            ))
                            .on_click(cx.listener(move |view, _, _, cx| view.scroll_step(step, cx)))
                            .child(
                                kit.pointable(
                                    div()
                                        .size_full()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .gap(px(qol_theme::SPACE_SNUG)),
                                    rgba(qol_theme::translucent(
                                        kit.palette.accent,
                                        qol_theme::Alpha::Halo,
                                    )),
                                )
                                .text(qol_theme::TextStyle::Detail)
                                .text_color(rgb(kit.palette.accent))
                                .child(crate::scrollbar::chevron(edge, kit.palette.accent))
                                .child(SharedString::from(format!("{count} {words}"))),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .left_0()
                                    .w_full()
                                    .h(px(crate::scrollbar::OVERFLOW_CHEVRON_STROKE))
                                    .bg(rgb(kit.palette.accent))
                                    .when(up, |line| line.top_0())
                                    .when(!up, |line| line.bottom_0()),
                            )
                    };
                    deck.child(
                        div()
                            .absolute()
                            .top_0()
                            .left(px(dx + current.width - pile::CARD_WIDTH))
                            .w(px(pile::CARD_WIDTH))
                            .h_full()
                            .when(above >= 1.0, |cue| {
                                cue.child(bar(
                                    crate::scrollbar::OverflowEdge::Top,
                                    "toast-scroll-up",
                                    above,
                                    pile::LIST_STEP,
                                ))
                            })
                            .when(below >= 1.0, |cue| {
                                cue.child(bar(
                                    crate::scrollbar::OverflowEdge::Bottom,
                                    "toast-scroll-down",
                                    below,
                                    -pile::LIST_STEP,
                                ))
                            }),
                    )
                })
                .into_any_element(),
        );
        layers.append(&mut strips);
        if let Some(band) = current.band.filter(|_| current.words > 0.01) {
            let host = self.host.clone();
            layers.push(
                place_on_window(div().id("toast-show-all"), band)
                    .when(hangs, |band| band.flex().flex_col().justify_end())
                    .occlude()
                    .cursor_pointer()
                    .on_mouse_move(
                        cx.listener(|view, _: &MouseMoveEvent, _, cx| view.point(None, true, cx)),
                    )
                    .on_click(move |_, _, cx| host.set_expanded(true, cx))
                    .child(card::show_all(current.words, hangs, kit))
                    .into_any_element(),
            );
        }

        if counting {
            window.request_animation_frame();
        }
        if count > 0 {
            self.age.after(AGE_TICK, cx);
        }
        let gliding = self.glide.is_some();
        self.strip_shown = current
            .strip
            .map(|strip| (pile::Pose::of(strip, current.width, current.height), count))
            .or(strip_ghost.filter(|_| gliding));
        self.shown = rows
            .iter()
            .zip(poses)
            .enumerate()
            .map(|(index, (row, pose))| Shown {
                row: (*row).clone(),
                pose,
                index,
                leaving: false,
                full_text: full_text[index],
            })
            .chain(ghosts.into_iter().filter(|_| gliding))
            .collect();
        if count > 0 {
            self.closing = false;
        } else if !gliding && !self.closing {
            self.closing = true;
            let host = self.host.clone();
            cx.defer(move |cx| host.close_if_empty(cx));
        }

        div()
            .id("toast-pile")
            .size_full()
            .relative()
            .top(px((1.0 - arrival)
                * qol_theme::SPACE_INSET
                * if hangs { -1.0 } else { 1.0 }))
            .opacity(arrival)
            .on_mouse_move(
                cx.listener(|view, event: &MouseMoveEvent, _, cx| view.sweep(event.position, cx)),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|view, event: &MouseDownEvent, _, cx| {
                    if !view.touches(event.position) {
                        view.fold(cx);
                    }
                }),
            )
            .on_scroll_wheel(
                cx.listener(|view, event: &ScrollWheelEvent, _, cx| view.scroll_by(event, cx)),
            )
            .on_hover(cx.listener(|view, hovered: &bool, _, cx| {
                if *hovered {
                    view.enter(cx);
                } else {
                    view.leave(cx);
                }
            }))
            .children(layers)
    }
}
