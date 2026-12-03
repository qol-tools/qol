use std::io::{self, Read, Write};
use std::path::Path;
use std::time::Duration;

use crate::local_ipc::LocalStream;

#[cfg(not(any(unix, windows)))]
mod fallback;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(not(any(unix, windows)))]
use fallback as active;
#[cfg(unix)]
use unix as active;
#[cfg(windows)]
use windows as active;

pub(super) use active::fallback_state_socket;

pub(crate) trait Connection: Read + Write + Send + Sync {
    fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()>;
    fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()>;
}

type Connected = Box<dyn Connection>;
type ConnectResult = io::Result<Connected>;

impl Connection for LocalStream {
    fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        LocalStream::set_read_timeout(self, timeout)
    }

    fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        LocalStream::set_write_timeout(self, timeout)
    }
}

pub(crate) fn connect(path: &Path) -> ConnectResult {
    active::connect(path)
}
