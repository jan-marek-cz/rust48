//! HP Saturn CPU simulator, used to test compiled code.

mod state;

pub use state::{Field, Memory, ReturnStack, get_field, set_field};
