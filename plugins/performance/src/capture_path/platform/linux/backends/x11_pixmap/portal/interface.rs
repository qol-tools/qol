use std::sync::Arc;

use zbus::fdo;
use zbus::message::Header;
use zbus::zvariant::OwnedObjectPath;
use zbus::{Connection, ObjectServer};

use super::callers::Callers;
use super::options::{
    empty_reply, reply_of, selected, Vardict, CURSOR_EMBEDDED, CURSOR_HIDDEN, RESPONSE_OTHER,
    RESPONSE_SUCCESS,
};
use super::session::{begin_request, Answer, Supervisor};
use crate::capture_path::SourceTypes;

const BACKEND_VERSION: u32 = 4;
const SESSION_VERSION: u32 = 1;
const TYPES_OPTION: &str = "types";
const CURSOR_MODE_OPTION: &str = "cursor_mode";

pub(super) struct ScreenCast {
    supervisor: Arc<Supervisor>,
    callers: Arc<Callers>,
}

pub(super) struct SessionObject {
    session: String,
    supervisor: Arc<Supervisor>,
    callers: Arc<Callers>,
}

pub(super) struct RequestObject {
    request: String,
    supervisor: Arc<Supervisor>,
    callers: Arc<Callers>,
}

impl ScreenCast {
    pub(super) fn new(supervisor: Arc<Supervisor>, callers: Callers) -> Self {
        Self {
            supervisor,
            callers: Arc::new(callers),
        }
    }
}

fn requested(options: &Vardict, key: &str) -> String {
    match options.get(key).map(u32::try_from) {
        Some(Ok(value)) => value.to_string(),
        Some(Err(_)) => "malformed".to_owned(),
        None => "unset".to_owned(),
    }
}

#[zbus::interface(name = "org.freedesktop.impl.portal.ScreenCast")]
impl ScreenCast {
    #[zbus(out_args("response", "results"))]
    #[allow(clippy::too_many_arguments)]
    async fn create_session(
        &self,
        _handle: OwnedObjectPath,
        session_handle: OwnedObjectPath,
        app_id: String,
        _options: Vardict,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &Connection,
        #[zbus(object_server)] server: &ObjectServer,
    ) -> fdo::Result<(u32, Vardict)> {
        self.callers.admit(connection, &header).await?;
        let session = session_handle.as_str();
        if let Err(refusal) = self.supervisor.create(session, &app_id) {
            log::warn!("CreateSession for {session} was refused: {refusal:?}");
            return Ok(empty_reply(RESPONSE_OTHER));
        }
        let object = SessionObject {
            session: session.to_owned(),
            supervisor: self.supervisor.clone(),
            callers: self.callers.clone(),
        };
        if let Err(error) = server.at(session, object).await {
            log::warn!("{session} cannot be served: {error}");
            self.supervisor.forget(session);
            return Ok(empty_reply(RESPONSE_OTHER));
        }
        Ok(empty_reply(RESPONSE_SUCCESS))
    }

    #[zbus(out_args("response", "results"))]
    async fn select_sources(
        &self,
        _handle: OwnedObjectPath,
        session_handle: OwnedObjectPath,
        _app_id: String,
        options: Vardict,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &Connection,
    ) -> fdo::Result<(u32, Vardict)> {
        self.callers.admit(connection, &header).await?;
        let session = session_handle.as_str();
        log::info!(
            "SelectSources asks for types={} cursor_mode={}",
            requested(&options, TYPES_OPTION),
            requested(&options, CURSOR_MODE_OPTION)
        );
        let selection = match selected(&options) {
            Ok(selection) => selection,
            Err(unserved) => {
                log::warn!("SelectSources for {session} asks for what is not served: {unserved:?}");
                return Ok(empty_reply(RESPONSE_OTHER));
            }
        };
        match self
            .supervisor
            .select(session, selection.cursor, selection.types)
        {
            Ok(()) => Ok(empty_reply(RESPONSE_SUCCESS)),
            Err(refusal) => {
                log::warn!("SelectSources for {session} was refused: {refusal:?}");
                Ok(empty_reply(RESPONSE_OTHER))
            }
        }
    }

    #[zbus(out_args("response", "results"))]
    #[allow(clippy::too_many_arguments)]
    async fn start(
        &self,
        handle: OwnedObjectPath,
        session_handle: OwnedObjectPath,
        _app_id: String,
        _parent_window: String,
        _options: Vardict,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &Connection,
        #[zbus(object_server)] server: &ObjectServer,
    ) -> fdo::Result<(u32, Vardict)> {
        let trace = begin_request();
        trace.mark("portal_start");
        self.callers.admit(connection, &header).await?;
        let request = handle.as_str();
        let session = session_handle.as_str();
        let object = RequestObject {
            request: request.to_owned(),
            supervisor: self.supervisor.clone(),
            callers: self.callers.clone(),
        };
        let exported = match server.at(request, object).await {
            Ok(exported) => exported,
            Err(error) => {
                log::warn!("{request} cannot be served, so it cannot be closed: {error}");
                false
            }
        };
        let answer = match self.supervisor.start(session, request, trace) {
            Ok(reply) => reply.await.unwrap_or(Answer::Failed),
            Err(refusal) => {
                log::warn!("Start for {session} was refused: {refusal:?}");
                Answer::Failed
            }
        };
        if exported {
            if let Err(error) = server.remove::<RequestObject, _>(request).await {
                log::debug!("{request} was already gone: {error}");
            }
        }
        Ok(reply_of(&answer))
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn available_source_types(&self) -> u32 {
        SourceTypes::Both.bits()
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn available_cursor_modes(&self) -> u32 {
        CURSOR_HIDDEN | CURSOR_EMBEDDED
    }

    #[zbus(property(emits_changed_signal = "const"), name = "version")]
    fn version(&self) -> u32 {
        BACKEND_VERSION
    }
}

#[zbus::interface(name = "org.freedesktop.impl.portal.Session")]
impl SessionObject {
    async fn close(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &Connection,
        #[zbus(object_server)] server: &ObjectServer,
    ) -> fdo::Result<()> {
        self.callers.admit(connection, &header).await?;
        self.supervisor.close_session(&self.session);
        if let Err(error) = server
            .remove::<SessionObject, _>(self.session.as_str())
            .await
        {
            log::debug!("{} was already gone: {error}", self.session);
        }
        Ok(())
    }

    #[zbus(property(emits_changed_signal = "const"), name = "version")]
    fn version(&self) -> u32 {
        SESSION_VERSION
    }
}

#[zbus::interface(name = "org.freedesktop.impl.portal.Request")]
impl RequestObject {
    async fn close(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &Connection,
    ) -> fdo::Result<()> {
        self.callers.admit(connection, &header).await?;
        self.supervisor.close_request(&self.request);
        Ok(())
    }
}
