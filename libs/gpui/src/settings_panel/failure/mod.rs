pub const LOAD_FAILED: &str = "Could not load this page. Try again.";
pub const ACTION_FAILED: &str = "Could not do that. Try again.";

#[cfg(test)]
mod tests {
    use super::{ACTION_FAILED, LOAD_FAILED};
    use qol_runtime::could_not;

    #[test]
    fn the_page_failures_read_as_the_shared_part_words_them() {
        assert_eq!(could_not("load this page").to_string(), LOAD_FAILED);
        assert_eq!(could_not("do that").to_string(), ACTION_FAILED);
    }
}
