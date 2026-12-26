use std::time::SystemTime;

use gpui::prelude::FluentBuilder;
use gpui::{
    div, px, rgb, rgba, uniform_list, AnyElement, Context, InteractiveElement, IntoElement,
    ParentElement, StatefulInteractiveElement, Styled,
};
use qol_gpui::kit::{kit, Chip, Kit};
use qol_gpui::text::TextStyled;
use qol_gpui::theme::{
    lift, TextStyle, HEIGHT_CONTROL, HEIGHT_INLINE, LINE, SPACE_CELL, SPACE_GUTTER, SPACE_INSET,
    SPACE_PAD, SPACE_TIGHT,
};
use qol_gpui::Key;

use super::choices::{choices, newer_here, newer_incoming, say, stamp_label};
use super::pictogram::{named_pictogram, PictogramSize};
use super::{ExplorerView, BAND};
use crate::ops::{Clash, Room, Survey};

const STAMP_WIDTH: f32 = 150.0;

pub(super) fn render(
    view: &ExplorerView,
    survey: &Survey,
    cx: &mut Context<ExplorerView>,
) -> AnyElement {
    let kit = kit();
    let pane = kit.grounds.pane;
    let blocked = matches!(survey.room, Room::Short { .. });
    let clashes = survey.clashes.len();
    let newer = survey
        .clashes
        .iter()
        .filter(|clash| !clash.merges() && clash.applies(&survey.clashes) && newer_here(clash))
        .count();
    let from = survey
        .transfer
        .sources
        .first()
        .and_then(|source| source.parent())
        .and_then(|parent| parent.file_name())
        .map_or_else(String::new, crate::listing::display_name);
    let undo = view.browser.undo_asking();
    let lines = if undo {
        view.browser
            .undo_lines()
            .map(<[String]>::to_vec)
            .unwrap_or_default()
    } else {
        say(view, survey)
    };
    let apply = if clashes > 0 {
        "Apply choices"
    } else {
        "Continue"
    };
    div()
        .absolute()
        .top(px(BAND))
        .left_0()
        .right_0()
        .bottom_0()
        .occlude()
        .flex()
        .flex_col()
        .bg(rgb(pane.bg))
        .child(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(SPACE_TIGHT))
                .px(px(SPACE_GUTTER))
                .py(px(SPACE_PAD))
                .children(lines.into_iter().map(|line| {
                    div()
                        .text(TextStyle::Name)
                        .text_color(rgb(pane.ink))
                        .child(line)
                })),
        )
        .when(clashes > 0, |sheet| {
            sheet
                .child(columns(kit, &from))
                .child(table(view, survey, kit, undo, cx))
                .when(newer > 0 && !undo, |sheet| sheet.child(hint(kit, newer)))
        })
        .when(clashes == 0, |sheet| sheet.child(div().flex_1()))
        .child(buttons(
            kit,
            apply,
            blocked,
            ExplorerView::cancel_clash,
            ExplorerView::apply_clash,
            cx,
        ))
        .into_any_element()
}

fn label(text: String, kit: Kit) -> gpui::Div {
    div()
        .text(TextStyle::Label)
        .text_color(rgb(kit.grounds.pane.faint))
        .child(text)
}

fn columns(kit: Kit, from: &str) -> AnyElement {
    div()
        .flex_none()
        .h(px(HEIGHT_INLINE))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(SPACE_CELL))
        .px(px(SPACE_GUTTER))
        .border_b(px(LINE))
        .border_color(rgba(kit.washes.hairline.packed()))
        .child(label("File".to_string(), kit).flex_1().min_w_0())
        .child(
            label("Here".to_string(), kit)
                .flex_none()
                .w(px(STAMP_WIDTH)),
        )
        .child(
            label(format!("From {from}"), kit)
                .flex_none()
                .w(px(STAMP_WIDTH))
                .overflow_hidden(),
        )
        .child(div().flex_none().w(px(segment_width())))
        .into_any_element()
}

fn segment_width() -> f32 {
    260.0
}

fn table(
    view: &ExplorerView,
    survey: &Survey,
    kit: Kit,
    undo: bool,
    cx: &mut Context<ExplorerView>,
) -> AnyElement {
    let clashes = survey.clashes.clone();
    let selected = view.clash_row;
    let count = clashes.len();
    div()
        .flex_1()
        .min_h_0()
        .child(
            uniform_list(
                "explorer-clashes",
                count,
                cx.processor(move |_, rows: std::ops::Range<usize>, _window, cx| {
                    let now = SystemTime::now();
                    rows.filter_map(|row| {
                        let clash = clashes.get(row)?;
                        let applies = clash.applies(&clashes);
                        let slot = Slot {
                            row,
                            selected: row == selected,
                            applies,
                            undo,
                        };
                        Some(clash_row(clash, slot, now, kit, cx))
                    })
                    .collect::<Vec<_>>()
                }),
            )
            .size_full()
            .track_scroll(view.clash_scroll.clone()),
        )
        .into_any_element()
}

#[derive(Clone, Copy)]
struct Slot {
    row: usize,
    selected: bool,
    applies: bool,
    undo: bool,
}

fn clash_row(
    clash: &Clash,
    slot: Slot,
    now: SystemTime,
    kit: Kit,
    cx: &mut Context<ExplorerView>,
) -> AnyElement {
    let Slot {
        row,
        selected,
        applies,
        undo,
    } = slot;
    let ground = kit.highlight_ground(selected);
    let name = clash
        .existing
        .file_name()
        .map_or_else(String::new, crate::listing::display_name);
    let choices = choices(clash, undo);
    let per_row = choices.len();
    let segments = choices
        .into_iter()
        .enumerate()
        .map(|(index, (choice, text))| {
            kit.segment(text, clash.choice == choice)
                .id(("explorer-clash-choice", row * per_row + index))
                .when(applies, |segment| {
                    segment
                        .cursor_pointer()
                        .on_click(cx.listener(move |view, _, _window, cx| {
                            view.choose_clash(row, choice, cx);
                        }))
                })
        });
    let element = div()
        .id(("explorer-clash", row))
        .w_full()
        .h(px(HEIGHT_CONTROL + SPACE_INSET))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(SPACE_CELL))
        .px(px(SPACE_GUTTER))
        .child(div().flex_none().w(px(16.0)).child(named_pictogram(
            &name,
            clash.here.folder,
            false,
            PictogramSize::Small,
            selected,
        )))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .text(TextStyle::ListName)
                .text_color(rgb(ground.ink))
                .child(name),
        )
        .child(stamp_cell(
            stamp_label(&clash.here, newer_here(clash), now),
            ground.soft,
        ))
        .child(stamp_cell(
            stamp_label(&clash.incoming, newer_incoming(clash), now),
            ground.soft,
        ))
        .child(
            kit.segmented_group()
                .w(px(segment_width()))
                .justify_end()
                .children(segments),
        )
        .on_click(cx.listener(move |view, _, _window, cx| {
            view.select_clash(row, cx);
        }))
        .when(!applies, |element| {
            element.opacity(qol_gpui::theme::OPACITY_DISABLED)
        });
    kit.highlight(element, selected).into_any_element()
}

fn stamp_cell(text: String, ink: u32) -> gpui::Div {
    div()
        .flex_none()
        .w(px(STAMP_WIDTH))
        .overflow_hidden()
        .whitespace_nowrap()
        .text(TextStyle::Detail)
        .text_color(rgb(ink))
        .child(text)
}

fn hint(kit: Kit, newer: usize) -> AnyElement {
    let pane = kit.grounds.pane;
    let key = |key: Key| kit.chip(Chip::Key(key), pane);
    div()
        .flex_none()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(SPACE_TIGHT))
        .px(px(SPACE_GUTTER))
        .py(px(SPACE_CELL))
        .text(TextStyle::Hint)
        .text_color(rgb(pane.faint))
        .child(format!(
            "The {newer} here {} newer, so {} kept unless you choose.",
            if newer == 1 { "is" } else { "are" },
            if newer == 1 { "it is" } else { "they are" },
        ))
        .child(key(Key::LEFT))
        .child("or")
        .child(key(Key::RIGHT))
        .child("chooses, and with")
        .child(kit.chip(Chip::KeyText("shift".into()), pane))
        .child("it chooses for every row.")
        .into_any_element()
}

type Press = fn(&mut ExplorerView, &mut Context<ExplorerView>);

pub(super) fn buttons(
    kit: Kit,
    apply: &'static str,
    blocked: bool,
    on_cancel: Press,
    on_apply: Press,
    cx: &mut Context<ExplorerView>,
) -> AnyElement {
    let cancel = kit
        .button_ghost("Cancel")
        .id("explorer-clash-cancel")
        .cursor_pointer()
        .on_click(cx.listener(move |view, _, _window, cx| on_cancel(view, cx)));
    let go = kit
        .button_inked(kit.grounds.pane)
        .id("explorer-clash-apply")
        .when(!blocked, |go| {
            kit.pointable(
                go,
                rgb(lift(kit.grounds.pane.mark, kit.grounds.pane.on_mark)),
            )
            .cursor_pointer()
            .on_click(cx.listener(move |view, _, _window, cx| on_apply(view, cx)))
        })
        .when(blocked, |go| go.opacity(qol_gpui::theme::OPACITY_DISABLED))
        .child(apply);
    div()
        .flex_none()
        .flex()
        .flex_row()
        .justify_end()
        .gap(px(SPACE_CELL))
        .px(px(SPACE_GUTTER))
        .pb(px(SPACE_PAD))
        .child(cancel)
        .child(go)
        .into_any_element()
}
