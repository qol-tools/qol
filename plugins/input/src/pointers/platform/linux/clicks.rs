use std::sync::mpsc::Receiver;

use anyhow::{anyhow, Result};
use qol_platform::{PressEvent, PressSubscription};
use x11rb::protocol::xproto::{Atom, AtomEnum, ConnectionExt as _, Window};

use super::{dots::existing, Display};

pub(super) fn listen(
    name: &str,
    listener: impl FnOnce(Receiver<PressEvent>) -> Result<()> + Send + 'static,
) -> Result<PressSubscription> {
    let (subscription, presses) = qol_platform::watch_presses()
        .map_err(|refusal| anyhow!("mouse clicks cannot be observed: {refusal:?}"))?;
    let thread = name.to_owned();
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            if let Err(error) = listener(presses) {
                log::warn!("{thread} stopped following added mice: {error:#}");
            }
        })?;
    Ok(subscription)
}

pub(super) struct Applications {
    managed: Atom,
    kind: Atom,
    dock: Atom,
    state: Atom,
    fullscreen: Atom,
}

impl Applications {
    pub(super) fn new(display: &Display) -> Result<Self> {
        let atom = |name: &[u8]| -> Result<Atom> {
            Ok(display.conn.intern_atom(false, name)?.reply()?.atom)
        };
        Ok(Self {
            managed: atom(b"WM_STATE")?,
            kind: atom(b"_NET_WM_WINDOW_TYPE")?,
            dock: atom(b"_NET_WM_WINDOW_TYPE_DOCK")?,
            state: atom(b"_NET_WM_STATE")?,
            fullscreen: atom(b"_NET_WM_STATE_FULLSCREEN")?,
        })
    }

    pub(super) fn below(&self, display: &Display, pointer: u16) -> Result<Option<Window>> {
        for window in display.windows_below(pointer)? {
            if self.property(display, window, self.managed)?.is_empty() {
                continue;
            }
            let docked = self
                .property(display, window, self.kind)?
                .contains(&self.dock);
            return Ok((!docked).then_some(window));
        }
        Ok(None)
    }

    pub(super) fn frame_below(&self, display: &Display, pointer: u16) -> Result<bool> {
        let below = display.windows_below(pointer)?;
        let Some(&frame) = below.first() else {
            return Ok(false);
        };
        let Some(tree) = existing(display.conn.query_tree(frame)?.reply())? else {
            return Ok(false);
        };
        for window in tree.children {
            if !self.property(display, window, self.managed)?.is_empty() {
                return Ok(!below.contains(&window));
            }
        }
        Ok(false)
    }

    pub(super) fn fullscreen_below(
        &self,
        display: &Display,
        pointer: u16,
    ) -> Result<Option<Window>> {
        let Some(window) = self.below(display, pointer)? else {
            return Ok(None);
        };
        let state = self.property(display, window, self.state)?;
        Ok(state.contains(&self.fullscreen).then_some(window))
    }

    fn property(&self, display: &Display, window: Window, name: Atom) -> Result<Vec<u32>> {
        let property = display
            .conn
            .get_property(false, window, name, AtomEnum::ANY, 0, 16)?;
        let reply = existing(property.reply())?;
        Ok(reply
            .and_then(|reply| Some(reply.value32()?.collect()))
            .unwrap_or_default())
    }
}
