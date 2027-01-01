use std::{future::Future, net::SocketAddr};

use tokio::{net::TcpStream, task::JoinSet, time::timeout};

use super::IO_DEADLINE;
use crate::service::{PeerConnection, PeerError};

pub(super) async fn first_verified<C, F>(
    endpoints: &[SocketAddr],
    handshake: C,
) -> Option<PeerConnection<TcpStream>>
where
    C: Fn(TcpStream) -> F + Clone + Send + 'static,
    F: Future<Output = Result<PeerConnection<TcpStream>, PeerError>> + Send + 'static,
{
    let mut attempts = JoinSet::new();
    for endpoint in endpoints.iter().copied() {
        let handshake = handshake.clone();
        attempts.spawn(async move {
            let stream = timeout(IO_DEADLINE, TcpStream::connect(endpoint))
                .await
                .ok()?
                .ok()?;
            timeout(IO_DEADLINE, handshake(stream)).await.ok()?.ok()
        });
    }
    while let Some(attempt) = attempts.join_next().await {
        if let Ok(Some(connection)) = attempt {
            return Some(connection);
        }
    }
    None
}
