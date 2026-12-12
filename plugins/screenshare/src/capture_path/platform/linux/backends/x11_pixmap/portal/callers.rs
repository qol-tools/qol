use zbus::fdo::{self, DBusProxy};
use zbus::message::Header;
use zbus::names::BusName;
use zbus::Connection;

const REFUSED: &str = "only the xdg-desktop-portal frontend may call this backend";

pub(super) enum Callers {
    OwnerOf(&'static str),
    #[cfg(test)]
    Only(String),
}

impl Callers {
    pub(super) fn owner_of(name: &'static str) -> Self {
        Self::OwnerOf(name)
    }

    pub(super) async fn admit(
        &self,
        connection: &Connection,
        header: &Header<'_>,
    ) -> fdo::Result<()> {
        let sender = header.sender().map(|name| name.as_str().to_owned());
        let expected = self.expected(connection).await;
        if admitted(sender.as_deref(), expected.as_deref()) {
            return Ok(());
        }
        log::warn!(
            "refused a ScreenCast call from {}",
            sender.as_deref().unwrap_or("an unnamed sender")
        );
        Err(fdo::Error::AccessDenied(REFUSED.into()))
    }

    async fn expected(&self, connection: &Connection) -> Option<String> {
        match self {
            Self::OwnerOf(name) => owner(connection, name).await,
            #[cfg(test)]
            Self::Only(name) => Some(name.clone()),
        }
    }
}

async fn owner(connection: &Connection, name: &'static str) -> Option<String> {
    let bus_name = BusName::try_from(name).ok()?;
    let proxy = DBusProxy::new(connection).await.ok()?;
    match proxy.get_name_owner(bus_name).await {
        Ok(owner) => Some(owner.as_str().to_owned()),
        Err(error) => {
            log::warn!("{name} has no owner: {error}");
            None
        }
    }
}

fn admitted(sender: Option<&str>, expected: Option<&str>) -> bool {
    matches!((sender, expected), (Some(sender), Some(expected)) if sender == expected)
}

#[cfg(test)]
mod tests {
    use super::admitted;

    #[test]
    fn only_the_frontend_named_by_the_bus_is_admitted() {
        let cases = [
            (Some(":1.7"), Some(":1.7"), true),
            (Some(":1.8"), Some(":1.7"), false),
            (None, Some(":1.7"), false),
            (Some(":1.7"), None, false),
            (None, None, false),
            (Some(":1.70"), Some(":1.7"), false),
        ];
        for (sender, expected, admit) in cases {
            assert_eq!(
                admitted(sender, expected),
                admit,
                "sender: {sender:?} expected: {expected:?}"
            );
        }
    }
}
