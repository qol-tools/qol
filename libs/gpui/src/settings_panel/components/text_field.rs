use crate::text::TextStyled;
use gpui::prelude::*;
use gpui::{div, px, rgb, rgba, AnyElement, App, RenderOnce, SharedString, Window};
use qol_theme::TextStyle;

use crate::key::Key;
use crate::kit::{Chip, Kit};
use crate::settings_panel::PANEL_FILTER_HEIGHT;
use crate::text_edit::{visible_char_count, TextField, TextFieldElement, CARET_WIDTH};

use super::{RowGround, FIELD_MAX_WIDTH, TEXT_FIELD_MIN_WIDTH};

fn editable_element(
    field: &TextField,
    visible: usize,
    advance: f32,
    row: RowGround,
    kit: Kit,
    hint: Option<SharedString>,
) -> AnyElement {
    let ground = row.rest(kit);
    let element = TextFieldElement::new(field, visible, advance).on(ground);
    let element = match hint {
        Some(hint) => element.placeholder(hint),
        None => element,
    };
    element.render().into_any_element()
}

#[derive(IntoElement)]
pub struct SettingsFilterField {
    filter: TextField,
    room: f32,
    open: bool,
    kit: Kit,
}

impl SettingsFilterField {
    pub fn new(filter: &str, room: f32, open: bool, kit: Kit) -> Self {
        Self {
            filter: TextField::with_text(filter),
            room,
            open,
            kit,
        }
    }
}

impl RenderOnce for SettingsFilterField {
    fn render(self, window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let SettingsFilterField {
            filter,
            room,
            open,
            kit,
        } = self;
        let pane = kit.grounds.pane;
        let advance = crate::text::shaped_width(
            window,
            "0",
            gpui::font(qol_theme::font_mono()),
            TextStyle::Code.spec().size,
        );
        let visible = visible_char_count(room - 2.0 * qol_theme::SPACE_PAD - CARET_WIDTH, advance);
        let text = TextFieldElement::new(&filter, visible, advance)
            .on(pane)
            .focused(open)
            .placeholder("Filter settings")
            .render();
        let (bg, edge) = if open {
            (rgb(pane.bg), rgb(pane.mark))
        } else {
            (
                rgba(kit.washes.fill_resting.packed()),
                rgba(kit.washes.hairline.packed()),
            )
        };
        kit.typable(div())
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(qol_theme::SPACE_INSET))
            .h(px(PANEL_FILTER_HEIGHT))
            .px(px(qol_theme::SPACE_PAD))
            .rounded(px(qol_theme::RADIUS_WELL))
            .bg(bg)
            .border(px(qol_theme::LINE))
            .border_color(edge)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text(TextStyle::Code)
                    .text_color(rgb(pane.ink))
                    .child(text),
            )
            .when(!open, |field| {
                field.child(kit.chip(Chip::Key(Key::symbol('/')), pane))
            })
    }
}

#[derive(IntoElement)]
pub struct SettingsTextField {
    text: SharedString,
    empty: bool,
    focused: bool,
    row: RowGround,
    kit: Kit,
    live: Option<TextField>,
    placeholder: Option<SharedString>,
    width: Option<f32>,
}

impl SettingsTextField {
    pub fn new(
        text: impl Into<SharedString>,
        empty: bool,
        focused: bool,
        row: RowGround,
        kit: Kit,
    ) -> Self {
        Self {
            text: text.into(),
            empty,
            focused,
            row,
            kit,
            live: None,
            placeholder: None,
            width: None,
        }
    }

    pub fn live(field: TextField, row: RowGround, kit: Kit) -> Self {
        Self {
            text: field.text().to_owned().into(),
            empty: field.is_empty(),
            focused: true,
            row,
            kit,
            live: Some(field),
            placeholder: None,
            width: None,
        }
    }

    pub fn placeholder(mut self, text: impl Into<SharedString>) -> Self {
        self.placeholder = Some(text.into());
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }
}

impl RenderOnce for SettingsTextField {
    fn render(self, window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let SettingsTextField {
            text,
            empty,
            focused,
            row,
            kit,
            live,
            placeholder,
            width,
        } = self;
        let (editable, width) = match live {
            Some(field) => {
                let mono = gpui::font(qol_theme::font_mono());
                let advance =
                    crate::text::shaped_width(window, "0", mono.clone(), qol_theme::TEXT_CAPTION);
                let content =
                    crate::text::shaped_width(window, field.text(), mono, qol_theme::TEXT_CAPTION);
                let width = (content + 2.0 * qol_theme::SPACE_CELL + 2.0)
                    .clamp(TEXT_FIELD_MIN_WIDTH, FIELD_MAX_WIDTH);
                let visible = crate::text_edit::visible_char_count(
                    width - 2.0 * qol_theme::SPACE_CELL - 4.0,
                    advance,
                );
                let hint = placeholder.clone().filter(|_| field.is_empty());
                let element = editable_element(&field, visible, advance, row, kit, hint);
                (Some(element), Some(width))
            }
            None => (None, width),
        };
        let ground = row.rest(kit);
        let band = row == RowGround::Band;
        let placeholder = placeholder.filter(|_| empty && !focused);
        let truncate_plain = editable.is_none() && placeholder.is_none();
        let content = match editable {
            Some(element) => div().w_full().truncate().child(element).into_any_element(),
            None => {
                placeholder.map_or_else(|| text.into_any_element(), IntoElement::into_any_element)
            }
        };
        let ink = match row {
            _ if empty && !focused => ground.faint,
            RowGround::Pane => ground.soft,
            RowGround::Band => ground.ink,
        };
        let field = div()
            .flex()
            .items_center()
            .when_some(width, |field, width| field.w(px(width)))
            .min_w(px(TEXT_FIELD_MIN_WIDTH))
            .max_w(px(FIELD_MAX_WIDTH))
            .h(px(qol_theme::HEIGHT_CONTROL))
            .px(px(qol_theme::SPACE_CELL))
            .rounded(px(qol_theme::RADIUS_CONTROL))
            .when(band, |field| {
                field.border(px(qol_theme::LINE)).border_color(rgba(0))
            })
            .when(focused, |field| {
                let border = if band { qol_theme::LINE } else { 0.0 };
                kit.ringed_within(field, ground, qol_theme::RADIUS_CONTROL, border)
            })
            .text(TextStyle::Code);
        let field = kit.typable(field.bg(rgba(ground.well.packed())));
        field.child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .when(truncate_plain, |text| text.truncate())
                .text_color(rgb(ink))
                .child(content),
        )
    }
}
