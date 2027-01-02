use crate::{Content, Taking};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Offer {
    Text,
    Png,
    Files(Taking),
}

impl From<Content> for Offer {
    fn from(content: Content) -> Self {
        match content {
            Content::Text => Self::Text,
            Content::Png => Self::Png,
        }
    }
}
