use std::ffi::{c_int, c_ulong};

use super::connection::{Connection, Sprite};
use super::monitor::Area;
use super::window::pointer_over;
use super::xlib::Xid;
use super::CaptureError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CursorPixels {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) hotspot: (i32, i32),
    pub(super) pixels: Vec<u32>,
}

impl CursorPixels {
    pub(super) fn from_words(
        width: u32,
        height: u32,
        hotspot: (i32, i32),
        words: &[c_ulong],
    ) -> Option<Self> {
        let count = (width as usize).checked_mul(height as usize)?;
        if count == 0 || words.len() != count {
            return None;
        }
        Some(Self {
            width,
            height,
            hotspot,
            pixels: words.iter().map(|&word| word as u32).collect(),
        })
    }
}

pub(super) fn placement(pointer: (i32, i32), hotspot: (i32, i32), area: Area) -> (i32, i32) {
    (
        pointer.0 - hotspot.0 - area.x,
        pointer.1 - hotspot.1 - area.y,
    )
}

pub(super) struct EmbeddedCursor {
    event: c_int,
    stale: bool,
    sprite: Option<Sprite>,
}

impl EmbeddedCursor {
    pub(super) fn watch(connection: &Connection) -> Result<Self, CaptureError> {
        Ok(Self {
            event: connection.watch_cursor()?,
            stale: true,
            sprite: None,
        })
    }

    pub(super) fn event(&self) -> c_int {
        self.event
    }

    pub(super) fn mark_stale(&mut self) {
        self.stale = true;
    }

    pub(super) fn draw(
        &mut self,
        connection: &Connection,
        area: Area,
        bounded: bool,
        picture: Xid,
    ) -> Result<(), CaptureError> {
        if connection.drain(Some(self.event)) {
            self.stale = true;
        }
        if self.stale {
            self.refresh(connection)?;
        }
        let (Some(sprite), Some(pointer)) = (self.sprite.as_ref(), connection.pointer()) else {
            return Ok(());
        };
        if bounded && !pointer_over(area, pointer) {
            return Ok(());
        }
        connection.composite_over(sprite, picture, placement(pointer, sprite.hotspot, area));
        Ok(())
    }

    fn refresh(&mut self, connection: &Connection) -> Result<(), CaptureError> {
        let Some(pixels) = connection.cursor_pixels() else {
            return Ok(());
        };
        let sprite = connection.upload_sprite(&pixels)?;
        if let Some(old) = self.sprite.replace(sprite) {
            connection.free_sprite(old);
        }
        self.stale = false;
        Ok(())
    }

    pub(super) fn release(&mut self, connection: &Connection) {
        if let Some(sprite) = self.sprite.take() {
            connection.free_sprite(sprite);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(x: i32, y: i32) -> Area {
        Area {
            x,
            y,
            width: 2560,
            height: 1440,
        }
    }

    #[test]
    fn the_cursor_lands_at_the_pointer_minus_its_hotspot_inside_the_monitor() {
        let cases = [
            ((100, 50), (0, 0), area(0, 0), (100, 50)),
            ((100, 50), (4, 7), area(0, 0), (96, 43)),
            ((2000, 300), (4, 7), area(1920, 0), (76, 293)),
            ((1920, 0), (10, 10), area(1920, 0), (-10, -10)),
            ((10, 600), (0, 0), area(-1080, 213), (1090, 387)),
            ((5000, 5000), (31, 31), area(1920, 0), (3049, 4969)),
        ];
        for (pointer, hotspot, monitor, expected) in cases {
            assert_eq!(
                placement(pointer, hotspot, monitor),
                expected,
                "pointer {pointer:?} hotspot {hotspot:?} monitor {monitor:?}"
            );
        }
    }

    type WordsCase = (u32, u32, Vec<c_ulong>, Option<Vec<u32>>);

    #[test]
    fn cursor_words_keep_their_low_argb_bits_and_must_fill_the_image() {
        let cases: [WordsCase; 6] = [
            (
                2,
                1,
                vec![0xff00_ff00, 0x8011_2233],
                Some(vec![0xff00_ff00, 0x8011_2233]),
            ),
            (1, 1, vec![0x1_0000_0000 | 0xff], Some(vec![0xff])),
            (1, 2, vec![0], None),
            (0, 4, vec![], None),
            (4, 0, vec![], None),
            (1, 1, vec![1, 2], None),
        ];
        for (width, height, words, expected) in cases {
            let pixels = CursorPixels::from_words(width, height, (1, 2), &words);
            assert_eq!(
                pixels.as_ref().map(|cursor| cursor.pixels.clone()),
                expected,
                "{width}x{height} {words:?}"
            );
            if let Some(cursor) = pixels {
                assert_eq!(
                    (cursor.width, cursor.height, cursor.hotspot),
                    (width, height, (1, 2))
                );
            }
        }
    }
}
