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
//!  LC(5) name+2             constants may be symbols, plus nibbles
//! .unit                     starts a new source, as far as `.local` goes
//! ```
//!
//! Data objects also start with `.global` or `.local`, and contain:
//!
//! ```text
//! .align 4                  in bytes; the default is 1
//!  NIBHEX 1234              nibbles, lowest address first
//!  BSS 100                  zero nibbles
//!  .pointer name+4          a 32-bit byte address, plus bytes
//! ```

mod archive;
mod inst;
mod link;
mod parse;

pub use archive::objects;
pub use inst::{Alu, Cond, Field, Inst, Ptr, Reg, Size};
pub use link::{Program, link};
pub use parse::parse_inst;
