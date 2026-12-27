//! Wants more memory than there is, see `build.rs`: must not start.
#![no_std]
#![no_main]

use hp48_rt::print;

#[unsafe(no_mangle)]
fn main() {
    print!("There was enough memory");
}
