use super::super::feed::{Feed, Unobservable};

pub(in super::super) fn start(feed: &'static Feed) {
    feed.refused(Unobservable::Unsupported);
}
