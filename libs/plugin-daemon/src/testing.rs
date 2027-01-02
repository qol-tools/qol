use crate::answer::Answer;

pub fn unasked() -> Answer {
    Answer::open().0
}
