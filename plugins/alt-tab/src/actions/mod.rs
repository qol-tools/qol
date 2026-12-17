mod front;
mod platform;

pub use platform::CloseWindowResult;

pub fn activate_window(window_id: u32, title: &str) {
    front::bring_to_front(window_id, title)
}

pub fn cancel_pending_activation() {
    front::cancel_pending()
}

pub fn close_window(window_id: u32) -> CloseWindowResult {
    platform::close_window(window_id)
}

pub fn quit_app(window_id: u32) {
    platform::quit_app(window_id)
}

pub fn destroyed_windows() -> Option<futures::channel::mpsc::UnboundedReceiver<u32>> {
    platform::destroyed_windows()
}

pub fn minimize_window_by_id(window_id: u32) {
    platform::minimize_window_by_id(window_id)
}
