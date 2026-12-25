use std::{
    io,
    pin::Pin,
    task::{Context, Poll},
    time::{Duration, SystemTime},
};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, ReadBuf};
use tokio_rustls::TlsStream;

use crate::{
    service::{identity::unix_seconds, validate_certificate, CertificateError, PeerError, PeerPin},
    PeerId,
};

use super::{ENROLLMENT_ALPN, NEARBY_ALPN, NORMAL_ALPN};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionKind {
    Normal,
    Enrollment,
    Nearby,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RemoteIdentity(PeerPin);

impl RemoteIdentity {
    pub fn pin(&self) -> &PeerPin {
        &self.0
    }

    pub fn peer_id(&self) -> PeerId {
        self.0.peer_id()
    }
}

pub struct PeerConnection<S> {
    stream: TlsStream<S>,
    remote: RemoteIdentity,
    kind: SessionKind,
}

impl<S: AsyncRead + AsyncWrite + Unpin> PeerConnection<S> {
    pub fn remote_identity(&self) -> &RemoteIdentity {
        &self.remote
    }

    pub fn session_kind(&self) -> SessionKind {
        self.kind
    }

    pub(in crate::service) async fn refused_as_unlinked(&mut self) -> bool {
        let mut byte = [0; 1];
        let _ = tokio::time::timeout(Duration::from_secs(1), self.stream.read(&mut byte)).await;
        let TlsStream::Client(stream) = &mut self.stream else {
            return false;
        };
        matches!(
            stream.get_mut().1.process_new_packets(),
            Err(rustls::Error::AlertReceived(
                rustls::AlertDescription::CertificateRevoked
            ))
        )
    }

    pub(super) fn from_verified_stream(
        stream: TlsStream<S>,
        kind: SessionKind,
    ) -> Result<Self, PeerError> {
        let (_, connection) = stream.get_ref();
        let alpn = match kind {
            SessionKind::Normal => NORMAL_ALPN,
            SessionKind::Enrollment => ENROLLMENT_ALPN,
            SessionKind::Nearby => NEARBY_ALPN,
        };
        if connection.is_handshaking()
            || connection.protocol_version() != Some(rustls::ProtocolVersion::TLSv1_3)
            || connection.alpn_protocol() != Some(alpn)
        {
            return Err(PeerError::Protocol);
        }
        let certificates = connection
            .peer_certificates()
            .ok_or(PeerError::MissingIdentity)?;
        let [certificate] = certificates else {
            return Err(CertificateError::Chain.into());
        };
        let pin = validate_certificate(certificate.as_ref(), unix_seconds(SystemTime::now())?)?;
        Ok(Self {
            stream,
            remote: RemoteIdentity(pin),
            kind,
        })
    }

    #[cfg(test)]
    pub(super) fn handshake_kind(&self) -> Option<rustls::HandshakeKind> {
        self.stream.get_ref().1.handshake_kind()
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> AsyncRead for PeerConnection<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_read(cx, buffer)
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> AsyncWrite for PeerConnection<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.stream).poll_write(cx, bytes)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}
