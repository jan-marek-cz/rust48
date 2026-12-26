//! Assembler and linker for the HP Saturn CPU.
//!
//! The syntax is HP's, one instruction per line, plus a few directives:
//!
//! ```text
//! * comment
//! .global name              starts a function; it ends at the next directive
//! .local name               the same, but only visible in this source
//! .unsupported reason       instead of a body: must not be reachable
//! label:                    local to the enclosing function
//!  ?A=C W
//!  GOYES label
//!  LC(5) name               constants may be symbols
//! ```

mod archive;
mod inst;
mod link;
mod parse;

pub use archive::objects;
pub use inst::{Alu, Cond, Field, Inst, Ptr, Reg, Size};
pub use link::{Program, link};
pub use parse::parse_inst;
