use qol_terminal_sessions::cli::CliLaunchProgram;

pub enum OwnCores {}

pub enum Keeper {}

impl OwnCores {
    pub fn beside_a_limit() -> Option<Self> {
        None
    }

    pub fn wrap(&self, _launch: &CliLaunchProgram) -> CliLaunchProgram {
        match *self {}
    }

    pub fn keep(self, _pid: u32) -> Keeper {
        match self {}
    }
}
