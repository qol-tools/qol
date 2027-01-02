use std::ffi::OsString;
use std::io::{Read, Write};
use std::net::Shutdown;
use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::process::{Command, ExitCode, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, PropMode};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

use super::selection::{hidden_window, X11Selection};
use crate::{Content, Taking};

const HOLD_ARGUMENT: &str = "__qol-hold-clipboard";
const EXECUTABLE: &str = "/proc/self/exe";
const READY: &str = "ready";
const REPLY_LIMIT: Duration = Duration::from_secs(10);
const CLAIM_ALARM_SECS: libc::c_uint = 10;

pub(super) fn hand_over(app: &str, content: Content, data: &[u8]) -> Result<()> {
    let (mut link, theirs) =
        UnixStream::pair().context("failed to open a link to the clipboard holder")?;
    spawn(app, content, data.len(), theirs)?;
    link.set_write_timeout(Some(REPLY_LIMIT))?;
    link.set_read_timeout(Some(REPLY_LIMIT))?;
    let sent = link
        .write_all(data)
        .and_then(|()| link.shutdown(Shutdown::Write));
    let mut reply = String::new();
    let received = link.read_to_string(&mut reply);
    verdict(&reply, sent.and(received.map(drop)))
}

fn verdict(reply: &str, link: std::io::Result<()>) -> Result<()> {
    if reply == READY {
        return Ok(());
    }
    if !reply.is_empty() {
        bail!("{reply}");
    }
    link.context("the clipboard holder stopped answering")?;
    bail!("the clipboard holder ended before it took the clipboard")
}

fn spawn(app: &str, content: Content, length: usize, theirs: UnixStream) -> Result<()> {
    let mut command = Command::new(EXECUTABLE);
    command
        .arg0(app)
        .arg(HOLD_ARGUMENT)
        .arg(app)
        .arg(label(content))
        .arg(length.to_string())
        .current_dir("/");
    qol_process::spawn_detached_with_stdin(&mut command, Stdio::from(OwnedFd::from(theirs)))
        .context("failed to start the clipboard holder")
}

fn label(content: Content) -> &'static str {
    match content {
        Content::Text => "text",
        Content::Png => "png",
        Content::Files(Taking::Copy) => "files",
        Content::Files(Taking::Cut) => "cut-files",
    }
}

const CONTENTS: [Content; 4] = [
    Content::Text,
    Content::Png,
    Content::Files(Taking::Copy),
    Content::Files(Taking::Cut),
];

fn content_of(name: &str) -> Option<Content> {
    CONTENTS.into_iter().find(|content| label(*content) == name)
}

pub(crate) fn run_holder() -> Option<ExitCode> {
    let mut args = std::env::args_os().skip(1);
    if args.next()?.to_str() != Some(HOLD_ARGUMENT) {
        return None;
    }
    Some(hold(&args.collect::<Vec<_>>()))
}

fn hold(args: &[OsString]) -> ExitCode {
    let mut link = match std::io::stdin().as_fd().try_clone_to_owned() {
        Ok(descriptor) => UnixStream::from(descriptor),
        Err(error) => {
            log::error!("the clipboard holder has no link to its caller: {error}");
            return ExitCode::FAILURE;
        }
    };
    unsafe { libc::alarm(CLAIM_ALARM_SECS) };
    let claimed = take_over(args, &mut link);
    unsafe { libc::alarm(0) };
    let (conn, mut selection) = match claimed {
        Ok(claimed) => claimed,
        Err(error) => {
            if let Err(lost) = answer(&mut link, &format!("{error:#}")) {
                log::warn!("the caller left before hearing why the copy failed: {lost}");
            }
            return ExitCode::FAILURE;
        }
    };
    if let Err(error) = answer(&mut link, READY) {
        log::warn!("the caller left before the clipboard was ready: {error}");
        return ExitCode::FAILURE;
    }
    match serve(&conn, &mut selection) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            log::error!("the clipboard holder stopped: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn answer(link: &mut UnixStream, message: &str) -> std::io::Result<()> {
    link.write_all(message.as_bytes())?;
    link.shutdown(Shutdown::Write)
}

fn take_over(args: &[OsString], link: &mut UnixStream) -> Result<(RustConnection, X11Selection)> {
    let [app, kind, length] = args else {
        bail!("the clipboard holder needs a name, a kind and a length");
    };
    let app = app.to_str().context("the holder name is not text")?;
    let content = kind
        .to_str()
        .and_then(content_of)
        .context("unknown clipboard content")?;
    let data = read_payload(link, length.to_str().and_then(|text| text.parse().ok()))?;
    let (conn, screen) = x11rb::connect(None).context("no X11 display to copy to")?;
    let window = hidden_window(&conn, screen)?;
    conn.change_property8(
        PropMode::REPLACE,
        window,
        AtomEnum::WM_CLASS,
        AtomEnum::STRING,
        format!("{app}\0{app}\0").as_bytes(),
    )?;
    let mut selection = X11Selection::new(&conn, window)?;
    let forms = match content {
        Content::Text => selection.text_forms(data),
        Content::Png => selection.png_forms(data),
        Content::Files(taking) => selection.file_forms(&data, taking),
    };
    if !selection.claim(&conn, forms, None)? {
        bail!("another app took the clipboard; try copying again");
    }
    Ok((conn, selection))
}

fn read_payload(source: &mut impl Read, length: Option<usize>) -> Result<Arc<[u8]>> {
    let length = length.context("the holder got no payload length")?;
    let mut data = Vec::new();
    source
        .read_to_end(&mut data)
        .context("failed to read the copy")?;
    if data.len() != length {
        bail!("the copy was cut short");
    }
    Ok(data.into())
}

fn serve(conn: &RustConnection, selection: &mut X11Selection) -> Result<()> {
    loop {
        conn.flush()?;
        let mut handled = false;
        while let Some(event) = conn.poll_for_event()? {
            handled |= selection.handle(conn, &event, Instant::now())?;
        }
        handled |= selection.drop_stalled(conn, Instant::now())?;
        if handled {
            continue;
        }
        if selection.finished() {
            conn.get_input_focus()?.reply()?;
            return Ok(());
        }
        wait_readable(conn, selection.deadline())?;
    }
}

fn wait_readable(conn: &RustConnection, deadline: Option<Instant>) -> Result<()> {
    let timeout = deadline.map_or(-1, |deadline| {
        let left = deadline.saturating_duration_since(Instant::now());
        i32::try_from(left.as_millis())
            .unwrap_or(i32::MAX)
            .saturating_add(1)
    });
    let mut descriptor = libc::pollfd {
        fd: conn.stream().as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    if unsafe { libc::poll(&mut descriptor, 1, timeout) } >= 0 {
        return Ok(());
    }
    let error = std::io::Error::last_os_error();
    if error.kind() == std::io::ErrorKind::Interrupted {
        return Ok(());
    }
    Err(error).context("failed to wait for the display")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_ready_answer_is_a_copy_that_worked() {
        let broken = || Err(std::io::Error::from(std::io::ErrorKind::BrokenPipe));
        let cases = [
            ("ready", Ok(()), None),
            ("ready", broken(), None),
            (
                "no X11 display to copy to",
                Ok(()),
                Some("no X11 display to copy to"),
            ),
            (
                "",
                Ok(()),
                Some("the clipboard holder ended before it took the clipboard"),
            ),
            ("", broken(), Some("the clipboard holder stopped answering")),
        ];
        for (reply, link, expected) in cases {
            let message = verdict(reply, link).err().map(|error| error.to_string());
            assert_eq!(message.as_deref(), expected, "reply: {reply:?}");
        }
    }

    #[test]
    fn a_payload_is_taken_only_when_all_of_it_arrived() {
        let cases: [(&[u8], Option<usize>, bool); 5] = [
            (b"path", Some(4), true),
            (b"", Some(0), true),
            (b"pat", Some(4), false),
            (b"paths", Some(4), false),
            (b"path", None, false),
        ];
        for (bytes, length, accepted) in cases {
            let taken = read_payload(&mut &bytes[..], length);
            assert_eq!(taken.is_ok(), accepted, "{bytes:?} as {length:?}");
            if let Ok(data) = taken {
                assert_eq!(&data[..], bytes);
            }
        }
    }

    #[test]
    fn every_content_survives_its_argument() {
        for content in CONTENTS {
            assert_eq!(content_of(label(content)), Some(content));
        }
        assert_eq!(content_of("html"), None);
    }
}
