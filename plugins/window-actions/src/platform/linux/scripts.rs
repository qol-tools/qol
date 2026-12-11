pub(super) const EXCLUDED_WINDOW_TYPE_EXPRESSION: &str =
    "win.get_window_type() === Meta.WindowType.DESKTOP \
    || win.get_window_type() === Meta.WindowType.DOCK";

fn focused_window_script(body: &str) -> String {
    format!(
        r#"
    const Meta = imports.gi.Meta;
    const win = global.display.focus_window;
    if (!win) {{
        'ERROR: No focused window';
    }} else if ({EXCLUDED_WINDOW_TYPE_EXPRESSION}) {{
        'ERROR: Focused surface is not an app window';
    }} else {{
{body}
    }}
"#
    )
}

fn snap_script(
    edge: &str,
    fraction: f64,
    requested_width: &str,
    requested_height: &str,
    target_x: &str,
    target_y: &str,
) -> String {
    let body = format!(
        r#"
        if (win.maximized_horizontally || win.maximized_vertically) {{
            win.unmaximize(3);
        }}

        const workArea = win.get_work_area_current_monitor();
        const fraction = {fraction};
        const requestedWidth = {requested_width};
        const requestedHeight = {requested_height};
        const before = win.get_frame_rect();

        win.move_resize_frame(true, before.x, before.y, requestedWidth, requestedHeight);

        const resized = win.get_frame_rect();
        const targetX = {target_x};
        const targetY = {target_y};

        win.move_frame(true, targetX, targetY);

        const actual = win.get_frame_rect();
        if (actual.x !== targetX || actual.y !== targetY) {{
            throw new Error('Failed to snap {edge}');
        }}

        'snap edge={edge} requested=' + requestedWidth + 'x' + requestedHeight
            + ' actual=' + actual.width + 'x' + actual.height
            + ' position=' + actual.x + ',' + actual.y;
"#
    );
    focused_window_script(&body)
}

pub fn snap_left_script(fraction: f64) -> String {
    snap_script(
        "left",
        fraction,
        "Math.floor(workArea.width * fraction)",
        "workArea.height",
        "workArea.x",
        "workArea.y",
    )
}

pub fn snap_right_script(fraction: f64) -> String {
    snap_script(
        "right",
        fraction,
        "Math.floor(workArea.width * fraction)",
        "workArea.height",
        "workArea.x + workArea.width - resized.width",
        "workArea.y",
    )
}

pub fn snap_bottom_script(fraction: f64) -> String {
    snap_script(
        "bottom",
        fraction,
        "workArea.width",
        "Math.floor(workArea.height * fraction)",
        "workArea.x",
        "workArea.y + workArea.height - resized.height",
    )
}

pub fn maximize_script() -> String {
    focused_window_script(
        r#"
        win.maximize(3);
        'Maximized window';
"#,
    )
}

pub fn center_script(config: &crate::config::WindowActionsConfig) -> String {
    let width = config.center_width_px.round().max(1.0);
    let height = config.center_height_px.round().max(1.0);
    let width_percent = config.center_width_percent.clamp(0.1, 1.0);
    let height_percent = config.center_height_percent.clamp(0.1, 1.0);
    let use_percent = if config.center_mode == crate::config::CenterMode::Percent {
        "true"
    } else {
        "false"
    };
    let body = format!(
        r#"
        if (win.maximized_horizontally || win.maximized_vertically) {{
            win.unmaximize(3);
        }}

        const workArea = win.get_work_area_current_monitor();
        const usePercent = {use_percent};
        const newWidth = usePercent
            ? Math.min(Math.floor(workArea.width * {width_percent}), workArea.width)
            : Math.min({width}, workArea.width);
        const newHeight = usePercent
            ? Math.min(Math.floor(workArea.height * {height_percent}), workArea.height)
            : Math.min({height}, workArea.height);
        const before = win.get_frame_rect();
        win.move_resize_frame(true, before.x, before.y, newWidth, newHeight);

        const resized = win.get_frame_rect();
        const newX = workArea.x + Math.floor((workArea.width - resized.width) / 2);
        const newY = workArea.y + Math.floor((workArea.height - resized.height) / 2);

        win.move_frame(true, newX, newY);

        const actual = win.get_frame_rect();
        if (actual.x !== newX || actual.y !== newY) {{
            throw new Error('Failed to center window');
        }}

        'Centered window actual=' + actual.width + 'x' + actual.height
            + ' position=' + actual.x + ',' + actual.y;
"#
    );
    focused_window_script(&body)
}

pub fn move_monitor_left_script() -> String {
    move_monitor_script(-1)
}

pub fn move_monitor_right_script() -> String {
    move_monitor_script(1)
}

fn move_monitor_script(delta: i32) -> String {
    let body = format!(
        r#"
        const beforeRect = win.get_frame_rect();
        const beforeWorkArea = win.get_work_area_current_monitor();
        const beforeMonitor = win.get_monitor();

        const widthRatio = beforeRect.width / beforeWorkArea.width;
        const heightRatio = beforeRect.height / beforeWorkArea.height;
        const xRatio = (beforeRect.x - beforeWorkArea.x) / beforeWorkArea.width;
        const yRatio = (beforeRect.y - beforeWorkArea.y) / beforeWorkArea.height;

        const numMonitors = global.display.get_n_monitors();
        const leftToRight = [];
        for (let index = 0; index < numMonitors; index++) {{
            leftToRight.push(index);
        }}
        leftToRight.sort((a, b) => {{
            const first = global.display.get_monitor_geometry(a);
            const second = global.display.get_monitor_geometry(b);
            return first.x - second.x || first.y - second.y;
        }});
        const beforePlace = leftToRight.indexOf(beforeMonitor);
        const targetMonitor = leftToRight[(beforePlace + {delta} + numMonitors) % numMonitors];

        win.move_to_monitor(targetMonitor);

        const afterWorkArea = win.get_work_area_current_monitor();
        const newWidth = Math.floor(afterWorkArea.width * widthRatio);
        const newHeight = Math.floor(afterWorkArea.height * heightRatio);
        const newX = afterWorkArea.x + Math.floor(afterWorkArea.width * xRatio);
        const newY = afterWorkArea.y + Math.floor(afterWorkArea.height * yRatio);

        win.move_resize_frame(true, newX, newY, newWidth, newHeight);

        'Moved from monitor ' + beforeMonitor + ' to ' + targetMonitor
            + ' | fullscreen=' + win.is_fullscreen()
            + ' | landed=' + win.get_monitor()
            + ' | xid=' + win.get_xwindow();
"#
    );
    focused_window_script(&body)
}

pub fn place_on_monitor_script(xid: u32, monitor: i32) -> String {
    format!(
        r#"
    const placed = global.get_window_actors()
        .map(actor => actor.meta_window)
        .find(candidate => candidate.get_xwindow() === {xid});
    if (!placed) {{
        'ERROR: The window to move is gone';
    }} else {{
        placed.move_to_monitor({monitor});
        'landed=' + placed.get_monitor();
    }}
"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{CenterMode, WindowActionsConfig};

    fn config() -> WindowActionsConfig {
        WindowActionsConfig {
            center_mode: CenterMode::Pixels,
            center_width_px: 1152.0,
            center_height_px: 892.0,
            center_width_percent: 0.64,
            center_height_percent: 0.79,
            snap_fraction: 0.5,
            reveal_taskbar_after_move: true,
            glide_speed_px_per_second: 1200.0,
        }
    }

    fn no_focused_window_is_guarded(script: &str) -> bool {
        let guard = script.find("'ERROR: No focused window';");
        guard
            .zip(first_window_mutation(script))
            .is_some_and(|(guard, mutation)| guard < mutation)
    }

    fn first_window_mutation(script: &str) -> Option<usize> {
        [
            script.find("win.maximize("),
            script.find("win.unmaximize("),
            script.find("win.move_frame("),
            script.find("win.move_resize_frame("),
            script.find("win.move_to_monitor("),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    fn excluded_window_types_are_guarded(script: &str) -> bool {
        let guard = script.find(EXCLUDED_WINDOW_TYPE_EXPRESSION);
        guard
            .zip(first_window_mutation(script))
            .is_some_and(|(guard, mutation)| guard < mutation)
    }

    fn action_scripts() -> Vec<(&'static str, String)> {
        vec![
            ("snap_left_script", snap_left_script(0.5)),
            ("snap_right_script", snap_right_script(0.5)),
            ("snap_bottom_script", snap_bottom_script(0.5)),
            ("center_script", center_script(&config())),
            ("maximize_script", maximize_script()),
            ("move_monitor_left_script", move_monitor_left_script()),
            ("move_monitor_right_script", move_monitor_right_script()),
        ]
    }

    #[test]
    fn monitor_moves_step_through_monitors_in_screen_order() {
        let cases = [
            (
                "left",
                move_monitor_left_script(),
                "(beforePlace + -1 + numMonitors)",
            ),
            (
                "right",
                move_monitor_right_script(),
                "(beforePlace + 1 + numMonitors)",
            ),
        ];
        for (direction, script, step) in cases {
            assert!(
                script.contains("return first.x - second.x || first.y - second.y;"),
                "{direction}: monitors must be ordered by where they sit on the desktop\n{script}",
            );
            assert!(
                script.contains(step),
                "{direction}: the step must be taken in that order, not in Muffin's index order\n{script}",
            );
            assert!(
                script.contains("win.move_to_monitor(targetMonitor);"),
                "{direction}: the window must move to the monitor picked from that order\n{script}",
            );
        }
    }

    #[test]
    fn monitor_moves_report_where_the_window_landed() {
        for script in [move_monitor_left_script(), move_monitor_right_script()] {
            for field in [
                "' | fullscreen=' + win.is_fullscreen()",
                "' | landed=' + win.get_monitor()",
                "' | xid=' + win.get_xwindow()",
            ] {
                assert!(
                    script.contains(field),
                    "the move must report {field} so a window that stayed is seen\n{script}",
                );
            }
        }
    }

    #[test]
    fn placing_a_window_names_it_by_xid_and_never_by_focus() {
        let script = place_on_monitor_script(222_298_113, 1);

        assert!(script.contains("candidate.get_xwindow() === 222298113"));
        assert!(script.contains("placed.move_to_monitor(1);"));
        assert!(script.contains("'landed=' + placed.get_monitor();"));
        assert!(
            !script.contains("focus_window"),
            "focus can change between the move and the retry\n{script}",
        );
        let gone = script.find("'ERROR: The window to move is gone';").unwrap();
        let mutation = script.find("placed.move_to_monitor(").unwrap();
        assert!(gone < mutation, "{script}");
    }

    #[test]
    fn no_focused_window_guards_every_win_dereference() {
        for (name, script) in action_scripts() {
            assert!(
                no_focused_window_is_guarded(&script),
                "{name}: `win` must not be dereferenced outside the `else` branch of the focus_window null check\n{script}",
            );
        }
    }

    #[test]
    fn desktop_and_dock_guards_precede_every_window_mutation() {
        for (name, script) in action_scripts() {
            assert!(
                excluded_window_types_are_guarded(&script),
                "{name}: desktop and dock surfaces must be rejected before mutation\n{script}",
            );
        }
    }

    #[test]
    fn snap_scripts_anchor_the_constrained_frame() {
        let cases = [
            (
                "left",
                snap_left_script(0.5),
                "const targetX = workArea.x;",
                "const targetY = workArea.y;",
            ),
            (
                "right",
                snap_right_script(0.5),
                "const targetX = workArea.x + workArea.width - resized.width;",
                "const targetY = workArea.y;",
            ),
            (
                "bottom",
                snap_bottom_script(0.5),
                "const targetX = workArea.x;",
                "const targetY = workArea.y + workArea.height - resized.height;",
            ),
        ];
        for (edge, script, target_x, target_y) in cases {
            assert!(
                script.contains("win.move_resize_frame(true, before.x, before.y"),
                "{edge}: resize must preserve position until Muffin applies size constraints\n{script}",
            );
            assert!(
                script.contains(target_x),
                "{edge}: constrained width must determine the horizontal anchor\n{script}",
            );
            assert!(
                script.contains(target_y),
                "{edge}: constrained height must determine the vertical anchor\n{script}",
            );
            assert!(
                script.contains("win.move_frame(true, targetX, targetY);"),
                "{edge}: constrained frame must be moved separately\n{script}",
            );
        }
    }

    #[test]
    fn center_script_anchors_the_constrained_frame() {
        let script = center_script(&config());

        assert!(script
            .contains("win.move_resize_frame(true, before.x, before.y, newWidth, newHeight);"));
        assert!(script.contains("const resized = win.get_frame_rect();"));
        assert!(script.contains("workArea.width - resized.width"));
        assert!(script.contains("workArea.height - resized.height"));
        assert!(script.contains("win.move_frame(true, newX, newY);"));
    }
}
