use anyhow::{bail, ensure, Context, Result};
use x11rb::connection::Connection;
use x11rb::errors::ReplyError;
use x11rb::protocol::xfixes::{ConnectionExt as _, CursorNotifyMask};
use x11rb::protocol::xinput::ConnectionExt as _;
use x11rb::protocol::xproto::{
    ChangeWindowAttributesAux, ColormapAlloc, ConfigureWindowAux, ConnectionExt as _, CreateGCAux,
    Cursor, ImageFormat, Rectangle, StackMode, VisualClass, Visualid, Window, WindowClass,
};
use x11rb::protocol::Event;

use super::{hierarchy::Plan, Display};

const COLORS: [u32; 6] = [0xc53559, 0x205ed2, 0x087763, 0x7738c6, 0xa14b10, 0x26526e];
const SIZE: u16 = 16;
const RING: f32 = 7.0;
const FILL: f32 = 5.0;

fn image(color: u32) -> Vec<u8> {
    let center = (f32::from(SIZE) - 1.0) / 2.0;
    let mut pixels = Vec::with_capacity(usize::from(SIZE).pow(2) * 4);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let distance = (f32::from(x) - center).hypot(f32::from(y) - center);
            let covered = |radius: f32| (radius - distance + 0.5).clamp(0.0, 1.0);
            let (ring, fill) = (covered(RING), covered(FILL));
            let channel = |shift: u32| {
                let value = ((color >> shift) & 0xff) as f32;
                ((ring - fill) * 255.0 + fill * value).round() as u32
            };
            let alpha = (ring * 255.0).round() as u32;
            let pixel = (alpha << 24) | (channel(16) << 16) | (channel(8) << 8) | channel(0);
            pixels.extend(pixel.to_ne_bytes());
        }
    }
    pixels
}

fn existing<T>(reply: Result<T, ReplyError>) -> Result<Option<T>> {
    match reply {
        Ok(reply) => Ok(Some(reply)),
        Err(ReplyError::X11Error(_)) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

impl Display {
    pub(super) fn transparent_visual(&self) -> Result<Visualid> {
        self.conn
            .setup()
            .roots
            .iter()
            .filter(|screen| screen.root == self.root)
            .flat_map(|screen| &screen.allowed_depths)
            .filter(|depth| depth.depth == 32)
            .flat_map(|depth| &depth.visuals)
            .find(|visual| visual.class == VisualClass::TRUE_COLOR)
            .map(|visual| visual.visual_id)
            .context("cursor dots need a 32-bit X11 visual")
    }

    fn blank_cursor(&self) -> Result<Cursor> {
        let conn = &self.conn;
        let (pixmap, gc, cursor) = (
            conn.generate_id()?,
            conn.generate_id()?,
            conn.generate_id()?,
        );
        conn.create_pixmap(1, pixmap, self.root, 1, 1)?.check()?;
        conn.create_gc(gc, pixmap, &CreateGCAux::new().foreground(0))?
            .check()?;
        let area = Rectangle {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        };
        conn.poly_fill_rectangle(pixmap, gc, &[area])?.check()?;
        conn.create_cursor(cursor, pixmap, pixmap, 0, 0, 0, 0, 0, 0, 0, 0)?
            .check()?;
        conn.free_gc(gc)?.check()?;
        conn.free_pixmap(pixmap)?.check()?;
        Ok(cursor)
    }

    fn set_cursor(&self, pointer: u16, window: Window, cursor: Cursor) -> Result<()> {
        self.conn
            .xinput_xi_change_cursor(window, cursor, pointer)?
            .ignore_error();
        Ok(())
    }

    pub(super) fn set_cursor_everywhere(&self, pointer: u16, cursor: Cursor) -> Result<()> {
        let mut parents = vec![self.root];
        while !parents.is_empty() {
            let trees = parents
                .iter()
                .map(|&window| self.conn.query_tree(window))
                .collect::<Result<Vec<_>, _>>()?;
            parents.clear();
            for tree in trees {
                let Some(tree) = existing(tree.reply())? else {
                    continue;
                };
                for &window in &tree.children {
                    self.set_cursor(pointer, window, cursor)?;
                }
                parents.extend(tree.children);
            }
        }
        Ok(())
    }

    fn set_cursor_below(&self, pointer: u16, cursor: Cursor) -> Result<()> {
        let mut window = self.root;
        loop {
            let position = self.conn.xinput_xi_query_pointer(window, pointer)?;
            match existing(position.reply())? {
                Some(position) if position.child != x11rb::NONE => window = position.child,
                _ => return Ok(()),
            }
            self.set_cursor(pointer, window, cursor)?;
        }
    }
}

struct Dot {
    pointer: u16,
    moved: bool,
    window: Window,
}

impl Dot {
    fn create(display: &Display, visual: Visualid, pointer: u16, color: u32) -> Result<Self> {
        let conn = &display.conn;
        let (window, colormap) = (conn.generate_id()?, conn.generate_id()?);
        conn.create_colormap(ColormapAlloc::NONE, colormap, display.root, visual)?
            .check()?;
        let attributes = qol_platform::native::overlay::configure_overlay_window(0)
            .border_pixel(0)
            .colormap(colormap);
        conn.create_window(
            32,
            window,
            display.root,
            0,
            0,
            SIZE,
            SIZE,
            0,
            WindowClass::INPUT_OUTPUT,
            visual,
            &attributes,
        )?
        .check()?;
        qol_platform::native::overlay::pass_clicks_through(conn, window)?.check()?;
        let (pixmap, gc) = (conn.generate_id()?, conn.generate_id()?);
        conn.create_pixmap(32, pixmap, window, SIZE, SIZE)?
            .check()?;
        conn.create_gc(gc, pixmap, &CreateGCAux::new())?.check()?;
        conn.put_image(
            ImageFormat::Z_PIXMAP,
            pixmap,
            gc,
            SIZE,
            SIZE,
            0,
            0,
            0,
            32,
            &image(color),
        )?
        .check()?;
        let painted = ChangeWindowAttributesAux::new().background_pixmap(pixmap);
        conn.change_window_attributes(window, &painted)?.check()?;
        conn.free_gc(gc)?.check()?;
        conn.free_pixmap(pixmap)?.check()?;
        let dot = Self {
            pointer,
            moved: false,
            window,
        };
        dot.position(display)?;
        conn.map_window(window)?.check()?;
        Ok(dot)
    }

    fn position(&self, display: &Display) -> Result<()> {
        let conn = &display.conn;
        let position = conn
            .xinput_xi_query_pointer(display.root, self.pointer)?
            .reply()?;
        let half = i32::from(SIZE / 2);
        let geometry = ConfigureWindowAux::new()
            .x((position.root_x >> 16) - half)
            .y((position.root_y >> 16) - half)
            .stack_mode(StackMode::ABOVE);
        conn.configure_window(self.window, &geometry)?;
        Ok(())
    }
}

pub(super) fn track(
    display: &Display,
    plan: &Plan,
    pointers: &[u16],
    window: Window,
) -> Result<()> {
    let conn = &display.conn;
    let visual = display.transparent_visual()?;
    let blank = display.blank_cursor()?;
    conn.xfixes_select_cursor_input(display.root, CursorNotifyMask::DISPLAY_CURSOR)?
        .check()?;
    let mut dots = Vec::new();
    for (&pointer, color) in pointers.iter().zip(COLORS.into_iter().cycle()) {
        dots.push(Dot::create(display, visual, pointer, color)?);
        display.set_cursor_everywhere(pointer, blank)?;
    }
    loop {
        let mut reshaped = false;
        let mut event = conn.wait_for_event()?;
        for index in 0..128 {
            match event {
                Event::ClientMessage(event) if event.window == window => return Ok(()),
                Event::SelectionClear(event) if event.owner == window => {
                    bail!("lost multi-cursor ownership")
                }
                Event::XinputHierarchy(_) => {
                    ensure!(
                        plan.intact(&display.devices()?),
                        "a pointer lost its mouse or a device was reassigned"
                    );
                }
                Event::XinputRawMotion(event) => {
                    if let Some(dot) = dots.iter_mut().find(|dot| dot.pointer == event.deviceid) {
                        dot.moved = true;
                    }
                }
                Event::XfixesCursorNotify(_) => reshaped = true,
                Event::Error(error) => bail!("X11 cursor error: {error:?}"),
                _ => (),
            }
            if index == 127 {
                break;
            }
            let Some(next) = conn.poll_for_event()? else {
                break;
            };
            event = next;
        }
        for dot in &mut dots {
            if dot.moved {
                dot.position(display)?;
                dot.moved = false;
            }
            if reshaped {
                display.set_cursor_below(dot.pointer, blank)?;
            }
        }
        conn.flush()?;
    }
}

#[cfg(test)]
mod tests {
    use super::{image, SIZE};

    #[test]
    fn a_dot_is_a_filled_disc_with_a_white_ring_and_clear_corners() {
        let pixels: Vec<u32> = image(0xc53559)
            .chunks_exact(4)
            .map(|pixel| u32::from_ne_bytes(pixel.try_into().unwrap()))
            .collect();
        let at = |x: u16, y: u16| pixels[usize::from(y * SIZE + x)];
        assert_eq!(at(8, 8), 0xffc53559);
        assert_eq!(at(8, 13), 0xffffffff);
        for corner in [(0, 0), (15, 0), (0, 15), (15, 15)] {
            assert_eq!(at(corner.0, corner.1), 0);
        }
    }

    #[test]
    fn dot_colors_never_exceed_their_opacity() {
        for pixel in image(0xffffff).chunks_exact(4) {
            let pixel = u32::from_ne_bytes(pixel.try_into().unwrap());
            for shift in [0, 8, 16] {
                assert!((pixel >> shift) & 0xff <= pixel >> 24);
            }
        }
    }
}
