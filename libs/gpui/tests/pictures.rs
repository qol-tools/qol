use std::path::PathBuf;
use std::slice;

use qol_gpui::pictures::{
    chevron, fitted_image, image, letters_for, markup, stacked_image, tick, PictureContext, Tone,
};
use qol_theme::{DesktopThemePreview, ThemeMode, WebThemePreview};

const BONE: DesktopThemePreview = DesktopThemePreview {
    pane: 0xfffefb,
    rail: 0xf5f2eb,
    edge: 0xe2ded4,
    ink: 0x1a1815,
    soft: 0x78736a,
    band: 0xbbb2d1,
    accent: 0x6f5da8,
};

const SLATE: DesktopThemePreview = DesktopThemePreview {
    pane: 0x16171a,
    rail: 0x101114,
    edge: 0x2a2b31,
    ink: 0xf3f2f0,
    soft: 0x8b8880,
    band: 0x464a79,
    accent: 0x8a93f7,
};

const WEB_SLATE: WebThemePreview = WebThemePreview {
    bg: 0x111317,
    surface: 0x1a1e26,
    raised: 0x272d38,
    border: 0x3e485b,
    text: 0x8a97ae,
    muted: 0x55627a,
};

const WEB_MIDNIGHT: WebThemePreview = WebThemePreview {
    bg: 0x090b19,
    surface: 0x141626,
    raised: 0x1b1e30,
    border: 0x34374d,
    text: 0xb2b6cc,
    muted: 0x555974,
};

const GOLDENS: &[&str] = &[
    "hold-to-switch",
    "sticky",
    "cycle-once",
    "show-only",
    "icon-corner:right",
    "icon-corner:left",
    "aa:15",
    "aa:22",
    "aa:30",
    "desktop-theme:bone",
    "desktop-theme:slate",
    "web-theme:slate",
    "web-theme:midnight",
    "swatch:amber",
    "swatch:green",
    "swatch:cyan",
    "swatch:magenta",
    "swatch:blue",
    "swatch:violet",
    "qol-toasts",
    "system-bubbles",
    "both-notices",
    "no-bubbles",
    "launch-app",
    "open-url",
    "bundle-ref",
    "path-ref",
    "name-ref",
    "browser-bundle-ref",
    "browser-path-ref",
    "browser-name-ref",
    "letters:D",
    "letters:WL",
    "letters:AT",
    "letters:B",
    "letters:CS",
    "letters:C",
    "letters:IC",
    "letters:KR",
    "letters:L",
    "letters:Li",
    "letters:M",
    "letters:OT",
    "letters:PZ",
    "letters:QM",
    "letters:QS",
    "letters:QV",
    "letters:WA",
    "letters:ZT",
    "letters:PK",
    "letters:W",
    "letters:SV",
    "letters:PF",
    "letters:NC",
    "letters:MS",
    "next-window",
    "previous-window",
    "gear",
    "adapter-auto",
    "adapter-chip",
    "schedule-off",
    "schedule-daily",
    "mic-default",
    "usb-mic",
    "webcam",
    "headset",
    "speaker-default",
    "hdmi",
    "headphones",
    "preset:100,100",
    "preset:88,92",
    "preset:76,84",
    "preset:64,78",
    "preset:54,72",
    "preset:44,66",
    "preset:33,60",
    "preset:22,56",
    "preset:12,52",
    "format:MKV",
    "format:MP4",
    "format:MOV",
    "format:WEBM",
    "copy-image",
    "copy-path",
    "no-terminal",
    "terminal-session:claude",
    "insert-only",
    "insert-submit",
    "prefer-local",
    "local-engine:onnx",
    "local-engine:candle",
    "remote-engine",
    "no-model",
    "model",
    "family-auto",
    "fixed-size",
    "relative-size",
];

const PICKER_LABELS: &[&str] = &[
    "Alt Tab",
    "Bluetooth",
    "CLI Sessions",
    "Controllers",
    "Key Remap",
    "Launcher",
    "Lights",
    "Monitor",
    "OS Themes",
    "PointZerver",
    "QoL Memory",
    "QoL Shot",
    "QoL Voice",
    "Window Actions",
];

const PICKER_LETTERS: &[&str] = &[
    "AT", "B", "CS", "C", "KR", "L", "Li", "M", "OT", "PZ", "QM", "QS", "QV", "WA",
];

fn context() -> PictureContext {
    PictureContext {
        mode: ThemeMode::Dark,
        bone: BONE,
        slate: SLATE,
        web_slate: WEB_SLATE,
        web_midnight: WEB_MIDNIGHT,
    }
}

fn golden_path(spec: &str) -> PathBuf {
    let name = spec.replace([':', ','], "-");
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/pictures")
        .join(format!("{name}.svg"))
}

#[test]
fn golden_markup_matches_the_locked_pictures() {
    let context = context();
    for spec in GOLDENS {
        let path = golden_path(spec);
        let expected = std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
        let actual = markup(spec, &context).unwrap_or_else(|| panic!("markup {spec}"));
        assert_eq!(actual, expected, "{spec}");
    }
}

#[test]
fn for_accent_reads_the_violet_preview() {
    let context = PictureContext::for_accent(ThemeMode::Dark, "violet");
    assert_eq!(context.slate, SLATE);
}

#[test]
fn every_picture_name_renders() {
    let context = context();
    for spec in sample_specs() {
        let rendered =
            image(&spec, SLATE.ink, 224, 140, &context).unwrap_or_else(|| panic!("image {spec}"));
        let bytes = rendered
            .as_bytes(0)
            .unwrap_or_else(|| panic!("frame {spec}"));
        assert!(bytes.chunks(4).any(|pixel| pixel[3] != 0), "{spec}");
    }
}

#[test]
fn every_picture_name_fits_whole_in_both_tones() {
    let context = context();
    for spec in sample_specs() {
        for tone in [Tone::Rest, Tone::Awake] {
            for scale in [1.0f32, 2.0] {
                let rendered = fitted_image(&spec, SLATE.soft, tone, 56.0, 35.0, scale, &context)
                    .unwrap_or_else(|| panic!("fitted image {spec}"));
                let bytes = rendered
                    .as_bytes(0)
                    .unwrap_or_else(|| panic!("frame {spec}"));
                assert!(bytes.chunks(4).any(|pixel| pixel[3] != 0), "{spec}");
            }
        }
    }
}

#[test]
fn every_picture_has_its_thing_in_the_middle_above_its_name() {
    let context = context();
    let mut aside = Vec::new();
    for spec in sample_specs() {
        let written = markup(&spec, &context).is_some_and(|drawing| drawing.contains("<text"));
        if written || spec.starts_with("mark:") {
            continue;
        }
        let parts = parts_of(&spec, &context);
        let centred = (1..=parts.len()).any(|count| {
            let [left, top, right, bottom] = ink_of(&parts[..count]);
            let big = (right - left).max(bottom - top) >= 28.0;
            big && (left + right - 96.0).abs() <= 2.0
        });
        if !centred {
            aside.push(format!("{spec} {:?}", ink_of(&parts)));
        }
    }
    assert!(aside.is_empty(), "{}", aside.join("\n"));
}

#[test]
fn no_picture_leaves_the_sheet_a_row_shows() {
    let context = context();
    let mut outside = Vec::new();
    for spec in sample_specs() {
        let parts = parts_of(&spec, &context);
        let [left, top, right, bottom] = ink_of(&parts);
        let whole = left >= 4.75 && top >= 2.75 && right <= 91.25 && bottom <= 57.25;
        let full_tile = matches!(
            spec.split(':').next(),
            Some("swatch" | "letters" | "empty" | "aa")
        );
        if !whole && !full_tile && !parts.is_empty() {
            outside.push(format!("{spec} {:?}", [left, top, right, bottom]));
        }
    }
    assert!(outside.is_empty(), "{}", outside.join("\n"));
}

#[test]
fn a_part_added_to_a_picture_never_moves_it() {
    let context = context();
    let specs = sample_specs();
    let body = |spec: &String| {
        let drawing = markup(spec, &context).unwrap_or_else(|| panic!("markup {spec}"));
        let start = drawing.find('>').unwrap() + 1;
        drawing[start..drawing.rfind("</svg>").unwrap()].to_owned()
    };
    let bodies: Vec<String> = specs.iter().map(body).collect();
    let mut grown = Vec::new();
    for (plain, plain_body) in specs.iter().zip(&bodies) {
        for (added, added_body) in specs.iter().zip(&bodies) {
            let Some(at) = added_body.find(plain_body.as_str()) else {
                continue;
            };
            let shrunk_copy = added_body[..at].contains("scale(0.");
            if plain_body.len() == added_body.len() || shrunk_copy {
                continue;
            }
            grown.push((plain.as_str(), added.as_str()));
            let may_cut = added_body.contains("<mask");
            for [before, after] in alphas_of(plain, added, &context) {
                let inked = before.iter().filter(|alpha| **alpha != 0).count();
                let moved = before.iter().zip(&after).filter(|(b, a)| *b > *a).count();
                let allowed = if may_cut { inked / 5 } else { 0 };
                assert!(
                    moved <= allowed,
                    "{added} moves {plain}: {moved} of {inked} pixels"
                );
            }
        }
    }
    assert!(grown.contains(&("headphones", "headset")), "{grown:?}");
}

fn alphas_of(plain: &str, added: &str, context: &PictureContext) -> Vec<[Vec<u8>; 2]> {
    let tile = |spec: &str, width, height| image(spec, SLATE.ink, width, height, context);
    let row =
        |spec: &str, scale| fitted_image(spec, SLATE.ink, Tone::Awake, 44.0, 28.0, scale, context);
    let stack = |spec: &str| {
        let tone = Tone::Awake;
        stacked_image(spec, "gear", SLATE.ink, tone, 44.0, 28.0, 2.0, context)
    };
    let alphas = |rendered: Option<std::sync::Arc<gpui::RenderImage>>| -> Vec<u8> {
        let rendered = rendered.expect("rendered");
        let bytes = rendered.as_bytes(0).expect("frame");
        bytes.chunks(4).map(|pixel| pixel[3]).collect()
    };
    let mut pairs = Vec::new();
    for (width, height) in [(112, 70), (104, 65), (88, 55), (224, 140)] {
        pairs.push([plain, added].map(|spec| alphas(tile(spec, width, height))));
    }
    for scale in [1.0, 1.5, 2.0] {
        pairs.push([plain, added].map(|spec| alphas(row(spec, scale))));
    }
    pairs.push([plain, added].map(|spec| alphas(stack(spec))));
    pairs
}

#[test]
fn no_two_pictures_draw_the_same() {
    let context = context();
    let mut drawn = std::collections::HashMap::new();
    let mut twins = Vec::new();
    for spec in sample_specs() {
        let drawing = markup(&spec, &context).unwrap_or_else(|| panic!("markup {spec}"));
        if let Some(twin) = drawn.insert(drawing, spec.clone()) {
            twins.push((twin, spec));
        }
    }
    let never_on_one_card = [("cycle-once".to_owned(), "next-window".to_owned())];
    assert_eq!(twins, never_on_one_card);
}

#[test]
fn a_plugin_mark_stays_clear_of_its_box_edges() {
    let context = context();
    for mark in qol_theme::Mark::ALL {
        let spec = format!("mark:{}", mark.name());
        let rendered =
            image(&spec, SLATE.ink, 96, 60, &context).unwrap_or_else(|| panic!("image {spec}"));
        let bytes = rendered
            .as_bytes(0)
            .unwrap_or_else(|| panic!("frame {spec}"));
        let edge_inked = bytes.chunks(4).enumerate().any(|(index, pixel)| {
            let column = index % 96;
            pixel[3] != 0 && !(20..76).contains(&column)
        });
        assert!(!edge_inked, "{spec} spills out of its square");
    }
}

#[test]
fn display_modes_draw_a_screen_in_their_own_shape() {
    let context = context();
    let wide = markup("display-mode:2560x1440", &context).unwrap_or_else(|| panic!("wide mode"));
    let hdmi = markup("hdmi", &context).unwrap_or_else(|| panic!("hdmi"));
    let screen = "<rect x=\"10\" y=\"6\" width=\"76\" height=\"44\" rx=\"4\"/>";
    assert!(wide.contains(screen) && hdmi.contains(screen));
    let tall = markup("display-mode:1280x1024", &context).unwrap_or_else(|| panic!("tall mode"));
    assert!(tall.contains("<rect x=\"21.28\" y=\"6\" width=\"53.44\" height=\"44\" rx=\"4\"/>"));
    assert!(tall.contains("<line x1=\"48\" y1=\"50\" x2=\"48\" y2=\"56\"/>"));
    assert!(tall.contains("<line x1=\"40\" y1=\"56\" x2=\"56\" y2=\"56\"/>"));
}

#[test]
fn the_stack_and_the_empty_tile_render_in_both_tones() {
    let context = context();
    for tone in [Tone::Rest, Tone::Awake] {
        for scale in [1.0f32, 2.0] {
            let width_px = (56.0 * scale).round() as u32;
            let height_px = (35.0 * scale).round() as u32;
            let frames = [
                stacked_image(
                    "letters:WH",
                    "letters:PB",
                    SLATE.ink,
                    tone,
                    56.0,
                    35.0,
                    scale,
                    &context,
                ),
                stacked_image(
                    "mic-default",
                    "speaker-default",
                    SLATE.ink,
                    tone,
                    56.0,
                    35.0,
                    scale,
                    &context,
                ),
                fitted_image("empty", SLATE.ink, tone, 56.0, 35.0, scale, &context),
            ];
            for frame in frames {
                let rendered = frame.unwrap_or_else(|| panic!("render {tone:?} {scale}"));
                let bytes = rendered
                    .as_bytes(0)
                    .unwrap_or_else(|| panic!("frame {tone:?} {scale}"));
                assert_eq!(bytes.len(), (width_px * height_px * 4) as usize);
                assert!(
                    bytes.chunks(4).any(|pixel| pixel[3] != 0),
                    "{tone:?} {scale}"
                );
            }
        }
    }
}

#[test]
fn a_colour_choice_keeps_its_colour_at_rest() {
    let context = context();
    for scale in [1.0f32, 2.0] {
        let rest = fitted_image(
            "swatch:violet",
            SLATE.soft,
            Tone::Rest,
            56.0,
            35.0,
            scale,
            &context,
        )
        .unwrap_or_else(|| panic!("swatch rest {scale}"));
        let awake = fitted_image(
            "swatch:violet",
            SLATE.soft,
            Tone::Awake,
            56.0,
            35.0,
            scale,
            &context,
        )
        .unwrap_or_else(|| panic!("swatch awake {scale}"));
        let rest_bytes = rest.as_bytes(0).unwrap_or_else(|| panic!("frame {scale}"));
        let awake_bytes = awake.as_bytes(0).unwrap_or_else(|| panic!("frame {scale}"));
        assert_eq!(rest_bytes, awake_bytes, "{scale}");
        assert!(
            rest_bytes
                .chunks(4)
                .any(|pixel| pixel[3] == 255 && (pixel[0] != pixel[1] || pixel[1] != pixel[2])),
            "{scale}"
        );
        let letters_rest = fitted_image(
            "letters:AT",
            SLATE.soft,
            Tone::Rest,
            56.0,
            35.0,
            scale,
            &context,
        )
        .unwrap_or_else(|| panic!("letters rest {scale}"));
        let letters_awake = fitted_image(
            "letters:AT",
            SLATE.soft,
            Tone::Awake,
            56.0,
            35.0,
            scale,
            &context,
        )
        .unwrap_or_else(|| panic!("letters awake {scale}"));
        assert_ne!(
            letters_rest
                .as_bytes(0)
                .unwrap_or_else(|| panic!("frame {scale}")),
            letters_awake
                .as_bytes(0)
                .unwrap_or_else(|| panic!("frame {scale}")),
            "{scale}"
        );
    }
}

#[test]
fn the_tick_draws_ink() {
    let rendered = tick(0xf3f2f0, 32, 24).unwrap_or_else(|| panic!("tick"));
    let bytes = rendered.as_bytes(0).unwrap_or_else(|| panic!("frame tick"));
    assert!(bytes.chunks(4).any(|pixel| pixel[3] != 0));
}

#[test]
fn letters_follow_the_picker_rule() {
    assert_eq!(letters_for(PICKER_LABELS), PICKER_LETTERS);
    assert_eq!(letters_for(&["default", "work laptop"]), ["D", "WL"]);
}

#[test]
fn the_chevron_draws_ink() {
    let rendered = chevron(0xf3f2f0, 16, 28).unwrap_or_else(|| panic!("chevron"));
    let bytes = rendered
        .as_bytes(0)
        .unwrap_or_else(|| panic!("frame chevron"));
    assert!(bytes.chunks(4).any(|pixel| pixel[3] != 0));
}

fn sample_specs() -> Vec<String> {
    let names = qol_config::contract::PICTURE_NAMES
        .iter()
        .map(|name| sample_spec(name));
    let families = qol_config::contract::PICTURE_FAMILIES
        .iter()
        .flat_map(|(family, choices)| {
            choices
                .iter()
                .map(move |choice| format!("{family}:{choice}"))
        });
    let marks = qol_theme::Mark::ALL
        .iter()
        .map(|mark| format!("mark:{}", mark.name()));
    names.chain(families).chain(marks).collect()
}

fn sample_spec(name: &str) -> String {
    match name {
        "icon-corner" => "icon-corner:right".to_owned(),
        "aa" => "aa:22".to_owned(),
        "desktop-theme" => "desktop-theme:slate".to_owned(),
        "web-theme" => "web-theme:slate".to_owned(),
        "swatch" => "swatch:violet".to_owned(),
        "letters" => "letters:AT".to_owned(),
        "preset" => "preset:88,92".to_owned(),
        "format" => "format:MP4".to_owned(),
        "terminal-session" => "terminal-session:claude".to_owned(),
        "local-engine" => "local-engine:onnx".to_owned(),
        "display-mode" => "display-mode:2560x1440".to_owned(),
        "switch" => "switch:toggle".to_owned(),
        other => other.to_owned(),
    }
}

#[test]
fn every_launcher_mark_renders() {
    for mark in qol_theme::Mark::ALL {
        assert!(
            qol_gpui::pictures::icon(mark.name(), mark.markup(), 0, 48).is_some(),
            "{} did not render",
            mark.name()
        );
    }
}

#[derive(Clone, Debug)]
struct Part {
    ink: [f32; 4],
    strokes: Vec<std::mem::Discriminant<resvg::tiny_skia::PathSegment>>,
    points: Vec<[f32; 2]>,
}

fn parts_of(spec: &str, context: &PictureContext) -> Vec<Part> {
    let drawing = markup(spec, context).unwrap_or_else(|| panic!("markup {spec}"));
    let tree = resvg::usvg::Tree::from_str(&drawing, &resvg::usvg::Options::default())
        .unwrap_or_else(|error| panic!("parse {spec}: {error}"));
    let mut parts = Vec::new();
    collect_parts(tree.root(), &mut parts);
    parts
}

fn collect_parts(group: &resvg::usvg::Group, parts: &mut Vec<Part>) {
    for node in group.children() {
        match node {
            resvg::usvg::Node::Group(inner) => collect_parts(inner, parts),
            resvg::usvg::Node::Path(path) => parts.push(Part {
                ink: {
                    let ink = path.abs_bounding_box();
                    [ink.left(), ink.top(), ink.right(), ink.bottom()]
                },
                strokes: path
                    .data()
                    .segments()
                    .map(|segment| std::mem::discriminant(&segment))
                    .collect(),
                points: path
                    .data()
                    .points()
                    .iter()
                    .map(|point| {
                        let to = path.abs_transform();
                        [
                            point.x * to.sx + point.y * to.kx + to.tx,
                            point.x * to.ky + point.y * to.sy + to.ty,
                        ]
                    })
                    .collect(),
            }),
            _ => {}
        }
    }
}

fn box_of(parts: &[Part]) -> [f32; 4] {
    let points = parts.iter().flat_map(|part| &part.points);
    points.fold(
        [f32::MAX, f32::MAX, f32::MIN, f32::MIN],
        |bounds, [x, y]| {
            [
                bounds[0].min(*x),
                bounds[1].min(*y),
                bounds[2].max(*x),
                bounds[3].max(*y),
            ]
        },
    )
}

fn ink_of(parts: &[Part]) -> [f32; 4] {
    let start = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    parts.iter().fold(start, |all, part| {
        let ink = part.ink;
        [
            all[0].min(ink[0]),
            all[1].min(ink[1]),
            all[2].max(ink[2]),
            all[3].max(ink[3]),
        ]
    })
}

fn placed(parts: &[Part], within: [f32; 4]) -> Vec<[f32; 2]> {
    let [left, top, right, bottom] = within;
    parts
        .iter()
        .flat_map(|part| &part.points)
        .map(|[x, y]| [(x - left) / (right - left), (y - top) / (bottom - top)])
        .collect()
}

fn is_a_thing(parts: &[Part]) -> bool {
    let bounds = box_of(parts);
    let big = bounds[2] - bounds[0] >= 18.0 && bounds[3] - bounds[1] >= 28.0;
    let inside = |at: &f32| (0.1..=0.9).contains(at);
    let inner = |[x, y]: &&[f32; 2]| inside(x) && inside(y);
    big && placed(parts, bounds).iter().any(|point| inner(&point))
}

fn same_thing(one: &[Part], other: &[Part]) -> bool {
    let near =
        |a: &[f32; 2], b: &[f32; 2]| (a[0] - b[0]).abs() < 0.07 && (a[1] - b[1]).abs() < 0.07;
    let (one_box, other_box) = (box_of(one), box_of(other));
    let (one, other) = (placed(one, one_box), placed(other, other_box));
    let alike = (shape_of(one_box) / shape_of(other_box) - 1.0).abs() < 0.2;
    alike && one.iter().zip(&other).all(|(a, b)| near(a, b))
}

fn shape_of([left, top, right, bottom]: [f32; 4]) -> f32 {
    (right - left) / (bottom - top)
}

fn holds(parts: &[Part], thing: &[Part]) -> bool {
    parts.windows(thing.len()).any(|run| {
        let same_strokes = run.iter().zip(thing).all(|(a, b)| a.strokes == b.strokes);
        same_strokes && !is_apart(box_of(run), box_of(thing)) && same_thing(run, thing)
    })
}

fn is_apart(one: [f32; 4], other: [f32; 4]) -> bool {
    one.iter().zip(other).any(|(a, b)| (a - b).abs() > 0.05)
}

#[test]
fn one_thing_has_one_size_and_one_place() {
    let context = context();
    let drawn: Vec<(String, Vec<Part>)> = sample_specs()
        .into_iter()
        .filter(|spec| !spec.starts_with("mark:"))
        .map(|spec| {
            let parts = parts_of(&spec, &context);
            (spec, parts)
        })
        .collect();
    let mut moved = Vec::new();
    for (index, (spec, parts)) in drawn.iter().enumerate() {
        for (other_spec, other) in &drawn[index + 1..] {
            if let Some([here, there]) = thing_at_two_places(parts, other) {
                moved.push(format!("{spec} {here:?} / {other_spec} {there:?}"));
            }
        }
    }
    assert!(moved.is_empty(), "{}\n{}", moved.len(), moved.join("\n"));
}

fn thing_at_two_places(one: &[Part], other: &[Part]) -> Option<[[f32; 4]; 2]> {
    for start in 0..one.len() {
        for other_start in 0..other.len() {
            let alike = one[start..]
                .iter()
                .zip(&other[other_start..])
                .take_while(|(a, b)| a.strokes == b.strokes)
                .count();
            for length in (1..=alike).rev() {
                let here = &one[start..start + length];
                let there = &other[other_start..other_start + length];
                let (at, to) = (box_of(here), box_of(there));
                let both_things = is_a_thing(here) && is_a_thing(there);
                let whole_moved = here
                    .iter()
                    .zip(there)
                    .all(|(a, b)| is_apart(box_of(slice::from_ref(a)), box_of(slice::from_ref(b))));
                if whole_moved
                    && both_things
                    && same_thing(here, there)
                    && !holds(other, here)
                    && !holds(one, there)
                {
                    return Some([at, to]);
                }
            }
        }
    }
    None
}
