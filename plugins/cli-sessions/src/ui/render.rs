use gpui::prelude::*;
use gpui::{
    div, px, rgb, rgba, AnyElement, ClickEvent, Context, CursorStyle, KeyDownEvent, KeyUpEvent,
    SharedString, Window,
};
use qol_gpui::kit::Chip;
use qol_gpui::surface::{DragGestureState, PanelDragArea};
use qol_gpui::text::TextStyled;
use qol_gpui::theme::TextStyle;
use qol_terminal_sessions::SessionId;

use crate::session::registry::{meaningful_name, SessionState};
use crate::session::status::Status;
use crate::ui::collapse;
use crate::ui::keys::{pressed, PanelCommand, PanelMoment, PANEL};
use crate::ui::SessionsView;

const CLOSE_KEY_REASON: &str = "close-key";
const ESCAPE_REASON: &str = "escape";
const STRIP_ESCAPE_REASON: &str = "strip-escape";

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn format_elapsed(since: u64) -> String {
    let secs = now_secs().saturating_sub(since);
    if secs < 5 {
        "now".to_string()
    } else if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m", secs / 60)
    } else {
        format!("{}h", secs / 3600)
    }
}

fn is_idle(status: Status) -> bool {
    status.definition().idle
}

const MASTER_READY: &str = "master \u{00B7} ready";

fn row_colors(kit: &qol_gpui::kit::Kit, s: &SessionState) -> (u32, u32) {
    if s.is_master_ready() {
        let tone = kit.palette.accent;
        return (
            tone,
            qol_gpui::theme::translucent(tone, qol_gpui::theme::Alpha::Halo),
        );
    }
    (s.status.definition().colors)(kit)
}

fn status_dot_el(
    kit: &qol_gpui::kit::Kit,
    s: &SessionState,
    id: impl Into<gpui::ElementId>,
) -> AnyElement {
    let (tone, halo) = row_colors(kit, s);
    kit.live_dot(id, tone, halo, s.status.is_active())
}

fn live_count(rows: &[SessionState]) -> usize {
    rows.iter()
        .filter(|row| !is_idle(row.status) && !row.is_master_ready())
        .count()
}

fn header(
    rows: &[SessionState],
    view: &SessionsView,
    cx: &mut Context<SessionsView>,
) -> impl IntoElement {
    let collapsed = view.is_collapsed();
    let kit = qol_gpui::kit::kit();
    div()
        .flex_none()
        .h(px(collapse::STRIP_HEIGHT))
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .px(px(qol_gpui::theme::SPACE_PAD))
        .bg(rgb(kit.grounds.rail.bg))
        .border_b(px(qol_gpui::theme::LINE))
        .border_color(rgba(kit.washes.hairline.packed()))
        .child(
            div()
                .id("sessions-header-title")
                .flex_1()
                .h_full()
                .flex()
                .items_center()
                .cursor(CursorStyle::OpenHand)
                .when(!collapsed, |title| title.panel_drag_area())
                .when(collapsed, |title| {
                    kit.pointable(title, rgb(kit.grounds.rail.lift))
                        .panel_drag_after(&view.drag_gesture)
                        .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                            if strip_click_activates(event, &this.drag_gesture.borrow()) {
                                this.expand_panel(window, cx);
                                cx.notify();
                            }
                        }))
                })
                .child(kit.heading_title(
                    TextStyle::Heading,
                    "sessions",
                    Some("every agent lane on this machine.".into()),
                    true,
                )),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(qol_gpui::theme::SPACE_STACK))
                .child(kit.chip(
                    Chip::Count(live_count(rows), "live".into()),
                    kit.grounds.pane,
                ))
                .child(panel_controls(collapsed, cx)),
        )
}

fn empty_state() -> impl IntoElement {
    qol_gpui::kit::kit().empty(
        "No sessions running",
        Some("Sessions you start will appear here.".into()),
    )
}

fn panel_controls(collapsed: bool, cx: &mut Context<SessionsView>) -> impl IntoElement {
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(qol_gpui::theme::SPACE_STACK))
        .child(header_control(
            "toggle-panel-button",
            if collapsed {
                qol_gpui::kit::WindowControlIcon::Expand
            } else {
                qol_gpui::kit::WindowControlIcon::Collapse
            },
            |this, window, cx| {
                if this.is_collapsed() {
                    this.expand_panel(window, cx);
                } else {
                    this.collapse_panel(window, cx);
                }
                cx.notify();
            },
            cx,
        ))
        .child(header_control(
            "hide-panel-button",
            qol_gpui::kit::WindowControlIcon::Close,
            |this, window, cx| {
                this.dismiss_with_reason("hide-button", window, cx);
            },
            cx,
        ))
}

fn header_control(
    id: &'static str,
    icon: qol_gpui::kit::WindowControlIcon,
    activate: fn(&mut SessionsView, &mut Window, &mut Context<SessionsView>),
    cx: &mut Context<SessionsView>,
) -> impl IntoElement {
    let kit = qol_gpui::kit::kit();
    kit.window_control(icon)
        .id(id)
        .focusable()
        .tab_stop(true)
        .cursor(CursorStyle::PointingHand)
        .focus(|style| style.bg(rgba(kit.washes.fill_hover.packed())))
        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
            if matches!(event, ClickEvent::Mouse(_)) {
                activate(this, window, cx);
                cx.stop_propagation();
            }
        }))
        .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
            if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                if this.key_repeat_guard(&event.keystroke.key) {
                    activate(this, window, cx);
                }
                cx.stop_propagation();
            }
        }))
}

fn session_summary(s: &SessionState, cx: &mut Context<SessionsView>) -> AnyElement {
    let kit = qol_gpui::kit::kit();
    if s.is_master_ready() {
        return text_line(
            MASTER_READY.to_owned(),
            TextStyle::Detail,
            row_colors(&kit, s).0,
        )
        .h(px(qol_gpui::theme::SPACE_PAD))
        .into_any_element();
    }
    if s.status == Status::YourTurn {
        let id = s.id.clone();
        let (tone, _) = (s.status.definition().colors)(&kit);
        return div()
            .flex()
            .min_w_0()
            .h(px(qol_gpui::theme::SPACE_PAD))
            .child(
                kit.pointable(
                    kit.chip(
                        Chip::Status {
                            tone: qol_gpui::theme::StatusTone::Warning,
                            text: "your turn".into(),
                        },
                        kit.grounds.pane,
                    )
                    .child(qol_gpui::icon::icon(
                        qol_gpui::Icon::Tick,
                        qol_gpui::theme::TEXT_NANO,
                        tone,
                    ))
                    .id(SharedString::from(format!("ack-{}", s.id)))
                    .cursor(CursorStyle::PointingHand),
                    rgb(kit.grounds.pane.lift),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.acknowledge(&id);
                    cx.notify();
                    cx.stop_propagation();
                })),
            )
            .into_any_element();
    }
    text_line(
        if s.bridged && s.driving.is_empty() {
            format!("{} · delegated", s.summary)
        } else {
            s.summary.clone()
        },
        TextStyle::Detail,
        (s.status.definition().colors)(&kit).0,
    )
    .h(px(qol_gpui::theme::SPACE_PAD))
    .into_any_element()
}

fn text_line(text: String, style: TextStyle, color: u32) -> gpui::Div {
    div().flex().w_full().min_w_0().overflow_hidden().child(
        div()
            .flex_1()
            .min_w_0()
            .text(style)
            .truncate()
            .text_color(rgb(color))
            .child(text),
    )
}

fn agent_chip(
    session: &SessionState,
    index: usize,
    cx: &mut Context<SessionsView>,
) -> impl IntoElement {
    let kit = qol_gpui::kit::kit();
    let pane = kit.grounds.pane;
    let driver = session.id.clone();
    kit.pointable(
        kit.chip(
            Chip::Count(session.driving.len(), SharedString::default()),
            pane,
        ),
        rgba(pane.well_lift.packed()),
    )
    .id(("cycle-agents", index))
    .cursor(CursorStyle::PointingHand)
    .on_click(cx.listener(move |this, _, _, cx| {
        this.cycle_implementers_of(&driver, true, cx);
        cx.stop_propagation();
    }))
}

fn mail_chip(kit: &qol_gpui::kit::Kit, s: &SessionState) -> Option<gpui::Div> {
    let chip = if s.open_asks > 0 {
        Chip::Status {
            tone: qol_gpui::theme::StatusTone::Warning,
            text: format!("{} ask", s.open_asks).into(),
        }
    } else if s.unread > 0 {
        Chip::Count(s.unread, "new".into())
    } else {
        return None;
    };
    Some(kit.chip(chip, kit.grounds.pane))
}

fn session_row(
    s: &SessionState,
    selected: bool,
    index: usize,
    cx: &mut Context<SessionsView>,
) -> impl IntoElement {
    let id = s.id.clone();
    let kit = qol_gpui::kit::kit();
    let idle = is_idle(s.status);
    let name = meaningful_name(s.name.as_deref())
        .or_else(|| meaningful_name(Some(&s.project)))
        .unwrap_or(&s.tool.label)
        .to_owned();
    let row = kit
        .row_compact_described()
        .id(SharedString::from(format!("session-row-{}", s.id)))
        .group("session-row")
        .flex_none()
        .pl(px(
            qol_gpui::vertical_label::WIDTH + qol_gpui::theme::SPACE_INSET
        ))
        .pr(px(qol_gpui::theme::SPACE_PAD))
        .overflow_hidden()
        .gap(px(qol_gpui::theme::SPACE_CELL))
        .cursor(CursorStyle::PointingHand)
        .child(kit.vertical_identity_tab(s.tool.label.clone(), s.tool.accent.rgb24()))
        .child(status_dot_el(
            &kit,
            s,
            SharedString::from(format!("session-status-{}", s.id)),
        ))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(qol_gpui::theme::SPACE_STACK))
                .child(
                    text_line(
                        name,
                        TextStyle::ListName,
                        if idle {
                            kit.palette.text_secondary
                        } else {
                            kit.palette.text_primary
                        },
                    )
                    .h(px(qol_gpui::theme::SPACE_PAD)),
                )
                .child(session_summary(s, cx)),
        )
        .child(
            div()
                .flex_none()
                .min_w(px(qol_gpui::theme::HEIGHT_INLINE))
                .flex()
                .justify_end()
                .gap(px(qol_gpui::theme::SPACE_STACK))
                .children(mail_chip(&kit, s))
                .when(!s.driving.is_empty(), |slot| {
                    slot.child(agent_chip(s, index, cx))
                }),
        )
        .child(
            kit.row_metadata()
                .child(div().h(px(qol_gpui::theme::SPACE_PAD)))
                .child(
                    div()
                        .flex_none()
                        .text(TextStyle::Code)
                        .text_color(rgb(kit.palette.text_muted))
                        .child(format_elapsed(s.last_activity)),
                ),
        )
        .when(!selected, |row| row.child(kit.row_separator()))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.jump_to_session(id.clone(), "row-click", cx);
            cx.notify();
        }));
    kit.highlight(row, selected)
}

fn strip_click_activates(event: &ClickEvent, gesture: &DragGestureState) -> bool {
    let ClickEvent::Mouse(click) = event else {
        return false;
    };
    if gesture.is_moving() {
        return false;
    }
    let dx = click.up.position.x.to_f64() - click.down.position.x.to_f64();
    let dy = click.up.position.y.to_f64() - click.down.position.y.to_f64();
    (dx * dx + dy * dy).sqrt() < gesture.threshold()
}

impl SessionsView {
    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.rows();
        let order: Vec<SessionId> = rows.iter().map(|row| row.id.clone()).collect();
        let selected = self.selection().highlight_index(&order);
        let now = PanelMoment::of(&rows, selected, self.is_collapsed());
        let Some(command) = pressed(&event.keystroke, &now) else {
            return;
        };
        self.run(command, &event.keystroke.key, window, cx);
    }

    fn run(
        &mut self,
        command: PanelCommand,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match command {
            PanelCommand::NextControl => window.focus_next(),
            PanelCommand::PreviousControl => window.focus_prev(),
            PanelCommand::Unfold => {
                if self.key_repeat_guard(key) {
                    self.expand_panel(window, cx);
                    cx.notify();
                }
                cx.stop_propagation();
            }
            PanelCommand::LeaveStrip => {
                self.dismiss_with_reason(STRIP_ESCAPE_REASON, window, cx);
            }
            PanelCommand::Down => {
                self.move_selection_down();
                cx.notify();
            }
            PanelCommand::Up => {
                self.move_selection_up();
                cx.notify();
            }
            PanelCommand::NextImplementer => {
                self.cycle_implementers(true, cx);
                cx.notify();
            }
            PanelCommand::PreviousImplementer => {
                self.cycle_implementers(false, cx);
                cx.notify();
            }
            PanelCommand::Focus => {
                if self.key_repeat_guard(key) {
                    self.focus_selected(cx);
                    cx.notify();
                }
            }
            PanelCommand::Acknowledge => {
                if self.key_repeat_guard(key) {
                    self.acknowledge_selected();
                    cx.notify();
                }
            }
            PanelCommand::Wake => {
                if self.key_repeat_guard(key) {
                    self.wake_selected();
                }
            }
            PanelCommand::Fold => {
                self.collapse_panel(window, cx);
                cx.notify();
            }
            PanelCommand::Close => {
                self.dismiss_with_reason(CLOSE_KEY_REASON, window, cx);
            }
            PanelCommand::Leave => {
                self.dismiss_with_reason(ESCAPE_REASON, window, cx);
            }
        }
    }

    fn render_panel(
        &self,
        rows: &[SessionState],
        body_visible: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let order: Vec<SessionId> = rows.iter().map(|s| s.id.clone()).collect();
        let highlight = self.selection().highlight_index(&order);
        let now = PanelMoment::of(rows, highlight, self.is_collapsed());
        let is_empty = rows.is_empty();
        if body_visible {
            self.list_scroll.follow(highlight, None, px(0.));
        }
        let kit = qol_gpui::kit::kit();
        let row_count = rows.len();
        let row_els: Vec<_> = rows
            .iter()
            .filter(|_| body_visible)
            .enumerate()
            .map(|(i, s)| session_row(s, highlight == Some(i), i, cx))
            .collect();

        qol_gpui::kit::kit()
            .window()
            .id("cli-sessions")
            .track_focus(&self.focus_handle)
            .tab_stop(true)
            .flex()
            .flex_col()
            .on_key_down(cx.listener(Self::on_key))
            .on_key_up(cx.listener(|this, ev: &KeyUpEvent, _window, _cx| {
                this.key_released(&ev.keystroke.key);
            }))
            .child(header(rows, self, cx))
            .when(body_visible, |panel| {
                panel
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .child(
                                div()
                                    .id("cli-sessions-list")
                                    .size_full()
                                    .track_scroll(self.list_scroll.handle())
                                    .overflow_y_scroll()
                                    .flex()
                                    .flex_col()
                                    .when(is_empty, |d| d.child(empty_state()))
                                    .children(row_els),
                            )
                            .child(kit.scroll_cue(
                                "cli-sessions-list-bar",
                                qol_gpui::scrollbar::ScrollSource::Handle {
                                    handle: self.list_scroll.handle().clone(),
                                    children: row_count,
                                },
                                kit.grounds.pane,
                            )),
                    )
                    .child(PANEL.legend_bar(&now, f32::INFINITY))
            })
            .into_any_element()
    }
}

impl Render for SessionsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = self.rows();
        let body_visible =
            !self.is_collapsed() && window.viewport_size().height > px(collapse::STRIP_HEIGHT);
        let active = body_visible && rows.iter().any(|row| row.status.is_active());
        let content = self.render_panel(&rows, body_visible, cx);
        qol_gpui::activity_animation::ActivityAnimation::new(
            "sessions-activity-animation",
            self.is_showing() && active,
            content,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{
        point, px, Bounds, KeyboardButton, KeyboardClickEvent, Modifiers, MouseButton,
        MouseClickEvent, MouseDownEvent, MouseUpEvent,
    };

    fn mouse_down(x: f32, y: f32) -> MouseDownEvent {
        MouseDownEvent {
            button: MouseButton::Left,
            position: point(px(x), px(y)),
            modifiers: Modifiers::default(),
            click_count: 1,
            first_mouse: false,
        }
    }

    fn mouse_up(x: f32, y: f32) -> MouseUpEvent {
        MouseUpEvent {
            button: MouseButton::Left,
            position: point(px(x), px(y)),
            modifiers: Modifiers::default(),
            click_count: 1,
        }
    }

    fn mouse_click(down: (f32, f32), up: (f32, f32)) -> ClickEvent {
        ClickEvent::Mouse(MouseClickEvent {
            down: mouse_down(down.0, down.1),
            up: mouse_up(up.0, up.1),
        })
    }

    fn keyboard_click() -> ClickEvent {
        ClickEvent::Keyboard(KeyboardClickEvent {
            button: KeyboardButton::Enter,
            bounds: Bounds::new(point(px(0.0), px(0.0)), gpui::size(px(1.0), px(1.0))),
        })
    }

    fn gesture(moving: bool) -> DragGestureState {
        let mut g = DragGestureState::new(4.0);
        g.on_down(point(px(0.0), px(0.0)));
        if moving {
            g.on_move(point(px(10.0), px(0.0)), true);
        }
        g
    }

    #[test]
    fn strip_clicks_expand_only_for_still_mouse_clicks() {
        assert!(strip_click_activates(
            &mouse_click((1.0, 1.0), (1.0, 1.0)),
            &gesture(false)
        ));
        assert!(!strip_click_activates(&keyboard_click(), &gesture(false)));
        assert!(!strip_click_activates(
            &mouse_click((1.0, 1.0), (1.0, 1.0)),
            &gesture(true)
        ));
        assert!(!strip_click_activates(
            &mouse_click((0.0, 0.0), (6.0, 0.0)),
            &gesture(false)
        ));
        assert!(strip_click_activates(
            &mouse_click((0.0, 0.0), (3.0, 0.0)),
            &gesture(false)
        ));
        assert!(!strip_click_activates(
            &mouse_click((0.0, 0.0), (4.0, 0.0)),
            &gesture(false)
        ));
    }

    #[test]
    fn a_gesture_that_crossed_the_threshold_never_expands_after_release() {
        let mut g = DragGestureState::new(4.0);
        g.on_down(point(px(0.0), px(0.0)));
        assert!(g.on_move(point(px(10.0), px(0.0)), true));
        g.on_up();
        assert!(!strip_click_activates(
            &mouse_click((0.0, 0.0), (10.0, 0.0)),
            &g
        ));
        g.on_down(point(px(0.0), px(0.0)));
        g.on_up();
        assert!(strip_click_activates(
            &mouse_click((0.0, 0.0), (0.0, 0.0)),
            &g
        ));
    }

    #[test]
    fn dismiss_reasons_are_distinct_per_surface() {
        assert_eq!(CLOSE_KEY_REASON, "close-key");
        assert_eq!(ESCAPE_REASON, "escape");
        assert_eq!(STRIP_ESCAPE_REASON, "strip-escape");
        assert_ne!(ESCAPE_REASON, STRIP_ESCAPE_REASON);
    }

    fn state(status: Status) -> SessionState {
        SessionState {
            id: SessionId::new(qol_terminal_sessions::kitty::backend_id().clone(), "k1_1.3")
                .unwrap(),
            root_pid: 1,
            project: "proj".into(),
            name: None,
            cwd: "/a/b/proj".into(),
            branch: None,
            tool: qol_terminal_sessions::cli::generic_tool(),
            status,
            summary: "x".into(),
            last_activity: 0,
            screen_hash: None,
            key: None,
            master: false,
            working_since: None,
            settled_since: None,
            bridged: false,
            driving: Vec::new(),
            runtime_status: None,
            unread: 0,
            open_asks: 0,
            park: None,
        }
    }

    fn offered(rows: &[SessionState], selected: Option<usize>) -> Vec<String> {
        PANEL
            .offers(&PanelMoment::of(rows, selected, false))
            .iter()
            .map(|offer| offer.label.text().to_owned())
            .collect()
    }

    #[test]
    fn the_footer_offers_only_what_the_selected_session_answers() {
        let keyed = |key: &str, status| SessionState {
            key: Some(key.to_owned()),
            ..state(status)
        };
        let cases = [
            (Vec::new(), None, vec!["fold"]),
            (
                vec![state(Status::YourTurn)],
                Some(0),
                vec!["focus", "ack", "fold"],
            ),
            (vec![state(Status::Working)], Some(0), vec!["focus", "fold"]),
            (
                vec![keyed("lane", Status::Acknowledged)],
                Some(0),
                vec!["focus", "wake", "fold"],
            ),
            (
                vec![keyed(
                    qol_sessions_engine::SWITCHBOARD_KEY,
                    Status::Acknowledged,
                )],
                Some(0),
                vec!["focus", "fold"],
            ),
        ];
        for (rows, selected, expected) in cases {
            assert_eq!(offered(&rows, selected), expected, "{rows:?}");
        }
    }

    #[test]
    fn header_live_count_excludes_inactive_sessions() {
        let rows = vec![
            state(Status::Working),
            state(Status::NeedsYou),
            state(Status::YourTurn),
            state(Status::Unknown),
            state(Status::Acknowledged),
        ];
        assert_eq!(live_count(&rows), 3);
        assert_eq!(live_count(&[]), 0);
    }

    #[test]
    fn the_resting_master_is_left_out_of_the_live_count() {
        let master = |status| SessionState {
            master: true,
            key: Some(qol_sessions_engine::SWITCHBOARD_KEY.to_owned()),
            ..state(status)
        };
        for (status, live) in [
            (Status::YourTurn, 0),
            (Status::Acknowledged, 0),
            (Status::Unknown, 0),
            (Status::Working, 1),
            (Status::NeedsYou, 1),
        ] {
            assert_eq!(
                live_count(&[master(status), state(Status::Unknown)]),
                live,
                "{status:?}"
            );
        }
    }

    #[test]
    fn the_resting_master_wears_the_accent_and_otherwise_its_status_colors() {
        let kit = qol_gpui::kit::kit();
        let master = |status| SessionState {
            master: true,
            ..state(status)
        };
        for status in Status::ALL {
            let expected = if matches!(
                status,
                Status::YourTurn | Status::Acknowledged | Status::Unknown
            ) {
                kit.palette.accent
            } else {
                (status.definition().colors)(&kit).0
            };
            assert_eq!(row_colors(&kit, &master(status)).0, expected, "{status:?}");
            assert_eq!(
                row_colors(&kit, &state(status)).0,
                (status.definition().colors)(&kit).0,
                "{status:?}"
            );
        }
        assert_eq!(MASTER_READY, "master \u{00B7} ready");
    }
}
