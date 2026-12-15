use std::io;
use std::sync::mpsc::Sender;

pub(crate) fn on_stop(_shutdown: Sender<()>) -> io::Result<()> {
    Ok(())
}
