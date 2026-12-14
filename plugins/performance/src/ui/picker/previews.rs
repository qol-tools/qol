use std::sync::mpsc::{channel, Receiver};

use qol_windowing::snapshot::{capture_scaled, Fit};

use super::monitors::{self, MonitorRow};

pub(super) const PREVIEW_WIDTH: usize = 480;
pub(super) const PREVIEW_HEIGHT: usize = 270;

pub(super) struct Preview {
    pub(super) index: usize,
    pub(super) pixels: Vec<u8>,
    pub(super) width: u32,
    pub(super) height: u32,
}

pub(super) fn start(rows: &[MonitorRow]) -> Receiver<Preview> {
    let targets = monitors::preview_targets(rows);
    let (sender, receiver) = channel();
    let spawned = std::thread::Builder::new()
        .name("qol-performance-previews".into())
        .spawn(move || {
            let captured = capture_scaled(&targets, PREVIEW_WIDTH, PREVIEW_HEIGHT, Fit::Contain);
            for (index, image) in captured {
                let Some(image) = image else {
                    continue;
                };
                let preview = Preview {
                    index,
                    pixels: image.data,
                    width: image.width as u32,
                    height: image.height as u32,
                };
                if sender.send(preview).is_err() {
                    return;
                }
            }
        });
    if let Err(error) = spawned {
        log::warn!("the picker shows no previews: {error}");
    }
    receiver
}
