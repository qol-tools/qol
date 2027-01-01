pub fn plural(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

pub fn capitalised(text: &str) -> String {
    let mut characters = text.chars();
    characters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(characters).collect()
    })
}

const MINUTE: u64 = 60;
const HOUR: u64 = 60 * MINUTE;
const DAY: u64 = 24 * HOUR;
const MONTH: u64 = 30 * DAY;
const YEAR: u64 = 365 * DAY;

pub fn format_age(seconds: u64) -> String {
    if seconds < MINUTE {
        return "now".to_string();
    }
    span(seconds)
}

pub fn format_ago(seconds: u64) -> String {
    if seconds < MINUTE {
        return "just now".to_string();
    }
    format!("{} ago", span(seconds))
}

pub fn format_duration(seconds: u64) -> String {
    let minutes = seconds % HOUR / MINUTE;
    if !(HOUR..DAY).contains(&seconds) || minutes == 0 {
        return span(seconds);
    }
    format!("{} {minutes} min", span(seconds))
}

fn span(seconds: u64) -> String {
    match seconds {
        0..MINUTE => format!("{seconds} s"),
        MINUTE..HOUR => format!("{} min", seconds / MINUTE),
        HOUR..DAY => format!("{} h", seconds / HOUR),
        DAY..MONTH => plural((seconds / DAY) as usize, "day", "days"),
        MONTH..YEAR => plural((seconds / MONTH) as usize, "month", "months"),
        YEAR.. => plural((seconds / YEAR) as usize, "year", "years"),
    }
}

const STEP: f64 = 1_000.0;
const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];

pub fn format_bytes(bytes: u64) -> String {
    if bytes < 1_000 {
        return format!("{bytes} B");
    }
    let mut amount = bytes as f64 / STEP;
    let mut unit = 0;
    while unit + 1 < UNITS.len() && amount.round() >= STEP {
        amount /= STEP;
        unit += 1;
    }
    let tenths = (amount * 10.0).round() as u64;
    if tenths < 100 {
        format!("{}.{} {}", tenths / 10, tenths % 10, UNITS[unit])
    } else {
        format!("{} {}", amount.round() as u64, UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::{capitalised, format_age, format_ago, format_bytes, format_duration, plural};

    const HOUR: u64 = 3_600;
    const DAY: u64 = 24 * HOUR;

    #[test]
    fn ages_and_durations_read_the_same_units() {
        let cases = [
            (0, "now", "just now", "0 s"),
            (59, "now", "just now", "59 s"),
            (60, "1 min", "1 min ago", "1 min"),
            (HOUR - 1, "59 min", "59 min ago", "59 min"),
            (HOUR, "1 h", "1 h ago", "1 h"),
            (15_135, "4 h", "4 h ago", "4 h 12 min"),
            (DAY - 1, "23 h", "23 h ago", "23 h 59 min"),
            (DAY, "1 day", "1 day ago", "1 day"),
            (3 * DAY + 90, "3 days", "3 days ago", "3 days"),
            (30 * DAY, "1 month", "1 month ago", "1 month"),
            (364 * DAY, "12 months", "12 months ago", "12 months"),
            (800 * DAY, "2 years", "2 years ago", "2 years"),
        ];
        for (seconds, age, ago, duration) in cases {
            assert_eq!(format_age(seconds), age, "seconds: {seconds}");
            assert_eq!(format_ago(seconds), ago, "seconds: {seconds}");
            assert_eq!(format_duration(seconds), duration, "seconds: {seconds}");
        }
    }

    #[test]
    fn capitalised_raises_only_the_first_letter() {
        for (text, expected) in [
            ("", ""),
            ("just now", "Just now"),
            ("5 min ago", "5 min ago"),
        ] {
            assert_eq!(capitalised(text), expected);
        }
    }

    #[test]
    fn plural_picks_the_singular_only_for_one() {
        for (count, expected) in [(0, "0 items"), (1, "1 item"), (2, "2 items")] {
            assert_eq!(plural(count, "item", "items"), expected, "count: {count}");
        }
    }

    #[test]
    fn format_bytes_uses_decimal_units() {
        let cases = [
            (0, "0 B"),
            (999, "999 B"),
            (1_000, "1.0 KB"),
            (999_499, "999 KB"),
            (999_500, "1.0 MB"),
            (1_000_000, "1.0 MB"),
            (1_500_000, "1.5 MB"),
            (999_499_999, "999 MB"),
            (999_949_999, "1.0 GB"),
            (1_000_000_000, "1.0 GB"),
            (2_500_000_000, "2.5 GB"),
            (999_999_999_999, "1.0 TB"),
            (3_298_534_883_328, "3.3 TB"),
            (140_737_488_355_328, "141 TB"),
            (2_000_000_000_000_000, "2000 TB"),
        ];
        for (bytes, expected) in cases {
            assert_eq!(format_bytes(bytes), expected, "bytes: {bytes}");
        }
    }

    #[test]
    fn format_bytes_shows_one_decimal_below_ten_and_whole_numbers_from_ten() {
        let cases = [
            (1_023, "1.0 KB"),
            (1_499, "1.5 KB"),
            (1_500, "1.5 KB"),
            (9_949, "9.9 KB"),
            (9_951, "10 KB"),
            (10_000, "10 KB"),
            (15_400_000, "15 MB"),
            (9_960_000_000, "10 GB"),
            (99_500_000_000, "100 GB"),
        ];
        for (bytes, expected) in cases {
            assert_eq!(format_bytes(bytes), expected, "bytes: {bytes}");
        }
    }
}
