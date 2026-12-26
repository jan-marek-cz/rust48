//! Assembler and linker for the HP Saturn CPU.
//!
//! The syntax is HP's, one instruction per line, plus a few directives:
//!
//! ```text
//! * comment
//! .global name              starts a function; it ends at the next directive
//! .unsupported name reason  a symbol that must not be reachable
//! label:                    local to the enclosing function
//!  ?A=C W
//!  GOYES label
//!  LC(5) name               constants may be symbols
//! ```

mod inst;
mod link;
mod parse;

pub use inst::{Alu, Cond, Field, Inst, Ptr, Reg, Size};
pub use link::{Program, link};
pub use parse::parse_inst;
