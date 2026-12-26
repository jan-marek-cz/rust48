//! HP Saturn CPU simulator, used to test compiled code.
//!
//! It is stricter than hardware: anything compiled code should never do, such
//! as overflowing the return stack, stops it with a [`Trap`]. All 2^20 nibbles
//! are RAM; there are no HP 48 devices and no ROM.

mod cpu;
mod state;

pub use cpu::{Cpu, Trap};
pub use state::{Memory, ReturnStack, get_field, set_field};
