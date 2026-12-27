//! The calculator's stack, for arguments and results.
//!
//! ```ignore
//! let Some(Object::Real(number)) = stack::pop() else {
//!     panic!("a number, please");
//! };
//! stack::push(number);
//! ```
//!
//! The stack only changes when the program ends: then the objects that it popped are
//! gone, and those that it pushed are there. If it printed something, that is a string
//! on level 1. After a panic there is only the message, on top of the arguments.

use crate::{__hp48_state, Real};

/// Laid out like `__hp48_stack` in `runtime.s`.
#[repr(C)]
struct Stack {
    /// The address of the nibbles where the address of the object on level 1 is.
    top: u32,
    depth: usize,
    popped: usize,
    /// The end of the results.
    results: *mut u8,
    count: usize,
}

// See `runtime.s`.
unsafe extern "C" {
    static mut __hp48_stack: Stack;
    safe fn __hp48_peek(address: u32) -> u64;
}

/// Prologs of objects. See docs/SOURCES.md.
const DOREAL: u32 = 0x02933;
const DOCSTR: u32 = 0x02A2C;

#[derive(Clone, Debug)]
pub enum Object {
    Real(Real),
    Text(Text),
    /// Of a type that this does not support.
    Other,
}

/// A string on the calculator's stack. This iterates over its bytes. ASCII characters
/// mean the same as in Rust, others do not.
#[derive(Clone, Debug)]
pub struct Text {
    /// Of a nibble. Bytes can start at odd ones, so there is no slice of them.
    address: u32,
    length: usize,
}

impl Iterator for Text {
    type Item = u8;

    fn next(&mut self) -> Option<u8> {
        self.length = self.length.checked_sub(1)?;
        let byte = __hp48_peek(self.address) as u8;
        self.address += 2;
        Some(byte)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.length, Some(self.length))
    }
}

impl ExactSizeIterator for Text {}

/// Five nibbles.
fn peek(address: u32) -> u32 {
    __hp48_peek(address) as u32 & 0xF_FFFF
}

/// How many objects there are to pop.
pub fn depth() -> usize {
    let stack = &raw const __hp48_stack;
    // SAFETY: programs have a single thread, and nothing else uses this while this
    // runs.
    unsafe { (*stack).depth - (*stack).popped }
}

/// Takes the object on level 1, or returns `None` if the stack is empty.
pub fn pop() -> Option<Object> {
    if depth() == 0 {
        return None;
    }
    let stack = &raw mut __hp48_stack;
    // SAFETY: as in `depth`.
    let level = unsafe {
        let popped = (*stack).popped;
        (*stack).popped = popped + 1;
        (*stack).top + 5 * popped as u32
    };
    let object = peek(level);
    let body = object + 5;
    Some(match peek(object) {
        DOREAL => Object::Real(Real::from_bits(__hp48_peek(body))),
        DOCSTR => Object::Text(Text {
            address: body + 5,
            // The length is in nibbles and counts itself.
            length: (peek(body) as usize - 5) / 2,
        }),
        _ => Object::Other,
    })
}

/// Leaves a number on the stack. Returns false if there is no space: results share the
/// output buffer with what the program prints.
pub fn push(number: Real) -> bool {
    // The prolog has an odd number of nibbles.
    let bits = number.to_bits();
    let start = (DOREAL as u64 | bits << 20).to_le_bytes();
    let end = ((bits >> 44) as u32).to_le_bytes();
    push_nibbles(21, start.into_iter().chain(end).take(11))
}

/// The same for a string.
pub fn push_text(text: &[u8]) -> bool {
    let length = 2 * text.len() as u32 + 5;
    let start = (DOCSTR as u64 | (length as u64) << 20).to_le_bytes();
    push_nibbles(
        length + 5,
        start.into_iter().take(5).chain(text.iter().copied()),
    )
}

/// Adds an object, for which `bytes` has as many nibbles as it needs.
fn push_nibbles(nibbles: u32, bytes: impl Iterator<Item = u8>) -> bool {
    let state = &raw mut __hp48_state;
    let stack = &raw mut __hp48_stack;
    let size = nibbles.div_ceil(2) as usize + 4;
    // SAFETY: as in `depth`. There is enough space between the output and the results,
    // and both are in the buffer.
    unsafe {
        let Some(capacity) = (*state).capacity.checked_sub(size) else {
            return false;
        };
        if capacity < (*state).length {
            return false;
        }
        if (*stack).count == 0 {
            (*stack).results = (*state).output.add((*state).capacity);
        }
        (*state).capacity = capacity;
        (*stack).count += 1;
        // The loader looks for the length just below the last result.
        let object = (*state).output.add(capacity);
        for (i, byte) in bytes.chain(nibbles.to_le_bytes()).enumerate() {
            object.add(i).write(byte);
        }
    }
    true
}
