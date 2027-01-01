use std::io;
use std::os::fd::AsFd;
use std::time::Instant;

use rustix::event::{poll, PollFd, PollFlags, Timespec};
use rustix::io::Errno;
use x11rb::connection::Connection;
use x11rb::errors::ConnectionError;
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;

pub fn next_event(
    conn: &RustConnection,
    deadline: Instant,
) -> Result<Option<Event>, ConnectionError> {
    loop {
        if let Some(event) = conn.poll_for_event()? {
            return Ok(Some(event));
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(None);
        }
        let left = Timespec::try_from(left).map_err(io::Error::other)?;
        let socket = conn.stream().as_fd();
        let mut sockets = [PollFd::from_borrowed_fd(socket, PollFlags::IN)];
        match poll(&mut sockets, Some(&left)) {
            Ok(_) | Err(Errno::INTR) => (),
            Err(error) => return Err(io::Error::from(error).into()),
        }
    }
}
