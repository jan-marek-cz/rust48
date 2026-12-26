//! Trait objects, closures, drops and formatting. See milestone1.rs for how
//! fixtures are used.

use core::cell::Cell;
use core::fmt::Write;
use core::hint::black_box;

trait Shape {
    fn area(&self) -> u32;
    fn grow(&mut self, by: u32);
    fn name(&self) -> &'static str {
        "shape"
    }
}

struct Square(u16);

struct Rectangle {
    width: u8,
    height: u32,
}

impl Shape for Square {
    fn area(&self) -> u32 {
        self.0 as u32 * self.0 as u32
    }

    fn grow(&mut self, by: u32) {
        self.0 ^= by as u16;
    }

    fn name(&self) -> &'static str {
        "square"
    }
}

impl Shape for Rectangle {
    fn area(&self) -> u32 {
        self.height.wrapping_mul(self.width as u32)
    }

    fn grow(&mut self, by: u32) {
        self.height = self.height.wrapping_add(by);
    }
}

#[unsafe(no_mangle)]
pub fn objects(a: u32, b: u32) -> u32 {
    let mut square = Square(a as u16);
    let mut rectangle = Rectangle {
        width: b as u8,
        height: a,
    };
    let shapes: [&mut dyn Shape; 2] = [&mut square, &mut rectangle];
    shapes[(a & 1) as usize].grow(b);
    let mut total = 0u32;
    for shape in &shapes {
        total = total.rotate_left(3) ^ shape.area() ^ shape.name().len() as u32;
        total ^= size_of_val::<dyn Shape>(&**shape) as u32;
        total ^= (align_of_val::<dyn Shape>(&**shape) as u32) << 8;
    }
    total
}

#[inline(never)]
fn apply(f: &dyn Fn(u32, u8) -> u32, a: u32) -> u32 {
    f(a, 3)
}

#[inline(never)]
fn twice(mut f: impl FnMut(u32)) {
    f(1);
    f(2);
}

#[inline(never)]
fn consume<F: FnOnce(u32, (u8, u32)) -> u32>(f: F) -> u32 {
    f(7, (1, 2))
}

fn free(a: u32, (b, c): (u8, u32)) -> u32 {
    a ^ b as u32 ^ c << 9
}

#[unsafe(no_mangle)]
pub fn closures(a: u32, b: u32) -> u32 {
    let mut total = apply(&|x, y| x ^ b ^ y as u32, a);
    twice(|x| total = total.wrapping_mul(31).wrapping_add(x ^ a));
    let pointer: fn(u32) -> u32 = |x| x >> 3;
    total ^= black_box(pointer)(b);
    total ^= consume(|x, (y, z)| x ^ a ^ y as u32 ^ z << 4);
    total ^ consume(free) ^ consume(black_box(free as fn(u32, (u8, u32)) -> u32))
}

struct Guard<'a>(&'a Cell<u32>, u32);

impl Drop for Guard<'_> {
    fn drop(&mut self) {
        self.0.set(self.0.get().wrapping_mul(33) ^ self.1);
    }
}

/// The order of drops, for moved, conditional, array and dynamic values.
#[unsafe(no_mangle)]
pub fn drops(a: u32, b: u32) -> u32 {
    let log = Cell::new(1);
    {
        let _first = Guard(&log, a);
        let maybe = Guard(&log, b);
        if a & 1 == 0 {
            drop(maybe);
        }
        let _array = [Guard(&log, 3), Guard(&log, 4)];
        let mut pair = (Guard(&log, 5), 6);
        pair.0 = Guard(&log, 7);
        let mut plain = 8u32;
        let mut object = core::mem::ManuallyDrop::new(Guard(&log, 9));
        let objects: [*mut dyn Send8; 2] = [&mut *object, &mut plain];
        for object in objects {
            // SAFETY: neither is used or dropped again.
            unsafe { object.drop_in_place() };
        }
    }
    log.get()
}

trait Send8 {}
impl Send8 for Guard<'_> {}
impl Send8 for u32 {}

#[unsafe(no_mangle)]
pub fn adapters(a: u32, b: u32) -> u32 {
    let values = [a, b, a ^ b, 1, 2, 3];
    let total = values
        .iter()
        .zip(values.iter().rev())
        .filter(|(x, _)| **x & 1 == a & 1)
        .map(|(x, y)| x.wrapping_sub(*y))
        .fold(0u32, |acc, x| acc.rotate_left(5) ^ x);
    let max = values.iter().copied().max().unwrap_or(0);
    let place = values.iter().position(|x| *x == 2).unwrap_or(9);
    let chunks = values.chunks(4).map(|c| c.len() as u32).sum::<u32>();
    total ^ max ^ (place as u32) << 8 ^ chunks << 16
}

struct Buffer {
    text: [u8; 160],
    len: usize,
}

impl Write for Buffer {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let end = self.len + s.len();
        let target = self.text.get_mut(self.len..end).ok_or(core::fmt::Error)?;
        target.copy_from_slice(s.as_bytes());
        self.len = end;
        Ok(())
    }
}

#[derive(Debug)]
#[allow(dead_code)]
struct Point {
    x: i32,
    y: Option<u8>,
}

/// A hash of the text, which has to be the same as on the host.
#[unsafe(no_mangle)]
pub fn formatting(a: u32, b: u32) -> u32 {
    let mut buffer = Buffer {
        text: [0; 160],
        len: 0,
    };
    let point = Point {
        x: a as i32,
        y: (b & 1 == 0).then_some(b as u8),
    };
    let word = if a > b { "saturn" } else { "hp" };
    write!(
        buffer,
        "{a} {b:#x} {:>12}|{word:<8}| {point:?} {:?}",
        b as i32, 'q'
    )
    .unwrap();
    let text = core::str::from_utf8(&buffer.text[..buffer.len]).unwrap();
    text.bytes()
        .fold(5381, |hash: u32, byte| hash.wrapping_mul(33) ^ byte as u32)
}
