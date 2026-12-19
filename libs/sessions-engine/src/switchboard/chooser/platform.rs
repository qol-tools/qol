use std::io::{self, Write};

#[cfg(unix)]
#[derive(Debug, Clone, PartialEq, Eq)]
enum Action {
    Up,
    Down,
    Confirm,
    Pick(usize),
    Cancel,
    Ignore,
}

#[cfg(unix)]
fn parse_key(bytes: &[u8]) -> Action {
    match bytes {
        [b'\r'] | [b'\n'] => Action::Confirm,
        [b'q'] | [b'Q'] | [0x03] | [0x04] => Action::Cancel,
        [0x1b] => Action::Cancel,
        [0x1b, b'[', b'A'] | [b'k'] | [b'K'] => Action::Up,
        [0x1b, b'[', b'B'] | [b'j'] | [b'J'] => Action::Down,
        [digit @ b'1'..=b'9'] => Action::Pick((*digit - b'1') as usize),
        _ => Action::Ignore,
    }
}

#[cfg(unix)]
struct RawTerminalGuard {
    saved: Option<String>,
}

#[cfg(unix)]
impl RawTerminalGuard {
    fn enter() -> Self {
        let saved = std::process::Command::new("stty")
            .arg("-g")
            .stdin(std::process::Stdio::inherit())
            .output()
            .ok()
            .filter(|out| out.status.success())
            .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned());
        if saved.is_some() {
            let _ = std::process::Command::new("stty")
                .args(["-echo", "-icanon", "min", "1", "time", "0"])
                .stdin(std::process::Stdio::inherit())
                .status();
        }
        Self { saved }
    }
}

#[cfg(unix)]
impl Drop for RawTerminalGuard {
    fn drop(&mut self) {
        if let Some(saved) = &self.saved {
            let _ = std::process::Command::new("stty")
                .arg(saved)
                .stdin(std::process::Stdio::inherit())
                .status();
        }
    }
}

#[cfg(unix)]
pub(super) fn run_loop(
    out: &mut dyn Write,
    count: usize,
    mut selected: usize,
    mut render: impl FnMut(&mut dyn Write, usize) -> io::Result<()>,
) -> io::Result<Option<usize>> {
    use std::io::Read;

    let _guard = RawTerminalGuard::enter();
    render(out, selected)?;
    let mut stdin = io::stdin();
    let mut buf = [0u8; 8];
    loop {
        let n = stdin.read(&mut buf)?;
        if n == 0 {
            return Ok(None);
        }
        match parse_key(&buf[..n]) {
            Action::Up => {
                selected = (selected + count - 1) % count;
                render(out, selected)?;
            }
            Action::Down => {
                selected = (selected + 1) % count;
                render(out, selected)?;
            }
            Action::Confirm => return Ok(Some(selected)),
            Action::Pick(idx) if idx < count => return Ok(Some(idx)),
            Action::Cancel => return Ok(None),
            Action::Pick(_) | Action::Ignore => {}
        }
    }
}

#[cfg(not(unix))]
fn parse_line_choice(line: &str, count: usize, default_idx: usize) -> Option<Option<usize>> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return Some(Some(default_idx));
    }
    if trimmed.eq_ignore_ascii_case("q") || trimmed.eq_ignore_ascii_case("esc") {
        return Some(None);
    }
    if let Ok(num) = trimmed.parse::<usize>() {
        if (1..=count).contains(&num) {
            return Some(Some(num - 1));
        }
    }
    None
}

#[cfg(not(unix))]
pub(super) fn run_loop(
    out: &mut dyn Write,
    count: usize,
    selected: usize,
    mut render: impl FnMut(&mut dyn Write, usize) -> io::Result<()>,
) -> io::Result<Option<usize>> {
    use std::io::BufRead;

    render(out, selected)?;
    let stdin = io::stdin();
    let mut line = String::new();
    loop {
        line.clear();
        write!(out, "Choice [{}]: ", selected + 1)?;
        out.flush()?;
        if stdin.lock().read_line(&mut line)? == 0 {
            return Ok(None);
        }
        if let Some(choice) = parse_line_choice(&line, count, selected) {
            return Ok(choice);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn key_parser_handles_digits_arrows_enter_and_cancel() {
        assert_eq!(parse_key(b"1"), Action::Pick(0));
        assert_eq!(parse_key(b"2"), Action::Pick(1));
        assert_eq!(parse_key(b"\x1b[A"), Action::Up);
        assert_eq!(parse_key(b"\x1b[B"), Action::Down);
        assert_eq!(parse_key(b"\r"), Action::Confirm);
        assert_eq!(parse_key(b"\x1b"), Action::Cancel);
        assert_eq!(parse_key(b"q"), Action::Cancel);
    }

    #[cfg(not(unix))]
    #[test]
    fn line_choice_parser_handles_default_digits_and_cancel() {
        assert_eq!(parse_line_choice("", 2, 1), Some(Some(1)));
        assert_eq!(parse_line_choice("1\n", 2, 1), Some(Some(0)));
        assert_eq!(parse_line_choice("2\n", 2, 0), Some(Some(1)));
        assert_eq!(parse_line_choice("q\n", 2, 0), Some(None));
        assert_eq!(parse_line_choice("9\n", 2, 0), None);
    }
}
