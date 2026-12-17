use std::sync::mpsc::{channel, Receiver};

use qol_windowing::snapshot::{capture_scaled, Fit, SnapshotTarget};

pub(super) const PREVIEW_WIDTH: usize = 480;
pub(super) const PREVIEW_HEIGHT: usize = 270;

pub(super) struct Preview {
    pub(super) id: String,
    pub(super) pixels: Vec<u8>,
    pub(super) width: u32,
    pub(super) height: u32,
}

pub(super) fn start(targets: Vec<(String, SnapshotTarget)>) -> Receiver<Preview> {
    let (sender, receiver) = channel();
    if targets.is_empty() {
        return receiver;
    }
    let spawned = std::thread::Builder::new()
        .name("qol-performance-previews".into())
        .spawn(move || {
            let (ids, areas): (Vec<String>, Vec<SnapshotTarget>) = targets.into_iter().unzip();
            let indexed: Vec<(usize, SnapshotTarget)> = areas.into_iter().enumerate().collect();
            let captured = capture_scaled(&indexed, PREVIEW_WIDTH, PREVIEW_HEIGHT, Fit::Contain);
            for (index, image) in captured {
                let (Some(image), Some(id)) = (image, ids.get(index)) else {
                    continue;
                };
                let preview = Preview {
                    id: id.clone(),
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
