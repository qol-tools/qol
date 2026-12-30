use super::parts::{
    arrow, arrow_both, boxed, bulb, bulb_rays, camera, clock, cog, cone, cross, glass, minus,
    mouse_body, plus, pointer, power, sun, text_row, tick, turn, waves,
};
use super::svg::{
    self, chip_frame, circle, desk_mic, dot, folder, line, mic, moon, path, rect, rune, screen,
    shrink, slashed, speaker, terminal, FILL, SOFT,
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
        "light-preset" => bulb(32.0) + &label(70.0, 38.5, argument, 24.0),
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
        "run" => path("M36 12 L68 30 L36 48 Z", TINT),
        "pointer-speed" => pointer_speed(),
        "swap-buttons" => swap_buttons(),
        "mouse-scroll" => mouse_body(21.0) + &arrow_both(68.0, 14.0, 68.0, 46.0),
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
        "phone" => shrink(&phone(), 1.0, 35.0, 30.0, 48.0, 30.0),
        "pair-phone" => phone() + &waves(57.0, 30.0) + &plus(82.0, 30.0),
        "layout" => layout(),
        "screen-reload" => screen() + &turn(48.0, 28.0, 11.0),
        "next-output" => next_output(),
        "mic-mute" => slashed(&desk_mic(6.0), 24.0, 8.0, 72.0, 50.0),
        "mic" => mic(0.0),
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

fn desk() -> String {
    rect(8.0, 6.0, 80.0, 48.0, 4.0, SOFT)
}

fn window(place: &str) -> Option<String> {
    Some(match place {
        "left" => desk() + &boxed(8.0, 6.0, 40.0, 48.0, 4.0) + &arrow(36.0, 30.0, 18.0, 30.0),
        "right" => desk() + &boxed(48.0, 6.0, 40.0, 48.0, 4.0) + &arrow(60.0, 30.0, 78.0, 30.0),
        "bottom" => desk() + &boxed(8.0, 30.0, 80.0, 24.0, 4.0) + &arrow(48.0, 35.0, 48.0, 48.0),
        "maximize" => {
            boxed(8.0, 6.0, 80.0, 48.0, 4.0)
                + &arrow(42.0, 25.0, 22.0, 15.0)
                + &arrow(54.0, 35.0, 74.0, 45.0)
        }
        "minimize" => {
            rect(20.0, 6.0, 56.0, 32.0, 4.0, SOFT)
                + &arrow(48.0, 16.0, 48.0, 42.0)
                + &boxed(32.0, 47.0, 32.0, 7.0, 2.0)
        }
        "restore" => {
            path(
                "M32 14 V12 A4 4 0 0 1 36 8 H78 A4 4 0 0 1 82 12 V36 A4 4 0 0 1 78 40 H68",
                SOFT,
            ) + &boxed(14.0, 19.0, 48.0, 33.0, 4.0)
                + &line(14.0, 27.0, 62.0, 27.0, "")
        }
        "center" => {
            desk()
                + &boxed(30.0, 19.0, 36.0, 22.0, 3.0)
                + &path("M48 6 V13 M48 47 V54 M8 30 H23 M73 30 H88", "")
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
        "one" => bulb(48.0),
        "auto" => {
            bulb(38.0)
                + &path("M68 8 Q69.5 16.5 78 18 Q69.5 19.5 68 28 Q66.5 19.5 58 18 Q66.5 16.5 68 8 Z", FILL)
                + &path("M76 32 Q77 37 82 38 Q77 39 76 44 Q75 39 70 38 Q75 37 76 32 Z", FILL)
        }
        "toggle" => bulb(30.0) + &power(70.0, 31.0, 11.0),
        "brighter" => bulb(32.0) + &bulb_rays(32.0) + &plus(76.0, 30.0),
        "dimmer" => bulb(32.0) + &minus(70.0, 30.0),
        "warmer" => {
            bulb(30.0)
                + &path(
                    "M70 10 C72 18 82 22 82 34 A12 12 0 0 1 58 34 C58 28 61 25 63 21 C64 26 66 27 68 27 C71 22 68 16 70 10 Z",
                    TINT,
                )
        }
        "cooler" => {
            bulb(30.0)
                + &path(
                    "M70 14 V46 M56.1 22 L83.9 38 M83.9 22 L56.1 38 M66 17 L70 21 L74 17 M66 43 L70 39 L74 43",
                    "",
                )
        }
        "color" => {
            bulb(28.0)
                + &circle(70.0, 23.0, 9.0, TINT)
                + &circle(63.5, 35.0, 9.0, TINT)
                + &circle(76.5, 35.0, 9.0, TINT)
        }
        "brightness" => {
            bulb(28.0)
                + &line(52.0, 30.0, 88.0, 30.0, SOFT)
                + &line(52.0, 30.0, 74.0, 30.0, " stroke-width=\"3.5\"")
                + &dot(74.0, 30.0, 6.0)
        }
        "temperature" => {
            bulb(30.0)
                + &path("M66 34 V14 A4 4 0 0 1 74 14 V34 A8 8 0 1 1 66 34 Z", "")
                + &dot(70.0, 41.0, 4.5)
                + &line(70.0, 24.0, 70.0, 40.0, BOLD)
        }
        "pair" => bulb(26.0) + &waves(48.0, 28.0) + &plus(78.0, 28.0),
        "stop-pair" => bulb(26.0) + &waves(48.0, 28.0) + &rect(71.0, 21.0, 14.0, 14.0, 2.0, FILL),
        "reconnect" => bulb(30.0) + &turn(70.0, 30.0, 12.0),
        _ => return None,
    })
}

fn bluetooth(what: &str) -> Option<String> {
    let sign = rune(30.0, 30.0, 2.0);
    Some(match what {
        "device" => boxed(26.0, 5.0, 44.0, 50.0, 9.0) + &rune(48.0, 30.0, 1.5),
        "reconnect" => sign + &turn(68.0, 30.0, 12.0),
        "trusted" => {
            sign + &path("M68 12 L83 17 V30 Q83 43 68 49 Q53 43 53 30 V17 Z", TINT)
                + &tick(68.0, 30.0)
        }
        "power" => sign + &power(68.0, 31.0, 12.0),
        "search" => sign + &glass(66.0, 27.0, 11.0),
        "stop-search" => sign + &slashed(&glass(66.0, 27.0, 11.0), 51.0, 46.0, 85.0, 12.0),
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
        "M22 20 Q24 13 32 13 H58 Q66 13 68 20 L74 40 Q75 48 69 48 Q65 48 62 42 L59 38 H31 L28 42 Q25 48 21 48 Q15 48 16 40 Z",
        TINT,
    ) + &path("M31 20 V30 M26 25 H36", "")
        + &dot(61.0, 22.0, 2.2)
        + &dot(56.0, 28.0, 2.2);
    Some(match what {
        "pad" => pad,
        "fix" => shrink(&pad, 0.9, 45.0, 30.0, 34.0, 30.0) + &tick(80.0, 30.0),
        "reclaim" => {
            shrink(&pad, 0.9, 45.0, 30.0, 34.0, 30.0)
                + &path("M72 38 H80 A8 8 0 0 0 80 22 H71 M76 17 L71 22 L76 27", "")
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
            desk()
                + &boxed(40.0, 22.0, 42.0, 27.0, 3.0)
                + &path("M44 45 L54 34 L62 41 L67 36 L78 45", "")
                + &circle(71.0, 29.0, 2.6, "")
        }
        _ => return None,
    })
}

fn volume(what: &str) -> Option<String> {
    Some(match what {
        "louder" => cone(12.0) + &waves(39.0, 30.0) + &plus(74.0, 30.0),
        "quieter" => cone(12.0) + &waves(39.0, 30.0) + &minus(74.0, 30.0),
        "mute" => cone(24.0) + &cross(66.0, 30.0, 8.0),
        _ => return None,
    })
}

fn listen(what: &str) -> Option<String> {
    let mark = match what {
        "start" => waves(56.0, 24.0),
        "stop" => rect(59.0, 17.0, 16.0, 16.0, 2.0, FILL),
        "toggle" => power(69.0, 28.0, 11.0),
        _ => return None,
    };
    Some(mic(-16.0) + &mark)
}

fn motion(what: &str) -> Option<String> {
    Some(match what {
        "system" => {
            screen() + &dot(62.0, 28.0, 7.0) + &path("M26 20 H46 M20 28 H46 M26 36 H46", SOFT)
        }
        "on" => dot(68.0, 30.0, 11.0) + &path("M22 18 H48 M10 30 H48 M22 42 H48", ""),
        "off" => circle(48.0, 32.0, 11.0, TINT) + &line(20.0, 47.0, 76.0, 47.0, ""),
        _ => return None,
    })
}

fn corner(what: &str) -> Option<String> {
    let (x, y) = match what {
        "top-left" => (13.0, 11.0),
        "top-right" => (51.0, 11.0),
        "bottom-left" => (13.0, 31.0),
        "bottom-right" => (51.0, 31.0),
        _ => return None,
    };
    Some(desk() + &boxed(x, y, 32.0, 18.0, 3.0))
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
    let mouse = mouse_body(12.0);
    Some(match what {
        "scroll" => {
            mouse + &boxed(56.0, 8.0, 28.0, 44.0, 3.0) + &arrow_both(70.0, 15.0, 70.0, 45.0)
        }
        "sideways" => {
            mouse + &boxed(50.0, 16.0, 40.0, 28.0, 3.0) + &arrow_both(56.0, 30.0, 84.0, 30.0)
        }
        "zoom" => mouse + &glass(66.0, 27.0, 12.0) + &path("M66 21.5 V32.5 M60.5 27 H71.5", ""),
        "step" => {
            mouse
                + &rect(49.0, 14.0, 18.0, 20.0, 2.0, SOFT)
                + &boxed(73.0, 14.0, 18.0, 20.0, 2.0)
                + &arrow_both(54.0, 45.0, 86.0, 45.0)
        }
        "nothing" => slashed(&mouse_body(33.0), 22.0, 8.0, 74.0, 52.0),
        _ => return None,
    })
}

fn night(what: &str) -> Option<String> {
    Some(match what {
        "toggle" => screen() + &moon(48.0, 28.0, 1.7, ""),
        "take-over" => {
            moon(22.0, 30.0, 1.9, "")
                + &arrow(56.0, 30.0, 38.0, 30.0)
                + &rect(60.0, 14.0, 30.0, 32.0, 3.0, SOFT)
                + &line(60.0, 22.0, 90.0, 22.0, SOFT)
        }
        "leave-alone" => {
            boxed(18.0, 7.0, 60.0, 46.0, 4.0)
                + &line(18.0, 16.0, 78.0, 16.0, "")
                + &moon(48.0, 34.0, 1.6, "")
        }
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
            path("M34 52 V27 A15 15 0 0 1 63 22 L74 28 Q75 38 64 36 V52", TINT) + &dot(52.0, 24.0, 2.6)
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
            moon(28.0, 30.0, 2.2, "") + &path("M50 30 L55 22 L61 40 L67 18 L73 38 L78 30 H84", "")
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
    mouse_body(50.0) + &path("M14 18 H40 M6 30 H40", "") + &path("M20 42 H40", SOFT)
}

fn swap_buttons() -> String {
    let filled = path(
        "M48 5 A15 15 0 0 1 63 20 V23 H48 Z",
        " fill=\"currentColor\" fill-opacity=\".6\" stroke=\"none\"",
    );
    shrink(&(mouse_body(33.0) + &filled), 0.8, 48.0, 30.0, 48.0, 36.0)
        + &path("M34 13 Q48 -2 62 13 M34 6 V13 H41 M62 6 V13 H55", "")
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
    boxed(20.0, 4.0, 30.0, 52.0, 5.0) + &line(31.0, 49.0, 39.0, 49.0, "")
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
        &(cone(22.0) + &path("M50 22 Q56 30 50 38", "")),
        0.8,
        36.0,
        30.0,
        20.0,
        30.0,
    ) + &arrow(40.0, 30.0, 55.0, 30.0)
        + &shrink(&svg::cans(), 0.55, 48.0, 30.0, 76.0, 30.0)
}

fn app() -> String {
    boxed(12.0, 7.0, 72.0, 46.0, 4.0)
        + &line(12.0, 17.0, 84.0, 17.0, "")
        + &dot(18.0, 12.0, 1.4)
        + &dot(23.0, 12.0, 1.4)
        + &path("M42 43 V26 L58 23 V40", "")
        + &dot(39.0, 43.0, 3.2)
        + &dot(55.0, 40.0, 3.2)
}
