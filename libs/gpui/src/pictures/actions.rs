use super::parts::{
    arrow, arrow_both, boxed, bulb, bulb_rays, camera, clock, cog, cross, glass, minus, mouse_body,
    plus, pointer, power, sun, text_row, tick, turn, waves, window_frame,
};
use super::svg::{
    self, chip_frame, circle, cone, desk_mic, dot, faint_screen, folder, line, mic, moon, path,
    rect, rune, screen, shrink, slashed, speaker, terminal, wash, FILL, SOFT,
};

const TINT: &str = " fill=\"currentColor\" fill-opacity=\".2\"";
const DASHED: &str = " stroke-dasharray=\"4 3.5\"";
const BOLD: &str = " stroke-width=\"2.4\"";

pub(super) fn markup_for(name: &str, argument: &str) -> Option<String> {
    let inner = match name {
        "window" => window(argument)?,
        "window-move" => window_move(argument)?,
        "window-glide" => window_glide(argument)?,
        "light" => light(argument)?,
        "light-preset" => bulb() + &label(77.0, 38.5, argument, 24.0),
        "bluetooth" => bluetooth(argument)?,
        "sessions" => sessions(argument)?,
        "clipboard" => clipboard(argument)?,
        "controller" => controller(argument)?,
        "brightness" => brightness(argument)?,
        "record" => record(argument)?,
        "screenshot" => screenshot(argument)?,
        "volume" => volume(argument)?,
        "listen" => listen(argument)?,
        "motion" => motion(argument)?,
        "corner" => corner(argument)?,
        "level" => level(argument.parse().ok()?),
        "view-size" => view_size(argument)?,
        "sort" => sort(argument)?,
        "wheel" => wheel(argument)?,
        "night" => night(argument)?,
        "model-family" => model_family(argument)?,
        _ => single(name)?,
    };
    Some(svg::svg(&inner))
}

fn single(name: &str) -> Option<String> {
    Some(match name {
        "run" => path("M32 12 L64 30 L32 48 Z", TINT),
        "pointer-speed" => pointer_speed(),
        "swap-buttons" => swap_buttons(),
        "mouse-scroll" => mouse_body() + &arrow_both(77.0, 14.0, 77.0, 46.0),
        "tap-click" => tap_click(),
        "touchpad" => touchpad(),
        "touchpad-scroll" => touchpad_scroll(),
        "system-settings" => screen() + &cog(48.0, 28.0),
        "folder" => folder(TINT),
        "search" => search(),
        "remove-app" => remove_app(),
        "lock" => lock(),
        "memory" => memory(),
        "speed" => speed(),
        "cursor-grow" => cursor_grow(),
        "theme-toggle" => circle(48.0, 30.0, 21.0, "") + &path("M48 9 A21 21 0 0 1 48 51 Z", FILL),
        "phone" => phone(),
        "pair-phone" => phone() + &waves(66.0, 28.0) + &plus(85.0, 28.0),
        "layout" => layout(),
        "screen-reload" => screen() + &turn(48.0, 28.0, 11.0),
        "next-output" => next_output(),
        "mic-mute" => slashed(&desk_mic(), 24.0, 8.0, 72.0, 50.0),
        "mic" => mic(),
        "speaker" => speaker(),
        "app" => app(),
        "engine" => chip_frame() + &path("M36 30 H41 L44 23 L49 37 L52 30 H60", ""),
        "terminal" => terminal(&path("M18 28 L25 34 L18 40 M30 41 H42", BOLD)),
        _ => return None,
    })
}

fn label(x: f64, y: f64, text: &str, size: f64) -> String {
    svg::text(x, y, text, size, "middle", "IBM Plex Sans, sans-serif", 600)
}

fn window(place: &str) -> Option<String> {
    Some(match place {
        "left" => {
            faint_screen() + &boxed(10.0, 6.0, 38.0, 44.0, 4.0) + &arrow(37.0, 28.0, 19.0, 28.0)
        }
        "right" => {
            faint_screen() + &boxed(48.0, 6.0, 38.0, 44.0, 4.0) + &arrow(59.0, 28.0, 77.0, 28.0)
        }
        "bottom" => {
            faint_screen() + &boxed(10.0, 28.0, 76.0, 22.0, 4.0) + &arrow(48.0, 32.5, 48.0, 45.0)
        }
        "maximize" => {
            screen()
                + &wash(10.0, 6.0, 76.0, 44.0, 4.0, 0.2)
                + &arrow(42.0, 23.0, 22.0, 14.0)
                + &arrow(54.0, 33.0, 74.0, 42.0)
        }
        "minimize" => {
            faint_screen() + &arrow(48.0, 13.0, 48.0, 33.0) + &boxed(32.0, 39.0, 32.0, 7.0, 2.0)
        }
        "restore" => {
            path(
                "M32 14 V12 A4 4 0 0 1 36 8 H78 A4 4 0 0 1 82 12 V36 A4 4 0 0 1 78 40 H68",
                SOFT,
            ) + &boxed(14.0, 19.0, 48.0, 33.0, 4.0)
                + &line(14.0, 27.0, 62.0, 27.0, "")
        }
        "center" => {
            faint_screen()
                + &boxed(31.0, 17.0, 34.0, 22.0, 3.0)
                + &path("M48 6 V12 M48 44 V50 M10 28 H24 M72 28 H86", "")
        }
        _ => return None,
    })
}

fn window_move(way: &str) -> Option<String> {
    let (to, from, tail, tip) = match way {
        "left" => (6.0, 54.0, 72.0, 24.0),
        "right" => (54.0, 6.0, 24.0, 72.0),
        _ => return None,
    };
    let ghost = " stroke-dasharray=\"3 3\" stroke-opacity=\".5\"";
    Some(
        rect(to, 8.0, 36.0, 28.0, 3.0, "")
            + &rect(from, 8.0, 36.0, 28.0, 3.0, SOFT)
            + &boxed(to + 8.0, 14.0, 20.0, 16.0, 2.0)
            + &rect(from + 8.0, 14.0, 20.0, 16.0, 2.0, ghost)
            + &arrow(tail, 48.0, tip, 48.0),
    )
}

fn window_glide(way: &str) -> Option<String> {
    Some(match way {
        "left" => {
            boxed(34.0, 17.0, 30.0, 26.0, 4.0)
                + &arrow(28.0, 30.0, 8.0, 30.0)
                + &path("M70 22 H80 M70 30 H88 M70 38 H80", SOFT)
        }
        "right" => {
            boxed(32.0, 17.0, 30.0, 26.0, 4.0)
                + &arrow(68.0, 30.0, 88.0, 30.0)
                + &path("M26 22 H16 M26 30 H8 M26 38 H16", SOFT)
        }
        "upward" => {
            boxed(32.0, 21.0, 32.0, 19.0, 4.0)
                + &arrow(48.0, 16.0, 48.0, 3.0)
                + &path("M40 45 V51 M48 45 V57 M56 45 V51", SOFT)
        }
        "downward" => {
            boxed(32.0, 20.0, 32.0, 19.0, 4.0)
                + &arrow(48.0, 44.0, 48.0, 57.0)
                + &path("M40 15 V9 M48 15 V3 M56 15 V9", SOFT)
        }
        _ => return None,
    })
}

fn light(what: &str) -> Option<String> {
    Some(match what {
        "one" => bulb(),
        "auto" => {
            bulb()
                + &path("M76 8 Q77.5 16.5 86 18 Q77.5 19.5 76 28 Q74.5 19.5 66 18 Q74.5 16.5 76 8 Z", FILL)
                + &path("M84 32 Q85 37 90 38 Q85 39 84 44 Q83 39 78 38 Q83 37 84 32 Z", FILL)
        }
        "toggle" => bulb() + &power(77.0, 31.0, 11.0),
        "brighter" => bulb() + &bulb_rays() + &plus(80.0, 32.0),
        "dimmer" => bulb() + &minus(80.0, 32.0),
        "warmer" => {
            bulb()
                + &path(
                    "M78 10 C80 18 90 22 90 34 A12 12 0 0 1 66 34 C66 28 69 25 71 21 C72 26 74 27 76 27 C79 22 76 16 78 10 Z",
                    TINT,
                )
        }
        "cooler" => {
            bulb()
                + &path(
                    "M77 16 V44 M64.9 23 L89.1 37 M89.1 23 L64.9 37 M73.5 18.5 L77 22 L80.5 18.5 M73.5 41.5 L77 38 L80.5 41.5",
                    "",
                )
        }
        "color" => {
            bulb()
                + &circle(77.0, 24.0, 7.5, TINT)
                + &circle(71.5, 34.0, 7.5, TINT)
                + &circle(82.5, 34.0, 7.5, TINT)
        }
        "brightness" => {
            bulb()
                + &line(66.0, 30.0, 90.0, 30.0, SOFT)
                + &line(66.0, 30.0, 80.0, 30.0, " stroke-width=\"3.5\"")
                + &dot(80.0, 30.0, 5.0)
        }
        "temperature" => {
            bulb()
                + &path("M73 34 V14 A4 4 0 0 1 81 14 V34 A8 8 0 1 1 73 34 Z", "")
                + &dot(77.0, 41.0, 4.5)
                + &line(77.0, 24.0, 77.0, 40.0, BOLD)
        }
        "pair" => bulb() + &waves(66.0, 28.0) + &plus(85.0, 28.0),
        "stop-pair" => bulb() + &waves(66.0, 28.0) + &rect(80.0, 23.0, 10.0, 10.0, 2.0, FILL),
        "reconnect" => bulb() + &turn(77.0, 30.0, 11.0),
        _ => return None,
    })
}

fn bluetooth(what: &str) -> Option<String> {
    let sign = rune(48.0, 30.0, 2.0);
    Some(match what {
        "device" => boxed(26.0, 5.0, 44.0, 50.0, 9.0) + &rune(48.0, 30.0, 1.5),
        "reconnect" => sign + &turn(77.0, 30.0, 11.0),
        "trusted" => {
            sign + &path(
                "M77 12 L90 16.5 V30 Q90 42 77 48 Q64 42 64 30 V16.5 Z",
                TINT,
            ) + &tick(77.0, 30.0)
        }
        "power" => sign + &power(77.0, 31.0, 11.0),
        "search" => sign + &glass(74.0, 27.0, 9.5),
        "stop-search" => sign + &slashed(&glass(74.0, 27.0, 9.5), 62.0, 42.0, 89.0, 13.0),
        _ => return None,
    })
}

fn sessions(what: &str) -> Option<String> {
    Some(match what {
        "list" => {
            boxed(12.0, 6.0, 72.0, 13.0, 3.0)
                + &rect(12.0, 23.5, 72.0, 13.0, 3.0, "")
                + &rect(12.0, 41.0, 72.0, 13.0, 3.0, "")
                + &dot(20.0, 12.5, 2.4)
                + &dot(20.0, 30.0, 2.4)
                + &dot(20.0, 47.5, 2.4)
                + &path("M28 12.5 H64 M28 30 H56 M28 47.5 H60", SOFT)
        }
        "next" => terminal(&arrow(30.0, 35.0, 66.0, 35.0)),
        "snapshot" => terminal(&camera(48.0, 36.0)),
        "switchboard" => {
            boxed(10.0, 6.0, 30.0, 19.0, 3.0)
                + &rect(56.0, 6.0, 30.0, 19.0, 3.0, "")
                + &rect(10.0, 35.0, 30.0, 19.0, 3.0, "")
                + &rect(56.0, 35.0, 30.0, 19.0, 3.0, "")
                + &path("M40 21 L48 30 L56 21 M40 39 L48 30 L56 39", "")
                + &dot(48.0, 30.0, 4.0)
        }
        _ => return None,
    })
}

fn clipboard(what: &str) -> Option<String> {
    let board = rect(27.0, 9.0, 42.0, 46.0, 4.0, "") + &boxed(38.0, 4.0, 20.0, 10.0, 3.0);
    Some(match what {
        "open" => board + &path("M35 24 H61", "") + &path("M35 33 H61 M35 42 H52", SOFT),
        "clear" => board + &cross(48.0, 34.0, 8.0),
        _ => return None,
    })
}

fn controller(what: &str) -> Option<String> {
    let pad = path(
        "M25 20 Q27 13 35 13 H61 Q69 13 71 20 L77 40 Q78 48 72 48 Q68 48 65 42 L62 38 H34 L31 42 Q28 48 24 48 Q18 48 19 40 Z",
        TINT,
    ) + &path("M34 20 V30 M29 25 H39", "")
        + &dot(64.0, 22.0, 2.2)
        + &dot(59.0, 28.0, 2.2);
    Some(match what {
        "pad" => pad,
        "fix" => pad + &tick(48.0, 49.0),
        "reclaim" => {
            pad + &path(
                "M42 55 H51 A5 5 0 0 0 51 45 H41 M44.5 41.5 L41 45 L44.5 48.5",
                "",
            )
        }
        _ => return None,
    })
}

fn brightness(what: &str) -> Option<String> {
    let mark = match what {
        "brighter" => plus(68.0, 28.0),
        "dimmer" => minus(68.0, 28.0),
        "preferred" => tick(68.0, 28.0),
        _ => return None,
    };
    Some(screen() + &sun(36.0, 28.0) + &mark)
}

fn record(what: &str) -> Option<String> {
    Some(match what {
        "area" => {
            rect(14.0, 7.0, 68.0, 46.0, 3.0, DASHED)
                + &circle(48.0, 30.0, 12.0, "")
                + &dot(48.0, 30.0, 7.0)
        }
        "screen" => screen() + &circle(48.0, 28.0, 12.0, "") + &dot(48.0, 28.0, 7.0),
        _ => return None,
    })
}

fn screenshot(what: &str) -> Option<String> {
    Some(match what {
        "area" => rect(14.0, 7.0, 68.0, 46.0, 3.0, DASHED) + &camera(48.0, 31.0),
        "screen" => screen() + &camera(48.0, 29.0),
        "preview" => {
            faint_screen()
                + &boxed(40.0, 19.0, 42.0, 27.0, 3.0)
                + &path("M44 42 L54 31 L62 38 L67 33 L78 42", "")
                + &circle(71.0, 26.0, 2.6, "")
        }
        _ => return None,
    })
}

fn volume(what: &str) -> Option<String> {
    Some(match what {
        "louder" => speaker() + &plus(82.0, 30.0),
        "quieter" => speaker() + &minus(82.0, 30.0),
        "mute" => cone() + &cross(62.0, 30.0, 7.0),
        _ => return None,
    })
}

fn listen(what: &str) -> Option<String> {
    let mark = match what {
        "start" => waves(68.0, 24.0),
        "stop" => rect(70.0, 17.0, 14.0, 14.0, 2.0, FILL),
        "toggle" => power(77.0, 28.0, 11.0),
        _ => return None,
    };
    Some(mic() + &mark)
}

fn motion(what: &str) -> Option<String> {
    Some(match what {
        "system" => {
            screen() + &dot(62.0, 28.0, 7.0) + &path("M26 20 H46 M20 28 H46 M26 36 H46", SOFT)
        }
        "on" => dot(71.0, 30.0, 11.0) + &path("M26 18 H51 M14 30 H51 M26 42 H51", ""),
        "off" => circle(48.0, 32.0, 11.0, TINT) + &line(20.0, 47.0, 76.0, 47.0, ""),
        _ => return None,
    })
}

fn corner(what: &str) -> Option<String> {
    let (x, y) = match what {
        "top-left" => (13.0, 9.0),
        "top-right" => (51.0, 9.0),
        "bottom-left" => (13.0, 29.0),
        "bottom-right" => (51.0, 29.0),
        _ => return None,
    };
    Some(faint_screen() + &boxed(x, y, 32.0, 18.0, 3.0))
}

fn level(filled: usize) -> String {
    (0..5)
        .map(|index| {
            let height = 12.0 + index as f64 * 8.0;
            let (x, y) = (15.0 + index as f64 * 14.0, 52.0 - height);
            let look = if index < filled { FILL } else { SOFT };
            rect(x, y, 10.0, height, 2.0, look)
        })
        .collect()
}

fn view_size(what: &str) -> Option<String> {
    let rows = |tops: &[f64]| tops.iter().map(|y| text_row(*y, 80.0)).collect::<String>();
    Some(match what {
        "compact" => rows(&[8.0, 15.0, 22.0, 29.0, 36.0, 43.0, 50.0]),
        "list" => rows(&[9.0, 19.5, 30.0, 40.5, 51.0]),
        "roomy" => [6.0, 23.0, 40.0]
            .into_iter()
            .map(|y| boxed(14.0, y, 14.0, 13.0, 3.0) + &line(36.0, y + 6.5, 80.0, y + 6.5, SOFT))
            .collect(),
        "icons" => [8.0, 34.0]
            .into_iter()
            .flat_map(|y| {
                [12.0, 31.5, 51.0, 70.5].map(|x| {
                    boxed(x, y, 14.0, 13.0, 3.0)
                        + &line(x + 1.0, y + 18.0, x + 13.0, y + 18.0, SOFT)
                })
            })
            .collect(),
        "big-icons" => [10.0, 52.0]
            .into_iter()
            .map(|x| boxed(x, 7.0, 34.0, 34.0, 5.0) + &line(x + 6.0, 50.0, x + 28.0, 50.0, SOFT))
            .collect(),
        _ => return None,
    })
}

fn sort(what: &str) -> Option<String> {
    let key = match what {
        "name" => label(32.0, 26.0, "A", 22.0) + &label(32.0, 52.0, "Z", 22.0),
        "size" => {
            boxed(14.0, 8.0, 44.0, 11.0, 2.0)
                + &boxed(14.0, 24.5, 30.0, 11.0, 2.0)
                + &boxed(14.0, 41.0, 16.0, 11.0, 2.0)
        }
        "modified" => clock(34.0, 30.0, 20.0),
        "kind" => {
            circle(24.0, 18.0, 9.0, TINT)
                + &boxed(39.0, 9.0, 18.0, 18.0, 2.0)
                + &path("M36 34 L47 52 H25 Z", TINT)
        }
        _ => return None,
    };
    Some(key + &arrow(76.0, 10.0, 76.0, 50.0))
}

fn wheel(what: &str) -> Option<String> {
    let mouse = mouse_body();
    Some(match what {
        "scroll" => {
            mouse + &boxed(68.0, 8.0, 21.0, 44.0, 3.0) + &arrow_both(78.5, 15.0, 78.5, 45.0)
        }
        "sideways" => {
            mouse + &boxed(67.0, 16.0, 23.0, 28.0, 3.0) + &arrow_both(70.5, 30.0, 86.5, 30.0)
        }
        "zoom" => mouse + &glass(77.0, 27.0, 8.5) + &path("M77 23 V31 M73 27 H81", ""),
        "step" => {
            mouse
                + &rect(67.0, 14.0, 10.0, 20.0, 2.0, SOFT)
                + &boxed(80.0, 14.0, 10.0, 20.0, 2.0)
                + &arrow_both(67.0, 45.0, 90.0, 45.0)
        }
        "nothing" => slashed(&mouse_body(), 22.0, 8.0, 74.0, 52.0),
        _ => return None,
    })
}

fn night(what: &str) -> Option<String> {
    Some(match what {
        "toggle" => screen() + &moon(48.0, 28.0, 1.6, ""),
        "take-over" => {
            moon(18.0, 30.0, 1.6, "")
                + &arrow(53.0, 30.0, 35.0, 30.0)
                + &rect(57.0, 14.0, 30.0, 32.0, 3.0, SOFT)
                + &line(57.0, 22.0, 87.0, 22.0, SOFT)
        }
        "leave-alone" => window_frame() + &moon(48.0, 34.0, 1.6, ""),
        _ => return None,
    })
}

fn model_family(what: &str) -> Option<String> {
    Some(match what {
        "transducer" => [22.0, 15.0, 8.0, 4.0, 8.0, 15.0, 22.0]
            .into_iter()
            .enumerate()
            .map(|(index, reach)| {
                let x = 15.0 + index as f64 * 11.0;
                line(x, 30.0 - reach, x, 30.0 + reach, " stroke-width=\"3.5\"")
            })
            .collect(),
        "nemo-transducer" => {
            path("M28 52 V27 A15 15 0 0 1 57 22 L68 28 Q69 38 58 36 V52", TINT) + &dot(46.0, 24.0, 2.6)
        }
        "whisper" => {
            path("M18 10 H78 A5 5 0 0 1 83 15 V37 A5 5 0 0 1 78 42 H42 L30 53 V42 H18 A5 5 0 0 1 13 37 V15 A5 5 0 0 1 18 10 Z", "")
                + &dot(34.0, 26.0, 2.6)
                + &dot(48.0, 26.0, 2.6)
                + &dot(62.0, 26.0, 2.6)
        }
        "sense-voice" => {
            circle(48.0, 30.0, 23.0, TINT)
                + &dot(40.0, 24.0, 2.6)
                + &dot(56.0, 24.0, 2.6)
                + &path("M37 35 Q48 47 59 35", "")
        }
        "paraformer" => [14.0, 38.0, 62.0]
            .into_iter()
            .map(|x| path(&format!("M{} 12 H{} L{} 48 H{x} Z", x + 8.0, x + 22.0, x + 14.0), TINT))
            .collect(),
        "nemo-ctc" => {
            boxed(8.0, 21.0, 18.0, 18.0, 3.0)
                + &rect(29.0, 21.0, 18.0, 18.0, 3.0, DASHED)
                + &boxed(50.0, 21.0, 18.0, 18.0, 3.0)
                + &rect(71.0, 21.0, 18.0, 18.0, 3.0, DASHED)
        }
        "moonshine" => {
            moon(24.0, 30.0, 1.6, "") + &path("M46 30 L51 22 L57 40 L63 18 L69 38 L74 30 H80", "")
        }
        _ => return None,
    })
}

fn touchpad() -> String {
    boxed(15.0, 7.0, 66.0, 46.0, 7.0) + &path("M15 41 H81 M48 41 V53", "")
}

fn tap_click() -> String {
    touchpad()
        + &dot(48.0, 24.0, 3.2)
        + &circle(48.0, 24.0, 7.5, "")
        + &circle(48.0, 24.0, 12.5, SOFT)
}

fn touchpad_scroll() -> String {
    touchpad() + &dot(33.0, 24.0, 4.0) + &dot(45.0, 24.0, 4.0) + &arrow_both(62.0, 11.0, 62.0, 37.0)
}

fn pointer_speed() -> String {
    mouse_body() + &path("M13 18 H27 M6 30 H27", "") + &path("M18 42 H27", SOFT)
}

fn swap_buttons() -> String {
    let filled = path(
        "M48 5 A15 15 0 0 1 63 20 V23 H48 Z",
        " fill=\"currentColor\" fill-opacity=\".6\" stroke=\"none\"",
    );
    mouse_body() + &filled + &arrow(28.0, 14.0, 10.0, 14.0) + &arrow(68.0, 14.0, 86.0, 14.0)
}

fn search() -> String {
    boxed(8.0, 15.0, 80.0, 30.0, 6.0)
        + &glass(24.0, 28.0, 6.0)
        + &path("M42 23 V37", BOLD)
        + &line(50.0, 30.0, 76.0, 30.0, SOFT)
}

fn remove_app() -> String {
    boxed(10.0, 13.0, 34.0, 34.0, 8.0)
        + &path(
            "M58 17 H86 M68 17 V12 H76 V17 M61 17 L63.5 49 H80.5 L83 17",
            "",
        )
        + &path("M69 25 V41 M75 25 V41", SOFT)
}

fn lock() -> String {
    boxed(29.0, 26.0, 38.0, 28.0, 5.0)
        + &path("M37 26 V17 A11 11 0 0 1 59 17 V26", "")
        + &dot(48.0, 37.0, 3.4)
        + &line(48.0, 37.0, 48.0, 45.0, BOLD)
}

fn memory() -> String {
    let chips = [15.0, 32.5, 50.0, 67.5]
        .map(|x| boxed(x, 19.0, 13.0, 13.0, 1.5))
        .concat();
    rect(8.0, 13.0, 80.0, 27.0, 3.0, "")
        + &chips
        + &path(
            "M16 40 V47 M26 40 V47 M36 40 V47 M46 40 V47 M56 40 V47 M66 40 V47 M76 40 V47",
            "",
        )
}

fn speed() -> String {
    path("M20.7 47.6 A29 29 0 1 1 75.3 47.6", "")
        + &path("M48 15 V20 M26 38 H31 M65 38 H70 M32.4 22.4 L36 26", SOFT)
        + &line(48.0, 38.0, 62.0, 23.0, BOLD)
        + &dot(48.0, 38.0, 4.0)
}

fn cursor_grow() -> String {
    pointer(12.0, 24.0, 0.9, "") + &arrow(28.0, 31.0, 44.0, 31.0) + &pointer(56.0, 8.0, 2.7, TINT)
}

fn phone() -> String {
    boxed(33.0, 4.0, 30.0, 52.0, 5.0) + &line(44.0, 49.0, 52.0, 49.0, "")
}

fn layout() -> String {
    boxed(6.0, 18.0, 46.0, 28.0, 3.0)
        + &rect(58.0, 6.0, 32.0, 40.0, 3.0, "")
        + &label(29.0, 38.0, "1", 16.0)
        + &label(74.0, 32.0, "2", 16.0)
        + &line(6.0, 54.0, 90.0, 54.0, SOFT)
}

fn next_output() -> String {
    shrink(
        &(cone() + &path("M56 22 Q62 30 56 38", "")),
        0.8,
        42.0,
        30.0,
        17.5,
        30.0,
    ) + &arrow(37.0, 30.0, 52.0, 30.0)
        + &shrink(&svg::cans(), 0.55, 48.0, 27.0, 73.0, 30.0)
}

fn app() -> String {
    window_frame()
        + &dot(16.0, 12.5, 1.4)
        + &dot(21.0, 12.5, 1.4)
        + &path("M42 43 V26 L58 23 V40", "")
        + &dot(39.0, 43.0, 3.2)
        + &dot(55.0, 40.0, 3.2)
}
