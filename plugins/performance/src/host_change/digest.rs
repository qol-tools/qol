use sha2::{Digest, Sha256};

use super::Prepared;

pub(crate) fn sha256_hex(parts: &[&[u8]]) -> String {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update(part);
    }
    format!("{:x}", hasher.finalize())
}

pub(super) fn of(prepared: &Prepared) -> String {
    let mut parts: Vec<&[u8]> = Vec::with_capacity(prepared.steps.len() * 2 + 2);
    for step in &prepared.steps {
        parts.push(step.as_bytes());
        parts.push(b"\0");
    }
    parts.push(b"\x01");
    parts.push(prepared.wrapper.as_bytes());
    sha256_hex(&parts)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn prepared(steps: &[&str], wrapper: &str) -> Prepared {
        Prepared {
            steps: steps.iter().map(|step| step.to_string()).collect(),
            wrapper: wrapper.to_string(),
            launcher: PathBuf::from("/usr/bin/app"),
        }
    }

    #[test]
    fn sha256_matches_the_published_test_vector() {
        assert_eq!(
            sha256_hex(&[b"abc"]),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(sha256_hex(&[b"a", b"bc"]), sha256_hex(&[b"abc"]));
    }

    #[test]
    fn the_digest_follows_the_steps_and_the_wrapper_and_nothing_else() {
        let base = of(&prepared(&["one", "two"], "wrapper"));
        assert_eq!(base, of(&prepared(&["one", "two"], "wrapper")));
        let changed = [
            ("a step", prepared(&["one", "three"], "wrapper")),
            ("the step order", prepared(&["two", "one"], "wrapper")),
            ("the wrapper", prepared(&["one", "two"], "other")),
            ("the split", prepared(&["one\ntwo"], "wrapper")),
        ];
        for (label, other) in changed {
            assert_ne!(of(&other), base, "case: {label}");
        }
        let mut elsewhere = prepared(&["one", "two"], "wrapper");
        elsewhere.launcher = PathBuf::from("/usr/bin/other");
        assert_eq!(of(&elsewhere), base);
    }
}
