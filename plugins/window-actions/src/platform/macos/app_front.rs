use std::ffi::c_void;
use std::thread::sleep;
use std::time::Instant;

use super::ax::{
    ax_bool_attr_is, frontmost_pid, ns_running_app, set_ax_bool_attr, VERIFY_INTERVAL,
    VERIFY_TIMEOUT,
};
use super::objc::{
    cfstr, msg_bool_usize, sel, AXUIElementCreateApplication, AXUIElementPerformAction, CfGuard,
};
use super::trace::timed_bool;

const FRONTMOST: &str = "AXFrontmost";

pub(super) fn activate_app(pid: i32, app: *const c_void, options: usize) -> bool {
    timed_bool("activate_app", pid, || {
        let _ = set_ax_bool_attr(app, FRONTMOST, true);
        front_through_a_fresh_element(pid);
        if wait_for_app_active(pid, app) {
            return true;
        }
        if let Some(ns_app) = ns_running_app(pid) {
            unsafe { msg_bool_usize(ns_app, sel("activateWithOptions:"), options) };
        }
        wait_for_app_active(pid, app)
    })
}

fn front_through_a_fresh_element(pid: i32) {
    let Some(app) = CfGuard::new(unsafe { AXUIElementCreateApplication(pid) }) else {
        return;
    };
    let _ = set_ax_bool_attr(app.as_const(), FRONTMOST, true);
}

pub(super) fn wait_for_app_active(pid: i32, app: *const c_void) -> bool {
    if app_is_active(pid, app) {
        return true;
    }

    let deadline = Instant::now() + VERIFY_TIMEOUT;
    while Instant::now() < deadline {
        sleep(VERIFY_INTERVAL);
        if app_is_active(pid, app) {
            return true;
        }
    }

    false
}

fn app_is_active(pid: i32, app: *const c_void) -> bool {
    frontmost_pid() == Some(pid) || ax_bool_attr_is(app, FRONTMOST, true)
}

pub(super) fn raise_window(window: *const c_void) {
    let Some(raise) = CfGuard::new(cfstr("AXRaise")) else {
        return;
    };
    unsafe {
        AXUIElementPerformAction(window, raise.as_const());
    }
}
