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
    /// Writes the lowest `count` nibbles of `value`, from 1 to 16.
    fn __hp48_poke(address: u32, value: u64, count: u32);
    safe fn __hp48_skip(object: u32) -> u32;
}

// Prologs of objects. See docs/SOURCES.md.
const DOREAL: u32 = 0x02933;
const DOCMP: u32 = 0x02977;
const DOCSTR: u32 = 0x02A2C;
const DOHSTR: u32 = 0x02A4E;
const DOLIST: u32 = 0x02A74;
/// All of them. In a list, anything else is the address of an object in ROM.
const PROLOGS: [u16; 25] = [
    0x2911, 0x2933, 0x2955, 0x2977, 0x299D, 0x29BF, 0x29E8, 0x2A0A, 0x2A2C, 0x2A4E, 0x2A74, 0x2A96,
    0x2AB8, 0x2ADA, 0x2AFC, 0x2B1E, 0x2B40, 0x2B62, 0x2B88, 0x2BAA, 0x2D9D, 0x2DCC, 0x2E48, 0x2E6D,
    0x2E92,
];
/// What ends a list.
const SEMI: u32 = 0x0312B;

#[derive(Clone, Debug)]
pub enum Object {
    Real(Real),
    /// A complex number: the real and the imaginary part.
    Complex(Real, Real),
    /// A binary integer, like `#1Fh`.
    Integer(u64),
    Text(Text),
    List(List),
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

/// A list on the calculator's stack. This iterates over its elements.
#[derive(Clone, Debug)]
pub struct List {
    /// Of the next element.
    address: u32,
}

impl List {
    /// Goes to the next element, and returns the address of the object at this one.
    fn advance(&mut self) -> Option<u32> {
        let start = self.address;
        let first = peek(start);
        if first == SEMI {
            return None;
        }
        if PROLOGS.iter().any(|prolog| u32::from(*prolog) == first) {
            self.address = __hp48_skip(start);
            Some(start)
        } else {
            self.address = start + 5;
            Some(first)
        }
    }
}

impl Iterator for List {
    type Item = Object;

    fn next(&mut self) -> Option<Object> {
        self.advance().map(object_at)
    }
}

/// Five nibbles.
fn peek(address: u32) -> u32 {
    __hp48_peek(address) as u32 & 0xF_FFFF
}

fn object_at(address: u32) -> Object {
    let body = address + 5;
    // After the prolog, many objects have a length in nibbles that counts itself.
    let length = || peek(body) - 5;
    match peek(address) {
        DOREAL => Object::Real(Real::from_bits(__hp48_peek(body))),
        DOCMP => {
            let [real, imaginary] = [body, body + 16].map(__hp48_peek);
            Object::Complex(Real::from_bits(real), Real::from_bits(imaginary))
        }
        DOCSTR => Object::Text(Text {
            address: body + 5,
            length: length() as usize / 2,
        }),
        DOHSTR => match length() {
            0 => Object::Integer(0),
            digits @ 1..=16 => {
                Object::Integer(__hp48_peek(body + 5) & u64::MAX >> (64 - 4 * digits))
            }
            _ => Object::Other,
        },
        DOLIST => Object::List(List { address: body }),
        _ => Object::Other,
    }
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
    Some(object_at(peek(level)))
}

/// Writes nibbles, but not after `end`.
#[doc(hidden)]
pub struct Writer {
    address: u32,
    end: u32,
}

impl Writer {
    fn write(&mut self, value: u64, count: u32) {
        let next = self.address + count;
        if next > self.end {
            wrong_size();
        }
        // SAFETY: `push` made sure that everything up to `end` is free.
        unsafe { __hp48_poke(self.address, value, count) };
        self.address = next;
    }

    /// Prolog and length of an object with so many nibbles after these.
    fn start(&mut self, prolog: u32, nibbles: u32) {
        self.write(u64::from(prolog) | u64::from(nibbles + 5) << 20, 10);
    }
}

#[cold]
fn wrong_size() -> ! {
    panic!("a list changed while it was written")
}

/// What `push` can leave on the stack: `Real`, a pair of these as a complex number, `u64`
/// as a binary integer, `&str`, `&[u8]`, what `pop` returned, and a `list` of any of them.
/// For lists with elements of different types, there is `&dyn Value`.
pub trait Value {
    /// The size of the object, or `None` for `Object::Other`.
    #[doc(hidden)]
    fn nibbles(&self) -> Option<u32>;
    #[doc(hidden)]
    fn write(&self, to: &mut Writer);
}

impl<T: Value + ?Sized> Value for &T {
    fn nibbles(&self) -> Option<u32> {
        (**self).nibbles()
    }

    fn write(&self, to: &mut Writer) {
        (**self).write(to);
    }
}

impl Value for Real {
    fn nibbles(&self) -> Option<u32> {
        Some(21)
    }

    fn write(&self, to: &mut Writer) {
        to.write(DOREAL.into(), 5);
        to.write(self.to_bits(), 16);
    }
}

impl Value for (Real, Real) {
    fn nibbles(&self) -> Option<u32> {
        Some(37)
    }

    fn write(&self, to: &mut Writer) {
        to.write(DOCMP.into(), 5);
        to.write(self.0.to_bits(), 16);
        to.write(self.1.to_bits(), 16);
    }
}

impl Value for u64 {
    fn nibbles(&self) -> Option<u32> {
        Some(26)
    }

    fn write(&self, to: &mut Writer) {
        to.start(DOHSTR, 16);
        to.write(*self, 16);
    }
}

fn write_text(length: usize, bytes: impl Iterator<Item = u8>, to: &mut Writer) {
    to.start(DOCSTR, 2 * length as u32);
    bytes.for_each(|byte| to.write(byte.into(), 2));
}

impl Value for [u8] {
    fn nibbles(&self) -> Option<u32> {
        Some(10 + 2 * self.len() as u32)
    }

    fn write(&self, to: &mut Writer) {
        write_text(self.len(), self.iter().copied(), to);
    }
}

impl Value for str {
    fn nibbles(&self) -> Option<u32> {
        self.as_bytes().nibbles()
    }

    fn write(&self, to: &mut Writer) {
        self.as_bytes().write(to);
    }
}

/// The rest of it, if there was something taken from it.
impl Value for Text {
    fn nibbles(&self) -> Option<u32> {
        Some(10 + 2 * self.length as u32)
    }

    fn write(&self, to: &mut Writer) {
        write_text(self.length, self.clone(), to);
    }
}

/// The elements that are left, also those of types that are not supported.
impl Value for List {
    fn nibbles(&self) -> Option<u32> {
        let mut end = self.clone();
        while end.advance().is_some() {}
        Some(end.address - self.address + 10)
    }

    fn write(&self, to: &mut Writer) {
        to.write(DOLIST.into(), 5);
        // Up to the end of what `nibbles` allowed, this is a copy.
        let mut left = self.nibbles().unwrap_or(10) - 5;
        let mut from = self.address;
        while left > 0 {
            let count = left.min(16);
            to.write(__hp48_peek(from), count);
            from += count;
            left -= count;
        }
    }
}

impl Value for Object {
    fn nibbles(&self) -> Option<u32> {
        match self {
            Object::Real(number) => number.nibbles(),
            Object::Complex(real, imaginary) => (*real, *imaginary).nibbles(),
            Object::Integer(number) => number.nibbles(),
            Object::Text(text) => text.nibbles(),
            Object::List(list) => list.nibbles(),
            Object::Other => None,
        }
    }

    fn write(&self, to: &mut Writer) {
        match self {
            Object::Real(number) => number.write(to),
            Object::Complex(real, imaginary) => (*real, *imaginary).write(to),
            Object::Integer(number) => number.write(to),
            Object::Text(text) => text.write(to),
            Object::List(list) => list.write(to),
            // `nibbles` returned `None`.
            Object::Other => {}
        }
    }
}

/// What `list` returns.
#[derive(Clone)]
pub struct ListOf<I>(I);

/// A list to push, also as an element of another list. The iterator runs twice.
///
/// ```ignore
/// stack::push(stack::list((1..=10).map(Real::from)));
/// ```
pub fn list<I>(elements: I) -> ListOf<I::IntoIter>
where
    I: IntoIterator<IntoIter: Clone, Item: Value>,
{
    ListOf(elements.into_iter())
}

impl<I: Iterator<Item: Value> + Clone> Value for ListOf<I> {
    fn nibbles(&self) -> Option<u32> {
        let mut sum = 10;
        for element in self.0.clone() {
            sum += element.nibbles()?;
        }
        Some(sum)
    }

    fn write(&self, to: &mut Writer) {
        to.write(DOLIST.into(), 5);
        self.0.clone().for_each(|element| element.write(to));
        to.write(SEMI.into(), 5);
    }
}

/// Leaves an object on the stack. Returns false if there is no space: results share the
/// output buffer with what the program prints. The same if it is or contains
/// `Object::Other`.
pub fn push(value: impl Value) -> bool {
    let Some(nibbles) = value.nibbles() else {
        return false;
    };
    let Some(mut to) = reserve(nibbles) else {
        return false;
    };
    value.write(&mut to);
    if to.address != to.end {
        wrong_size();
    }
    true
}

/// The same as `push`.
pub fn push_text(text: &[u8]) -> bool {
    push(text)
}

/// Makes space for a result.
fn reserve(nibbles: u32) -> Option<Writer> {
    let state = &raw mut __hp48_state;
    let stack = &raw mut __hp48_stack;
    let size = nibbles.div_ceil(2) as usize + 4;
    // SAFETY: as in `depth`. There is enough space between the output and the results,
    // and both are in the buffer.
    unsafe {
        let capacity = (*state).capacity.checked_sub(size)?;
        if capacity < (*state).length {
            return None;
        }
        if (*stack).count == 0 {
            (*stack).results = (*state).output.add((*state).capacity);
        }
        (*state).capacity = capacity;
        (*stack).count += 1;
        let object = (*state).output.add(capacity);
        // The loader looks for the length just below the last result.
        object
            .add(size - 4)
            .cast::<[u8; 4]>()
            .write(nibbles.to_le_bytes());
        let address = 2 * object.expose_provenance() as u32;
        Some(Writer {
            address,
            end: address + nibbles,
        })
    }
}
