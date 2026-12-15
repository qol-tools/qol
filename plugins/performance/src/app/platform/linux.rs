use std::io;
use std::sync::mpsc::Sender;
use std::thread;

use signal_hook::consts::{SIGINT, SIGTERM};
use signal_hook::iterator::Signals;

pub(crate) fn on_stop(shutdown: Sender<()>) -> io::Result<()> {
    let mut signals = Signals::new([SIGTERM, SIGINT])?;
    thread::Builder::new()
        .name("performance-stop".into())
        .spawn(move || {
            if signals.forever().next().is_some() {
                let _ = shutdown.send(());
            }
        })?;
    Ok(())
}
