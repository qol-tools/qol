use crate::text::TextStyled;
use gpui::prelude::*;
use gpui::{div, px, rgb, rgba, AnimationExt, SharedString};
use qol_theme::{Curve, Motion, TextStyle};
use std::time::Duration;

use crate::deck::with_alpha;
use crate::kit::Kit;
use crate::theme::Ground;

use super::{ground_bg, ground_text, settings_selected_text, RowGround};

#[derive(Debug, Clone, Copy, PartialEq)]
pub(in crate::settings_panel) enum SliderFlavor {
    Plain,
    Level(f32),
}

impl SliderFlavor {
    pub(in crate::settings_panel) fn from_variant(
        variant: Option<&str>,
        level: Option<f32>,
    ) -> Option<Self> {
        match variant {
            Some("slider") => Some(level.map_or(Self::Plain, Self::Level)),
            _ => None,
        }
    }
}

pub(in crate::settings_panel) const SLIDER_WIDTH: f32 = 128.0;
const SLIDER_HEIGHT: f32 = qol_theme::HEIGHT_INLINE;

#[derive(Debug, PartialEq)]
pub(in crate::settings_panel) struct NumberCue {
    pub(in crate::settings_panel) editing: bool,
    pub(in crate::settings_panel) dragging: bool,
    pub(in crate::settings_panel) limit: Option<String>,
    pub(in crate::settings_panel) marked: bool,
    pub(in crate::settings_panel) settle: Option<(f32, usize)>,
    pub(in crate::settings_panel) bloom: Option<(f32, usize)>,
    pub(in crate::settings_panel) glowing: bool,
}

impl NumberCue {
    pub(in crate::settings_panel) const SETTLE: Motion = Motion {
        duration: Duration::from_millis(200),
        curve: Curve::Settle,
    };
}

const CARET_WIDTH: f32 = 2.0;
const CARET_HEIGHT: f32 = 18.0;
const LEVEL_LOUD_FROM: f32 = 0.7;
const LEVEL_PEAK_FROM: f32 = 0.9;
const BOLT: f32 = 18.0;
const HEX: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="18" height="18" viewBox="0 0 18 18"><path fill="currentColor" fill-rule="evenodd" d="M9 0L17 4.5V13.5L9 18L1 13.5V4.5ZM9 5.8A3.2 3.2 0 1 0 9 12.2A3.2 3.2 0 1 0 9 5.8Z"/></svg>"#;
const BLOOM: f32 = 34.0;
const BLOOM_MARKUP: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="34" height="34" viewBox="0 0 34 34"><defs><radialGradient id="b" cx="50%" cy="50%" r="50%"><stop offset="34%" stop-color="currentColor" stop-opacity="0.3"/><stop offset="68%" stop-color="currentColor" stop-opacity="0.1"/><stop offset="100%" stop-color="currentColor" stop-opacity="0"/></radialGradient></defs><circle cx="17" cy="17" r="17" fill="url(#b)"/></svg>"#;

fn marker_centre(fraction: f32) -> f32 {
    fraction.clamp(0.0, 1.0) * SLIDER_WIDTH
}

fn marker_inset(left: f32) -> f32 {
    let width = SLIDER_WIDTH;
    let radius = qol_theme::RADIUS_CONTROL;
    let centre = left + qol_theme::LINE / 2.0;
    let edge = centre.min(width - centre);
    if edge >= radius {
        return 0.0;
    }
    radius - (radius * radius - (radius - edge) * (radius - edge)).sqrt()
}

fn bolt_mark(ink: u32) -> gpui::AnyElement {
    crate::icon::svg("settings-number-bolt", HEX, BOLT, ink).into_any_element()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LevelTone {
    Quiet,
    Loud,
    Peak,
}

const LEVEL_BANDS: [(LevelTone, f32, f32); 3] = [
    (LevelTone::Quiet, 0.0, LEVEL_LOUD_FROM),
    (LevelTone::Loud, LEVEL_LOUD_FROM, LEVEL_PEAK_FROM),
    (LevelTone::Peak, LEVEL_PEAK_FROM, 1.0),
];

fn level_reach(level: f32, fraction: f32) -> f32 {
    let unit = |value: f32| {
        if value.is_nan() {
            0.0
        } else {
            value.clamp(0.0, 1.0)
        }
    };
    unit(level) * unit(fraction)
}

fn tone_fill(tone: LevelTone, ground: Ground) -> gpui::Rgba {
    let tone = match tone {
        LevelTone::Quiet => ground.level.quiet,
        LevelTone::Loud => ground.level.loud,
        LevelTone::Peak => ground.level.peak,
    };
    with_alpha(tone, qol_theme::OPACITY_FILL_HELD)
}

fn level_meter(
    level: f32,
    fraction: f32,
    cue: &NumberCue,
    ground: Ground,
    hover: Option<Ground>,
) -> gpui::AnyElement {
    let radius = qol_theme::RADIUS_CONTROL;
    let bands = div()
        .absolute()
        .left_0()
        .top_0()
        .h_full()
        .overflow_hidden()
        .children(LEVEL_BANDS.map(|(tone, from, to)| {
            let band = div()
                .absolute()
                .top_0()
                .h_full()
                .left(px(from * SLIDER_WIDTH))
                .w(px((to - from) * SLIDER_WIDTH));
            let band = match tone {
                LevelTone::Quiet => band.rounded_l(px(radius)),
                LevelTone::Loud => band,
                LevelTone::Peak => band.rounded_r(px(radius)),
            };
            ground_bg(
                band,
                tone_fill(tone, ground),
                hover.map(|hover| tone_fill(tone, hover)),
            )
        }));
    settling(
        bands,
        "settings-number-level",
        fraction,
        cue.settle,
        move |bands, at| bands.w(px(level_reach(level, at) * SLIDER_WIDTH)),
    )
}

pub(in crate::settings_panel) struct NumberText {
    pub(in crate::settings_panel) shown: String,
    pub(in crate::settings_panel) widest: String,
    pub(in crate::settings_panel) selected: bool,
}

fn number_value(
    text: NumberText,
    unit: Option<SharedString>,
    cue: &NumberCue,
    ground: Ground,
    hover: Option<Ground>,
    kit: Kit,
) -> gpui::Div {
    let shown = div().absolute().top_0().right_0().text(TextStyle::Value);
    let shown = if text.selected {
        settings_selected_text(shown, kit)
    } else {
        ground_text(shown, rgb(ground.ink), hover.map(|hover| rgb(hover.ink)))
    };
    let caret = cue.editing && !text.selected;
    let digits = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(qol_theme::SPACE_STACK))
        .child(
            div()
                .relative()
                .child(ground_text(div().text(TextStyle::Value), rgba(0), None).child(text.widest))
                .child(shown.child(text.shown)),
        )
        .when(caret, |digits| {
            digits.child(ground_bg(
                div().flex_none().w(px(CARET_WIDTH)).h(px(CARET_HEIGHT)),
                rgb(ground.ink),
                hover.map(|hover| rgb(hover.ink)),
            ))
        });
    let faint = |style: TextStyle| {
        ground_text(
            div().text(style),
            rgb(ground.faint),
            hover.map(|hover| rgb(hover.faint)),
        )
    };
    let after = match (&cue.limit, unit) {
        (Some(limit), _) => Some(faint(TextStyle::Key).child(limit.clone())),
        (None, Some(unit)) => Some(faint(TextStyle::Detail).child(unit)),
        (None, None) => None,
    };
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(qol_theme::SPACE_INSET))
        .child(digits)
        .children(after)
}

fn settling(
    piece: gpui::Div,
    name: &'static str,
    to: f32,
    settle: Option<(f32, usize)>,
    place: impl Fn(gpui::Div, f32) -> gpui::Div + 'static,
) -> gpui::AnyElement {
    let Some((from, step)) = settle else {
        return place(piece, to).into_any_element();
    };
    piece
        .with_animation(
            (name, step),
            crate::motion::animation(NumberCue::SETTLE),
            move |piece, delta| place(piece, from + (to - from) * delta),
        )
        .into_any_element()
}

fn bloom(ink: u32) -> impl IntoElement {
    crate::icon::svg("settings-number-bloom", BLOOM_MARKUP, BLOOM, ink)
}

fn marker_mark(
    fraction: f32,
    cue: &NumberCue,
    ground: Ground,
    hover: Option<Ground>,
) -> gpui::AnyElement {
    let ink = hover.unwrap_or(ground).ink;
    let strength = if cue.glowing { 1.0 } else { 0.0 };
    let seat = SLIDER_HEIGHT - BOLT / 2.0;
    let halo = settling(
        div()
            .absolute()
            .top(px(seat - (BLOOM - BOLT) / 2.0))
            .size(px(BLOOM))
            .child(bloom(ink)),
        "settings-number-bloom-position",
        fraction,
        cue.settle,
        |halo, at| halo.left(px(marker_centre(at) - BLOOM / 2.0)),
    );
    let halo = settling(
        div().absolute().inset_0().child(halo),
        "settings-number-bloom",
        strength,
        cue.bloom,
        |halo, opacity| halo.opacity(opacity),
    );
    let bolt = bolt_mark(ink);
    let bolt = settling(
        div()
            .absolute()
            .top(px(seat))
            .size(px(BOLT))
            .when(cue.marked, |mark| mark.child(bolt)),
        "settings-number-grip",
        fraction,
        cue.settle,
        |mark, at| mark.left(px(marker_centre(at) - BOLT / 2.0)),
    );
    div()
        .absolute()
        .inset_0()
        .child(halo)
        .child(bolt)
        .into_any_element()
}

fn scrub_field(
    value: gpui::Div,
    fraction: f32,
    flavor: SliderFlavor,
    cue: &NumberCue,
    ground: Ground,
    hover: Option<Ground>,
    kit: Kit,
) -> gpui::Div {
    let width = SLIDER_WIDTH;
    let strength = if cue.dragging {
        qol_theme::OPACITY_FILL_HELD
    } else {
        qol_theme::OPACITY_FILL
    };
    let radius = qol_theme::RADIUS_CONTROL;
    let fill = settling(
        ground_bg(
            div()
                .absolute()
                .left_0()
                .top_0()
                .h_full()
                .rounded_l(px(radius)),
            with_alpha(ground.mark, strength),
            hover.map(|hover| with_alpha(hover.mark, strength)),
        ),
        "settings-number-fill",
        fraction,
        cue.settle,
        move |fill, at| {
            let filled = at * width;
            let fill = fill.w(px(filled));
            if width - filled < radius {
                fill.rounded_r(px(radius))
            } else {
                fill
            }
        },
    );
    let meter = match flavor {
        SliderFlavor::Plain => None,
        SliderFlavor::Level(level) => Some(level_meter(level, fraction, cue, ground, hover)),
    };
    let field = ground_bg(
        div()
            .absolute()
            .inset_0()
            .rounded(px(qol_theme::RADIUS_CONTROL))
            .overflow_hidden(),
        rgba(ground.well.packed()),
        hover.map(|hover| rgba(hover.well.packed())),
    )
    .child(fill)
    .children(meter)
    .children(cue.marked.then(|| {
        settling(
            ground_bg(
                div().absolute().w(px(qol_theme::LINE)),
                rgb(ground.ink),
                hover.map(|hover| rgb(hover.ink)),
            ),
            "settings-number-pin",
            fraction,
            cue.settle,
            |pin, at| {
                let left = (marker_centre(at) - qol_theme::LINE / 2.0)
                    .clamp(0.0, SLIDER_WIDTH - qol_theme::LINE);
                pin.left(px(left))
                    .top(px(marker_inset(left)))
                    .bottom(px(BOLT / 2.0))
            },
        )
    }));
    div()
        .relative()
        .flex_none()
        .w(px(width))
        .h(px(SLIDER_HEIGHT))
        .child(field)
        .when(cue.editing, |track| {
            kit.ringed(track, ground, qol_theme::RADIUS_CONTROL)
        })
        .children(
            (cue.marked || cue.bloom.is_some()).then(|| marker_mark(fraction, cue, ground, hover)),
        )
        .child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .flex_row()
                .items_center()
                .justify_center()
                .child(value),
        )
}

pub(in crate::settings_panel) fn number_field(
    mut text: NumberText,
    unit: Option<SharedString>,
    track: Option<(f32, SliderFlavor)>,
    cue: NumberCue,
    interact: impl FnOnce(gpui::Div) -> gpui::Div,
    row: RowGround,
    kit: Kit,
) -> gpui::Div {
    let ground = row.rest(kit);
    let hover = row.hover(kit);
    if let Some((fraction, flavor)) = track {
        text.widest = text.shown.clone();
        let value =
            number_value(text, unit, &cue, ground, hover, kit).gap(px(qol_theme::SPACE_TIGHT));
        return interact(scrub_field(
            value, fraction, flavor, &cue, ground, hover, kit,
        ));
    }
    let value = number_value(text, unit, &cue, ground, hover, kit);
    let chip = div()
        .flex()
        .flex_row()
        .items_center()
        .h(px(qol_theme::HEIGHT_INLINE))
        .px(px(qol_theme::SPACE_INSET))
        .rounded(px(qol_theme::RADIUS_CONTROL))
        .child(value)
        .when(cue.editing, |chip| {
            kit.ringed(chip, ground, qol_theme::RADIUS_CONTROL)
        });
    div().flex().flex_row().items_center().child(ground_bg(
        chip,
        rgba(ground.well.packed()),
        hover.map(|hover| rgba(hover.well.packed())),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEPS: [f32; 11] = [0.0, 0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9, 1.0];

    #[test]
    fn the_marker_rides_the_boundary_inside_the_field() {
        assert_eq!(marker_centre(0.5), SLIDER_WIDTH / 2.0);
        assert_eq!(marker_centre(0.0), 0.0);
        assert_eq!(marker_centre(1.0), SLIDER_WIDTH);
        for fraction in [0.0, 0.02, 0.25, 0.5, 0.75, 0.98, 1.0] {
            let centre = marker_centre(fraction);
            assert!(
                (0.0..=SLIDER_WIDTH).contains(&centre),
                "fraction {fraction}: centre {centre}"
            );
        }
    }

    #[test]
    fn the_one_slider_is_the_slider_variant_and_a_level_only_flavors_it() {
        assert_eq!(
            SliderFlavor::from_variant(Some("slider"), None),
            Some(SliderFlavor::Plain)
        );
        assert_eq!(
            SliderFlavor::from_variant(Some("slider"), Some(0.4)),
            Some(SliderFlavor::Level(0.4))
        );
        for retired in ["wide_slider", "level_slider", "danger"] {
            assert_eq!(SliderFlavor::from_variant(Some(retired), Some(0.4)), None);
        }
        assert_eq!(SliderFlavor::from_variant(None, None), None);
    }

    #[test]
    fn the_live_level_never_passes_the_knob() {
        for fraction in STEPS {
            for level in STEPS.into_iter().chain([1.5, -0.5, f32::NAN]) {
                let reach = level_reach(level, fraction);
                assert!(
                    (0.0..=fraction).contains(&reach),
                    "fraction {fraction} level {level}: reach {reach}"
                );
            }
            assert_eq!(level_reach(0.0, fraction), 0.0);
        }
        assert_eq!(level_reach(1.0, 1.0), 1.0);
    }

    #[test]
    fn the_level_turns_loud_past_seventy_and_peaks_past_ninety_percent_of_the_field() {
        assert_eq!(LEVEL_BANDS[0].1, 0.0);
        assert_eq!(LEVEL_BANDS[LEVEL_BANDS.len() - 1].2, 1.0);
        for pair in LEVEL_BANDS.windows(2) {
            assert_eq!(pair[0].2, pair[1].1);
        }
        let tones: Vec<LevelTone> = LEVEL_BANDS.iter().map(|band| band.0).collect();
        assert_eq!(tones, [LevelTone::Quiet, LevelTone::Loud, LevelTone::Peak]);
        assert_eq!(LEVEL_BANDS[1].1, 0.7);
        assert_eq!(LEVEL_BANDS[2].1, 0.9);
    }
}
