use std::net::Ipv4Addr;

use tokio::net::TcpListener;

use super::*;
use crate::service::{enrollment::EnrollmentOutcome, SessionKind};

#[test]
fn retained_unknown_results_are_not_evicted_to_admit_a_new_transaction() {
    let authority = PeerAuthority::session("local".into(), std::time::SystemTime::now()).unwrap();
    let remote = PeerAuthority::session("remote".into(), std::time::SystemTime::now()).unwrap();
    let invitation = remote
        .create_invitation(vec!["127.0.0.1:1234".parse().unwrap()])
        .unwrap();
    let transaction = authority
        .prepare_join(authority.projection().unwrap().revision, &invitation)
        .unwrap();
    let (control, _owner) = prepare(std::net::Ipv4Addr::LOCALHOST, true);
    for index in 0..=MAX_RESULTS {
        let key = TransactionId::from_random((index as u128).to_be_bytes());
        if key == transaction {
            continue;
        }
        if control.attempts.lock().len() == MAX_RESULTS {
            break;
        }
        control.attempts.lock().insert(
            key,
            Attempt {
                state: AttemptState::Unknown {
                    reason: EnrollmentFailure::Transport,
                },
                cancel: None,
            },
        );
    }
    let result = control.admit(
        &authority,
        authority.projection().unwrap().revision,
        transaction,
        Some(invitation.export().unwrap()),
        Vec::new(),
        Vec::new(),
    );
    assert_eq!(result, Err(refusal(EnrollmentFailure::Capacity)));
    assert_eq!(control.attempts.lock().len(), MAX_RESULTS);
    assert!(control.attempts.lock().values().all(|attempt| matches!(
        attempt.state,
        AttemptState::Unknown {
            reason: EnrollmentFailure::Transport
        }
    )));
}

fn session(name: &str) -> PeerAuthority {
    PeerAuthority::session(name.into(), std::time::SystemTime::now()).unwrap()
}

fn revision(authority: &PeerAuthority) -> StoreRevision {
    authority.projection().unwrap().revision
}

async fn listen(authority: PeerAuthority) -> SocketAddr {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let config = authority.enrollment_server_config().unwrap();
            let Ok(connection) = config.accept(stream).await else {
                continue;
            };
            let _ = match connection.session_kind() {
                SessionKind::Nearby => authority.serve_nearby(connection, address).await,
                SessionKind::Normal | SessionKind::Enrollment => {
                    authority.serve_enrollment(connection).await.map(|_| ())
                }
            };
        }
    });
    address
}

struct DeadAndWrong {
    endpoints: Vec<SocketAddr>,
    stranger: PeerAuthority,
    _silent: TcpListener,
}

async fn dead_and_wrong() -> DeadAndWrong {
    let refused = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap()
        .local_addr()
        .unwrap();
    let silent = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let stranger = session("stranger");
    let wrong = listen(stranger.clone()).await;
    DeadAndWrong {
        endpoints: vec![refused, silent.local_addr().unwrap(), wrong],
        stranger,
        _silent: silent,
    }
}

#[tokio::test]
async fn a_join_reaches_the_inviter_behind_dead_and_wrong_addresses() {
    let inviter = session("inviter");
    let joiner = session("joiner");
    let mut ahead = dead_and_wrong().await;
    ahead.endpoints.push(listen(inviter.clone()).await);
    let invitation = inviter.create_invitation(ahead.endpoints.clone()).unwrap();
    let transaction = joiner.prepare_join(revision(&joiner), &invitation).unwrap();
    let document = invitation.export().unwrap();
    let approve = async {
        let mut changes = inviter.watch_enrollment();
        loop {
            if let Some(request) = inviter.pending_enrollments().unwrap().first() {
                inviter
                    .approve_enrollment(revision(&inviter), request.key)
                    .unwrap();
                return;
            }
            changes.changed().await.unwrap();
        }
    };
    let join = transport::exchange(
        &joiner,
        invitation.inviter_pin(),
        transaction,
        &ahead.endpoints,
        Some(&document),
    );
    let (outcome, ()) = tokio::time::timeout(Duration::from_secs(20), async {
        tokio::join!(join, approve)
    })
    .await
    .unwrap();
    assert!(matches!(outcome.unwrap(), EnrollmentOutcome::Completed(_)));
    assert!(ahead.stranger.pending_enrollments().unwrap().is_empty());
}

#[tokio::test]
async fn a_nearby_offer_comes_from_the_wanted_device_behind_dead_and_wrong_addresses() {
    let inviter = session("inviter");
    let joiner = session("joiner");
    let mut ahead = dead_and_wrong().await;
    ahead.endpoints.push(listen(inviter.clone()).await);
    let (_keep, cancel) = watch::channel(false);
    let job = OfferJob {
        peer: inviter.local_pin().unwrap().peer_id(),
        endpoints: ahead.endpoints.clone(),
        cancel,
    };
    let offer = tokio::time::timeout(Duration::from_secs(20), nearby::offer(joiner, job))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        offer.invitation.inviter_pin(),
        &inviter.local_pin().unwrap()
    );
    assert_eq!(inviter.inbound_nearby().unwrap().len(), 1);
    assert!(ahead.stranger.inbound_nearby().unwrap().is_empty());
}

#[tokio::test]
async fn no_address_is_used_when_none_proves_the_wanted_identity() {
    let joiner = session("joiner");
    let stranger = session("stranger");
    let wanted = session("wanted").local_pin().unwrap();
    let endpoints = [listen(stranger).await];
    let config = joiner.enrollment_client_config(wanted).unwrap();
    let connection = dial::first_verified(&endpoints, move |stream| {
        let config = config.clone();
        async move { config.connect(stream).await }
    })
    .await;
    assert!(connection.is_none());
}
