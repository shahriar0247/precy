extern crate libc;
extern crate x11;

mod common;
mod display;
#[cfg(feature = "unstable_grab")]
pub(crate) mod grab;
mod keyboard;
pub(crate) mod keycodes;
mod listen;
mod simulate;

pub use crate::linux::display::display_size;
#[cfg(feature = "unstable_grab")]
pub use crate::linux::grab::grab;
pub use crate::linux::keyboard::Keyboard;
pub use crate::linux::listen::listen;
pub use crate::linux::simulate::simulate;
