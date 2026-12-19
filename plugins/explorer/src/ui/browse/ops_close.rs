use std::mem;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use super::ops_activity::transfer_done;
use super::ops_text;
use super::Browser;

const LOOK_AGAIN: Duration = Duration::from_millis(20);

impl Browser {
    pub fn working(&self) -> bool {
        self.ops.running.is_some()
            || !self.ops.queued.is_empty()
            || self.ops.undo.is_some()
            || self.ops.trashing > 0
            || self.ops.deleting > 0
    }

    pub fn shut_down(&mut self, patience: Duration) {
        self.drop_queued();
        if let Some(running) = &self.ops.running {
            running.job.stop.store(true, Ordering::Relaxed);
        }
        self.stop_undo();
        let deadline = Instant::now() + patience;
        self.drain_ops();
        while self.working() && Instant::now() < deadline {
            thread::sleep(LOOK_AGAIN);
            self.drain_ops();
        }
        if let Some(running) = self.ops.running.take() {
            let trip = running.trip;
            self.ops.history.close(trip.step);
            let arrived = self
                .ops
                .history
                .step(trip.step)
                .map_or(0, ops_text::arrived_items);
            log::warn!(
                "the window closed before the {} into {} ended, after {arrived} items",
                ops_text::verb_noun(trip.verb),
                trip.into.display()
            );
            self.transfer_ended(
                trip.step,
                &trip.into,
                transfer_done(trip.verb, arrived, 0, true),
            );
            self.post(ops_text::cut_off_note(
                trip.verb,
                &trip.label,
                &ops_text::name_of(&trip.into),
            ));
        }
        if let Some(run) = self.ops.undo.take() {
            log::warn!(
                "the window closed before the {} ended",
                ops_text::word(run.direction)
            );
            self.post(ops_text::unfinished_note(ops_text::word(run.direction)));
        }
        if mem::take(&mut self.ops.trashing) > 0 {
            self.post(ops_text::unfinished_note("move to the trash"));
        }
        if mem::take(&mut self.ops.deleting) > 0 {
            self.post(ops_text::unfinished_note("delete"));
        }
        self.outbox = mpsc::channel().0;
    }

    fn drop_queued(&mut self) {
        let waiting = self.ops.queued.len();
        let queued: Vec<_> = self.ops.queued.drain(..).map(|(_, trip)| trip).collect();
        for trip in queued {
            self.ops.history.close(trip.step);
            self.transfer_ended(trip.step, &trip.into, transfer_done(trip.verb, 0, 0, true));
        }
        if waiting > 0 {
            log::warn!("the window closed with {waiting} copies or moves not started");
            self.post(ops_text::never_started(waiting));
        }
    }
}
