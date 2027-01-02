use qol_peers::admin::{Error, PointzRequest, Request, Response};
use qol_runtime::protocol::Told;
use qol_runtime::{could_not, CouldNot, PlatformStateClient};

pub(crate) fn begin() -> Result<Told, CouldNot> {
    let mut answer = request(PointzRequest::BeginPairing {});
    if matches!(
        answer,
        Some(Response::Error {
            error: Error::PointzUnavailable
        })
    ) && matches!(
        request(PointzRequest::Serve { on: true }),
        Some(Response::PointzStatus { .. })
    ) {
        answer = request(PointzRequest::BeginPairing {});
    }
    match answer {
        Some(Response::PointzPairing { pairing }) if pairing.open => {
            log::info!(
                "PointZ pairing open for {} seconds",
                pairing.seconds_remaining
            );
            Ok(Told::says("Ready to pair").opening("Open the code", "settings"))
        }
        Some(Response::Error { error }) => Err(could_not("start pairing").logged(error)),
        _ => Err(could_not("start pairing").logged("qol-tray did not open it")),
    }
}

pub(crate) fn request(request: PointzRequest) -> Option<Response> {
    PlatformStateClient::from_env()
        .peer_admin(Request::Pointz { request })
        .ok()
}

pub(crate) fn status() -> Option<qol_peers::admin::PointzStatus> {
    match request(PointzRequest::Status {}) {
        Some(Response::PointzStatus { status }) => Some(status),
        _ => None,
    }
}
