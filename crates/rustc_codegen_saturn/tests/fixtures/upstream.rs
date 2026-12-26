//! A dependency of downstream.rs, to test linking across crates.
#![no_std]

#[inline(never)]
pub fn scale(a: u32, b: u32) -> u32 {
    helper(a, b) - 1
}

/// Private, and so only reachable through `scale`.
#[inline(never)]
fn helper(a: u32, b: u32) -> u32 {
    (a << 4) + b
}
