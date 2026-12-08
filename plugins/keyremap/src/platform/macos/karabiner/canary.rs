use std::os::unix::net::UnixDatagram;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};

use super::compile::KNOWN_VARIABLE;
use super::hotkeys::modifier_keys;

const SOCKET_FILE: &str = "qol-keyremap-karabiner.sock";
const PAYLOAD: &str = "lost";
const DATAGRAM_BYTES: usize = 256;
const REBIND_PAUSE: Duration = Duration::from_secs(2);

pub(crate) fn manipulators(endpoint: &Path) -> Vec<Value> {
    modifier_keys()
        .map(|key_code| {
            json!({
                "type": "basic",
                "from": { "key_code": key_code, "modifiers": { "optional": ["any"] } },
                "to": [
                    { "send_user_command": { "endpoint": endpoint, "payload": PAYLOAD } },
                    { "key_code": key_code },
                ],
                "conditions": [{ "type": "variable_if", "name": KNOWN_VARIABLE, "value": 0 }],
            })
        })
        .collect()
}

fn endpoint() -> Option<PathBuf> {
    qol_runtime::plugin_socket::assigned_socket_path(SOCKET_FILE)
}

pub(crate) fn bound_endpoint() -> Option<PathBuf> {
    endpoint().filter(|path| path.exists())
}

pub(crate) fn listen(on_lost: impl FnMut() + Send + 'static) -> Option<PathBuf> {
    let path = endpoint()?;
    listen_at(path, on_lost)
}

fn listen_at(path: PathBuf, mut on_lost: impl FnMut() + Send + 'static) -> Option<PathBuf> {
    let socket = match bind(&path) {
        Ok(socket) => socket,
        Err(error) => {
            log::warn!(
                "Karabiner-Elements canary socket {} unavailable: {error}",
                path.display()
            );
            return None;
        }
    };
    let served = path.clone();
    let spawned = std::thread::Builder::new()
        .name("keyremap-karabiner-canary".into())
        .spawn(move || serve(socket, &served, &mut on_lost));
    match spawned {
        Ok(_) => Some(path),
        Err(error) => {
            log::warn!("Karabiner-Elements canary thread did not start: {error}");
            None
        }
    }
}

fn bind(path: &Path) -> std::io::Result<UnixDatagram> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let _ = std::fs::remove_file(path);
    UnixDatagram::bind(path)
}

fn serve(mut socket: UnixDatagram, path: &Path, on_lost: &mut impl FnMut()) {
    let mut buffer = [0u8; DATAGRAM_BYTES];
    loop {
        match socket.recv(&mut buffer) {
            Ok(_) => on_lost(),
            Err(error) => {
                log::warn!(
                    "Karabiner-Elements canary socket {} failed: {error}; binding it again",
                    path.display()
                );
                std::thread::sleep(REBIND_PAUSE);
                match bind(path) {
                    Ok(rebound) => socket = rebound,
                    Err(error) => log::warn!(
                        "could not bind the Karabiner-Elements canary socket {}: {error}",
                        path.display()
                    ),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    #[test]
    fn each_modifier_key_passes_through_and_reports_only_while_the_variables_are_unknown() {
        let endpoint = Path::new("/run/qol/canary.sock");
        let manipulators = manipulators(endpoint);
        let keys: Vec<&str> = modifier_keys().collect();
        assert_eq!(manipulators.len(), keys.len());
        for (manipulator, key) in manipulators.iter().zip(keys) {
            assert_eq!(manipulator["from"]["key_code"], key);
            assert_eq!(
                manipulator["conditions"],
                json!([{ "type": "variable_if", "name": KNOWN_VARIABLE, "value": 0 }])
            );
            let to = manipulator["to"].as_array().unwrap();
            assert_eq!(
                to[0]["send_user_command"]["endpoint"],
                "/run/qol/canary.sock"
            );
            assert_eq!(
                to.last().unwrap(),
                &json!({ "key_code": key }),
                "the key comes last so Karabiner-Elements holds it until key up"
            );
        }
    }

    #[test]
    fn a_datagram_on_the_canary_socket_reports_the_loss() {
        let path = std::env::temp_dir().join(format!("qol-canary-{}.sock", std::process::id()));
        let (tx, rx) = mpsc::channel();
        let bound = listen_at(path.clone(), move || {
            let _ = tx.send(());
        });
        assert_eq!(bound.as_deref(), Some(path.as_path()));
        UnixDatagram::unbound()
            .unwrap()
            .send_to(br#""lost""#, &path)
            .unwrap();
        assert!(rx.recv_timeout(Duration::from_secs(5)).is_ok());
        let _ = std::fs::remove_file(&path);
    }
}
