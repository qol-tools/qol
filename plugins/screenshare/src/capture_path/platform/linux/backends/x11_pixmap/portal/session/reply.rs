use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};

use qol_sync::Mutex;

struct Slot<T> {
    value: Option<T>,
    waker: Option<Waker>,
    dropped: bool,
}

pub(crate) struct Replier<T> {
    slot: Arc<Mutex<Slot<T>>>,
}

pub(crate) struct Reply<T> {
    slot: Arc<Mutex<Slot<T>>>,
}

pub(crate) fn reply<T>() -> (Replier<T>, Reply<T>) {
    let slot = Arc::new(Mutex::new(Slot {
        value: None,
        waker: None,
        dropped: false,
    }));
    (Replier { slot: slot.clone() }, Reply { slot })
}

impl<T> Replier<T> {
    pub(crate) fn send(self, value: T) {
        let waker = {
            let mut slot = self.slot.lock();
            slot.value = Some(value);
            slot.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

impl<T> Drop for Replier<T> {
    fn drop(&mut self) {
        let waker = {
            let mut slot = self.slot.lock();
            slot.dropped = true;
            slot.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

impl<T> Future for Reply<T> {
    type Output = Option<T>;

    fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<T>> {
        let mut slot = self.slot.lock();
        if let Some(value) = slot.value.take() {
            return Poll::Ready(Some(value));
        }
        if slot.dropped {
            return Poll::Ready(None);
        }
        slot.waker = Some(context.waker().clone());
        Poll::Pending
    }
}

#[cfg(test)]
mod tests {
    use std::thread;

    use super::reply;

    #[test]
    fn a_reply_carries_the_value_sent_from_another_thread() {
        let (replier, reply) = reply();
        let sender = thread::spawn(move || replier.send(7_u32));
        assert_eq!(zbus::block_on(reply), Some(7));
        sender.join().unwrap();
    }

    #[test]
    fn a_reply_whose_replier_is_dropped_carries_nothing() {
        let (replier, reply) = reply::<u32>();
        let dropper = thread::spawn(move || drop(replier));
        assert_eq!(zbus::block_on(reply), None);
        dropper.join().unwrap();
    }
}
