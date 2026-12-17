# Desktop simulation tests

Focus and window behavior is tested as plain unit tests: our real focus code runs against a simulated desktop, time is a counter, and every order of events the other programs could produce is tried in milliseconds.
A failing order prints the actors in the order they ran.
End-to-end runs in a guest stay as a few checks that the simulated rules match a real desktop.

The proposal this design comes from is the Claude Doc "Desktop simulation tests: proposal" (task 50).
This file covers its step 2: the simulated desktop with the Linux rules, and the focus calls of alt-tab and the qol-gpui popup behind one contract.

## What the guest run showed

PR #700 shipped a hand-rolled simulation of the Alt-Tab pick over a fullscreen game that takes focus late.
Before this design, its rules were checked against a real desktop.

The check ran on the Linux Mint 22.3 Cinnamon guest (`qol env up linux/mint-cinnamon`), with the released qol-tray 3.164.0 and the released alt-tab builds from the plugin registry: 0.141.0 before the fix and 0.141.1 with it.
A small X11 program stood in for the game: a fullscreen window with input hint false and `WM_TAKE_FOCUS`, which sets focus on itself with the message's timestamp 0, 10, 30 or 100 ms after the message arrives, as Wine does from the game thread.
A second program logged every `_NET_ACTIVE_WINDOW` request with its timestamp and every change of the active window.
Each trial activated the game, held Alt, opened the picker through the daemon, released Alt and read the focus owner 1.5 s later.

| Build | Trials | Focus left on the game | When |
| --- | --- | --- | --- |
| 0.141.0 | 183 | 2 | Both only in trials where the dismiss's request for the game and the activator's request for the picked window carried the same millisecond (2 of 7 such trials; 0 of 176 trials with 1 ms or more between them) |
| 0.141.1 | 60 | 0 | The game never got `WM_TAKE_FOCUS` during a pick |

The old build sent the game `WM_TAKE_FOCUS` on every pick; the fixed build on none.

The hand-rolled simulation said the old order lost focus only when the activator's clock ran behind.
The guest shows a different cause: X timestamps are milliseconds, two requests sent within one millisecond carry the same stamp, the window manager raises the second request to its last focus stamp, and the X server accepts a focus change whose stamp equals the last one.
The game's late `XSetInputFocus` then wins without any clock running behind.
The rules below encode that, and the scenario asserts both halves: shared milliseconds lose in some order, distinct milliseconds never do.

## Layout

| Path | Holds |
| --- | --- |
| `libs/windowing/src/focus/` | The contract: `FocusCall`, `FocusReply`, `FocusOps`, `FocusMachine`, `run`, and the two focus machines `HandBack` and `Activation` |
| `libs/gpui/src/popup_window/platform/linux.rs` | `PopupFocus`, the X11 `FocusOps` the popup's hand-back runs on |
| `plugins/alt-tab/src/actions/platform/linux/mod.rs` | `ActivatorFocus`, the X11 `FocusOps` the activator thread runs on |
| `libs/desktop-sim/src/world.rs` | Windows and their focus model, focus owner, last focus change, active window, focus return, window manager inbox, app inboxes, the clock |
| `libs/desktop-sim/src/platform/linux/` | `LinuxX11`, the X11 and window manager rules |
| `libs/desktop-sim/src/sim.rs` | `Sim`, which runs our machines and the desktop's actors one step at a time |
| `libs/sim/src/explore.rs` | `explore`, every order of steps, with the order that led to each end; `qol-desktop-sim` re-exports it |
| `plugins/alt-tab/src/picker/view/focus_sim.rs` | The Alt-Tab pick scenario |

`qol-desktop-sim` depends only on `qol-windowing` and `qol-sim` and is a dev-dependency of the plugins that use it.

## Focus machines

A focus hand-off is a machine that stops at every desktop call.
`resume` takes the reply to the last call and returns the next `FocusCall` or the end.
`run` drives a machine to its end against a `FocusOps` backend, which performs one call and returns its `FocusReply`.
A backend that cannot make a call returns `FocusReply::Unsupported`, never a reply that pretends it ran.

The real code and the simulation run the same machines, so the order of calls and every decision on a reply are the real ones.
Only the calls themselves differ: X11 requests in the backends, the rules below in the simulation.

`HandBack` is what the popup does when it hides: if it still holds focus, it takes the focus return, asks the window manager to activate that window and then sets focus on it directly; with no focus return, focus goes to the pointer root; if focus already moved elsewhere, it does nothing and leaves the focus return in place.

`Activation` is alt-tab's activator: it asks the window manager to activate the window, waits 16, 24, 40, 60 and 100 ms, and after each wait parks if the window is active or asks again.
A newer request during a wait ends it with that window; a failed call ends the activator.

The waits are `FocusCall::Wait`: the activator answers them from its request channel with `recv_timeout`, and the simulation answers them by moving its clock.
Passing a clock and scheduler into the other timed loops (the reassert driver, `BlurGuard`) is step 3 of the proposal.

## Linux rules

Each rule is one a bug or the guest run proved our code depends on.

- `XSetInputFocus` is ignored when its stamp is older than the last focus change or later than now; a stamp equal to the last change is accepted.
  `CurrentTime` means now.
- A request to activate a window goes to the window manager's inbox stamped with the caller's time; requests sent within one millisecond share a stamp.
- The window manager handles its inbox in order, raises a request older than its last focus stamp to that stamp, and marks the window active at once.
  A window that takes focus from the window manager gets focus with that stamp.
  A window with input hint false and `WM_TAKE_FOCUS` gets the message with that stamp instead, and sets focus on itself later, with that stamp.
- When focus moves to a managed window by other means, the window manager marks that window active.
- The window manager ignores windows it does not manage, such as the override-redirect picker.

`World::with_request_stamps(RequestStamps::DistinctMillisecond)` gives every request its own millisecond, to show which losses need a shared one.

## Exploring orders

The actors are us (our queued actions and machines), the window manager, each app that takes focus itself, and the clock.
The clock may tick a set number of times while work is pending, so stamps may or may not differ between steps.
`explore` runs a depth-first search over every order of enabled actors and skips states it has already reached, so its cost follows the number of distinct states, not the number of orders.
It stops with a panic past `max_states`, so a growing scenario fails loudly instead of slowing CI.
Each end keeps the order that reached it, and `Exploration::order_to` prints it.

## Scenarios

A scenario builds a `World`, lists our actions and asserts over the ends.
Our actions are `OurAction::SetFocusReturn` and `OurAction::Run` with a machine, in the order the real code runs them.
The Alt-Tab scenario turns the real `pick_steps` into actions: `HandFocusTo` sets the focus return, `Dismiss` runs `HandBack` for the picker, `Activate` runs `Activation` for the picked window.

alt-tab is a binary crate, so its scenario lives in a `#[cfg(test)]` module in the crate, not in `tests/sim/main.rs` as the proposal said; a plugin with a library target can use `tests/sim/main.rs`.

## Next

1. Pass a clock and scheduler into the reassert driver and the activator thread, and move `BlurGuard` onto the executor's clock.
2. Add the macOS rules (the teardown race, apps that take the front back) as `platform/macos/`, and run the Alt-Tab scenario under both rule sets.
3. Record desktop events in release builds and replay a recorded trace as a scenario.
4. Add the Windows rules once Windows has focus return or retry code worth testing.

The guest check is not automated: its programs live in the session that ran it.
A `qol flow` workflow that runs the same trials against a pull request's build is the way to keep the rules honest as they grow.
