use crate::text::TextStyled;
use crate::word::HintLabel;
use gpui::prelude::*;
use gpui::{div, px, rgb, rgba, ElementId, SharedString};
use qol_theme::TextStyle;

use crate::busy::Busy;
use crate::kit::kit;
use crate::kit::{Chip, Kit};
use crate::theme::Ground;

mod choice_value;
mod confirmation;
mod device_entry;
mod display_layout_tile;
mod feature;
mod feedback;
mod finder;
mod group_header;
mod hint_bar;
mod key_combination;
mod launch;
mod modifier_chip;
mod number_field;
mod placement_preview;
mod qr_code;
mod question;
mod row;
mod text_field;
mod tile;
mod toggle;

use choice_value::SettingsChevron;
pub use choice_value::{ChoiceArt, SettingsChoiceArt, SettingsWell};
pub use confirmation::{ConfirmationAnswer, SettingsConfirmation};
pub use device_entry::{
    settings_device_kind, settings_device_list, DeviceLight, SettingsDeviceEntry,
    DEVICE_KIND_HEIGHT, DEVICE_LIST_WIDTH,
};
pub use display_layout_tile::{
    display_layout_ghost, display_layout_stage, display_layout_tile, display_layout_tile_style,
    DisplayLayoutTile, DisplayLayoutTileStyle,
};
pub use feature::SettingsFeature;
pub use feedback::SettingsFeedback;
pub use finder::{
    settings_finder_empty, settings_finder_unmatched, settings_search_mark, settings_signal_bars,
    FinderPickEnd, SettingsFinderLead, SettingsFinderPick, FINDER_MARK_SMALL,
};
pub use group_header::SettingsGroupHeader;
pub use hint_bar::{hint_tone_color, HintTone, SettingsHint, SettingsHintBar};
pub use key_combination::SettingsKeyCombination;
pub use launch::{settings_launch_description, Launch};
pub use modifier_chip::SettingsModifierChip;
pub(super) use number_field::{number_field, NumberCue, NumberText, SliderFlavor, SLIDER_WIDTH};
pub use placement_preview::{
    placement_caption, placement_hold_progress, placement_toast, PlacementHold,
};
pub(super) use qr_code::{qr_block, qr_code_display, qr_heights, QrBlock};
pub use question::{QuestionKey, SettingsAnswer, SettingsQuestion};
pub use row::{settings_row_shade, SettingsRow};
pub use text_field::{SettingsFilterField, SettingsTextField};
pub use tile::{
    settings_tile_rows, tile_art, tile_arts, tile_grid_gap, tile_layout, ChooseKey, ChooseMoment,
    SettingsTick, SettingsTile, TileArt, TileLayout, TILE_HEIGHT,
};
pub use toggle::SettingsToggle;

pub const DIMMED_OPACITY: f32 = qol_theme::OPACITY_DISABLED;
const WELL_WIDTH: f32 = 44.0;
const WELL_HEIGHT: f32 = qol_theme::HEIGHT_INLINE;
const CHOICE_PICTURE_WIDTH: f32 = 56.0;
const CHOICE_PICTURE_HEIGHT: f32 = 35.0;
const CHOICE_CHEVRON_WIDTH: f32 = 8.0;
const CHOICE_CHEVRON_HEIGHT: f32 = 14.0;
const CHOICE_CHEVRON_REST_OPACITY: f32 = qol_theme::OPACITY_REST;
const CHOICE_CHEVRON_HOVER_STEP: f32 = qol_theme::SPACE_STACK;
const TEXT_FIELD_MIN_WIDTH: f32 = 220.0;
const FIELD_MAX_WIDTH: f32 = 320.0;
const TILE_SPINNER_SIZE: f32 = 44.0;

pub const SETTINGS_ROW_GROUP: &str = "settings-row";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowGround {
    Pane,
    Band,
}

impl RowGround {
    pub fn of(selected: bool, focused: bool) -> Self {
        if selected && focused {
            Self::Band
        } else {
            Self::Pane
        }
    }

    pub fn rest(self, kit: Kit) -> Ground {
        match self {
            Self::Pane => kit.grounds.pane,
            Self::Band => kit.grounds.band,
        }
    }
}

pub fn settings_selected_text(text: gpui::Div, kit: Kit) -> gpui::Div {
    let (bg, ink) = kit.grounds.selected_text(kit.grounds.pane);
    text.bg(rgb(bg)).text_color(rgb(ink))
}

const MASTHEAD_RULE_HEIGHT: f32 = 1.0;

fn masthead_rule() -> gpui::Div {
    div()
        .flex_none()
        .h(px(MASTHEAD_RULE_HEIGHT))
        .bg(rgba(kit().washes.hairline.packed()))
}

pub fn paint_settings_selection<E: Styled>(row: E, kit: Kit) -> E {
    row.relative()
        .w_auto()
        .ml(px(-qol_theme::SPACE_PAD))
        .mr(px(-(qol_theme::SPACE_PAD - qol_theme::SPACE_INSET)))
        .pl(px(qol_theme::SPACE_PAD + qol_theme::SPACE_INSET))
        .pr(px(qol_theme::SPACE_PAD))
        .rounded_none()
        .bg(rgb(kit.grounds.band.bg))
}

pub fn settings_row_pointable<E: InteractiveElement + Styled>(row: E, kit: Kit) -> E {
    kit.pressable(settings_row_lit(row, kit))
}

pub fn settings_row_lit<E: InteractiveElement + Styled>(row: E, kit: Kit) -> E {
    kit.lit(row.group(SETTINGS_ROW_GROUP))
}

pub fn settings_rail_item<E: InteractiveElement + Styled>(
    item: E,
    chosen: bool,
    focused: bool,
    kit: Kit,
) -> E {
    let item = kit.pointable(item);
    if !chosen {
        return item;
    }
    let fill = if focused {
        kit.grounds.band.bg
    } else {
        qol_theme::band_rest_fill(kit.palette)
    };
    item.bg(rgb(fill))
}

fn paint_settings_attention<E: Styled + ParentElement>(row: E, kit: Kit) -> E {
    row.bg(rgb(kit.grounds.attention.bg))
}

fn attention_dot(kit: Kit) -> gpui::Div {
    kit.status_dot(
        kit.grounds.attention.mark,
        kit.washes.halo_attention.packed(),
    )
}

pub fn one_line<E: Styled>(element: E) -> E {
    element.line_clamp(1).text_ellipsis()
}

pub fn settings_label(text: impl Into<SharedString>, kit: Kit) -> gpui::Div {
    div()
        .text(TextStyle::Name)
        .text_color(rgb(kit.grounds.pane.ink))
        .child(text.into())
}

fn finder_display_label(text: impl Into<SharedString>, row: RowGround, kit: Kit) -> gpui::Div {
    one_line(
        div()
            .text(TextStyle::Heading)
            .text_color(rgb(row.rest(kit).ink))
            .child(text.into()),
    )
}

pub fn settings_list_subheader(text: impl Into<SharedString>, kit: Kit) -> gpui::Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .h(px(qol_theme::LIST_ENTRY_HEIGHTS[0]))
        .pt(px(qol_theme::SPACE_CELL))
        .px(px(qol_theme::SPACE_INSET))
        .text(TextStyle::Colophon)
        .text_color(rgb(kit.grounds.pane.faint))
        .child(text.into())
}

pub fn settings_description(text: impl Into<SharedString>, row: RowGround, kit: Kit) -> gpui::Div {
    let ground = row.rest(kit);
    let ink = match row {
        RowGround::Pane => ground.faint,
        RowGround::Band => ground.soft,
    };
    div()
        .text(TextStyle::Detail)
        .child(text.into())
        .text_color(rgb(ink))
}

/// The header line of a block row (a list or an entry array drawn as a card):
/// its label, its value and, when enter opens the block, the open part last.
pub fn settings_block_header(
    height: f32,
    label: impl IntoElement,
    value: impl IntoElement,
    opens: bool,
    row: RowGround,
    kit: Kit,
) -> gpui::Div {
    div()
        .flex()
        .flex_none()
        .flex_row()
        .items_center()
        .h(px(height))
        .justify_between()
        .gap(px(qol_theme::SPACE_CELL))
        .child(label)
        .child(value)
        .when(opens, |header| header.child(SettingsChevron::new(row, kit)))
}

pub fn settings_value_group() -> gpui::Div {
    div()
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .justify_end()
        .gap(px(qol_theme::SPACE_INSET))
}

pub fn settings_mono_label(text: impl Into<SharedString>, row: RowGround, kit: Kit) -> gpui::Div {
    let ground = row.rest(kit);
    let ink = match row {
        RowGround::Pane => ground.soft,
        RowGround::Band => ground.ink,
    };
    div()
        .flex_1()
        .min_w_0()
        .text(TextStyle::Code)
        .child(text.into())
        .text_color(rgb(ink))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsValueTone {
    Normal,
    Muted,
    Attention,
    Danger,
    Success,
}

pub fn settings_value_text(
    text: impl Into<SharedString>,
    tone: SettingsValueTone,
    row: RowGround,
    kit: Kit,
) -> gpui::Div {
    let value = kit.value(text);
    let ground = row.rest(kit);
    match tone {
        SettingsValueTone::Normal => value.text_color(rgb(match row {
            RowGround::Pane => ground.soft,
            RowGround::Band => ground.ink,
        })),
        SettingsValueTone::Muted => value.text_color(rgb(match row {
            RowGround::Pane => ground.faint,
            RowGround::Band => ground.soft,
        })),
        SettingsValueTone::Attention => value.text_color(rgb(kit.palette.warning_ink)),
        SettingsValueTone::Danger => value.text_color(rgb(kit.palette.danger)),
        SettingsValueTone::Success => value.text_color(rgb(kit.palette.success)),
    }
}

const ACTION_MARK_SIZE: f32 = 14.0;

pub fn settings_action_word(
    id: impl Into<ElementId>,
    verb: impl Into<HintLabel>,
    busy: bool,
    row: RowGround,
    kit: Kit,
) -> gpui::Div {
    div()
        .flex()
        .flex_none()
        .flex_row()
        .items_center()
        .gap(px(qol_theme::SPACE_INSET))
        .when(busy, |end| {
            end.child(action_mark_frame().child(settings_action_spinner(id, kit).size(px(12.))))
        })
        .child(settings_tag(
            verb.into(),
            SettingsValueTone::Normal,
            row,
            kit,
        ))
}

fn action_mark_frame() -> gpui::Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(ACTION_MARK_SIZE))
}

pub fn rail_caption_height() -> f32 {
    qol_theme::HEIGHT_BAND
}

pub fn rail_caption(
    label: impl Into<SharedString>,
    detail: Option<SharedString>,
    focused: bool,
) -> gpui::Div {
    let kit = kit();
    let label: SharedString = label.into();
    let block = div()
        .flex_none()
        .relative()
        .flex()
        .items_center()
        .w_full()
        .h(px(rail_caption_height()))
        .mb(px(qol_theme::SPACE_INSET))
        .px(px(qol_theme::SPACE_CELL))
        .child(kit.heading_title(
            TextStyle::Masthead,
            SharedString::from(label.to_lowercase()),
            detail.map(|detail| SharedString::from(detail.to_lowercase())),
            focused,
        ));
    block.child(
        masthead_rule()
            .absolute()
            .bottom_0()
            .left(px(qol_theme::SPACE_CELL))
            .right(px(qol_theme::SPACE_CELL)),
    )
}

pub fn settings_page() -> gpui::Div {
    div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .px(px(qol_theme::SPACE_PAD))
        .pb(px(qol_theme::SPACE_PAD))
        .gap(px(qol_theme::SPACE_TIGHT))
}

pub const SETTINGS_LIST_GAP: f32 = qol_theme::SPACE_TIGHT;

pub fn settings_list() -> gpui::Div {
    div()
        .relative()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .gap(px(SETTINGS_LIST_GAP))
        .mr(px(-qol_theme::SPACE_PAD))
        .pr(px(qol_theme::SPACE_PAD))
}

pub fn settings_rows(opens_with_heading: bool) -> gpui::Div {
    div()
        .when(!opens_with_heading, |rows| {
            rows.pt(px(qol_theme::SPACE_PAD))
        })
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .gap(px(SETTINGS_LIST_GAP))
}

pub fn settings_label_group(
    label: impl Into<SharedString>,
    description: Option<SharedString>,
    row: RowGround,
    kit: Kit,
) -> gpui::Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(qol_theme::SPACE_STACK))
        .child(settings_label(label, kit))
        .children(description.map(|text| settings_description(text, row, kit)))
}

fn tag_ink(tone: SettingsValueTone, row: RowGround, kit: Kit) -> u32 {
    let ground = row.rest(kit);
    match (row, tone) {
        (RowGround::Band, SettingsValueTone::Muted) => ground.soft,
        (RowGround::Band, _) => ground.ink,
        (RowGround::Pane, SettingsValueTone::Normal) => ground.soft,
        (RowGround::Pane, SettingsValueTone::Muted) => ground.faint,
        (RowGround::Pane, SettingsValueTone::Attention) => kit.palette.warning_ink,
        (RowGround::Pane, SettingsValueTone::Danger) => kit.palette.danger,
        (RowGround::Pane, SettingsValueTone::Success) => kit.palette.success,
    }
}

pub fn settings_tag(
    text: impl Into<SharedString>,
    tone: SettingsValueTone,
    row: RowGround,
    kit: Kit,
) -> gpui::Div {
    let ground = row.rest(kit);
    let tag = one_line(
        kit.chip(Chip::Tag(text.into()), ground)
            .flex_shrink()
            .min_w_0()
            .overflow_hidden(),
    );
    tag.text_color(rgb(tag_ink(tone, row, kit)))
}

pub fn settings_tagged_label_group(
    label: impl Into<SharedString>,
    tags: impl IntoIterator<Item = gpui::Div>,
    description: Option<SharedString>,
    row: RowGround,
    kit: Kit,
) -> gpui::Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(qol_theme::SPACE_CELL))
        .child(settings_label_group(label, description, row, kit))
        .children(tags)
}

pub fn settings_destroy_label_group(
    label: impl Into<SharedString>,
    description: Option<SharedString>,
    row: RowGround,
    kit: Kit,
) -> gpui::Div {
    inked_label_group(label, description, kit.palette.danger, row, kit)
}

fn inked_label_group(
    label: impl Into<SharedString>,
    description: Option<SharedString>,
    ink: u32,
    row: RowGround,
    kit: Kit,
) -> gpui::Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(qol_theme::SPACE_STACK))
        .child(
            div()
                .text(TextStyle::Name)
                .text_color(rgb(ink))
                .child(label.into()),
        )
        .children(description.map(|text| settings_description(text, row, kit)))
}

pub fn settings_card<E: Styled + ParentElement>(card: E, selected: bool, kit: Kit) -> E {
    let card = card.rounded(px(qol_theme::RADIUS_CARD));
    if selected {
        kit.ringed(card, kit.grounds.pane, qol_theme::RADIUS_CARD)
    } else {
        card
    }
}

pub fn floating_card<E: Styled>(card: E, kit: Kit) -> E {
    kit.lifted(card)
}

pub fn rail_scrim_layer(kit: Kit) -> gpui::Div {
    div()
        .absolute()
        .inset_0()
        .bg(crate::kit::rail_scrim(kit.grounds.pane.bg))
}

pub fn settings_band_bar(height: f32, kit: Kit) -> gpui::Div {
    div()
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(qol_theme::SPACE_GUTTER))
        .h(px(height))
        .px(px(qol_theme::SPACE_GUTTER))
        .border_b(px(qol_theme::LINE))
        .border_color(rgba(kit.washes.hairline.packed()))
        .bg(rgb(kit.grounds.rail.bg))
}

pub fn settings_filter_overlay(kit: Kit) -> gpui::Div {
    div()
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .px(px(qol_theme::SPACE_PAD))
        .pt(px(qol_theme::SPACE_CELL))
        .pb(px(qol_theme::SPACE_INSET))
        .bg(rgb(kit.grounds.pane.bg))
}

pub fn settings_arrow(ink: u32) -> gpui::Div {
    div()
        .flex_none()
        .text(TextStyle::Detail)
        .text_color(rgb(ink))
        .child("\u{2192}")
}

pub fn settings_swatch(color: u32) -> gpui::Div {
    div()
        .flex_none()
        .size(px(qol_theme::SPACE_CELL))
        .rounded(px(qol_theme::RADIUS_TIGHT))
        .bg(rgb(color))
}

pub fn settings_swatch_tile(color: u32, lit: bool, kit: Kit) -> gpui::Div {
    div()
        .flex_none()
        .w(px(CHOICE_PICTURE_WIDTH))
        .h(px(CHOICE_PICTURE_HEIGHT))
        .rounded(px(qol_theme::RADIUS_TIGHT))
        .border_1()
        .border_color(gpui::rgba(kit.washes.hairline_strong.packed()))
        .bg(rgb(color))
        .when(!lit, |tile| tile.opacity(qol_theme::OPACITY_REST))
}

pub fn settings_accent_dot(accent: u32) -> gpui::Div {
    div()
        .flex_none()
        .size(px(qol_theme::SPACE_INSET))
        .rounded_full()
        .bg(rgb(accent))
}

pub fn settings_error_line(text: impl Into<SharedString>, kit: Kit) -> gpui::Div {
    div()
        .px(px(qol_theme::SPACE_INSET))
        .text(TextStyle::Detail)
        .text_color(rgb(kit.palette.danger))
        .child(text.into())
}

pub fn rail_item_label(label: impl Into<SharedString>, active: bool, kit: Kit) -> gpui::Div {
    let rail = kit.grounds.rail;
    div()
        .min_w_0()
        .text(TextStyle::Name)
        .text_color(rgb(if active { rail.ink } else { rail.soft }))
        .child(label.into())
}

pub fn settings_failure(text: impl Into<SharedString>, kit: Kit) -> gpui::Div {
    settings_message_frame(kit.palette.danger).child(kit.notice(
        crate::kit::NoticeTone::Invalid,
        text,
        None,
    ))
}

fn settings_message_frame(color: u32) -> gpui::Div {
    div()
        .flex_1()
        .flex()
        .items_center()
        .justify_center()
        .text(TextStyle::Value)
        .text_color(rgb(color))
}

/// Busy recipe for a query-backed value that has not answered yet.
pub fn settings_query_spinner(id: impl Into<ElementId>, row: RowGround, kit: Kit) -> Busy {
    let color = match row {
        RowGround::Pane => kit.grounds.pane.faint,
        RowGround::Band => kit.grounds.band.soft,
    };
    Busy::ring(id, rgb(color))
}

pub fn settings_tile_spinner(id: impl Into<ElementId>, kit: Kit) -> Busy {
    Busy::ring(id, rgb(kit.grounds.pane.faint)).size(px(TILE_SPINNER_SIZE))
}

/// Busy recipe for a pending action inside a settings surface.
pub fn settings_action_spinner(id: impl Into<ElementId>, kit: Kit) -> Busy {
    Busy::ring(id, rgb(kit.palette.success))
}

pub fn settings_connection_spinner(
    id: impl Into<ElementId>,
    level: qol_connection_health::Level,
    kit: Kit,
) -> Busy {
    Busy::ring(id, rgb(kit.connection_hue(level)))
}

/// Busy recipe sharing the settings_failure frame for in-progress work.
pub fn settings_busy_message(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    kit: Kit,
) -> gpui::Div {
    settings_message_frame(kit.grounds.pane.faint).child(Busy::new(
        id,
        text,
        rgb(kit.grounds.pane.faint),
    ))
}

#[cfg(test)]
mod tests {
    use gpui::prelude::*;
    use gpui::{div, px, size, Context, TestAppContext, Window};

    use super::{
        settings_list, settings_page, settings_rows, tag_ink, RowGround, SettingsGroupHeader,
        SettingsValueTone,
    };
    use crate::kit::{kit, Kit};
    use crate::scroll_list::SelectionScroll;
    use crate::theme::{ThemeMode, DARK_SYSTEM};

    struct Page {
        headed: bool,
        scroll: SelectionScroll,
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let heading = self
                .headed
                .then(|| SettingsGroupHeader::titled("first", kit()).into_any_element());
            let row = div()
                .debug_selector(|| "row".into())
                .flex_none()
                .h(px(qol_theme::HEIGHT_SETTING_ROW))
                .into_any_element();
            div()
                .size_full()
                .flex()
                .flex_col()
                .child(settings_page().child(self.scroll.scroller(
                    "page",
                    settings_list(),
                    settings_rows(self.headed),
                    heading.into_iter().chain([row]).collect(),
                    kit().grounds.pane,
                )))
        }
    }

    #[gpui::test]
    fn a_page_keeps_one_space_above_its_first_row_or_heading(cx: &mut TestAppContext) {
        for (headed, first) in [(false, "row"), (true, "section first")] {
            let (_, cx) = cx.add_window_view(|_, _| Page {
                headed,
                scroll: SelectionScroll::new(),
            });
            cx.simulate_resize(size(px(600.0), px(400.0)));
            cx.run_until_parked();
            let top = cx.debug_bounds(first).expect("the page is drawn").top();
            let space = if headed { 0.0 } else { qol_theme::SPACE_PAD };
            assert_eq!(top, px(space), "{first}");
        }
    }

    #[test]
    fn row_ground_is_band_only_with_selection_and_body_focus() {
        assert_eq!(RowGround::of(false, false), RowGround::Pane);
        assert_eq!(RowGround::of(false, true), RowGround::Pane);
        assert_eq!(RowGround::of(true, false), RowGround::Pane);
        assert_eq!(RowGround::of(true, true), RowGround::Band);
    }

    #[test]
    fn a_tag_on_the_band_never_takes_a_status_colour_and_a_muted_tag_is_quieter() {
        let kit = Kit::new(ThemeMode::Dark, DARK_SYSTEM.with_accent(0x8a93f7));
        let band = RowGround::Band.rest(kit);
        for tone in [
            SettingsValueTone::Normal,
            SettingsValueTone::Attention,
            SettingsValueTone::Danger,
            SettingsValueTone::Success,
        ] {
            assert_eq!(tag_ink(tone, RowGround::Band, kit), band.ink);
        }
        for row in [RowGround::Pane, RowGround::Band] {
            assert_ne!(
                tag_ink(SettingsValueTone::Muted, row, kit),
                tag_ink(SettingsValueTone::Normal, row, kit)
            );
        }
    }
}
