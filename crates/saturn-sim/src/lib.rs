//! HP Saturn CPU simulator, used to test compiled code.
//!
//! It is stricter than hardware: anything compiled code should never do, such
//! as overflowing the return stack, stops it with a [`Trap`]. All 2^20 nibbles
//! are RAM. There are no HP 48 devices and there is no ROM: [`hp48`] imitates the
//! few ROM routines that programs start and end with.

mod cpu;
pub mod hp48;
mod state;

pub use cpu::{Cpu, Trap};
pub use state::{Memory, ReturnStack, get_field, set_field};
