#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Atoms {
    pub(super) normal: u32,
    pub(super) dialog: u32,
    pub(super) skip_taskbar: u32,
    pub(super) hidden: u32,
}

pub(super) fn words(format: u8, value: &[u8]) -> Vec<u32> {
    if format != 32 {
        return Vec::new();
    }
    value
        .chunks_exact(4)
        .filter_map(|chunk| <[u8; 4]>::try_from(chunk).ok())
        .map(u32::from_ne_bytes)
        .collect()
}

pub(super) fn top_first(mut windows: Vec<u32>) -> Vec<u32> {
    windows.reverse();
    windows
}

pub(super) fn pid_from(values: &[u32]) -> Option<u32> {
    values.first().copied().filter(|pid| *pid != 0)
}

pub(super) fn title_from(utf8: &[u8], legacy: &[u8]) -> String {
    if !utf8.is_empty() {
        return String::from_utf8_lossy(utf8).into_owned();
    }
    match std::str::from_utf8(legacy) {
        Ok(text) => text.to_string(),
        Err(_) => legacy.iter().map(|byte| char::from(*byte)).collect(),
    }
}

pub(super) fn class_from(wm_class: &[u8]) -> String {
    wm_class
        .split(|byte| *byte == 0)
        .nth(1)
        .map(|class| String::from_utf8_lossy(class).into_owned())
        .unwrap_or_default()
}

pub(super) fn is_minimized(state: &[u32], atoms: &Atoms) -> bool {
    state.contains(&atoms.hidden)
}

pub(super) fn is_skipped(window_type: &[u32], state: &[u32], atoms: &Atoms) -> bool {
    let unusual_type = !window_type.is_empty()
        && !window_type
            .iter()
            .any(|kind| *kind == atoms.normal || *kind == atoms.dialog);
    unusual_type || state.contains(&atoms.skip_taskbar)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ATOMS: Atoms = Atoms {
        normal: 10,
        dialog: 11,
        skip_taskbar: 20,
        hidden: 21,
    };

    fn native(values: &[u32]) -> Vec<u8> {
        values
            .iter()
            .flat_map(|value| value.to_ne_bytes())
            .collect()
    }

    #[test]
    fn a_32_bit_reply_decodes_to_its_words() {
        assert_eq!(
            words(32, &native(&[7, 9, 4_000_000_000])),
            vec![7, 9, 4_000_000_000]
        );
    }

    #[test]
    fn a_reply_of_another_format_or_a_ragged_tail_is_read_safely() {
        assert!(words(8, &native(&[7])).is_empty());
        assert!(words(32, &[]).is_empty());
        let mut ragged = native(&[5]);
        ragged.push(1);
        assert_eq!(words(32, &ragged), vec![5]);
    }

    #[test]
    fn the_stacking_list_runs_bottom_to_top_so_it_is_reversed() {
        assert_eq!(top_first(vec![1, 2, 3]), vec![3, 2, 1]);
        assert!(top_first(Vec::new()).is_empty());
    }

    #[test]
    fn a_missing_or_zero_pid_is_unknown() {
        assert_eq!(pid_from(&[4242]), Some(4242));
        assert_eq!(pid_from(&[0]), None);
        assert_eq!(pid_from(&[]), None);
    }

    #[test]
    fn the_title_prefers_the_utf8_name_then_the_legacy_one() {
        assert_eq!(title_from("Café".as_bytes(), b"old"), "Café");
        assert_eq!(title_from(b"", b"plain"), "plain");
        assert_eq!(title_from(b"", &[0x63, 0x61, 0x66, 0xe9]), "café");
        assert_eq!(title_from(b"", b""), "");
    }

    #[test]
    fn the_class_is_the_second_string_of_wm_class() {
        let cases = [
            (&b"discord\0Discord\0"[..], "Discord"),
            (&b"discord\0Discord"[..], "Discord"),
            (&b"onlyinstance\0"[..], ""),
            (&b"onlyinstance"[..], ""),
            (&b""[..], ""),
        ];
        for (value, expected) in cases {
            assert_eq!(class_from(value), expected, "value: {value:?}");
        }
    }

    #[test]
    fn a_window_is_minimized_only_when_its_state_holds_hidden() {
        assert!(is_minimized(&[3, ATOMS.hidden], &ATOMS));
        assert!(!is_minimized(&[3, ATOMS.skip_taskbar], &ATOMS));
        assert!(!is_minimized(&[], &ATOMS));
    }

    #[test]
    fn only_unusual_types_and_taskbar_skippers_are_skipped() {
        let cases = [
            ("no type", vec![], vec![], false),
            ("normal", vec![ATOMS.normal], vec![], false),
            ("dialog", vec![ATOMS.dialog], vec![], false),
            ("dock", vec![99], vec![], true),
            ("dock then normal", vec![99, ATOMS.normal], vec![], false),
            (
                "skip taskbar",
                vec![ATOMS.normal],
                vec![ATOMS.skip_taskbar],
                true,
            ),
            (
                "no type but skip taskbar",
                vec![],
                vec![ATOMS.skip_taskbar],
                true,
            ),
            ("hidden only", vec![], vec![ATOMS.hidden], false),
        ];
        for (label, window_type, state, skipped) in cases {
            assert_eq!(
                is_skipped(&window_type, &state, &ATOMS),
                skipped,
                "case: {label}"
            );
        }
    }
}
