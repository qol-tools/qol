use std::time::Duration;

use qol_platform::InputMark;
use x11rb::connection::Connection;
use x11rb::rust_connection::RustConnection;

use super::{Asserted, Looked, Strategy};
use crate::focus::{Cadence, Front, Lacks, Lead, Refusal, Rival, Seen, X11_CADENCE};
use crate::foreground::{AppTarget, Hazard, Target};
use crate::platform::linux::active_window::ActiveWindow;
use crate::platform::linux::server_time;

const NO_DISPLAY: Refusal = Refusal::Unsupported(Lacks::DisplayServer);

pub(in crate::foreground) struct Platform {
    conn: RustConnection,
    root: u32,
    active_window: ActiveWindow,
    last_stamp: Option<u32>,
}

pub(in crate::foreground) struct Aim {
    window: u32,
}

fn stamp_after(last: Option<u32>, now: u32) -> u32 {
    match last {
        Some(last) if now.wrapping_sub(last).wrapping_sub(1) >= u32::MAX / 2 => {
            last.wrapping_add(1)
        }
        Some(_) | None => now,
    }
}

impl Strategy for Platform {
    type Aim = Aim;

    const SETTLE: Duration = Duration::ZERO;

    fn connect() -> Result<Self, Refusal> {
        let (conn, screen) = x11rb::connect(None).map_err(|_| NO_DISPLAY)?;
        let root = conn.setup().roots.get(screen).ok_or(NO_DISPLAY)?.root;
        let active_window = ActiveWindow::on(&conn).ok_or(NO_DISPLAY)?;
        server_time::ensure_baseline(&conn, root).ok_or(NO_DISPLAY)?;
        Ok(Self {
            conn,
            root,
            active_window,
            last_stamp: None,
        })
    }

    fn front_self() -> Result<(), Refusal> {
        Err(Refusal::Unsupported(Lacks::Platform))
    }

    fn cadence(&self, _lead: Lead, _hazard: Hazard) -> Cadence {
        X11_CADENCE
    }

    fn aim(&mut self, target: &Target, _lead: Lead) -> Result<Aim, Refusal> {
        match target {
            Target::Window(id) => id
                .as_u32()
                .filter(|window| *window != 0)
                .map(|window| Aim { window })
                .ok_or(Refusal::NoSuchTarget),
            Target::App(AppTarget::Pid(_) | AppTarget::Id(_)) => {
                Err(Refusal::Unsupported(Lacks::AppTarget))
            }
        }
    }

    fn pid(&self, _aim: &Aim) -> Option<u32> {
        None
    }

    fn assert(&mut self, aim: &mut Aim, _attempt: u8, _detail: bool) -> Result<Asserted, Refusal> {
        let time = stamp_after(self.last_stamp, server_time::now().unwrap_or(0));
        let posted = self
            .active_window
            .post_activation_request(&self.conn, self.root, aim.window, time);
        let sent = posted && self.conn.flush().is_ok();
        if !sent {
            return Err(Refusal::AssertFailed);
        }
        self.last_stamp = Some(time);
        Ok(Asserted {
            forced: false,
            stamp: Some(time),
            facts: Vec::new(),
        })
    }

    fn look(&mut self, aim: &mut Aim, mark: &InputMark, _detail: bool) -> Looked {
        let active = self.active_window.read(&self.conn, self.root);
        let front = if active == Some(aim.window) {
            Front::Target
        } else {
            Front::Other(Rival::Unknown)
        };
        Looked {
            seen: Seen {
                at: mark.elapsed(),
                front,
                presses: mark.presses().ok(),
                pointer_on_target: false,
            },
            facts: Vec::new(),
        }
    }

    fn hand_back(&mut self, _pid: u32) -> Result<(), Refusal> {
        Err(Refusal::Unsupported(Lacks::Platform))
    }

    fn lacks_trust(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_request_carries_a_later_stamp_than_the_one_before() {
        let cases = [
            ("first request", None, 500, 500),
            ("clock moved on", Some(500), 520, 520),
            ("same millisecond", Some(500), 500, 501),
            ("clock behind the last stamp", Some(500), 498, 501),
            ("across the wrap", Some(u32::MAX), 3, 3),
            ("same millisecond at the wrap", Some(u32::MAX), u32::MAX, 0),
        ];
        for (case, last, now, expected) in cases {
            assert_eq!(stamp_after(last, now), expected, "case: {case}");
        }
    }

    #[test]
    fn the_watch_follows_the_shared_x11_cadence() {
        assert_eq!(X11_CADENCE.undo_window, Duration::ZERO);
        assert_eq!(X11_CADENCE.looks.len(), 5);
    }
}
