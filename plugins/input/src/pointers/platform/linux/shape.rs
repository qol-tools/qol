use x11rb::protocol::xfixes::GetCursorImageAndNameReply;
use x11rb::protocol::xproto::Atom;

pub(super) const DOT: u16 = 12;
const RING: f32 = 5.0;
const FILL: f32 = 3.6;
const FAINT: u32 = 40;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Area {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Area {
    pub fn shifted(self, (x, y): (i32, i32)) -> Self {
        Self {
            left: self.left + x,
            top: self.top + y,
            right: self.right + x,
            bottom: self.bottom + y,
        }
    }

    pub fn contains(&self, (x, y): (i32, i32)) -> bool {
        (self.left..self.right).contains(&x) && (self.top..self.bottom).contains(&y)
    }
}

#[derive(Clone)]
pub(super) struct Shape {
    pub serial: u32,
    pub name: Atom,
    pub width: u16,
    pub height: u16,
    pub hotspot: (i32, i32),
    pub pixels: Vec<u32>,
}

impl From<GetCursorImageAndNameReply> for Shape {
    fn from(reply: GetCursorImageAndNameReply) -> Self {
        Self {
            serial: reply.cursor_serial,
            name: reply.cursor_atom,
            width: reply.width,
            height: reply.height,
            hotspot: (reply.xhot.into(), reply.yhot.into()),
            pixels: reply.cursor_image,
        }
    }
}

impl Shape {
    pub fn bounds(&self) -> Option<Area> {
        let mut bounds: Option<Area> = None;
        let rows = self.pixels.chunks(usize::from(self.width).max(1));
        for (y, row) in (-self.hotspot.1..).zip(rows) {
            for (x, pixel) in (-self.hotspot.0..).zip(row) {
                if pixel >> 24 <= FAINT {
                    continue;
                }
                let seen = bounds.get_or_insert(Area {
                    left: x,
                    top: y,
                    right: x + 1,
                    bottom: y + 1,
                });
                seen.left = seen.left.min(x);
                seen.right = seen.right.max(x + 1);
                seen.bottom = y + 1;
            }
        }
        bounds
    }
}

pub(super) fn beside(cursor: Area, monitor: Area) -> (i32, i32) {
    let size = i32::from(DOT);
    let x = if cursor.right + size <= monitor.right {
        cursor.right
    } else {
        cursor.left - size
    };
    let y = cursor.bottom - size;
    (
        x.min(monitor.right - size).max(monitor.left),
        y.min(monitor.bottom - size).max(monitor.top),
    )
}

pub(super) fn dot(color: u32) -> Vec<u32> {
    let center = (f32::from(DOT) - 1.0) / 2.0;
    let mut pixels = Vec::with_capacity(usize::from(DOT).pow(2));
    for y in 0..DOT {
        for x in 0..DOT {
            let distance = (f32::from(x) - center).hypot(f32::from(y) - center);
            let covered = |radius: f32| (radius - distance + 0.5).clamp(0.0, 1.0);
            let (ring, fill) = (covered(RING), covered(FILL));
            let blend = |value: u8| ((ring - fill) * 255.0 + fill * f32::from(value)).round() as u8;
            let [_, red, green, blue] = color.to_be_bytes();
            let alpha = (ring * 255.0).round() as u8;
            pixels.push(u32::from_be_bytes([
                alpha,
                blend(red),
                blend(green),
                blend(blue),
            ]));
        }
    }
    pixels
}

#[cfg(test)]
mod tests {
    use super::*;

    const ARROW: Area = Area {
        left: -2,
        top: 0,
        right: 16,
        bottom: 22,
    };
    const BEAM: Area = Area {
        left: -5,
        top: -11,
        right: 6,
        bottom: 11,
    };

    #[test]
    fn a_dot_is_a_filled_disc_with_a_white_ring_and_clear_corners() {
        let pixels = dot(0xc53559);
        let at = |x: u16, y: u16| pixels[usize::from(y * DOT + x)];
        assert_eq!(at(6, 6), 0xffc53559);
        assert_eq!(at(2, 3), 0xffffffff);
        for corner in [(0, 0), (DOT - 1, 0), (0, DOT - 1), (DOT - 1, DOT - 1)] {
            assert_eq!(at(corner.0, corner.1), 0);
        }
    }

    #[test]
    fn dot_colors_never_exceed_their_opacity() {
        for pixel in dot(0xffffff) {
            for shift in [0, 8, 16] {
                assert!((pixel >> shift) & 0xff <= pixel >> 24);
            }
        }
    }

    #[test]
    fn the_dot_is_whole_and_clear_of_the_cursor_at_every_point_of_a_monitor() {
        let monitor = Area {
            left: -300,
            top: 40,
            right: 0,
            bottom: 240,
        };
        let size = i32::from(DOT);
        for shape in [ARROW, BEAM] {
            for x in monitor.left..monitor.right {
                for y in monitor.top..monitor.bottom {
                    let cursor = shape.shifted((x, y));
                    let (left, top) = beside(cursor, monitor);
                    assert!(monitor.contains((left, top)), "{x} {y}");
                    assert!(
                        monitor.contains((left + size - 1, top + size - 1)),
                        "{x} {y}"
                    );
                    assert!(
                        left >= cursor.right || left + size <= cursor.left,
                        "{x} {y}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_dot_sits_at_the_foot_of_the_cursor_and_changes_side_at_the_right_edge() {
        let monitor = Area {
            left: 0,
            top: 0,
            right: 1280,
            bottom: 800,
        };
        for (point, expected) in [
            ((600, 400), (616, 410)),
            ((0, 0), (16, 10)),
            ((1279, 0), (1265, 10)),
            ((1279, 799), (1265, 788)),
            ((0, 799), (16, 788)),
        ] {
            assert_eq!(beside(ARROW.shifted(point), monitor), expected);
        }
    }

    #[test]
    fn bounds_cover_the_opaque_pixels_around_the_hotspot() {
        let mut shape = Shape {
            serial: 1,
            name: 0,
            width: 4,
            height: 3,
            hotspot: (1, 1),
            pixels: vec![0; 12],
        };
        assert_eq!(shape.bounds(), None);
        shape.pixels[1] = 0xff000000;
        shape.pixels[7] = 0xffffffff;
        shape.pixels[8] = 0x10000000;
        assert_eq!(
            shape.bounds(),
            Some(Area {
                left: 0,
                top: -1,
                right: 3,
                bottom: 1
            })
        );
    }
}
