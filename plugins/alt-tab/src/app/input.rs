use crate::actions;
use crate::picker::layout::picker_layout;
use crate::picker::{AltTabApp, PICKER_VISIBLE};
use gpui::{Context, Keystroke, Modifiers, Window};

use super::keys::{PickerCommand, PickerMoment, FOOTER, HEADER};

pub(crate) fn handle_key_down(
    this: &mut AltTabApp,
    event: &gpui::KeyDownEvent,
    window: &mut Window,
    cx: &mut Context<AltTabApp>,
) {
    let visible = PICKER_VISIBLE.load(std::sync::atomic::Ordering::Relaxed);
    #[cfg(debug_assertions)]
    let focused = this.focus_handle.is_focused(window);
    #[cfg(debug_assertions)]
    log::debug!(
        "key_down: key={:?} alt={} shift={}",
        event.keystroke.key,
        event.keystroke.modifiers.alt,
        event.keystroke.modifiers.shift,
    );
    // A missing KEY_RECV while the picker is open and cannot cycle means keys
    // never reached us: the window is visible but not the key window (the
    // activation race left a sibling app frontmost), not an input-logic bug.
    #[cfg(debug_assertions)]
    qol_runtime::probe!(
        "KEY_RECV",
        "key={:?} shift={} selected={:?} visible={} focus={}",
        event.keystroke.key,
        event.keystroke.modifiers.shift,
        this.delegate.read(cx).selected_index,
        visible,
        focused,
    );
    if !visible {
        return;
    }
    let stroke = Keystroke {
        modifiers: Modifiers {
            shift: event.keystroke.modifiers.shift,
            ..Modifiers::default()
        },
        ..event.keystroke.clone()
    };
    let now = PickerMoment::of(this.delegate.read(cx));
    let command = HEADER
        .action(&stroke, &now)
        .or_else(|| FOOTER.action(&stroke, &now));
    if let Some(command) = command {
        run(this, command, window, cx);
    }
}

fn run(
    this: &mut AltTabApp,
    command: PickerCommand,
    window: &mut Window,
    cx: &mut Context<AltTabApp>,
) {
    match command {
        PickerCommand::Dismiss => this.dismiss("key/escape", window, cx),
        PickerCommand::Activate => this.activate_and_dismiss("key/enter", window, cx),
        PickerCommand::CloseWindow => on_close(this, window, cx),
        PickerCommand::QuitApp => on_quit(this, window, cx),
        PickerCommand::Minimize => on_minimize(this, window, cx),
        PickerCommand::Next => on_tab(this, false, cx),
        PickerCommand::Previous => on_tab(this, true, cx),
        PickerCommand::Right => on_arrow(this, "arrow-right", |s, c| s.select_right(c), window, cx),
        PickerCommand::Left => on_arrow(this, "arrow-left", |s, c| s.select_left(c), window, cx),
        PickerCommand::Down => on_arrow(this, "arrow-down", |s, c| s.select_down(c), window, cx),
        PickerCommand::Up => on_arrow(this, "arrow-up", |s, c| s.select_up(c), window, cx),
    }
}

fn on_close(this: &mut AltTabApp, window: &mut Window, cx: &mut Context<AltTabApp>) {
    let Some(win_id) = selected_window_id(this, cx) else {
        return;
    };
    let app_name = this
        .delegate
        .read(cx)
        .windows
        .iter()
        .find(|w| w.id == win_id)
        .map(|w| w.app_name.clone());
    match actions::close_window(win_id) {
        actions::CloseWindowResult::ClosedWindow => {
            this.forget_window(win_id, window, cx);
        }
        actions::CloseWindowResult::CloseRequested => {}
        actions::CloseWindowResult::QuitApp => {
            if let Some(name) = app_name {
                this.delegate
                    .update(cx, |s, ctx| s.remove_app_windows(&name, ctx, Some(window)));
            }
        }
        actions::CloseWindowResult::Unsupported => {}
    }
    cx.notify();
}

fn on_quit(this: &mut AltTabApp, window: &mut Window, cx: &mut Context<AltTabApp>) {
    let Some(win_id) = selected_window_id(this, cx) else {
        return;
    };
    let app_name = this
        .delegate
        .read(cx)
        .windows
        .iter()
        .find(|w| w.id == win_id)
        .map(|w| w.app_name.clone());
    actions::quit_app(win_id);
    if let Some(name) = app_name {
        this.delegate
            .update(cx, |s, ctx| s.remove_app_windows(&name, ctx, Some(window)));
    }
    cx.notify();
}

fn on_minimize(this: &mut AltTabApp, window: &mut Window, cx: &mut Context<AltTabApp>) {
    let Some(win_id) = selected_window_id(this, cx) else {
        return;
    };
    actions::minimize_window_by_id(win_id);
    this.delegate
        .update(cx, |s, ctx| s.mark_minimized(win_id, ctx, Some(window)));
    cx.notify();
}

fn on_tab(this: &mut AltTabApp, reverse: bool, cx: &mut Context<AltTabApp>) {
    let from = this.delegate.read(cx).selected_index;
    this.delegate.update(cx, |s, _| {
        if reverse {
            s.select_prev();
        } else {
            s.select_next();
        }
    });
    this.mark_cycle(if reverse { "shift-tab" } else { "tab" }, from);
    cx.notify();
}

fn on_arrow(
    this: &mut AltTabApp,
    method: &'static str,
    nav: impl FnOnce(&mut crate::picker::state::PickerState, usize),
    _window: &Window,
    cx: &mut Context<AltTabApp>,
) {
    let state = this.delegate.read(cx);
    let layout = picker_layout(
        state.windows.len().max(1),
        state.max_columns,
        state.layout_budget,
        state.show_hotkey_hints,
        state.card_scale,
        state.card_padding,
        state.dynamic_card_scale,
    );
    let from = state.selected_index;
    this.delegate.update(cx, |s, _| nav(s, layout.columns));
    #[cfg(debug_assertions)]
    {
        let state = this.delegate.read(cx);
        qol_runtime::probe!(
            "NAV_GRID",
            "method={} from={:?} to={:?} cols={} count={} scale={} dynamic={} padding={} budget={:?}",
            method,
            from,
            state.selected_index,
            layout.columns,
            state.windows.len(),
            state.card_scale,
            state.dynamic_card_scale,
            state.card_padding,
            state.layout_budget,
        );
    }
    this.mark_cycle(method, from);
    cx.notify();
}

fn selected_window_id(this: &AltTabApp, cx: &Context<AltTabApp>) -> Option<u32> {
    this.delegate.read(cx).selected_window_id()
}
