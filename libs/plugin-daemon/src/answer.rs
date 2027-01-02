use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

use qol_runtime::protocol::{DaemonResponse, Told};
use qol_runtime::CouldNot;
use qol_sync::Mutex;

pub const ANSWER_WITHIN: Duration = Duration::from_secs(8);
const UNANSWERED: &str = "the command ended without an answer";

enum Line {
    Waiting(Sender<DaemonResponse>),
    Late,
    Closed,
}

struct Asked(Arc<Mutex<Line>>);

#[derive(Clone)]
pub struct Answer(Arc<Asked>);

pub struct Pending {
    line: Arc<Mutex<Line>>,
    answers: Receiver<DaemonResponse>,
}

impl Answer {
    pub(crate) fn open() -> (Self, Pending) {
        let (sender, answers) = channel();
        let line = Arc::new(Mutex::new(Line::Waiting(sender)));
        let answer = Self(Arc::new(Asked(Arc::clone(&line))));
        (answer, Pending { line, answers })
    }

    pub fn tell(&self, told: Told) {
        self.0.send(DaemonResponse::told(told));
    }

    pub fn failed(&self, failure: &CouldNot) {
        self.0.send(DaemonResponse::Error {
            message: failure.to_string(),
        });
    }

    pub fn end(&self, ended: Result<Told, CouldNot>) {
        match ended {
            Ok(told) => self.tell(told),
            Err(failure) => self.failed(&failure),
        }
    }
}

impl std::fmt::Debug for Answer {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Answer")
    }
}

impl PartialEq for Answer {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl Eq for Answer {}

impl Asked {
    fn send(&self, response: DaemonResponse) {
        let mut line = self.0.lock();
        match std::mem::replace(&mut *line, Line::Closed) {
            Line::Waiting(sender) => {
                let _ = sender.send(response);
            }
            Line::Late => {
                drop(line);
                crate::notification::send_late_answer(&response);
            }
            Line::Closed => {}
        }
    }
}

impl Drop for Asked {
    fn drop(&mut self) {
        self.send(DaemonResponse::Error {
            message: UNANSWERED.to_string(),
        });
    }
}

impl Pending {
    pub(crate) fn wait(self) -> DaemonResponse {
        self.wait_for(ANSWER_WITHIN)
    }

    pub fn wait_for(self, limit: Duration) -> DaemonResponse {
        if let Ok(response) = self.answers.recv_timeout(limit) {
            return response;
        }
        let mut line = self.line.lock();
        if let Ok(response) = self.answers.try_recv() {
            return response;
        }
        *line = Line::Late;
        DaemonResponse::told(Told::Sent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qol_runtime::could_not;

    fn told(response: DaemonResponse) -> Option<Told> {
        match response {
            DaemonResponse::Handled { told, .. } => told,
            other => panic!("expected an outcome, got {other:?}"),
        }
    }

    #[test]
    fn an_answer_carries_what_came_of_the_command() {
        let (answer, pending) = Answer::open();
        answer.tell(Told::says("Cleared 12 copies"));
        assert_eq!(told(pending.wait()), Some(Told::says("Cleared 12 copies")));

        let (answer, pending) = Answer::open();
        answer.end(Err(could_not("clear the copies")));
        let DaemonResponse::Error { message } = pending.wait() else {
            panic!("a failure arrives as an error");
        };
        assert!(CouldNot::is_told(&message), "{message}");
    }

    #[test]
    fn a_command_dropped_by_its_last_holder_is_a_failure() {
        let (answer, pending) = Answer::open();
        let copy = answer.clone();
        drop(answer);
        assert!(matches!(*pending.line.lock(), Line::Waiting(_)));
        drop(copy);
        assert!(matches!(pending.wait(), DaemonResponse::Error { .. }));
    }

    #[test]
    fn only_the_first_answer_counts() {
        let (answer, pending) = Answer::open();
        answer.tell(Told::done());
        answer.failed(&could_not("do it twice"));
        drop(answer);
        assert_eq!(told(pending.wait()), Some(Told::done()));
    }

    #[test]
    fn a_slow_command_is_sent_and_never_called_done() {
        let (answer, pending) = Answer::open();
        let line = Arc::clone(&pending.line);
        assert_eq!(told(pending.wait_for(Duration::ZERO)), Some(Told::Sent));
        assert!(matches!(*line.lock(), Line::Late));
        drop(answer);
        assert!(matches!(*line.lock(), Line::Closed));
    }
}
