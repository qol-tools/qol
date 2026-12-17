mod platform;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Client {
    pub window: u32,
    pub pid: Option<u32>,
    pub title: String,
    pub class: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub minimized: bool,
}

pub fn list() -> Vec<Client> {
    platform::list()
}
