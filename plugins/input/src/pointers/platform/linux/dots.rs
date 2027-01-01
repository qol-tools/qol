use std::cell::OnceCell;
use std::collections::BTreeSet;
use std::time::Instant;

use anyhow::{bail, ensure, Context, Result};
use qol_platform::native::drawn_cursors::DrawnCursors;
use qol_platform::native::x11_events::next_event;
use qol_windowing::platform::linux::ENLARGED_CURSOR;
use x11rb::connection::Connection;
use x11rb::cursor::Handle;
use x11rb::errors::ReplyError;
use x11rb::protocol::randr::{ConnectionExt as _, NotifyMask};
use x11rb::protocol::render::{ConnectionExt as _, CreatePictureAux, PictType};
use x11rb::protocol::xfixes::{ConnectionExt as _, CursorNotifyMask};
use x11rb::protocol::xinput::ConnectionExt as _;
use x11rb::protocol::xproto::{
    Atom, ChangeWindowAttributesAux, ColormapAlloc, ConfigureWindowAux, ConnectionExt as _,
    CreateGCAux, Cursor, ImageFormat, Pixmap, Rectangle, StackMode, Visualid, Window, WindowClass,
};
use x11rb::protocol::Event;
use x11rb::resource_manager::new_from_default;

use super::clicks::Applications;
use super::drag::{Drags, Step};
use super::hierarchy::{synthetic_mice, Plan};
use super::in_use::InUse;
use super::modifiers::Modifiers;
use super::motion::{Motion, Seat};
use super::primary::Primary;
use super::session::Order;
use super::shape::{beside, dot, Area, Shape};
use super::Display;
use crate::pointers::Dot;

const COPIED: &[u8] = b"qol-input-copied";
const ARROW: &[u8] = b"qol-input-arrow";

#[derive(Clone, Copy)]
struct Blank {
    cursor: Cursor,
    name: Atom,
}

struct Arrow {
    cursor: Cursor,
    name: Atom,
    shape: OnceCell<Shape>,
}

pub(super) struct Known {
    arrow: Arrow,
    current: Blank,
    others: Blank,
    copied: Atom,
    enlarged: Atom,
}

impl Known {
    fn blank(&self, name: Atom) -> bool {
        [self.current.name, self.others.name].contains(&name)
    }

    pub(super) fn ours(&self, name: Atom) -> bool {
        self.blank(name) || name == self.copied
    }

    pub(super) fn enlarged(&self, name: Atom) -> bool {
        name == self.enlarged
    }
}

pub(super) fn existing<T>(reply: Result<T, ReplyError>) -> Result<Option<T>> {
    match reply {
        Ok(reply) => Ok(Some(reply)),
        Err(ReplyError::X11Error(_)) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

impl Display {
    pub(super) fn transparent_visual(&self) -> Result<Visualid> {
        qol_platform::native::overlay::transparent_visual(&self.conn, self.root)
            .context("cursor dots need a 32-bit X11 visual")
    }

    fn blank_cursor(&self, name: &[u8]) -> Result<Blank> {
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
        conn.xfixes_set_cursor_name(cursor, name)?.check()?;
        let name = conn.intern_atom(false, name)?.reply()?.atom;
        Ok(Blank { cursor, name })
    }

    fn arrow(&self) -> Result<Arrow> {
        let conn = &self.conn;
        let screen = conn
            .setup()
            .roots
            .iter()
            .position(|screen| screen.root == self.root)
            .context("the X server has no screen for its root window")?;
        let theme = new_from_default(conn)?;
        let cursor = Handle::new(conn, screen, &theme)?
            .reply()?
            .load_cursor(conn, "left_ptr")?;
        conn.xfixes_set_cursor_name(cursor, ARROW)?.ignore_error();
        Ok(Arrow {
            cursor,
            name: conn.intern_atom(false, ARROW)?.reply()?.atom,
            shape: OnceCell::new(),
        })
    }

    fn readable_shape(&self) -> Result<Option<Shape>> {
        let shape = self.conn.xfixes_get_cursor_image_and_name()?.reply();
        Ok(existing(shape)?.map(Shape::from))
    }

    pub(super) fn shape_or_arrow(
        &self,
        known: &Known,
        pointer: u16,
        window: Option<Window>,
    ) -> Result<Option<Shape>> {
        if let Some(shape) = self.readable_shape()? {
            return Ok(Some(shape));
        }
        let arrow = &known.arrow;
        if let (None, Some(window)) = (arrow.shape.get(), window) {
            self.set_cursor(pointer, window, arrow.cursor)?;
            let shape = self.readable_shape()?;
            self.set_cursor(pointer, window, x11rb::NONE)?;
            return Ok(shape
                .filter(|shape| shape.name == arrow.name)
                .map(|shape| arrow.shape.get_or_init(|| shape).clone()));
        }
        Ok(arrow.shape.get().cloned())
    }

    fn pixmap(
        &self,
        drawable: Window,
        (width, height): (u16, u16),
        pixels: &[u32],
    ) -> Result<Pixmap> {
        let conn = &self.conn;
        let (pixmap, gc) = (conn.generate_id()?, conn.generate_id()?);
        let bytes: Vec<u8> = pixels
            .iter()
            .flat_map(|pixel| pixel.to_ne_bytes())
            .collect();
        conn.create_pixmap(32, pixmap, drawable, width, height)?;
        conn.create_gc(gc, pixmap, &CreateGCAux::new())?;
        conn.put_image(
            ImageFormat::Z_PIXMAP,
            pixmap,
            gc,
            width,
            height,
            0,
            0,
            0,
            32,
            &bytes,
        )?;
        conn.free_gc(gc)?;
        Ok(pixmap)
    }

    pub(super) fn copied_cursor(&self, shape: &Shape) -> Result<Cursor> {
        let conn = &self.conn;
        let format = conn
            .render_query_pict_formats()?
            .reply()?
            .formats
            .iter()
            .find(|format| {
                format.type_ == PictType::DIRECT
                    && format.depth == 32
                    && format.direct.alpha_shift == 24
                    && format.direct.alpha_mask == 0xff
                    && format.direct.red_shift == 16
            })
            .map(|format| format.id)
            .context("the X server has no 32-bit cursor format")?;
        let pixmap = self.pixmap(self.root, (shape.width, shape.height), &shape.pixels)?;
        let (picture, cursor) = (conn.generate_id()?, conn.generate_id()?);
        conn.render_create_picture(picture, pixmap, format, &CreatePictureAux::new())?;
        let (x, y) = shape.hotspot;
        conn.render_create_cursor(cursor, picture, u16::try_from(x)?, u16::try_from(y)?)?;
        conn.render_free_picture(picture)?;
        conn.free_pixmap(pixmap)?;
        conn.xfixes_set_cursor_name(cursor, COPIED)?;
        Ok(cursor)
    }

    pub(super) fn set_cursor(&self, pointer: u16, window: Window, cursor: Cursor) -> Result<()> {
        self.conn
            .xinput_xi_change_cursor(window, cursor, pointer)?
            .ignore_error();
        Ok(())
    }

    fn grabbed_cursor(
        &self,
        pointer: u16,
        uncovered: &[Window],
        known: &Known,
    ) -> Result<Option<Shape>> {
        let mut windows = self.conn.query_tree(self.root)?.reply()?.children;
        windows.extend_from_slice(uncovered);
        for &window in &windows {
            self.set_cursor(pointer, window, x11rb::NONE)?;
        }
        let shape = self.shape_or_arrow(known, pointer, None)?;
        for &window in &windows {
            self.set_cursor(pointer, window, known.others.cursor)?;
        }
        Ok(shape.filter(|shape| !known.blank(shape.name)))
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

    pub(super) fn position(&self, pointer: u16) -> Result<(i32, i32)> {
        let position = self
            .conn
            .xinput_xi_query_pointer(self.root, pointer)?
            .reply()?;
        Ok((position.root_x >> 16, position.root_y >> 16))
    }

    fn outermost(&self, pointer: u16) -> Result<Option<Window>> {
        let position = self
            .conn
            .xinput_xi_query_pointer(self.root, pointer)?
            .reply()?;
        Ok((position.child != x11rb::NONE).then_some(position.child))
    }

    pub(super) fn windows_below(&self, pointer: u16) -> Result<Vec<Window>> {
        let mut windows = Vec::new();
        let mut window = self.root;
        loop {
            let position = self.conn.xinput_xi_query_pointer(window, pointer)?;
            match existing(position.reply())? {
                Some(position) if position.child != x11rb::NONE => window = position.child,
                _ => return Ok(windows),
            }
            windows.push(window);
        }
    }

    fn monitors(&self) -> Result<Vec<Area>> {
        let reply = self.conn.randr_get_monitors(self.root, true)?.reply()?;
        Ok(reply
            .monitors
            .iter()
            .map(|monitor| Area {
                left: monitor.x.into(),
                top: monitor.y.into(),
                right: i32::from(monitor.x) + i32::from(monitor.width),
                bottom: i32::from(monitor.y) + i32::from(monitor.height),
            })
            .collect())
    }

    fn raise(&self, overlays: &[Window]) -> Result<()> {
        let windows = self.conn.query_tree(self.root)?.reply()?.children;
        let below = windows.len().saturating_sub(overlays.len());
        if windows[below..]
            .iter()
            .all(|window| overlays.contains(window))
        {
            return Ok(());
        }
        let above = ConfigureWindowAux::new().stack_mode(StackMode::ABOVE);
        for &overlay in overlays {
            self.conn.configure_window(overlay, &above)?;
        }
        Ok(())
    }
}

pub(super) struct Overlay(pub(super) Window);

impl Overlay {
    pub(super) fn create(display: &Display, visual: Visualid) -> Result<Self> {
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
            -512,
            -512,
            1,
            1,
            0,
            WindowClass::INPUT_OUTPUT,
            visual,
            &attributes,
        )?
        .check()?;
        qol_platform::native::overlay::pass_clicks_through(conn, window)?.check()?;
        Ok(Self(window))
    }

    pub(super) fn paint(&self, display: &Display, shape: &Shape) -> Result<()> {
        self.fill(display, shape.width, shape.height, &shape.pixels)
    }

    fn fill(&self, display: &Display, width: u16, height: u16, pixels: &[u32]) -> Result<()> {
        let conn = &display.conn;
        let pixmap = display.pixmap(self.0, (width, height), pixels)?;
        let painted = ChangeWindowAttributesAux::new().background_pixmap(pixmap);
        conn.change_window_attributes(self.0, &painted)?;
        let size = ConfigureWindowAux::new()
            .width(u32::from(width))
            .height(u32::from(height));
        conn.configure_window(self.0, &size)?;
        conn.free_pixmap(pixmap)?;
        self.redraw(display)
    }

    fn redraw(&self, display: &Display) -> Result<()> {
        display.conn.clear_area(false, self.0, 0, 0, 0, 0)?;
        Ok(())
    }

    pub(super) fn show(&self, display: &Display, visible: bool) -> Result<()> {
        if visible {
            display.conn.map_window(self.0)?;
        } else {
            display.conn.unmap_window(self.0)?;
        }
        Ok(())
    }

    pub(super) fn place(&self, display: &Display, (x, y): (i32, i32)) -> Result<()> {
        let geometry = ConfigureWindowAux::new().x(x).y(y);
        display.conn.configure_window(self.0, &geometry)?;
        Ok(())
    }
}

pub(super) struct Marker {
    overlay: Overlay,
    size: u16,
}

impl Marker {
    pub(super) fn create(display: &Display, visual: Visualid, dot: Dot) -> Result<Self> {
        let mut marker = Self {
            overlay: Overlay::create(display, visual)?,
            size: dot.size,
        };
        marker.paint(display, dot)?;
        Ok(marker)
    }

    pub(super) fn paint(&mut self, display: &Display, look: Dot) -> Result<()> {
        self.size = look.size;
        self.overlay.fill(display, look.size, look.size, &dot(look))
    }

    pub(super) fn show(&self, display: &Display, visible: bool) -> Result<()> {
        self.overlay.show(display, visible)
    }

    pub(super) fn window(&self) -> Window {
        self.overlay.0
    }

    pub(super) fn place_beside(
        &self,
        display: &Display,
        point: (i32, i32),
        bounds: Area,
        monitors: &[Area],
    ) -> Result<()> {
        let monitor = monitors
            .iter()
            .find(|monitor| monitor.contains(point))
            .or(monitors.first())
            .context("no monitor holds the pointer")?;
        let corner = beside(bounds.shifted(point), *monitor, self.size);
        self.overlay.place(display, corner)
    }
}

struct Marked {
    pointer: u16,
    picture: Overlay,
    dot: Marker,
    below: Vec<Window>,
    uncovered: Vec<Window>,
    own: Option<Shape>,
    drawn: Option<(u32, bool)>,
    refused: Option<u32>,
    hotspot: (i32, i32),
    bounds: Option<Area>,
    motion: Motion,
    read_at: Instant,
}

impl Marked {
    fn create(display: &Display, visual: Visualid, pointer: u16, dot: Dot) -> Result<Self> {
        Ok(Self {
            pointer,
            picture: Overlay::create(display, visual)?,
            dot: Marker::create(display, visual, dot)?,
            below: Vec::new(),
            uncovered: Vec::new(),
            own: None,
            drawn: None,
            refused: None,
            hotspot: (0, 0),
            bounds: None,
            motion: Motion::starting(Instant::now()),
            read_at: Instant::now(),
        })
    }

    fn due(&self, seats: &[Seat]) -> Option<Instant> {
        self.seat().due(seats, self.read_at)
    }

    fn read(
        &mut self,
        display: &Display,
        known: &Known,
        windows: Vec<Window>,
        seats: &[Seat],
        (frozen, shaken): (bool, bool),
        now: Instant,
    ) -> Result<()> {
        self.read_at = now;
        let conn = &display.conn;
        conn.xinput_xi_set_client_pointer(x11rb::NONE, self.pointer)?
            .ignore_error();
        conn.grab_server()?;
        let seen = conn.xfixes_get_cursor_image_and_name()?;
        for &window in &windows {
            display.set_cursor(self.pointer, window, x11rb::NONE)?;
        }
        let mut inherited = display.shape_or_arrow(known, self.pointer, windows.last().copied())?;
        if inherited
            .as_ref()
            .is_some_and(|shape| known.blank(shape.name))
        {
            inherited = display.grabbed_cursor(self.pointer, &self.uncovered, known)?;
        } else {
            self.uncovered.clone_from(&windows);
        }
        for (index, &window) in windows.iter().rev().enumerate() {
            let blank = if index == 0 {
                known.current
            } else {
                known.others
            };
            display.set_cursor(self.pointer, window, blank.cursor)?;
        }
        conn.ungrab_server()?;
        let seen = existing(seen.reply())?.map(Shape::from);
        let stayed = windows.last() == self.below.last();
        self.below = windows;
        self.own = match seen {
            Some(seen) if known.blank(seen.name) => self
                .own
                .take()
                .filter(|_| stayed && seen.name == known.current.name),
            seen => seen.filter(|seen| {
                inherited
                    .as_ref()
                    .is_none_or(|inherited| inherited.serial != seen.serial)
            }),
        };
        let Some(shape) = self.own.as_ref().or(inherited.as_ref()) else {
            if self.below.is_empty() {
                self.drawn = None;
                self.picture.show(display, false)?;
            }
            return Ok(());
        };
        if self.own.is_none() && !shaken && known.enlarged(shape.name) {
            return self.picture.redraw(display);
        }
        let serial = shape.serial;
        if frozen || (stayed && self.refuses(serial, seats, now)) {
            return self.picture.redraw(display);
        }
        self.draw(display, inherited.as_ref())
    }

    fn refuses(&mut self, serial: u32, seats: &[Seat], now: Instant) -> bool {
        let refused = match self.drawn {
            Some((drawn, _)) if drawn != serial && self.bounds.is_some() => {
                if self.refused == Some(serial) {
                    !self.motion.answered(now)
                } else {
                    !self.seat().caused_change(seats, now)
                }
            }
            _ => false,
        };
        self.refused = refused.then_some(serial);
        refused
    }

    fn seat(&self) -> Seat {
        Seat {
            pointer: self.pointer,
            motion: self.motion.clone(),
        }
    }

    fn draw(&mut self, display: &Display, inherited: Option<&Shape>) -> Result<()> {
        let Some(shape) = self.own.as_ref().or(inherited) else {
            return Ok(());
        };
        let covered = !self.below.is_empty();
        if self.drawn == Some((shape.serial, covered)) {
            return self.picture.redraw(display);
        }
        self.drawn = Some((shape.serial, covered));
        self.hotspot = shape.hotspot;
        self.bounds = shape.bounds();
        self.picture.paint(display, shape)?;
        let visible = self.bounds.is_some();
        self.picture.show(display, visible && covered)?;
        self.dot.show(display, visible)
    }

    fn follow(&self, display: &Display, monitors: &[Area]) -> Result<()> {
        let Some(bounds) = self.bounds else {
            return Ok(());
        };
        let point = display.position(self.pointer)?;
        self.picture.place(
            display,
            (point.0 - self.hotspot.0, point.1 - self.hotspot.1),
        )?;
        self.dot.place_beside(display, point, bounds, monitors)
    }
}

pub(super) fn track(
    display: &Display,
    plan: &Plan,
    pointers: &[u16],
    dots: &[Dot],
    window: Window,
) -> Result<()> {
    let conn = &display.conn;
    let (&main, added) = dots.split_first().context("the main cursor has no dot")?;
    ensure!(added.len() == pointers.len(), "a cursor has no dot");
    let visual = display.transparent_visual()?;
    let known = Known {
        arrow: display.arrow()?,
        current: display.blank_cursor(b"qol-input-blank-current")?,
        others: display.blank_cursor(b"qol-input-blank")?,
        copied: conn.intern_atom(false, COPIED)?.reply()?.atom,
        enlarged: conn
            .intern_atom(false, ENLARGED_CURSOR.to_bytes())?
            .reply()?
            .atom,
    };
    conn.xfixes_select_cursor_input(display.root, CursorNotifyMask::DISPLAY_CURSOR)?
        .check()?;
    conn.randr_select_input(display.root, NotifyMask::SCREEN_CHANGE)?
        .check()?;
    let mut primary = Primary::new(display, visual, plan.core, main)?;
    let cursors = pointers
        .iter()
        .zip(added)
        .map(|(&pointer, &dot)| Marked::create(display, visual, pointer, dot))
        .collect::<Result<Vec<_>>>()?;
    let mut drags = Drags::new(display, plan.core, pointers, known.others.cursor)?;
    let tracked = track_all(
        display,
        plan,
        window,
        &known,
        cursors,
        &mut primary,
        &mut drags,
    );
    let ended = drags.end(display);
    let unpinned = primary.unpin(display);
    tracked.and(ended).and(unpinned)
}

fn seats_of(cursors: &[Marked], primary: &Primary) -> Vec<Seat> {
    cursors
        .iter()
        .map(Marked::seat)
        .chain([primary.seat()])
        .collect()
}

fn track_all(
    display: &Display,
    plan: &Plan,
    window: Window,
    known: &Known,
    mut cursors: Vec<Marked>,
    primary: &mut Primary,
    drags: &mut Drags,
) -> Result<()> {
    let conn = &display.conn;
    let applications = Applications::new(display)?;
    let modifiers = Modifiers::share(display, plan.keyboard, drags.added)?;
    let mut in_use = InUse::starting(display, plan.core)?;
    let synthetic = synthetic_mice(&display.devices()?);
    let mut monitors = display.monitors()?;
    for cursor in &mut cursors {
        display.set_cursor_everywhere(cursor.pointer, known.others.cursor)?;
        let windows = display.windows_below(cursor.pointer)?;
        cursor.read(display, known, windows, &[], (false, false), Instant::now())?;
        cursor.follow(display, &monitors)?;
    }
    let overlays: Vec<Window> = cursors
        .iter()
        .flat_map(|cursor| [cursor.picture.0, cursor.dot.window()])
        .chain(primary.overlays())
        .collect();
    let drawn = DrawnCursors::on(conn, display.root, overlays.clone())?;
    conn.flush()?;
    loop {
        let seats = seats_of(&cursors, primary);
        let mut next = match cursors
            .iter()
            .filter_map(|cursor| cursor.due(&seats))
            .chain(primary.due(&seats))
            .min()
        {
            Some(deadline) => next_event(conn, deadline)?,
            None => Some(conn.wait_for_event()?),
        };
        let (mut uncovered, mut resized, mut left) = (false, false, 128);
        let mut moved = BTreeSet::new();
        let mut painted = BTreeSet::new();
        let mut used = Vec::new();
        while let Some(event) = next {
            match event {
                Event::ClientMessage(event) if event.window == window => {
                    match Order::read(event.data.as_data32()) {
                        Order::Stop => return Ok(()),
                        Order::Paint(0, dot) => {
                            primary.dot.paint(display, dot)?;
                            painted.insert(primary.pointer);
                        }
                        Order::Paint(cursor, dot) => {
                            if let Some(cursor) = cursors.get_mut(cursor - 1) {
                                cursor.dot.paint(display, dot)?;
                                painted.insert(cursor.pointer);
                            }
                        }
                    }
                }
                Event::ClientMessage(event) => drags.request(event),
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
                    moved.insert(event.deviceid);
                }
                Event::XinputRawButtonRelease(event) => {
                    moved.insert(event.deviceid);
                    if !synthetic.contains(&event.sourceid) {
                        used.push(event.deviceid);
                    }
                    drags.watch(display)?;
                }
                Event::XinputEnter(event) => drags.note(&event, true),
                Event::XinputLeave(event) => drags.note(&event, false),
                Event::XfixesCursorNotify(event) => uncovered = !known.ours(event.name),
                Event::XfixesSelectionNotify(event) => drawn.follow(conn, &event)?,
                Event::XkbStateNotify(event) => {
                    modifiers.changed(display, event.device_id, event.mods)?;
                }
                Event::RandrScreenChangeNotify(_) => resized = true,
                Event::Error(error) => bail!("X11 cursor error: {error:?}"),
                _ => (),
            }
            left -= 1;
            next = if left == 0 {
                None
            } else {
                conn.poll_for_event()?
            };
        }
        if resized {
            let found = display.monitors()?;
            if !found.is_empty() {
                monitors = found;
            }
        }
        let moves = |pointer| resized || moved.contains(&pointer) || painted.contains(&pointer);
        let now = Instant::now();
        let mut started = false;
        for cursor in &mut cursors {
            if moved.contains(&cursor.pointer) {
                started |= cursor.motion.note(now);
                let outermost = display.outermost(cursor.pointer)?;
                cursor.motion.over(outermost, now);
            }
        }
        let added_started = started;
        if moved.contains(&primary.pointer) {
            started |= primary.motion.note(now);
            let outermost = display.outermost(primary.pointer)?;
            primary.motion.over(outermost, now);
        }
        match drags.follow(display, &applications, &moved)? {
            Some(Step::Begun(Some(home))) => primary.stay(display, home)?,
            Some(Step::Ended) => {
                primary.leave(display)?;
                uncovered = true;
            }
            Some(Step::Begun(None)) | None => (),
        }
        let staying = drags.frozen(primary.pointer);
        if added_started && !drags.live() && !display.pressed(primary.pointer)? {
            if let Some(application) = applications.below(display, primary.pointer)? {
                display.release_confined(primary.pointer, application)?;
            }
        }
        let read = |due: Option<Instant>| uncovered || due.is_some_and(|due| due <= now);
        let seats = seats_of(&cursors, primary);
        let reads: Vec<bool> = cursors
            .iter()
            .map(|cursor| read(cursor.due(&seats)))
            .collect();
        let look = reads.contains(&true) || read(primary.due(&seats));
        if started || look {
            let mut moving: Vec<(Instant, u16)> = cursors
                .iter()
                .map(|cursor| (cursor.pointer, &cursor.motion))
                .chain([(primary.pointer, &primary.motion)])
                .filter(|(_, motion)| motion.just_moved(now))
                .map(|(pointer, motion)| (motion.last, pointer))
                .collect();
            moving.sort_unstable();
            if !moving.iter().any(|&(_, pointer)| in_use.is(pointer)) {
                used = moving
                    .into_iter()
                    .map(|(_, pointer)| pointer)
                    .chain(used)
                    .collect();
            }
        }
        if !drags.live() {
            in_use.follow(display, &applications, &used)?;
        }
        if look {
            let mut below = Vec::new();
            for cursor in &mut cursors {
                cursor.motion.held = display.pressed(cursor.pointer)?;
                let windows = display.windows_below(cursor.pointer)?;
                cursor.motion.over(windows.first().copied(), now);
                below.push(windows);
            }
            primary.motion.held = display.pressed(primary.pointer)?;
            let windows = display.windows_below(primary.pointer)?;
            primary.motion.over(windows.first().copied(), now);
            let seats = seats_of(&cursors, primary);
            if !staying {
                let shaken = in_use.is(primary.pointer);
                let window = windows.last().copied();
                primary.read(display, known, window, &seats, shaken, now)?;
            }
            for ((cursor, windows), &read) in cursors.iter_mut().zip(below).zip(&reads) {
                if read {
                    let held = (drags.frozen(cursor.pointer), in_use.is(cursor.pointer));
                    cursor.read(display, known, windows, &seats, held, now)?;
                }
            }
            display.raise(&overlays)?;
        }
        if !staying && (look || moves(primary.pointer)) {
            primary.follow(display, &monitors)?;
        }
        for (cursor, read) in cursors.iter().zip(reads) {
            if read || moves(cursor.pointer) {
                cursor.follow(display, &monitors)?;
            }
        }
        conn.flush()?;
    }
}
