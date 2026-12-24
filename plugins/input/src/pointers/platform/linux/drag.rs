use std::collections::BTreeSet;

use anyhow::Result;
use x11rb::connection::Connection;
use x11rb::protocol::composite::ConnectionExt as _;
use x11rb::protocol::xinput::{
    ConnectionExt as _, DeviceType, EnterEvent, EventMask as Selection, NotifyMode, XIEventMask,
};
use x11rb::protocol::xproto::{
    Atom, ChangeWindowAttributesAux, ClientMessageEvent, ConnectionExt as _, Cursor, EventMask,
    GrabStatus, ModMask, Window, BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT,
};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::CURRENT_TIME;

use super::clicks::Applications;
use super::{dots::existing, hierarchy::synthetic, Display};

const LAST_POINTER_DIRECTION: u32 = 8;

struct Drag {
    mover: u16,
    pressed: Option<u8>,
    home: Option<(i32, i32)>,
    held: Vec<u16>,
}

pub(super) enum Step {
    Begun(Option<(i32, i32)>),
    Ended,
}

pub(super) struct Drags<'a> {
    core: u16,
    pub added: &'a [u16],
    blank: Cursor,
    compositor: Atom,
    move_resize: Atom,
    request: Option<ClientMessageEvent>,
    owner: Window,
    stage: Window,
    asked: Option<bool>,
    pressing: bool,
    live: Option<Drag>,
}

impl<'a> Drags<'a> {
    pub fn new(display: &Display, core: u16, added: &'a [u16], blank: Cursor) -> Result<Self> {
        let screen = display
            .conn
            .setup()
            .roots
            .iter()
            .position(|screen| screen.root == display.root)
            .unwrap_or_default();
        let name = format!("_NET_WM_CM_S{screen}");
        let mut drags = Self {
            core,
            added,
            blank,
            compositor: display
                .conn
                .intern_atom(false, name.as_bytes())?
                .reply()?
                .atom,
            move_resize: display
                .conn
                .intern_atom(false, b"_NET_WM_MOVERESIZE")?
                .reply()?
                .atom,
            request: None,
            owner: x11rb::NONE,
            stage: x11rb::NONE,
            asked: None,
            pressing: false,
            live: None,
        };
        let selection = ChangeWindowAttributesAux::new().event_mask(EventMask::SUBSTRUCTURE_NOTIFY);
        display
            .conn
            .change_window_attributes(display.root, &selection)?
            .check()?;
        drags.watch(display)?;
        Ok(drags)
    }

    pub fn watch(&mut self, display: &Display) -> Result<()> {
        let conn = &display.conn;
        let owner = conn.get_selection_owner(self.compositor)?.reply()?.owner;
        if owner == self.owner && self.stage != x11rb::NONE {
            return Ok(());
        }
        self.owner = owner;
        self.stage = x11rb::NONE;
        if owner == x11rb::NONE {
            return Ok(());
        }
        let overlay = conn.composite_get_overlay_window(display.root)?.reply()?;
        conn.composite_release_overlay_window(display.root)?
            .ignore_error();
        let Some(tree) = existing(conn.query_tree(overlay.overlay_win)?.reply())? else {
            return Ok(());
        };
        let Some(&stage) = tree.children.first() else {
            return Ok(());
        };
        let selection = Selection {
            deviceid: self.core,
            mask: vec![XIEventMask::ENTER | XIEventMask::LEAVE],
        };
        let watched = conn.xinput_xi_select_events(stage, &[selection])?.check();
        if existing(watched)?.is_some() {
            self.stage = stage;
        }
        Ok(())
    }

    pub fn note(&mut self, crossing: &EnterEvent, entered: bool) {
        let mode = if entered {
            NotifyMode::GRAB
        } else {
            NotifyMode::UNGRAB
        };
        if (crossing.event, crossing.deviceid, crossing.mode) == (self.stage, self.core, mode) {
            self.asked = Some(entered);
        }
    }

    pub fn request(&mut self, message: ClientMessageEvent) {
        let wanted = message.type_ == self.move_resize
            && message.data.as_data32()[2] <= LAST_POINTER_DIRECTION;
        if wanted && self.live.is_none() {
            self.request = Some(message);
        }
    }

    pub fn frozen(&self, pointer: u16) -> bool {
        self.live.as_ref().is_some_and(|drag| drag.mover != pointer)
    }

    pub fn live(&self) -> bool {
        self.live.is_some()
    }

    pub fn follow(
        &mut self,
        display: &Display,
        applications: &Applications,
        moved: &BTreeSet<u16>,
    ) -> Result<Option<Step>> {
        let asked = self.asked.take();
        if let Some(request) = self.request.take() {
            return self.grant(display, applications, request);
        }
        if let Some(drag) = &self.live {
            let released = asked == Some(false) && drag.pressed.is_none();
            if released || !display.pressed(drag.mover)? {
                self.end(display)?;
                return Ok(Some(Step::Ended));
            }
        } else if asked == Some(true) || self.gripped(display, applications, moved)? {
            let mover = self.mover(display, applications)?;
            return self.begin(display, applications, mover);
        }
        let Some(drag) = &mut self.live else {
            return Ok(None);
        };
        if drag.home.is_some() && moved.contains(&drag.mover) {
            display.bring(self.core, drag.mover)?;
        }
        for &pointer in self.added.iter().filter(|pointer| moved.contains(pointer)) {
            drag.still(display, applications, pointer, self.blank)?;
        }
        Ok(None)
    }

    fn gripped(
        &mut self,
        display: &Display,
        applications: &Applications,
        moved: &BTreeSet<u16>,
    ) -> Result<bool> {
        if moved.is_empty() {
            return Ok(false);
        }
        let before = self.pressing;
        self.pressing = display.pressed(self.core)?;
        if before || !self.pressing {
            return Ok(false);
        }
        Ok(applications.frame_below(display, self.core)? || display.alt_held(self.core)?)
    }

    fn grant(
        &mut self,
        display: &Display,
        applications: &Applications,
        mut request: ClientMessageEvent,
    ) -> Result<Option<Step>> {
        if display.pressed(self.core)? {
            return self.begin(display, applications, Some(self.core));
        }
        let mut mover = None;
        for &pointer in self.added {
            if display.pressed(pointer)?
                && display.windows_below(pointer)?.contains(&request.window)
            {
                mover = Some(pointer);
            }
        }
        let begun = self.begin(display, applications, mover)?;
        let Some(drag) = &mut self.live else {
            return Ok(None);
        };
        let mut data = request.data.as_data32();
        let button = u8::try_from(data[3].clamp(1, 3))?;
        display.press_unseen(self.core, button, true)?;
        drag.pressed = Some(button);
        let (x, y) = display.position(self.core)?;
        data[0] = x.cast_unsigned();
        data[1] = y.cast_unsigned();
        data[3] = u32::from(button);
        request.data = data.into();
        display
            .conn
            .send_event(
                false,
                display.root,
                EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
                request,
            )?
            .ignore_error();
        Ok(begun)
    }

    fn begin(
        &mut self,
        display: &Display,
        applications: &Applications,
        mover: Option<u16>,
    ) -> Result<Option<Step>> {
        let Some(mover) = mover else {
            return Ok(None);
        };
        let mut drag = Drag {
            mover,
            pressed: None,
            home: None,
            held: Vec::new(),
        };
        if mover != self.core {
            for mouse in display.mice_of(self.core)? {
                drag.hold(display, mouse, x11rb::NONE)?;
            }
            drag.home = Some(display.position(self.core)?);
            display.bring(self.core, mover)?;
        }
        for &pointer in self.added {
            drag.still(display, applications, pointer, self.blank)?;
        }
        let home = drag.home;
        self.live = Some(drag);
        Ok(Some(Step::Begun(home)))
    }

    fn mover(&self, display: &Display, applications: &Applications) -> Result<Option<u16>> {
        if display.pressed(self.core)? {
            return Ok(Some(self.core));
        }
        for &pointer in self.added {
            if display.pressed(pointer)?
                && applications.fullscreen_below(display, pointer)?.is_none()
            {
                return Ok(Some(pointer));
            }
        }
        Ok(None)
    }

    pub fn end(&mut self, display: &Display) -> Result<()> {
        let Some(drag) = self.live.take() else {
            return Ok(());
        };
        if let Some(button) = drag.pressed {
            display.press_unseen(self.core, button, false)?;
        }
        for device in drag.held {
            display
                .conn
                .xinput_xi_ungrab_device(CURRENT_TIME, device)?
                .ignore_error();
        }
        if let Some(home) = drag.home {
            display.warp(self.core, home)?;
        }
        display.conn.flush()?;
        Ok(())
    }
}

impl Drag {
    fn still(
        &mut self,
        display: &Display,
        applications: &Applications,
        pointer: u16,
        blank: Cursor,
    ) -> Result<()> {
        if pointer == self.mover || self.held.contains(&pointer) {
            return Ok(());
        }
        if applications.fullscreen_below(display, pointer)?.is_none() {
            self.hold(display, pointer, blank)?;
        }
        Ok(())
    }

    fn hold(&mut self, display: &Display, device: u16, cursor: Cursor) -> Result<()> {
        if display.grab(device, cursor)? == Some(GrabStatus::SUCCESS) {
            self.held.push(device);
        }
        Ok(())
    }
}

impl Display {
    fn mice_of(&self, pointer: u16) -> Result<Vec<u16>> {
        let devices = self.devices()?;
        let attached = devices.iter().filter(|device| {
            device.type_ == DeviceType::SLAVE_POINTER
                && device.attachment == pointer
                && !synthetic(device)
        });
        Ok(attached.map(|device| device.deviceid).collect())
    }

    pub(super) fn press(&self, pointer: u16, button: u8, down: bool) -> Result<()> {
        let kind = if down {
            BUTTON_PRESS_EVENT
        } else {
            BUTTON_RELEASE_EVENT
        };
        self.conn
            .xinput_xi_set_client_pointer(x11rb::NONE, pointer)?
            .ignore_error();
        self.conn
            .xtest_fake_input(kind, button, CURRENT_TIME, x11rb::NONE, 0, 0, 0)?
            .check()?;
        Ok(())
    }

    fn press_unseen(&self, pointer: u16, button: u8, down: bool) -> Result<()> {
        let unseen = self.grab(pointer, x11rb::NONE)? == Some(GrabStatus::SUCCESS);
        let pressed = self.press(pointer, button, down);
        if unseen {
            self.conn
                .xinput_xi_ungrab_device(CURRENT_TIME, pointer)?
                .ignore_error();
        }
        pressed
    }

    fn alt_held(&self, pointer: u16) -> Result<bool> {
        let position = self.conn.xinput_xi_query_pointer(self.root, pointer)?;
        let mods = existing(position.reply())?.map_or(0, |position| position.mods.effective);
        Ok(mods & u32::from(ModMask::M1 | ModMask::M4) != 0)
    }

    fn bring(&self, pointer: u16, to: u16) -> Result<()> {
        self.warp(pointer, self.position(to)?)
    }

    fn warp(&self, pointer: u16, (x, y): (i32, i32)) -> Result<()> {
        self.conn
            .xinput_xi_warp_pointer(
                x11rb::NONE,
                self.root,
                0,
                0,
                0,
                0,
                x << 16,
                y << 16,
                pointer,
            )?
            .ignore_error();
        Ok(())
    }
}
