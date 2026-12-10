mod linux;

use qol_windowing::focus::{FocusCall, FocusReply};

use crate::world::World;

pub use linux::LinuxX11;

pub trait DesktopRules: Clone + Copy + std::fmt::Debug + PartialEq + Eq + std::hash::Hash {
    fn perform(world: &mut World, call: FocusCall) -> FocusReply;

    fn manager_step(world: &mut World) -> bool;

    fn app_step(world: &mut World, app: usize) -> bool;
}
