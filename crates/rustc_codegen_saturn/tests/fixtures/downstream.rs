//! Calls into another crate's rlib, directly and through a pointer.
extern crate upstream;

#[unsafe(no_mangle)]
pub fn cross(a: u32, b: u32) -> u32 {
    let f: fn(u32, u32) -> u32 = upstream::scale;
    f(upstream::scale(a, b), 2)
}
