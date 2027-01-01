use anyhow::{Context, Result};
use qol_platform::native::cursor::CursorInUse;
use qol_windowing::platform::linux::active_window::ActiveWindow;

use super::clicks::Applications;
use super::Display;

pub(super) struct InUse {
    cursor: CursorInUse,
    active: ActiveWindow,
    pointer: u16,
}

impl InUse {
    pub fn starting(display: &Display, pointer: u16) -> Result<Self> {
        let cursor = CursorInUse::on(&display.conn);
        cursor.publish(&display.conn, display.root, pointer)?;
        let active = ActiveWindow::on(&display.conn).context("no active window to compare")?;
        Ok(Self {
            cursor,
            active,
            pointer,
        })
    }

    pub fn is(&self, pointer: u16) -> bool {
        self.pointer == pointer
    }

    pub fn follow(
        &mut self,
        display: &Display,
        applications: &Applications,
        used: &[u16],
    ) -> Result<()> {
        if used.last().is_none_or(|&last| self.is(last)) || display.pressed(self.pointer)? {
            return Ok(());
        }
        let active = self.active.read(&display.conn, display.root);
        let in_side_game = |pointer| -> Result<bool> {
            let window = applications.fullscreen_below(display, pointer)?;
            Ok(window.is_some() && window != active)
        };
        let Some(next) = successor(self.pointer, used, in_side_game)? else {
            return Ok(());
        };
        self.cursor.publish(&display.conn, display.root, next)?;
        self.pointer = next;
        Ok(())
    }
}

fn successor(
    current: u16,
    used: &[u16],
    in_side_game: impl Fn(u16) -> Result<bool>,
) -> Result<Option<u16>> {
    for &pointer in used.iter().rev() {
        if pointer == current {
            return Ok(None);
        }
        if !in_side_game(pointer)? {
            return Ok(Some(pointer));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_used_cursor_outside_a_side_game_takes_over() {
        const GAME: u16 = 20;
        let cases: [(&str, u16, &[u16], Option<u16>); 6] = [
            ("nobody moved", 2, &[], None),
            ("the same one moved", 2, &[2], None),
            ("another moved", 2, &[14], Some(14)),
            ("the later of two", 2, &[14, 16], Some(16)),
            ("the game's own mouse", 2, &[GAME], None),
            ("beside the game", 2, &[14, GAME], Some(14)),
        ];
        for (case, current, used, expected) in cases {
            let next = successor(current, used, |pointer| Ok(pointer == GAME)).unwrap();
            assert_eq!(next, expected, "case: {case}");
        }
        let leaving_the_game = successor(GAME, &[2], |pointer| Ok(pointer == GAME)).unwrap();
        assert_eq!(leaving_the_game, Some(2));
    }
}
