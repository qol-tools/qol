use std::ffi::c_void;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Once;
use std::thread::JoinHandle;

use crate::devices::Direction;
use crate::watch::Change;
use crate::AudioError;

use super::default_output::default_device;
use super::hal::{self, Heard, ObjectId, Property};

const CHANNEL_ELEMENTS: [u32; 3] = [hal::MAIN_ELEMENT, 1, 2];
const DIRECTIONS: [Direction; 2] = [Direction::Output, Direction::Input];

enum Hint {
    Heard(Heard),
    Stop,
}

type Client = &'static Sender<Hint>;

pub(crate) struct ChangeWatch {
    hints: Sender<Hint>,
    worker: Option<JoinHandle<()>>,
}

impl Drop for ChangeWatch {
    fn drop(&mut self) {
        let _ = self.hints.send(Hint::Stop);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub(crate) fn watch_changes(
    on_change: Box<dyn Fn(Change) + Send>,
) -> Result<Option<ChangeWatch>, AudioError> {
    static OWN_THREAD: Once = Once::new();
    OWN_THREAD.call_once(|| {
        if let Err(error) = hal::notify_on_own_thread() {
            log::warn!("audio: Core Audio keeps notifying on its run loop: {error}");
        }
    });
    let (hints, receiver) = mpsc::channel();
    let client: Client = Box::leak(Box::new(hints.clone()));
    let mut listeners = Listeners::new(client);
    listeners.listen_system()?;
    for direction in DIRECTIONS {
        listeners.follow(direction);
    }
    let worker = std::thread::Builder::new()
        .name("qol-audio-watch".into())
        .spawn(move || run(listeners, receiver, on_change))
        .map_err(|error| AudioError::Operation(format!("cannot start the audio watch: {error}")))?;
    Ok(Some(ChangeWatch {
        hints,
        worker: Some(worker),
    }))
}

fn run(mut listeners: Listeners, receiver: Receiver<Hint>, on_change: Box<dyn Fn(Change) + Send>) {
    while let Ok(Hint::Heard(heard)) = receiver.recv() {
        for change in changes_of(heard) {
            match change {
                Change::DefaultDevice(direction) => listeners.follow(direction),
                Change::Devices if heard.selector == hal::SERVICE_RESTARTED => {
                    listeners.restart();
                }
                Change::Devices | Change::Volume(_) | Change::Mute(_) => {}
            }
            on_change(change);
        }
    }
    listeners.clear();
}

fn changes_of(heard: Heard) -> Vec<Change> {
    match (heard.selector, heard.direction) {
        (hal::DEFAULT_OUTPUT, _) => vec![Change::DefaultDevice(Direction::Output)],
        (hal::DEFAULT_INPUT, _) => vec![Change::DefaultDevice(Direction::Input)],
        (hal::DEVICES, _) => vec![Change::Devices],
        (hal::SERVICE_RESTARTED, _) => vec![
            Change::Devices,
            Change::DefaultDevice(Direction::Output),
            Change::DefaultDevice(Direction::Input),
        ],
        (hal::VIRTUAL_MAIN_VOLUME | hal::VOLUME_SCALAR, Some(direction)) => {
            vec![Change::Volume(direction)]
        }
        (hal::MUTE, Some(direction)) => vec![Change::Mute(direction)],
        _ => Vec::new(),
    }
}

unsafe extern "C" fn on_property(
    object: ObjectId,
    count: u32,
    addresses: *const hal::Address,
    client: *mut c_void,
) -> i32 {
    if client.is_null() {
        return 0;
    }
    let hints = unsafe { &*client.cast::<Sender<Hint>>() };
    for heard in unsafe { hal::heard(object, count, addresses) } {
        let _ = hints.send(Hint::Heard(heard));
    }
    0
}

struct Listened {
    object: ObjectId,
    property: Property,
    element: u32,
}

struct Followed {
    device: ObjectId,
    listened: Vec<Listened>,
}

struct Listeners {
    client: Client,
    system: Vec<Listened>,
    followed: [Option<Followed>; 2],
}

impl Listeners {
    fn new(client: Client) -> Self {
        Self {
            client,
            system: Vec::new(),
            followed: [None, None],
        }
    }

    fn client_data(&self) -> *mut c_void {
        std::ptr::from_ref(self.client).cast_mut().cast()
    }

    fn add(&self, object: ObjectId, property: Property, element: u32) -> Option<Listened> {
        if !hal::has_on(object, property, element) {
            return None;
        }
        match hal::add_listener(object, property, element, on_property, self.client_data()) {
            Ok(()) => Some(Listened {
                object,
                property,
                element,
            }),
            Err(error) => {
                log::warn!("audio: cannot listen for a change: {error}");
                None
            }
        }
    }

    fn remove(&self, listened: Vec<Listened>) {
        for listened in listened {
            hal::remove_listener(
                listened.object,
                listened.property,
                listened.element,
                on_property,
                self.client_data(),
            );
        }
    }

    fn listen_system(&mut self) -> Result<(), AudioError> {
        let properties = [
            Property::default_device(Direction::Output),
            Property::default_device(Direction::Input),
            Property::global(hal::DEVICES),
            Property::global(hal::SERVICE_RESTARTED),
        ];
        self.system = properties
            .into_iter()
            .filter_map(|property| self.add(hal::SYSTEM, property, hal::MAIN_ELEMENT))
            .collect();
        if self.system.is_empty() {
            return Err(AudioError::Operation(
                "Core Audio accepted no listener on the system object".to_owned(),
            ));
        }
        Ok(())
    }

    fn follow(&mut self, direction: Direction) {
        let device = match default_device(direction) {
            Ok(device) => device,
            Err(error) => {
                log::warn!("audio: cannot read the default device to follow: {error}");
                None
            }
        };
        let slot = slot_of(direction);
        if self.followed[slot].as_ref().map(|followed| followed.device) == device {
            return;
        }
        if let Some(previous) = self.followed[slot].take() {
            self.remove(previous.listened);
        }
        self.followed[slot] = device.map(|device| Followed {
            device,
            listened: self.device_listeners(device, direction),
        });
    }

    fn device_listeners(&self, device: ObjectId, direction: Direction) -> Vec<Listened> {
        let main = std::iter::once((hal::VIRTUAL_MAIN_VOLUME, hal::MAIN_ELEMENT));
        let channels = [hal::VOLUME_SCALAR, hal::MUTE]
            .into_iter()
            .flat_map(|selector| CHANNEL_ELEMENTS.map(|element| (selector, element)));
        main.chain(channels)
            .filter_map(|(selector, element)| {
                self.add(device, Property::scoped(selector, direction), element)
            })
            .collect()
    }

    fn restart(&mut self) {
        self.clear();
        if let Err(error) = self.listen_system() {
            log::warn!("audio: cannot listen again after Core Audio restarted: {error}");
        }
        for direction in DIRECTIONS {
            self.follow(direction);
        }
    }

    fn clear(&mut self) {
        let system = std::mem::take(&mut self.system);
        self.remove(system);
        for slot in 0..self.followed.len() {
            if let Some(followed) = self.followed[slot].take() {
                self.remove(followed.listened);
            }
        }
    }
}

fn slot_of(direction: Direction) -> usize {
    match direction {
        Direction::Output => 0,
        Direction::Input => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heard(selector: [u8; 4], direction: Option<Direction>) -> Heard {
        Heard {
            object: 7,
            selector,
            direction,
        }
    }

    #[test]
    fn each_heard_property_maps_to_the_change_it_means() {
        let cases = [
            (
                heard(hal::VIRTUAL_MAIN_VOLUME, Some(Direction::Output)),
                vec![Change::Volume(Direction::Output)],
            ),
            (
                heard(hal::VOLUME_SCALAR, Some(Direction::Input)),
                vec![Change::Volume(Direction::Input)],
            ),
            (
                heard(hal::MUTE, Some(Direction::Output)),
                vec![Change::Mute(Direction::Output)],
            ),
            (
                heard(hal::DEFAULT_INPUT, None),
                vec![Change::DefaultDevice(Direction::Input)],
            ),
            (heard(hal::DEVICES, None), vec![Change::Devices]),
            (
                heard(hal::SERVICE_RESTARTED, None),
                vec![
                    Change::Devices,
                    Change::DefaultDevice(Direction::Output),
                    Change::DefaultDevice(Direction::Input),
                ],
            ),
            (heard(hal::MUTE, None), vec![]),
            (heard(hal::NAME, Some(Direction::Output)), vec![]),
        ];
        for (heard, expected) in cases {
            assert_eq!(changes_of(heard), expected, "{heard:?}");
        }
    }
}
