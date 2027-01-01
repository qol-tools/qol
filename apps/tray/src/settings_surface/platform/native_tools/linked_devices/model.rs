use super::snapshot::Snapshot;
use crate::features::linked_devices::settings::{CatalogOperation, InvitationInfo};
use crate::plugins::PluginId;
use qol_config::text::plural;
use qol_gpui::settings_panel::SettingsValueTone;
use qol_gpui::Word;
use qol_peers::admin::{
    AuthoritySummary, EnrollmentFailure, EnrollmentRequest, ExpectedAuthority, Lifecycle,
    NearbyRequest, NearbyState, PointzRequest, PointzStatus, Request, Response,
};
use qol_peers::enrollment::{
    EnrollmentRejection, ExportedInvitation, OutboundEnrollment, OutboundEnrollmentState,
};
use qol_peers::pointz::{PointzDevice, PointzPlugin, PointzTransport};
use qol_peers::{AuthorityLifetime, AuthorityStatus, PeerId};
use qol_plugin_api::operations::OperationKey;
use qol_runtime::{could_not, no};

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;

pub(super) const NAME_RULE: &str =
    "A name cannot be empty, start or end with a space, or be very long.";

const ENDS_WITH_QOL: &str = "The link ends when qol stops";

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Place {
    Nearby,
    Linked,
    Networks,
    Outgoing,
    Phones,
    Device(PeerId),
    Unmatched(PeerId),
}

#[derive(Clone, Copy, Default)]
pub(super) struct Known<'a> {
    pub snapshot: Option<&'a Snapshot>,
    pub catalog: Option<&'a [CatalogOperation]>,
    pub withheld: &'a [PluginId],
    pub source: Option<&'a (ExportedInvitation, InvitationInfo)>,
    pub invitation: Option<&'a Response>,
}

#[derive(Clone)]
pub(super) enum Action {
    Refresh,
    Name,
    Paste,
    Copy,
    Toggle(PluginId),
    Open(Place),
    Send(Request),
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Control {
    None,
    Value(String, SettingsValueTone),
    Toggle(bool),
    Chip,
}

pub(super) struct Row {
    pub label: String,
    pub detail: String,
    pub control: Control,
    pub verb: Option<Word>,
    pub opens: bool,
    pub action: Option<Action>,
    pub remove: Option<(Word, Action)>,
    pub header: bool,
}

impl Row {
    fn new(label: impl Into<String>, detail: impl Into<String>, action: Option<Action>) -> Self {
        Self {
            label: label.into(),
            detail: detail.into(),
            control: Control::None,
            verb: None,
            opens: false,
            action,
            remove: None,
            header: false,
        }
    }

    fn header(title: &str, colophon: &str) -> Self {
        Self {
            header: true,
            ..Self::new(title, colophon, None)
        }
    }

    fn value(mut self, text: impl Into<String>, tone: SettingsValueTone) -> Self {
        self.control = Control::Value(text.into(), tone);
        self
    }

    fn toggle(mut self, on: bool) -> Self {
        self.control = Control::Toggle(on);
        self.verb = Some(if on { Word::TURN_OFF } else { Word::TURN_ON });
        self
    }

    fn chip(mut self, verb: Word) -> Self {
        self.control = Control::Chip;
        self.verb = Some(verb);
        self
    }

    fn verb(mut self, verb: Word) -> Self {
        self.verb = Some(verb);
        self
    }

    fn opens(mut self) -> Self {
        self.verb = Some(Word::OPEN);
        self.opens = true;
        self
    }

    fn remove(mut self, verb: Word, action: Action) -> Self {
        self.remove = Some((verb, action));
        self
    }
}

pub(super) fn wants_enable(snapshot: &Snapshot) -> bool {
    match snapshot.status.lifecycle {
        Lifecycle::Inactive => true,
        Lifecycle::Active => snapshot
            .status
            .authority
            .as_ref()
            .is_some_and(|authority| authority.lifetime == AuthorityLifetime::Session),
        Lifecycle::Standby
        | Lifecycle::Stopping
        | Lifecycle::Unavailable { .. }
        | Lifecycle::Shutdown => false,
    }
}

fn ready(snapshot: &Snapshot) -> Option<&AuthoritySummary> {
    snapshot.status.authority.as_ref().filter(|authority| {
        matches!(snapshot.status.lifecycle, Lifecycle::Active)
            && authority.status == AuthorityStatus::Ready
    })
}

pub(super) fn rows(snapshot: Option<&Snapshot>) -> Vec<Row> {
    let mut rows = vec![Row::header(
        "this computer",
        "how other devices see this one",
    )];
    let Some(snapshot) = snapshot else {
        rows.push(
            Row::new("Refresh", "Check for changes", Some(Action::Refresh)).chip(Word::REFRESH),
        );
        return rows;
    };
    let Some(authority) = &snapshot.status.authority else {
        let detail = match snapshot.status.lifecycle {
            Lifecycle::Unavailable { .. } => String::from(could_not("start linking")),
            _ => "Links this computer to your other devices".into(),
        };
        let row = match snapshot.status.lifecycle {
            Lifecycle::Inactive => {
                Row::new("Linking", detail, Some(Action::Send(Request::Enable))).toggle(false)
            }
            ref lifecycle => Row::new("Linking", detail, None)
                .value(lifecycle_label(lifecycle), SettingsValueTone::Muted),
        };
        rows.push(row);
        return rows;
    };
    let expected = authority.expected();
    let ready = ready(snapshot).is_some();
    let mut name = Row::new(
        "Device name",
        "Shown to the devices you link",
        ready.then_some(Action::Name),
    )
    .value(authority.name.clone(), SettingsValueTone::Normal);
    if ready {
        name = name.verb(Word::RENAME);
    }
    rows.push(name);
    rows.push(if ready {
        Row::new(
            "Linking",
            lifetime_detail(authority.lifetime),
            Some(Action::Send(Request::Stop { expected })),
        )
        .toggle(true)
    } else {
        Row::new("Linking", lifetime_detail(authority.lifetime), None).value(
            linking_label(&snapshot.status.lifecycle, authority),
            SettingsValueTone::Attention,
        )
    });
    if !ready {
        return rows;
    }

    rows.extend(place_rows(snapshot));
    rows
}

fn place_rows(snapshot: &Snapshot) -> Vec<Row> {
    let mut rows = vec![
        Row::header("other devices", "found, linked and paired"),
        asks(
            opening(
                "Nearby devices",
                count(snapshot.nearby.len()),
                Place::Nearby,
            ),
            snapshot
                .nearby
                .iter()
                .filter(|device| wants_answer(device))
                .count(),
        ),
        opening("Linked devices", count(snapshot.peers.len()), Place::Linked),
        asks(
            opening(
                "Other networks",
                "Only when the devices cannot see each other",
                Place::Networks,
            ),
            snapshot.pending.len(),
        ),
    ];
    if let Some(pointz) = phones_of(snapshot) {
        let row = opening(
            "Phones",
            "PointZ phones that reach this computer",
            Place::Phones,
        );
        rows.push(match phone_trouble(pointz) {
            Some(trouble) => row.value(trouble, SettingsValueTone::Attention),
            None => row,
        });
    }
    rows
}

fn opening(label: &str, detail: impl Into<String>, place: Place) -> Row {
    Row::new(label, detail, Some(Action::Open(place))).opens()
}

fn count(devices: usize) -> String {
    match devices {
        0 => no("devices").to_string(),
        devices => plural(devices, "device", "devices"),
    }
}

fn asks(row: Row, requests: usize) -> Row {
    if requests == 0 {
        return row;
    }
    row.value(
        plural(requests, "request", "requests"),
        SettingsValueTone::Attention,
    )
}

fn wants_answer(device: &qol_peers::admin::NearbyDevice) -> bool {
    device
        .link
        .as_ref()
        .is_some_and(|link| matches!(link.state, NearbyState::Confirm {}))
}

fn phones_of(snapshot: &Snapshot) -> Option<&PointzStatus> {
    snapshot
        .pointz
        .as_ref()
        .filter(|pointz| !matches!(pointz.plugin, PointzPlugin::Absent))
}

fn phone_trouble(status: &PointzStatus) -> Option<&'static str> {
    if !matches!(status.plugin, PointzPlugin::Compatible) {
        return None;
    }
    if not_listening(status) {
        return Some("not listening");
    }
    must_pair_again(status).then_some("pair again")
}

fn not_listening(status: &PointzStatus) -> bool {
    matches!(
        status.transport,
        PointzTransport::PortBusy { .. } | PointzTransport::Failed { .. }
    )
}

fn must_pair_again(status: &PointzStatus) -> bool {
    status
        .migration
        .is_some_and(|migration| migration.phones_must_pair_again())
}

pub(super) fn page(known: Known<'_>, place: Place) -> Option<(String, Vec<Row>)> {
    let snapshot = known.snapshot?;
    let authority = ready(snapshot)?;
    let expected = authority.expected();
    match place {
        Place::Nearby => Some((
            "Nearby devices".into(),
            nearby_page(snapshot, authority.lifetime, expected),
        )),
        Place::Linked => Some(("Linked devices".into(), linked_rows(snapshot, expected))),
        Place::Networks => Some((
            "Other networks".into(),
            network_rows(known, snapshot, authority.lifetime, expected),
        )),
        Place::Outgoing => {
            let rows = outgoing_rows(snapshot, known.source, expected);
            (!rows.is_empty()).then(|| ("Outgoing requests".into(), rows))
        }
        Place::Phones => phones_of(snapshot).map(|status| {
            (
                "Phones".into(),
                phone_rows(status, &snapshot.phones, expected),
            )
        }),
        Place::Device(peer_id) => device_page(known, snapshot, authority, peer_id),
        Place::Unmatched(peer_id) => {
            let rows = unmatched_rows(snapshot, known.catalog, peer_id, expected);
            (!rows.is_empty()).then(|| ("Other permissions".into(), rows))
        }
    }
}

fn nearby_page(
    snapshot: &Snapshot,
    lifetime: AuthorityLifetime,
    expected: ExpectedAuthority,
) -> Vec<Row> {
    let mut rows = request_rows(snapshot, expected);
    rows.extend(nearby_rows(snapshot, lifetime, expected));
    rows
}

fn request_rows(snapshot: &Snapshot, expected: ExpectedAuthority) -> Vec<Row> {
    let mut rows = Vec::new();
    for device in &snapshot.nearby {
        let Some(state) = &device.link else {
            continue;
        };
        let decline = decline(device.peer_id, expected);
        match state.state {
            NearbyState::Confirm {} => rows.push(
                Row::new(
                    request_label(device),
                    format!("Link if {} shows the same code", device.name),
                    Some(Action::Open(Place::Device(device.peer_id))),
                )
                .opens()
                .remove(Word::DECLINE, decline),
            ),
            NearbyState::WaitingForPeer {} => rows.push(
                Row::new(
                    request_label(device),
                    format!(
                        "Choose Link on {} if it shows {}",
                        device.name,
                        link_code(device)
                    ),
                    None,
                )
                .value("waiting", SettingsValueTone::Muted)
                .remove(Word::CANCEL, decline),
            ),
            NearbyState::Connecting {} | NearbyState::Failed { .. } => {}
        }
    }
    if rows.is_empty() {
        return rows;
    }
    rows.insert(
        0,
        Row::header("link requests", "compare the code on both devices"),
    );
    rows
}

fn request_label(device: &qol_peers::admin::NearbyDevice) -> String {
    format!("{} \u{b7} {}", device.name, link_code(device))
}

fn link_code(device: &qol_peers::admin::NearbyDevice) -> String {
    device
        .link
        .as_ref()
        .and_then(|link| link.code)
        .map(|code| code.to_string())
        .unwrap_or_default()
}

fn decline(peer_id: PeerId, expected: ExpectedAuthority) -> Action {
    Action::Send(Request::Nearby {
        request: NearbyRequest::Decline { expected, peer_id },
    })
}

fn device_page(
    known: Known<'_>,
    snapshot: &Snapshot,
    authority: &AuthoritySummary,
    peer_id: PeerId,
) -> Option<(String, Vec<Row>)> {
    let expected = authority.expected();
    let request = snapshot
        .nearby
        .iter()
        .find(|device| device.peer_id == peer_id && wants_answer(device));
    if let Some(device) = request {
        return Some((
            device.name.clone(),
            request_card(
                device,
                known.catalog,
                known.withheld,
                authority.lifetime,
                expected,
            ),
        ));
    }
    let peer = snapshot.peers.iter().find(|peer| peer.peer_id == peer_id)?;
    Some((
        peer.name.clone(),
        linked_card(snapshot, peer, known.catalog, expected),
    ))
}

fn request_card(
    device: &qol_peers::admin::NearbyDevice,
    catalog: Option<&[CatalogOperation]>,
    withheld: &[PluginId],
    lifetime: AuthorityLifetime,
    expected: ExpectedAuthority,
) -> Vec<Row> {
    let grants = grants(catalog, withheld);
    let mut rows = vec![Row::new(
        "Link",
        before_linking(
            &format!("Only if {} shows {}", device.name, link_code(device)),
            lifetime,
        ),
        Some(Action::Send(Request::Nearby {
            request: NearbyRequest::Confirm {
                expected,
                peer_id: device.peer_id,
                grants,
            },
        })),
    )
    .chip(Word::LINK)];
    rows.extend(new_link_permissions(catalog, withheld));
    rows.push(
        Row::new(
            "Decline",
            "Neither device links",
            Some(decline(device.peer_id, expected)),
        )
        .chip(Word::DECLINE),
    );
    rows
}

fn grants(catalog: Option<&[CatalogOperation]>, withheld: &[PluginId]) -> Vec<OperationKey> {
    catalog
        .into_iter()
        .flatten()
        .filter(|operation| !withheld.contains(&operation.plugin_id))
        .map(|operation| operation.key.clone())
        .collect()
}

fn before_linking(detail: &str, lifetime: AuthorityLifetime) -> String {
    match lifetime {
        AuthorityLifetime::Session => format!("{detail}. {ENDS_WITH_QOL}"),
        AuthorityLifetime::Persistent => detail.to_owned(),
    }
}

fn nearby_rows(
    snapshot: &Snapshot,
    lifetime: AuthorityLifetime,
    expected: ExpectedAuthority,
) -> Vec<Row> {
    let mut rows = vec![Row::header("nearby", "devices on this network")];
    for device in &snapshot.nearby {
        let link = Action::Send(Request::Nearby {
            request: NearbyRequest::Link {
                expected,
                peer_id: device.peer_id,
                grants: Vec::new(),
            },
        });
        match device.link.as_ref().map(|link| link.state) {
            None => rows.push(
                Row::new(
                    &device.name,
                    before_linking("On this network, not linked", lifetime),
                    Some(link),
                )
                .chip(Word::LINK),
            ),
            Some(NearbyState::Connecting {}) => rows.push(
                Row::new(&device.name, "Asking it for a code", None)
                    .value("connecting", SettingsValueTone::Muted),
            ),
            Some(NearbyState::Failed { error }) => rows
                .push(Row::new(&device.name, failure_detail(error), Some(link)).chip(Word::RETRY)),
            Some(NearbyState::Confirm {} | NearbyState::WaitingForPeer {}) => {}
        }
    }
    if snapshot.nearby.is_empty() {
        rows.push(Row::new(
            "Looking for devices",
            "Open Linked devices on the other device. Both need to be on this network.",
            None,
        ));
    }
    if rows.len() == 1 {
        rows.clear();
    }
    rows
}

fn plugins(catalog: Option<&[CatalogOperation]>) -> Vec<&CatalogOperation> {
    let mut plugins: Vec<&CatalogOperation> = Vec::new();
    for operation in catalog.into_iter().flatten() {
        if !plugins
            .iter()
            .any(|seen| seen.plugin_id == operation.plugin_id)
        {
            plugins.push(operation);
        }
    }
    plugins
}

fn new_link_permissions(catalog: Option<&[CatalogOperation]>, withheld: &[PluginId]) -> Vec<Row> {
    plugins(catalog)
        .into_iter()
        .map(|operation| {
            Row::new(
                format!("Let it use {}", plugin_label(&operation.plugin_id)),
                operation.description.clone(),
                Some(Action::Toggle(operation.plugin_id.clone())),
            )
            .toggle(!withheld.contains(&operation.plugin_id))
        })
        .collect()
}

fn linked_rows(snapshot: &Snapshot, expected: ExpectedAuthority) -> Vec<Row> {
    let mut rows = Vec::new();
    if snapshot.peers.is_empty() {
        rows.push(Row::new(
            no("linked devices"),
            "Link one from Nearby devices",
            None,
        ));
    }
    for peer in &snapshot.peers {
        rows.push(
            Row::new(
                peer.name.clone(),
                connection_detail(snapshot, peer.peer_id),
                Some(Action::Open(Place::Device(peer.peer_id))),
            )
            .opens()
            .remove(
                Word::UNLINK,
                Action::Send(Request::Revoke {
                    expected,
                    peer_id: peer.peer_id,
                }),
            ),
        );
    }
    rows
}

fn connection_detail(snapshot: &Snapshot, peer_id: PeerId) -> &'static str {
    if snapshot
        .sessions
        .iter()
        .any(|session| session.peer_id == peer_id)
    {
        "Connected at last refresh"
    } else {
        "Not connected at last refresh"
    }
}

fn granted(snapshot: &Snapshot, peer_id: PeerId) -> &[OperationKey] {
    snapshot
        .grants
        .iter()
        .find(|(id, _)| *id == peer_id)
        .map(|(_, grants)| grants.as_slice())
        .unwrap_or_default()
}

fn set_grants(
    expected: ExpectedAuthority,
    peer_id: PeerId,
    grants: Vec<OperationKey>,
) -> Option<Action> {
    Some(Action::Send(Request::SetGrants {
        expected,
        peer_id,
        grants,
    }))
}

fn unmatched<'a>(
    granted: &'a [OperationKey],
    catalog: Option<&[CatalogOperation]>,
) -> Vec<&'a OperationKey> {
    granted
        .iter()
        .filter(|grant| {
            !catalog
                .into_iter()
                .flatten()
                .any(|operation| operation.key == **grant)
        })
        .collect()
}

fn unmatched_rows(
    snapshot: &Snapshot,
    catalog: Option<&[CatalogOperation]>,
    peer_id: PeerId,
    expected: ExpectedAuthority,
) -> Vec<Row> {
    let granted = granted(snapshot, peer_id);
    unmatched(granted, catalog)
        .into_iter()
        .map(|grant| {
            let kept = granted
                .iter()
                .filter(|key| *key != grant)
                .cloned()
                .collect();
            Row::new(
                format!("Can use {}", grant_label(grant)),
                "Its plugin is not installed here",
                set_grants(expected, peer_id, kept),
            )
            .chip(Word::REMOVE)
        })
        .collect()
}

fn linked_card(
    snapshot: &Snapshot,
    peer: &qol_peers::admin::PeerSummary,
    catalog: Option<&[CatalogOperation]>,
    expected: ExpectedAuthority,
) -> Vec<Row> {
    let mut rows = Vec::new();
    let granted = granted(snapshot, peer.peer_id);
    for plugin in plugins(catalog) {
        let owned: Vec<_> = catalog
            .into_iter()
            .flatten()
            .filter(|operation| operation.plugin_id == plugin.plugin_id)
            .map(|operation| &operation.key)
            .collect();
        let allowed = owned.iter().all(|key| granted.contains(key));
        let updated = if allowed {
            granted
                .iter()
                .filter(|key| !owned.contains(key))
                .cloned()
                .collect()
        } else {
            let mut updated = granted.to_vec();
            updated.extend(
                owned
                    .into_iter()
                    .filter(|key| !granted.contains(key))
                    .cloned(),
            );
            updated
        };
        rows.push(
            Row::new(
                format!("Can use {}", plugin_label(&plugin.plugin_id)),
                plugin.description.clone(),
                set_grants(expected, peer.peer_id, updated),
            )
            .toggle(allowed),
        );
    }
    if catalog.is_none() {
        rows.push(Row::new(
            "Could not load the permissions",
            "Refresh to retry. Existing permissions are retained.",
            None,
        ));
    }
    if catalog.is_some_and(|operations| operations.is_empty()) {
        rows.push(Row::new(
            no("permissions to allow"),
            "Existing permissions are retained.",
            None,
        ));
    }
    let others = unmatched(granted, catalog).len();
    if others > 0 {
        rows.push(opening(
            "Other permissions",
            format!(
                "{} without an installed plugin",
                plural(others, "permission", "permissions")
            ),
            Place::Unmatched(peer.peer_id),
        ));
    }
    rows.push(
        Row::new(
            "Unlink",
            "Both devices forget the link",
            Some(Action::Send(Request::Revoke {
                expected,
                peer_id: peer.peer_id,
            })),
        )
        .chip(Word::UNLINK),
    );
    rows
}

fn network_rows(
    known: Known<'_>,
    snapshot: &Snapshot,
    lifetime: AuthorityLifetime,
    expected: ExpectedAuthority,
) -> Vec<Row> {
    let mut rows = Vec::new();
    let current = known.invitation.filter(|response| {
        matches!(response, Response::Invitation { authority, .. }
            if authority.authority_id == expected.authority_id
                && authority.activation_id == expected.activation_id)
    });
    match current {
        Some(Response::Invitation { invitation, .. }) => {
            rows.push(
                Row::new(
                    "Copy invitation",
                    "Step 2 of 3: paste it on the other device within two minutes",
                    Some(Action::Copy),
                )
                .chip(Word::COPY),
            );
            rows.push(
                enroll(
                    "Cancel invitation",
                    "The invitation stops working",
                    EnrollmentRequest::CancelInvitation {
                        expected,
                        invitation: *invitation,
                    },
                )
                .chip(Word::CANCEL),
            );
        }
        _ => {
            rows.push(
                enroll(
                    "Create invitation",
                    &before_linking(
                        "Step 1 of 3: make one here, then paste it on the other device",
                        lifetime,
                    ),
                    EnrollmentRequest::CreateInvitation {
                        expected,
                        addresses: Vec::new(),
                    },
                )
                .chip(Word::CREATE),
            );
            rows.push(
                Row::new(
                    "Paste invitation",
                    before_linking(
                        "Have one already? Copy it on the other device, then paste it here",
                        lifetime,
                    ),
                    Some(Action::Paste),
                )
                .chip(Word::PASTE),
            );
        }
    }
    for pending in &snapshot.pending {
        let requester = format!(
            "{} \u{b7} {}",
            pending.name,
            lifetime_label(pending.remote_lifetime)
        );
        let detail = before_linking(&format!("Step 3 of 3: {requester}"), lifetime);
        rows.push(
            enroll(
                "Approve request",
                &detail,
                EnrollmentRequest::Approve {
                    expected,
                    key: pending.key,
                },
            )
            .chip(Word::APPROVE),
        );
        rows.push(
            enroll(
                "Reject request",
                &detail,
                EnrollmentRequest::Reject {
                    expected,
                    key: pending.key,
                },
            )
            .chip(Word::REJECT),
        );
    }
    if !outgoing(snapshot).is_empty() {
        rows.push(opening(
            "Outgoing requests",
            "Waiting for the other device",
            Place::Outgoing,
        ));
    }
    rows
}

fn outgoing(snapshot: &Snapshot) -> Vec<&OutboundEnrollment> {
    snapshot
        .outbound
        .iter()
        .filter(|item| {
            matches!(item.state, OutboundEnrollmentState::Pending {})
                && !snapshot
                    .nearby
                    .iter()
                    .any(|device| device.peer_id == item.key.peer && device.link.is_some())
        })
        .collect()
}

fn outgoing_rows(
    snapshot: &Snapshot,
    source: Option<&(ExportedInvitation, InvitationInfo)>,
    expected: ExpectedAuthority,
) -> Vec<Row> {
    outgoing(snapshot)
        .into_iter()
        .flat_map(|item| outbound_rows(item, snapshot, source, expected))
        .collect()
}

fn outbound_rows(
    item: &OutboundEnrollment,
    snapshot: &Snapshot,
    source: Option<&(ExportedInvitation, InvitationInfo)>,
    expected: ExpectedAuthority,
) -> Vec<Row> {
    let transaction = item.key.transaction;
    let attempt = snapshot
        .attempts
        .iter()
        .find(|(id, _)| *id == transaction)
        .map(|(_, state)| state);
    let detail = format!(
        "Approve it on the other device \u{b7} {}",
        attempt
            .map(crate::features::linked_devices::enrollment::attempt_name)
            .unwrap_or("unavailable")
    );
    let mut rows = vec![Row::new("Outgoing request", detail.clone(), None)
        .value("pending", SettingsValueTone::Attention)];
    if let Some((_, info)) = source
        .filter(|(_, info)| info.invitation == item.key.invitation && info.peer == item.key.peer)
    {
        rows.push(
            enroll(
                "Finish the earlier link request",
                &detail,
                EnrollmentRequest::Recover {
                    expected,
                    transaction,
                    endpoints: info.endpoints.clone(),
                },
            )
            .chip(Word::RECOVER),
        );
    }
    rows.push(
        enroll(
            "Abandon",
            &detail,
            EnrollmentRequest::Abandon {
                expected,
                transaction,
            },
        )
        .chip(Word::ABANDON),
    );
    rows
}

fn phone_rows(
    status: &PointzStatus,
    phones: &[PointzDevice],
    expected: ExpectedAuthority,
) -> Vec<Row> {
    if matches!(status.plugin, PointzPlugin::Legacy) {
        return vec![Row::new(
            "PointZerver",
            "Keeps its own phone pairing until PointZerver is updated",
            None,
        )];
    }
    let mut rows = Vec::new();
    if must_pair_again(status) {
        rows.push(Row::new(
            "Some phones must pair again",
            "Not every PointZerver pairing could move into linked devices",
            None,
        ));
    }
    if not_listening(status) {
        rows.push(Row::new(
            "PointZerver is not listening",
            "Another program may be using its network ports",
            None,
        ));
    }
    if phones.is_empty() {
        rows.push(Row::new(
            no("paired phones"),
            "Pair a phone from PointZerver settings",
            None,
        ));
    }
    for phone in phones {
        rows.push(
            send(
                "Remove phone",
                &phone.name,
                Request::Pointz {
                    request: PointzRequest::Remove {
                        expected,
                        device_id: phone.device_id,
                    },
                },
            )
            .chip(Word::REMOVE),
        );
    }
    rows
}

fn failure_detail(error: EnrollmentFailure) -> &'static str {
    match error {
        EnrollmentFailure::Transport | EnrollmentFailure::Unavailable => {
            "Could not reach it. Check that Linked devices is open there, then retry."
        }
        EnrollmentFailure::Rejected(EnrollmentRejection::Expired) => {
            "The code ran out before both devices chose Link"
        }
        EnrollmentFailure::Rejected(
            EnrollmentRejection::Cancelled | EnrollmentRejection::InvalidInvitation,
        ) => "It declined, or its request ended",
        EnrollmentFailure::Rejected(EnrollmentRejection::Capacity)
        | EnrollmentFailure::Capacity => "It is busy with other requests. Retry in a moment.",
        EnrollmentFailure::Abandoned => "Cancelled here",
        _ => "Could not link. Retry to start again.",
    }
}

fn plugin_label(plugin: &PluginId) -> String {
    let name = plugin
        .as_str()
        .strip_prefix("qol-")
        .unwrap_or(plugin.as_str());
    let mut characters = name.chars();
    characters
        .next()
        .map(|first| first.to_uppercase().chain(characters).collect())
        .unwrap_or_default()
}

fn grant_label(grant: &OperationKey) -> String {
    format!("{} {}", grant.kind.as_str(), grant.name)
}

fn lifecycle_label(lifecycle: &Lifecycle) -> &'static str {
    match lifecycle {
        Lifecycle::Inactive => "off",
        Lifecycle::Standby => "starting",
        Lifecycle::Active => "on",
        Lifecycle::Stopping => "stopping",
        Lifecycle::Unavailable { .. } => "unavailable",
        Lifecycle::Shutdown => "shut down",
    }
}

fn lifetime_label(lifetime: AuthorityLifetime) -> &'static str {
    match lifetime {
        AuthorityLifetime::Session => "this session",
        AuthorityLifetime::Persistent => "persistent",
    }
}

fn lifetime_detail(lifetime: AuthorityLifetime) -> &'static str {
    match lifetime {
        AuthorityLifetime::Session => "Links end when qol stops. Keep settings in place keeps them",
        AuthorityLifetime::Persistent => "Links stay after qol stops",
    }
}

fn linking_label(lifecycle: &Lifecycle, authority: &AuthoritySummary) -> String {
    if authority.status != AuthorityStatus::Ready {
        return "faulted".into();
    }
    match lifecycle {
        Lifecycle::Active => "on".into(),
        lifecycle => lifecycle_label(lifecycle).into(),
    }
}

fn send(label: &str, detail: &str, request: Request) -> Row {
    Row::new(label, detail, Some(Action::Send(request)))
}

fn enroll(label: &str, detail: &str, request: EnrollmentRequest) -> Row {
    send(label, detail, Request::Enrollment { request })
}
