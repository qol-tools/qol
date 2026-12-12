use std::io;
use std::mem::MaybeUninit;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::time::Duration;

use super::StreamError;

const STDIN: RawFd = 0;
const READABLE: libc::c_short = libc::POLLIN | libc::POLLHUP | libc::POLLERR | libc::POLLNVAL;
const STOP_SIGNALS: [libc::c_int; 2] = [libc::SIGTERM, libc::SIGINT];

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct Ready {
    pub(super) stop: bool,
    pub(super) tick: bool,
    pub(super) display: bool,
    pub(super) pipewire: bool,
}

pub(super) struct Wakeups {
    signals: OwnedFd,
    timer: OwnedFd,
}

impl Wakeups {
    pub(super) fn open() -> Result<Self, StreamError> {
        let mask = stop_mask();
        // SAFETY: the mask is an initialized sigset, and blocking happens before any EGL or PipeWire thread starts, so they inherit it.
        let blocked =
            unsafe { libc::pthread_sigmask(libc::SIG_BLOCK, &mask, std::ptr::null_mut()) };
        if blocked != 0 {
            return Err(StreamError::System {
                call: "pthread_sigmask",
                errno: blocked,
            });
        }
        // SAFETY: the mask is an initialized sigset and -1 asks for a new descriptor.
        let signals = owned(
            unsafe { libc::signalfd(-1, &mask, libc::SFD_NONBLOCK | libc::SFD_CLOEXEC) },
            "signalfd",
        )?;
        // SAFETY: timerfd_create takes plain flags and returns a new descriptor or -1.
        let timer = owned(
            unsafe {
                libc::timerfd_create(
                    libc::CLOCK_MONOTONIC,
                    libc::TFD_NONBLOCK | libc::TFD_CLOEXEC,
                )
            },
            "timerfd_create",
        )?;
        Ok(Self { signals, timer })
    }

    pub(super) fn arm(&self, interval: Duration) -> Result<(), StreamError> {
        let period = timespec(interval);
        let schedule = libc::itimerspec {
            it_interval: period,
            it_value: period,
        };
        // SAFETY: the timer descriptor is open and the schedule is fully initialized; the old value is not asked for.
        let armed = unsafe {
            libc::timerfd_settime(self.timer.as_raw_fd(), 0, &schedule, std::ptr::null_mut())
        };
        if armed < 0 {
            return Err(last_error("timerfd_settime"));
        }
        Ok(())
    }

    pub(super) fn wait(&self, display: RawFd, pipewire: RawFd) -> Result<Ready, StreamError> {
        let mut fds = [
            poll_entry(self.signals.as_raw_fd()),
            poll_entry(STDIN),
            poll_entry(self.timer.as_raw_fd()),
            poll_entry(display),
            poll_entry(pipewire),
        ];
        // SAFETY: fds is a valid array of pollfd entries whose length is passed with it.
        let woke = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, -1) };
        if woke < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                return Ok(Ready::default());
            }
            return Err(system_error("poll", &error));
        }
        let [signal, stdin, timer, display, pipewire] =
            fds.map(|entry| entry.revents & READABLE != 0);
        Ok(Ready {
            stop: (signal && drain(self.signals.as_raw_fd())) || (stdin && stdin_closed()),
            tick: timer && drain(self.timer.as_raw_fd()),
            display,
            pipewire,
        })
    }
}

fn empty_mask() -> libc::sigset_t {
    let mut mask = MaybeUninit::<libc::sigset_t>::uninit();
    // SAFETY: sigemptyset initializes the whole set it is given.
    unsafe {
        libc::sigemptyset(mask.as_mut_ptr());
        mask.assume_init()
    }
}

fn stop_mask() -> libc::sigset_t {
    let mut mask = empty_mask();
    for signal in STOP_SIGNALS {
        // SAFETY: the mask is initialized and the signal number is valid.
        unsafe { libc::sigaddset(&mut mask, signal) };
    }
    mask
}

fn poll_entry(fd: RawFd) -> libc::pollfd {
    libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    }
}

fn drain(fd: RawFd) -> bool {
    let mut buffer = [0u8; 256];
    let mut any = false;
    loop {
        // SAFETY: the buffer is writable for its whole length and the descriptor is non-blocking.
        let read = unsafe { libc::read(fd, buffer.as_mut_ptr().cast(), buffer.len()) };
        if read <= 0 {
            return any;
        }
        any = true;
    }
}

fn stdin_closed() -> bool {
    let mut buffer = [0u8; 4096];
    // SAFETY: the buffer is writable for its whole length; poll reported stdin readable, so the read does not block.
    let read = unsafe { libc::read(STDIN, buffer.as_mut_ptr().cast(), buffer.len()) };
    if read > 0 {
        return false;
    }
    read == 0
        || !matches!(
            io::Error::last_os_error().kind(),
            io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
        )
}

fn timespec(interval: Duration) -> libc::timespec {
    libc::timespec {
        tv_sec: interval.as_secs() as libc::time_t,
        tv_nsec: interval.subsec_nanos() as libc::c_long,
    }
}

fn owned(fd: RawFd, call: &'static str) -> Result<OwnedFd, StreamError> {
    if fd < 0 {
        return Err(last_error(call));
    }
    // SAFETY: the descriptor was just created by this process and nothing else owns it.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn last_error(call: &'static str) -> StreamError {
    system_error(call, &io::Error::last_os_error())
}

fn system_error(call: &'static str, error: &io::Error) -> StreamError {
    StreamError::System {
        call,
        errno: error.raw_os_error().unwrap_or(0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intervals_become_timer_periods_without_losing_nanoseconds() {
        let cases = [
            (Duration::from_nanos(16_666_666), (0, 16_666_666)),
            (Duration::from_nanos(33_333_333), (0, 33_333_333)),
            (Duration::from_secs(1), (1, 0)),
            (Duration::from_nanos(2_500_000_001), (2, 500_000_001)),
        ];
        for (interval, (seconds, nanos)) in cases {
            let period = timespec(interval);
            assert_eq!(
                (period.tv_sec as u64, period.tv_nsec as u64),
                (seconds, nanos),
                "interval: {interval:?}"
            );
        }
    }
}
