mod settle;
pub mod words;

pub use settle::{Phase, Settle, Step, SETTLE_AFTER};
pub use words::Writing;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Commit {
    WhenChosen,
    TypedAndConfirmed,
    Settled,
    Draft,
}

impl Commit {
    pub const ALL: [Commit; 4] = [
        Commit::WhenChosen,
        Commit::TypedAndConfirmed,
        Commit::Settled,
        Commit::Draft,
    ];

    pub fn writes_when_chosen(self) -> bool {
        match self {
            Commit::WhenChosen => true,
            Commit::TypedAndConfirmed | Commit::Settled | Commit::Draft => false,
        }
    }

    pub fn asks_a_question(self) -> bool {
        match self {
            Commit::Draft => true,
            Commit::WhenChosen | Commit::TypedAndConfirmed | Commit::Settled => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Commit;

    #[test]
    fn only_a_draft_record_asks_a_question_and_only_a_choice_writes_by_itself() {
        let cases = [
            (Commit::WhenChosen, true, false),
            (Commit::TypedAndConfirmed, false, false),
            (Commit::Settled, false, false),
            (Commit::Draft, false, true),
        ];
        assert_eq!(cases.len(), Commit::ALL.len());
        for (commit, chosen, asks) in cases {
            assert_eq!(commit.writes_when_chosen(), chosen, "case: {commit:?}");
            assert_eq!(commit.asks_a_question(), asks, "case: {commit:?}");
            assert!(Commit::ALL.contains(&commit), "case: {commit:?}");
        }
    }
}
