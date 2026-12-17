use std::io::{self, BufRead, Write};
use std::sync::mpsc::{Receiver, Sender};
use std::thread;

use super::{decode_command, encode, Command, Reply};

pub fn read_commands(commands: Sender<Command>) -> io::Result<()> {
    thread::Builder::new()
        .name("qol-picker-host-commands".into())
        .spawn(move || {
            for line in io::stdin().lock().lines().map_while(Result::ok) {
                match decode_command(&line) {
                    Ok(command) => {
                        if commands.send(command).is_err() {
                            return;
                        }
                    }
                    Err(problem) => {
                        log::warn!("the daemon sent something unreadable: {problem}");
                        return;
                    }
                }
            }
        })?;
    Ok(())
}

pub fn write_replies(replies: Receiver<Reply>) -> io::Result<()> {
    thread::Builder::new()
        .name("qol-picker-host-replies".into())
        .spawn(move || {
            while let Ok(reply) = replies.recv() {
                let mut out = io::stdout().lock();
                let written = out
                    .write_all(encode(&reply).as_bytes())
                    .and_then(|()| out.flush());
                if let Err(error) = written {
                    log::warn!("the daemon cannot be answered: {error}");
                    return;
                }
            }
        })?;
    Ok(())
}
