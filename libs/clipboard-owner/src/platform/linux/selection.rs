use std::sync::Arc;
use std::time::Instant;

use anyhow::Result;
use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::xproto::{
    self, Atom, AtomEnum, ChangeWindowAttributesAux, ConnectionExt as _, CreateWindowAux,
    EventMask, PropMode, Property, SelectionNotifyEvent, Window, WindowClass,
};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

use super::files::FileForms;
use crate::serving::{self, Action, Form, Names, Request, Serving};
use crate::Taking;

const CUT_MARK: &[u8] = b"1";
const MAX_CHUNK: usize = 256 * 1024;
const REQUEST_HEADER_ROOM: usize = 64;

pub fn hidden_window(conn: &RustConnection, screen: usize) -> Result<Window> {
    let window = conn.generate_id()?;
    conn.create_window(
        x11rb::COPY_DEPTH_FROM_PARENT,
        window,
        conn.setup().roots[screen].root,
        0,
        0,
        1,
        1,
        0,
        WindowClass::INPUT_ONLY,
        x11rb::COPY_FROM_PARENT,
        &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE),
    )?;
    Ok(window)
}

pub struct X11Selection {
    window: Window,
    clipboard: Atom,
    utf8_string: Atom,
    text_plain_utf8: Atom,
    text_plain: Atom,
    text: Atom,
    png: Atom,
    uri_list: Atom,
    marked_files: Atom,
    cut_mark: Atom,
    serving: Serving,
}

impl X11Selection {
    pub fn new(conn: &RustConnection, window: Window) -> Result<Self> {
        let intern = |name: &str| -> Result<Atom> {
            Ok(conn.intern_atom(false, name.as_bytes())?.reply()?.atom)
        };
        let clipboard = intern("CLIPBOARD")?;
        let names = Names {
            selection: clipboard,
            targets: intern("TARGETS")?,
            atom_list: AtomEnum::ATOM.into(),
            incr: intern("INCR")?,
        };
        let chunk = conn
            .maximum_request_bytes()
            .saturating_sub(REQUEST_HEADER_ROOM)
            .min(MAX_CHUNK);
        Ok(Self {
            window,
            clipboard,
            utf8_string: intern("UTF8_STRING")?,
            text_plain_utf8: intern("text/plain;charset=utf-8")?,
            text_plain: intern("text/plain")?,
            text: intern("TEXT")?,
            png: intern("image/png")?,
            uri_list: intern("text/uri-list")?,
            marked_files: intern("x-special/gnome-copied-files")?,
            cut_mark: intern("application/x-kde-cutselection")?,
            serving: Serving::new(names, chunk),
        })
    }

    pub fn text_forms(&self, data: Arc<[u8]>) -> Vec<Form> {
        let string: Atom = AtomEnum::STRING.into();
        [
            (self.utf8_string, self.utf8_string),
            (self.text_plain_utf8, self.text_plain_utf8),
            (self.text_plain, self.text_plain),
            (string, string),
            (self.text, self.utf8_string),
        ]
        .into_iter()
        .map(|(target, kind)| Form {
            target,
            kind,
            data: data.clone(),
        })
        .collect()
    }

    pub fn png_forms(&self, data: Arc<[u8]>) -> Vec<Form> {
        vec![Form {
            target: self.png,
            kind: self.png,
            data,
        }]
    }

    pub(super) fn file_forms(&self, data: &[u8], taking: Taking) -> Vec<Form> {
        let files = FileForms::read(data, taking);
        let same = |target: Atom, data: Arc<[u8]>| Form {
            target,
            kind: target,
            data,
        };
        let mut forms = vec![
            same(self.uri_list, files.uri_list),
            same(self.marked_files, files.marked),
        ];
        if taking == Taking::Cut {
            forms.push(same(self.cut_mark, CUT_MARK.into()));
        }
        forms.extend(self.text_forms(files.plain));
        forms
    }

    pub fn claim(
        &mut self,
        conn: &RustConnection,
        forms: Vec<Form>,
        until: Option<Instant>,
    ) -> Result<bool> {
        self.serving.offer(forms, until);
        conn.set_selection_owner(self.window, self.clipboard, x11rb::CURRENT_TIME)?;
        conn.flush()?;
        let owned = self.owns(conn)?;
        if !owned {
            self.serving.withdraw();
        }
        Ok(owned)
    }

    pub fn release(&mut self, conn: &RustConnection) -> Result<()> {
        self.serving.withdraw();
        if self.owns(conn)? {
            conn.set_selection_owner(x11rb::NONE, self.clipboard, x11rb::CURRENT_TIME)?;
            conn.flush()?;
        }
        Ok(())
    }

    pub fn expired(&self, now: Instant) -> bool {
        self.serving.expired(now)
    }

    pub fn finished(&self) -> bool {
        self.serving.finished()
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.serving.deadline()
    }

    pub fn handle(&mut self, conn: &RustConnection, event: &Event, now: Instant) -> Result<bool> {
        let (event, addressed_to_owner) = match event {
            Event::SelectionRequest(request) => (
                serving::Event::Requested(Request {
                    requestor: request.requestor,
                    selection: request.selection,
                    target: request.target,
                    property: request.property,
                    time: request.time,
                }),
                true,
            ),
            Event::SelectionClear(clear) if clear.selection == self.clipboard => (
                serving::Event::Cleared {
                    still_owner: self.owns(conn)?,
                },
                true,
            ),
            Event::PropertyNotify(change) if change.state == Property::DELETE => (
                serving::Event::PropertyDeleted {
                    window: change.window,
                    property: change.atom,
                },
                false,
            ),
            Event::DestroyNotify(gone) => (serving::Event::WindowGone(gone.window), false),
            _ => return Ok(false),
        };
        let actions = self.serving.step(event, now);
        let consumed = addressed_to_owner || !actions.is_empty();
        self.perform(conn, actions)?;
        Ok(consumed)
    }

    pub fn drop_stalled(&mut self, conn: &RustConnection, now: Instant) -> Result<bool> {
        let actions = self.serving.drop_stalled(now);
        let dropped = !actions.is_empty();
        self.perform(conn, actions)?;
        Ok(dropped)
    }

    fn owns(&self, conn: &RustConnection) -> Result<bool> {
        Ok(conn.get_selection_owner(self.clipboard)?.reply()?.owner == self.window)
    }

    fn perform(&self, conn: &RustConnection, actions: Vec<Action>) -> Result<()> {
        if actions.is_empty() {
            return Ok(());
        }
        for action in actions {
            match action {
                Action::Watch(window) => self.listen(
                    conn,
                    window,
                    EventMask::PROPERTY_CHANGE | EventMask::STRUCTURE_NOTIFY,
                )?,
                Action::Unwatch(window) => self.listen(conn, window, EventMask::NO_EVENT)?,
                Action::WriteBytes {
                    window,
                    property,
                    kind,
                    data,
                    span,
                } => {
                    conn.change_property8(PropMode::REPLACE, window, property, kind, &data[span])?;
                }
                Action::WriteWords {
                    window,
                    property,
                    kind,
                    words,
                } => {
                    conn.change_property32(PropMode::REPLACE, window, property, kind, &words)?;
                }
                Action::Answer { request, property } => {
                    let notify = SelectionNotifyEvent {
                        response_type: xproto::SELECTION_NOTIFY_EVENT,
                        sequence: 0,
                        time: request.time,
                        requestor: request.requestor,
                        selection: request.selection,
                        target: request.target,
                        property: property.unwrap_or(x11rb::NONE),
                    };
                    conn.send_event(false, request.requestor, EventMask::NO_EVENT, notify)?;
                }
            }
        }
        conn.flush()?;
        Ok(())
    }

    fn listen(&self, conn: &RustConnection, window: Window, events: EventMask) -> Result<()> {
        if window == self.window {
            return Ok(());
        }
        conn.change_window_attributes(
            window,
            &ChangeWindowAttributesAux::new().event_mask(events),
        )?;
        Ok(())
    }
}
