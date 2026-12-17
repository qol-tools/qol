const MONITOR_BIT: u32 = 1;
const WINDOW_BIT: u32 = 2;
const MONITOR_PREFIX: &str = "monitor:";
const WINDOW_PREFIX: &str = "window:";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Monitor(String),
    Window(u32),
}

impl Source {
    pub fn line(&self) -> String {
        match self {
            Source::Monitor(connector) => format!("{MONITOR_PREFIX}{connector}"),
            Source::Window(xid) => format!("{WINDOW_PREFIX}{xid}"),
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        if let Some(connector) = text.strip_prefix(MONITOR_PREFIX) {
            return (!connector.is_empty()).then(|| Source::Monitor(connector.to_string()));
        }
        let xid = text.strip_prefix(WINDOW_PREFIX)?;
        xid.parse().ok().map(Source::Window)
    }

    pub fn describe(&self) -> String {
        match self {
            Source::Monitor(connector) => format!("monitor {connector}"),
            Source::Window(xid) => format!("window {xid}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceTypes {
    Monitors,
    Windows,
    Both,
}

impl SourceTypes {
    pub fn from_bits(bits: u32) -> Option<Self> {
        match (bits & MONITOR_BIT != 0, bits & WINDOW_BIT != 0) {
            (true, false) => Some(SourceTypes::Monitors),
            (false, true) => Some(SourceTypes::Windows),
            (true, true) => Some(SourceTypes::Both),
            (false, false) => None,
        }
    }

    pub fn bits(self) -> u32 {
        match self {
            SourceTypes::Monitors => MONITOR_BIT,
            SourceTypes::Windows => WINDOW_BIT,
            SourceTypes::Both => MONITOR_BIT | WINDOW_BIT,
        }
    }

    pub fn flag(self) -> String {
        self.bits().to_string()
    }

    pub fn from_flag(text: &str) -> Option<Self> {
        match text {
            "1" | "2" | "3" => text.parse().ok().and_then(Self::from_bits),
            _ => None,
        }
    }

    pub fn wants_monitors(self) -> bool {
        self.bits() & MONITOR_BIT != 0
    }

    pub fn wants_windows(self) -> bool {
        self.bits() & WINDOW_BIT != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_source_prints_and_parses_back_to_itself() {
        let cases = [
            (Source::Monitor("DP-2".into()), "monitor:DP-2"),
            (Source::Monitor("eDP-1 ü".into()), "monitor:eDP-1 ü"),
            (Source::Monitor("a:b".into()), "monitor:a:b"),
            (Source::Window(0), "window:0"),
            (Source::Window(77_594_631), "window:77594631"),
            (Source::Window(u32::MAX), "window:4294967295"),
        ];
        for (source, line) in cases {
            assert_eq!(source.line(), line);
            assert_eq!(Source::parse(line), Some(source), "line {line:?}");
        }
    }

    #[test]
    fn text_that_names_no_source_does_not_parse() {
        let cases = [
            "",
            "DP-2",
            "monitor:",
            "window:",
            "window:-1",
            "window:12x",
            "window:4294967296",
            "window: 5",
            "Window:5",
            "monitor",
            "screen:1",
        ];
        for text in cases {
            assert_eq!(Source::parse(text), None, "text {text:?}");
        }
    }

    #[test]
    fn requested_bits_map_to_the_types_and_virtual_does_not_count() {
        let cases = [
            (0, None),
            (1, Some(SourceTypes::Monitors)),
            (2, Some(SourceTypes::Windows)),
            (3, Some(SourceTypes::Both)),
            (4, None),
            (5, Some(SourceTypes::Monitors)),
            (6, Some(SourceTypes::Windows)),
            (7, Some(SourceTypes::Both)),
            (8, None),
            (u32::MAX, Some(SourceTypes::Both)),
        ];
        for (bits, expected) in cases {
            assert_eq!(SourceTypes::from_bits(bits), expected, "bits {bits}");
        }
    }

    #[test]
    fn types_round_trip_through_their_bits_and_their_flag() {
        let cases = [
            (SourceTypes::Monitors, 1, "1", true, false),
            (SourceTypes::Windows, 2, "2", false, true),
            (SourceTypes::Both, 3, "3", true, true),
        ];
        for (types, bits, flag, monitors, windows) in cases {
            assert_eq!(types.bits(), bits);
            assert_eq!(types.flag(), flag);
            assert_eq!(SourceTypes::from_bits(bits), Some(types));
            assert_eq!(SourceTypes::from_flag(flag), Some(types));
            assert_eq!(types.wants_monitors(), monitors);
            assert_eq!(types.wants_windows(), windows);
        }
    }

    #[test]
    fn only_the_three_flags_parse() {
        for text in [
            "", "0", "4", "5", "7", "01", "+1", "-1", "1 ", "a", "monitor",
        ] {
            assert_eq!(SourceTypes::from_flag(text), None, "flag {text:?}");
        }
    }
}
