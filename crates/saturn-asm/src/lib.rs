//! Assembler and linker for the HP Saturn CPU.
//!
//! The syntax is HP's, one instruction per line, plus a few directives:
//!
//! ```text
//! * comment
//! .global name              starts a function; it ends at the next directive
//! .local name               the same, but only visible in this source
//! .shared name              like .global, but if several sources define it, the
//!                           first is used; they must all be the same
//! .unsupported reason       instead of a body: must not be reachable
//! label:                    local to the enclosing function
//!  ?A=C W
//!  GOYES label
//!  LC(5) name+2             constants may be symbols, plus nibbles
//!  .jump name               the shortest jump that reaches a label or symbol
//!  .call name               the same for calls
//!  .branch name ?A=0 W      a jump of any distance if the test holds
//!  .branch name GOC         the same if carry is set, or with GONC, if it is not
//!  .loadpointer name+2      LC(5) with a byte address, plus bytes
//! .foldable                 anywhere inside: may be the same as others that are
//!                           equal and foldable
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
pub mod hp48;
mod inst;
mod link;
mod outline;
mod parse;

pub use archive::objects;
pub use inst::{Alu, Cond, Field, Inst, Ptr, Reg, Size};
pub use link::{Program, Relocation, link};
pub use parse::parse_inst;
