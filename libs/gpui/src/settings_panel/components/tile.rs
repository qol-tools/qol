use std::sync::LazyLock;

use crate::key::Key;
use crate::keymap::{Binding, Command, Hint, Keymap};
use crate::settings_panel::CustomHints;
use crate::text::TextStyled;
use crate::word::Word;
use gpui::prelude::*;
use gpui::{
    div, img, px, rgb, rgba, AnyElement, App, ClickEvent, Div, ElementId, Keystroke, RenderOnce,
    SharedString, Window,
};
use qol_theme::TextStyle;

use qol_config::contract::is_picture_spec;

use crate::kit::kit;
use crate::kit::Kit;
use crate::pictures::{self, PictureContext};

use super::{settings_tile_spinner, RowGround};

pub const TILE_HEIGHT: f32 = 116.0;

const TICK_WIDTH: f32 = 16.0;
const TICK_HEIGHT: f32 = 12.0;

#[derive(Clone, Debug, PartialEq)]
pub enum TileArt {
    Picture(String),
    Waiting,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TileLayout {
    pub per_row: usize,
    pub art_width: f32,
    pub art_height: f32,
    pub art_top: f32,
    pub gap: f32,
    pub name_style: TextStyle,
}

pub fn tile_layout(tile_count: usize) -> TileLayout {
    if tile_count <= 6 {
        TileLayout {
            per_row: 3,
            art_width: 112.0,
            art_height: 70.0,
            art_top: qol_theme::SPACE_SNUG,
            gap: qol_theme::SPACE_STACK,
            name_style: TextStyle::ListName,
        }
    } else if tile_count <= 8 {
        TileLayout {
            per_row: 4,
            art_width: 104.0,
            art_height: 65.0,
            art_top: qol_theme::SPACE_INSET,
            gap: qol_theme::SPACE_TIGHT,
            name_style: TextStyle::ListName,
        }
    } else {
        TileLayout {
            per_row: 5,
            art_width: 88.0,
            art_height: 55.0,
            art_top: qol_theme::SPACE_PAD,
            gap: qol_theme::SPACE_SNUG,
            name_style: TextStyle::Detail,
        }
    }
}

pub fn tile_grid_gap(per_row: usize) -> f32 {
    match per_row {
        3 | 4 => qol_theme::SPACE_CELL,
        _ => qol_theme::SPACE_INSET,
    }
}

const LETTERS: &str = "letters:";

pub(in crate::settings_panel) fn is_lettered(spec: &str) -> bool {
    spec.starts_with(LETTERS)
}

pub fn tile_art(name: &str) -> String {
    match tile_arts(&[name], &[]).pop() {
        Some(TileArt::Picture(spec)) => spec,
        _ => format!("{LETTERS}?"),
    }
}

pub fn tile_arts(names: &[&str], pictures: &[Option<&str>]) -> Vec<TileArt> {
    let letters = pictures::letters_for(names);
    let picture_at = |index: usize| {
        pictures
            .get(index)
            .copied()
            .flatten()
            .filter(|picture| is_picture_spec(picture))
    };
    (0..names.len())
        .map(|index| {
            if let Some(picture) = picture_at(index) {
                return TileArt::Picture(picture.to_string());
            }
            let spec = format!(
                "{LETTERS}{}",
                letters.get(index).map(String::as_str).unwrap_or_default()
            );
            if is_picture_spec(&spec) {
                TileArt::Picture(spec)
            } else {
                TileArt::Picture(format!("{LETTERS}?"))
            }
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChooseCommand {
    Choose,
    Left,
    Right,
    Up,
    Down,
    Back,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChooseKey {
    Choose,
    Moved(usize),
    Back,
    Held,
}

#[derive(Clone, Copy, Debug)]
pub struct ChooseMoment {
    pub highlighted: usize,
    pub count: usize,
    pub enter: Option<Word>,
}

impl ChooseMoment {
    fn per_row(&self) -> usize {
        tile_layout(self.count).per_row
    }

    pub fn on_key(&self, keystroke: &Keystroke) -> ChooseKey {
        let next = match KEYS.action(keystroke, self) {
            Some(ChooseCommand::Choose) => return ChooseKey::Choose,
            Some(ChooseCommand::Back) => return ChooseKey::Back,
            Some(ChooseCommand::Left) => self.highlighted.checked_sub(1),
            Some(ChooseCommand::Right) => Some(self.highlighted + 1),
            Some(ChooseCommand::Up) => self.highlighted.checked_sub(self.per_row()),
            Some(ChooseCommand::Down) => Some(self.row_below()),
            None => None,
        };
        next.filter(|next| *next < self.count && *next != self.highlighted)
            .map_or(ChooseKey::Held, ChooseKey::Moved)
    }

    fn row_below(&self) -> usize {
        let per_row = self.per_row();
        let last = self.count - 1;
        if self.highlighted + per_row <= last {
            return self.highlighted + per_row;
        }
        if last / per_row > self.highlighted / per_row {
            return last;
        }
        self.highlighted
    }

    pub fn hints(&self) -> CustomHints {
        KEYS.settings_hints(self)
    }
}

impl Command<ChooseMoment> for ChooseCommand {
    fn enabled(self, now: &ChooseMoment) -> bool {
        match self {
            Self::Choose => now.enter.is_some(),
            Self::Left | Self::Right => now.count > 1,
            Self::Up | Self::Down => in_rows(now),
            Self::Back => true,
        }
    }
}

fn in_rows(now: &ChooseMoment) -> bool {
    now.count > now.per_row()
}

static KEYS: LazyLock<Keymap<ChooseCommand, ChooseMoment>> =
    LazyLock::new(|| Keymap::fixed(CHOOSE_KEYS));

const CHOOSE_KEYS: &[Binding<ChooseCommand, ChooseMoment>] = &[
    Binding {
        id: "choose",
        action: Some(ChooseCommand::Choose),
        keys: &["Enter", "Space"],
        shown: None,
        hint: Some(Hint::asks(
            |now: &ChooseMoment| now.enter.map(Into::into),
            2,
        )),
        when: |_| true,
    },
    Binding {
        id: "next",
        action: Some(ChooseCommand::Right),
        keys: &["Right"],
        shown: Some(Key::LEFT_RIGHT),
        hint: Some(Hint::new(Word::MOVE, 1)),
        when: |now| !in_rows(now),
    },
    Binding {
        id: "next_in_rows",
        action: Some(ChooseCommand::Right),
        keys: &["Right"],
        shown: Some(Key::ARROWS),
        hint: Some(Hint::new(Word::MOVE, 1)),
        when: in_rows,
    },
    Binding {
        id: "previous",
        action: Some(ChooseCommand::Left),
        keys: &["Left"],
        shown: None,
        hint: None,
        when: |_| true,
    },
    Binding {
        id: "up",
        action: Some(ChooseCommand::Up),
        keys: &["Up"],
        shown: None,
        hint: None,
        when: |_| true,
    },
    Binding {
        id: "down",
        action: Some(ChooseCommand::Down),
        keys: &["Down"],
        shown: None,
        hint: None,
        when: |_| true,
    },
    Binding {
        id: "back",
        action: Some(ChooseCommand::Back),
        keys: &["Escape"],
        shown: None,
        hint: Some(Hint::pinned(Word::BACK)),
        when: |_| true,
    },
];

pub fn settings_tile_rows(per_row: usize, tiles: Vec<AnyElement>) -> Vec<Div> {
    let mut rows = Vec::new();
    let mut tiles = tiles.into_iter();
    loop {
        let mut row = div()
            .flex()
            .flex_row()
            .w_full()
            .gap(px(tile_grid_gap(per_row)));
        let mut filled = 0;
        for tile in tiles.by_ref().take(per_row) {
            row = row.child(div().flex_1().min_w_0().child(tile));
            filled += 1;
        }
        if filled == 0 {
            break;
        }
        for _ in filled..per_row {
            row = row.child(div().flex_1().min_w_0());
        }
        let row = if rows.is_empty() {
            row.pt(px(qol_theme::SPACE_INSET))
        } else {
            row
        };
        rows.push(row);
    }
    rows
}

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

fn tick_image(color: u32, scale: f32) -> Option<gpui::Img> {
    let width = (TICK_WIDTH * scale).round() as u32;
    let height = (TICK_HEIGHT * scale).round() as u32;
    pictures::tick(color, width, height)
        .map(|image| img(image).w(px(TICK_WIDTH)).h(px(TICK_HEIGHT)))
}

#[derive(IntoElement)]
pub struct SettingsTick {
    row: RowGround,
    kit: Kit,
}

impl SettingsTick {
    pub fn new(row: RowGround, kit: Kit) -> Self {
        Self { row, kit }
    }
}

impl RenderOnce for SettingsTick {
    fn render(self, window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let color = match self.row {
            RowGround::Band => self.kit.grounds.band.ink,
            RowGround::Pane => self.kit.grounds.pane.mark,
        };
        div()
            .flex_none()
            .w(px(TICK_WIDTH))
            .h(px(TICK_HEIGHT))
            .children(tick_image(color, window.scale_factor()))
    }
}

#[derive(IntoElement)]
pub struct SettingsTile {
    id: ElementId,
    name: SharedString,
    detail: Option<SharedString>,
    art: TileArt,
    layout: TileLayout,
    context: PictureContext,
    kit: Kit,
    highlighted: bool,
    ticked: bool,
    on_click: Option<ClickHandler>,
}

impl SettingsTile {
    pub fn new(
        id: impl Into<ElementId>,
        name: impl Into<SharedString>,
        art: TileArt,
        layout: TileLayout,
        context: PictureContext,
        kit: Kit,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            detail: None,
            art,
            layout,
            context,
            kit,
            highlighted: false,
            ticked: false,
            on_click: None,
        }
    }

    pub fn detail(mut self, detail: Option<SharedString>) -> Self {
        self.detail = detail;
        self
    }

    pub fn highlighted(mut self, highlighted: bool) -> Self {
        self.highlighted = highlighted;
        self
    }

    pub fn ticked(mut self, ticked: bool) -> Self {
        self.ticked = ticked;
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for SettingsTile {
    fn render(self, window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let shared = kit();
        let SettingsTile {
            id,
            name,
            detail,
            art,
            layout,
            context,
            kit,
            highlighted,
            ticked,
            on_click,
        } = self;
        let ground = kit.grounds.pane;
        let band = kit.grounds.band;
        let waiting = matches!(art, TileArt::Waiting);
        let scale = window.scale_factor();

        let mut tile = div()
            .id(id.clone())
            .relative()
            .w_full()
            .h(px(TILE_HEIGHT))
            .flex()
            .flex_col()
            .items_center()
            .pt(px(layout.art_top))
            .gap(px(layout.gap))
            .px(px(qol_theme::SPACE_SNUG))
            .rounded(px(qol_theme::RADIUS_CARD));
        let border_color = if highlighted {
            0
        } else if waiting {
            shared.washes.hairline.packed()
        } else {
            shared.washes.hairline_strong.packed()
        };
        tile = tile
            .border(px(qol_theme::LINE))
            .border_color(rgba(border_color))
            .when(highlighted, |tile| tile.bg(rgb(band.bg)));

        let ink = if highlighted { band.ink } else { ground.soft };
        let art_box = div()
            .flex_none()
            .w(px(layout.art_width))
            .h(px(layout.art_height))
            .flex()
            .items_center()
            .justify_center();
        let art_box = match art {
            TileArt::Picture(spec) => {
                let width = (layout.art_width * scale).round() as u32;
                let height = (layout.art_height * scale).round() as u32;
                match pictures::image(&spec, ink, width, height, &context) {
                    Some(image) => {
                        art_box.child(img(image).w(px(layout.art_width)).h(px(layout.art_height)))
                    }
                    None => art_box,
                }
            }
            TileArt::Waiting => art_box.child(settings_tile_spinner(id, kit)),
        };

        let name_color = if waiting {
            ground.faint
        } else if highlighted {
            band.ink
        } else {
            ground.soft
        };
        let name = div()
            .w_full()
            .text_center()
            .text(layout.name_style)
            .clamps(2)
            .text_color(rgb(name_color))
            .child(name);

        let detail = detail.map(|detail| {
            let color = if highlighted { band.soft } else { ground.faint };
            div()
                .w_full()
                .text_center()
                .text(TextStyle::Detail)
                .text_color(rgb(color))
                .child(detail)
        });

        let words = div()
            .flex()
            .flex_col()
            .items_center()
            .w_full()
            .min_w_0()
            .child(name)
            .children(detail);

        let tick = if ticked && !waiting {
            let color = if highlighted { band.ink } else { ground.mark };
            tick_image(color, scale).map(|image| {
                image
                    .absolute()
                    .top(px(qol_theme::SPACE_CELL))
                    .right(px(qol_theme::SPACE_INSET))
            })
        } else {
            None
        };

        let mut tile = tile.child(art_box).child(words).children(tick);
        if let Some(on_click) = on_click {
            tile = kit
                .pointable(tile)
                .on_click(move |event, window, cx| on_click(event, window, cx));
        }
        tile
    }
}

#[cfg(test)]
mod tests {
    use super::{
        tile_arts, tile_grid_gap, tile_layout, ChooseKey, ChooseMoment, TileArt, TileLayout,
        TILE_HEIGHT,
    };
    use crate::key::Key;
    use crate::word::Word;
    use gpui::Keystroke;
    use qol_theme::TextStyle;

    #[test]
    fn tile_layout_steps_with_the_option_count() {
        let cases = [
            (
                1usize,
                TileLayout {
                    per_row: 3,
                    art_width: 112.0,
                    art_height: 70.0,
                    art_top: qol_theme::SPACE_SNUG,
                    gap: qol_theme::SPACE_STACK,
                    name_style: TextStyle::ListName,
                },
            ),
            (
                6,
                TileLayout {
                    per_row: 3,
                    art_width: 112.0,
                    art_height: 70.0,
                    art_top: qol_theme::SPACE_SNUG,
                    gap: qol_theme::SPACE_STACK,
                    name_style: TextStyle::ListName,
                },
            ),
            (
                7,
                TileLayout {
                    per_row: 4,
                    art_width: 104.0,
                    art_height: 65.0,
                    art_top: qol_theme::SPACE_INSET,
                    gap: qol_theme::SPACE_TIGHT,
                    name_style: TextStyle::ListName,
                },
            ),
            (
                8,
                TileLayout {
                    per_row: 4,
                    art_width: 104.0,
                    art_height: 65.0,
                    art_top: qol_theme::SPACE_INSET,
                    gap: qol_theme::SPACE_TIGHT,
                    name_style: TextStyle::ListName,
                },
            ),
            (
                9,
                TileLayout {
                    per_row: 5,
                    art_width: 88.0,
                    art_height: 55.0,
                    art_top: qol_theme::SPACE_PAD,
                    gap: qol_theme::SPACE_SNUG,
                    name_style: TextStyle::Detail,
                },
            ),
            (
                15,
                TileLayout {
                    per_row: 5,
                    art_width: 88.0,
                    art_height: 55.0,
                    art_top: qol_theme::SPACE_PAD,
                    gap: qol_theme::SPACE_SNUG,
                    name_style: TextStyle::Detail,
                },
            ),
        ];
        for (count, expected) in cases {
            assert_eq!(tile_layout(count), expected, "count {count}");
        }
    }

    #[test]
    fn a_two_line_name_leaves_the_picture_where_it_is() {
        for count in [6, 8, 9] {
            let layout = tile_layout(count);
            let name = layout.name_style.spec();
            let line = name.size * name.line_height;
            let used = layout.art_top + layout.art_height + layout.gap + 2.0 * line;
            assert!(
                used <= TILE_HEIGHT - 2.0 * qol_theme::LINE,
                "{count}: {used}"
            );
        }
    }

    #[test]
    fn tile_grid_gap_tightens_at_five_per_row() {
        assert_eq!(tile_grid_gap(3), qol_theme::SPACE_CELL);
        assert_eq!(tile_grid_gap(4), qol_theme::SPACE_CELL);
        assert_eq!(tile_grid_gap(5), qol_theme::SPACE_INSET);
    }

    #[test]
    fn tile_arts_keep_valid_pictures_and_letter_the_rest() {
        let names = ["Bone", "Slate", "Nope", ""];
        let pictures = [
            Some("desktop-theme:bone"),
            None,
            Some("not-a-picture"),
            None,
        ];
        let arts = tile_arts(&names, &pictures);
        assert_eq!(arts[0], TileArt::Picture("desktop-theme:bone".to_string()));
        assert_eq!(arts[1], TileArt::Picture("letters:S".to_string()));
        assert_eq!(arts[2], TileArt::Picture("letters:N".to_string()));
        assert_eq!(arts[3], TileArt::Picture("letters:?".to_string()));
        let short = tile_arts(&["Bone"], &[]);
        assert_eq!(short[0], TileArt::Picture("letters:B".to_string()));
    }

    #[test]
    fn things_of_one_kind_show_the_same_picture() {
        let names = ["Desk", "Hall", "Lamp", "Porch"];
        let light = Some("light:one");
        let arts = tile_arts(&names, &[light, Some("gear"), light, light]);
        let expected = ["light:one", "gear", "light:one", "light:one"];
        assert_eq!(
            arts,
            expected.map(|spec| TileArt::Picture(spec.to_string()))
        );
    }

    fn tiles(highlighted: usize, count: usize) -> ChooseMoment {
        ChooseMoment {
            highlighted,
            count,
            enter: Some(Word::CHOOSE),
        }
    }

    fn press(now: &ChooseMoment, key: &str) -> ChooseKey {
        now.on_key(&Keystroke::parse(key).expect("a readable key"))
    }

    #[test]
    fn choosing_steps_stop_at_every_edge() {
        assert_eq!(tile_layout(7).per_row, 4);
        let cases = [
            (0usize, "left", None),
            (0, "right", Some(1)),
            (0, "up", None),
            (0, "down", Some(4)),
            (1, "left", Some(0)),
            (1, "right", Some(2)),
            (1, "up", None),
            (1, "down", Some(5)),
            (2, "left", Some(1)),
            (2, "right", Some(3)),
            (2, "up", None),
            (2, "down", Some(6)),
            (3, "left", Some(2)),
            (3, "right", Some(4)),
            (3, "up", None),
            (3, "down", Some(6)),
            (4, "left", Some(3)),
            (4, "right", Some(5)),
            (4, "up", Some(0)),
            (4, "down", None),
            (5, "left", Some(4)),
            (5, "right", Some(6)),
            (5, "up", Some(1)),
            (5, "down", None),
            (6, "left", Some(5)),
            (6, "right", None),
            (6, "up", Some(2)),
            (6, "down", None),
        ];
        for (highlighted, key, expected) in cases {
            assert_eq!(
                press(&tiles(highlighted, 7), key),
                expected.map_or(ChooseKey::Held, ChooseKey::Moved),
                "tile {highlighted} on {key}"
            );
        }
        assert_eq!(press(&tiles(0, 7), "escape"), ChooseKey::Back);
        assert_eq!(press(&tiles(0, 7), "enter"), ChooseKey::Choose);
    }

    #[test]
    fn the_hints_follow_the_tile_grid() {
        for (count, key) in [(3, Key::LEFT_RIGHT), (10, Key::ARROWS)] {
            let hints = tiles(0, count).hints();
            assert_eq!(hints.left.len(), 2);
            assert_eq!(hints.left[0].key, Some(Key::ENTER));
            assert_eq!(hints.left[0].label, "choose");
            assert_eq!(hints.left[1].key, Some(key));
            assert_eq!(hints.left[1].label, "move");
            assert_eq!(hints.right[0].key, Some(Key::ESC));
        }
    }

    #[test]
    fn a_lone_or_waiting_tile_offers_nothing_it_cannot_do() {
        let lone = tiles(0, 1).hints();
        assert_eq!(lone.left.len(), 1);
        assert_eq!(press(&tiles(0, 1), "right"), ChooseKey::Held);
        let waiting = ChooseMoment {
            enter: None,
            ..tiles(0, 3)
        };
        assert_eq!(waiting.hints().left.len(), 1);
        assert_eq!(press(&waiting, "enter"), ChooseKey::Held);
    }
}
