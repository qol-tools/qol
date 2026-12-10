use qol_windowing::focus::{FocusCall, FocusReply, FocusTarget};

use super::LinuxX11;
use crate::platform::DesktopRules;
use crate::world::{ManagerEvent, SimWindow, World};

const POPUP: u32 = 1;
const GAME: u32 = 2;
const EDITOR: u32 = 3;

fn desktop() -> World {
    World::new(
        &[
            SimWindow::popup(POPUP),
            SimWindow::late_focus_grabber(GAME),
            SimWindow::managed(EDITOR),
        ],
        POPUP,
    )
}

fn manager_runs_all(world: &mut World) {
    while LinuxX11::manager_step(world) {}
}

#[test]
fn x_ignores_a_focus_change_stamped_before_the_last_change_or_after_now() {
    let cases = [
        ("older stamp ignored", 5, 4, Some(POPUP)),
        ("same stamp accepted", 5, 5, Some(EDITOR)),
        ("newer stamp accepted", 5, 6, Some(EDITOR)),
        ("future stamp ignored", 5, 9, Some(POPUP)),
    ];
    for (case, last_change, stamp, focus) in cases {
        let mut world = desktop();
        world.now = 8;
        world.last_focus_change = last_change;
        world.manager_inbox.push_back(ManagerEvent::Activate {
            window: EDITOR,
            stamp,
        });
        world.manager_last_focus_stamp = 0;
        manager_runs_all(&mut world);
        assert_eq!(world.focused_window(), focus, "case: {case}");
    }
}

#[test]
fn the_window_manager_raises_an_old_request_to_its_last_focus_stamp() {
    let mut world = desktop();
    world.now = 10;
    world.manager_last_focus_stamp = 7;
    world.last_focus_change = 7;
    world.manager_inbox.push_back(ManagerEvent::Activate {
        window: EDITOR,
        stamp: 3,
    });
    manager_runs_all(&mut world);
    assert_eq!(world.focused_window(), Some(EDITOR));
    assert_eq!(world.last_focus_change, 7);
}

#[test]
fn a_late_focus_grabber_takes_focus_with_the_managers_stamp_unless_focus_moved_later() {
    let cases = [
        ("nothing moved focus after the stamp", None, Some(GAME)),
        ("focus moved in the same millisecond", Some(0), Some(GAME)),
        ("focus moved a millisecond later", Some(1), Some(EDITOR)),
    ];
    for (case, editor_after, focus) in cases {
        let mut world = desktop().with_active(POPUP);
        world.now = 20;
        LinuxX11::perform(&mut world, FocusCall::RequestActivation(GAME));
        manager_runs_all(&mut world);
        assert_eq!(world.active, Some(GAME), "case: {case}");
        if let Some(later) = editor_after {
            world.now += later;
            LinuxX11::perform(
                &mut world,
                FocusCall::SetInputFocus(FocusTarget::Window(EDITOR)),
            );
        }
        assert!(LinuxX11::app_step(&mut world, 0), "case: {case}");
        assert_eq!(world.focused_window(), focus, "case: {case}");
    }
}

#[test]
fn the_window_manager_marks_active_the_window_an_app_focused_itself() {
    let mut world = desktop().with_active(EDITOR);
    world.now = 5;
    world.take_focus_inboxes[0].1.push_back(5);
    assert!(LinuxX11::app_step(&mut world, 0));
    assert_eq!(world.active, Some(EDITOR));
    manager_runs_all(&mut world);
    assert_eq!(world.active, Some(GAME));
}

#[test]
fn the_window_manager_ignores_unmanaged_popups() {
    let mut world = desktop().with_active(EDITOR);
    world.now = 5;
    assert_eq!(
        LinuxX11::perform(&mut world, FocusCall::RequestActivation(POPUP)),
        FocusReply::Sent
    );
    manager_runs_all(&mut world);
    assert_eq!(world.active, Some(EDITOR));
    assert_eq!(world.focused_window(), Some(POPUP));
}
