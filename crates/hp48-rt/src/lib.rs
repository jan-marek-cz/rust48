//! Run-time support for programs on the HP 48.
//!
//! ```ignore
//! #![no_std]
//! #![no_main]
//!
//! use hp48_rt::println;
//!
//! #[unsafe(no_mangle)]
//! fn main() {
//!     println!("Hello!");
//! }
//! ```
//!
//! What a program prints becomes a string on the calculator's stack when it ends,
//! also after a panic. With `stack`, programs can take arguments from there and leave
//! other results. The code that starts and ends programs is part of the
//! linker, in `crates/saturn-asm/src/hp48`.
#![no_std]
// Empty for other targets, so that the workspace also builds for the host.
#![cfg(target_arch = "saturn")]

pub mod keys;
mod real;
pub mod screen;
pub mod stack;
pub mod time;
pub mod ui;

use core::fmt::{self, Write};
use core::panic::PanicInfo;

pub use real::Real;

/// Laid out like `__hp48_state` in `runtime.s`.
#[repr(C)]
struct State {
    exit: u32,
    string: u32,
    output: *mut u8,
    capacity: usize,
    length: usize,
    /// Whether the program panicked.
    failed: u32,
}

unsafe extern "C" {
    static mut __hp48_state: State;
    safe fn __hp48_exit() -> !;
}

/// Ends the program. What it printed so far is on the stack then.
pub fn exit() -> ! {
    __hp48_exit()
}

/// The same after a panic. That leaves the program's arguments on the stack, see
/// `stack`.
fn fail() -> ! {
    // SAFETY: as in `write_bytes`.
    unsafe { __hp48_state.failed = 1 };
    exit()
}

/// The text that the program leaves on the stack.
pub struct Output;

impl Output {
    /// Appends bytes. ASCII characters mean the same on the calculator, others do
    /// not. Returns false if there is no space for all of them.
    pub fn write_bytes(&mut self, bytes: &[u8]) -> bool {
        let state = &raw mut __hp48_state;
        // SAFETY: programs have a single thread, and nothing else uses the state
        // while this runs. The loader provides the buffer.
        unsafe {
            for byte in bytes {
                let length = (*state).length;
                if length == (*state).capacity {
                    return false;
                }
                (*state).output.add(length).write(*byte);
                (*state).length = length + 1;
            }
        }
        true
    }
}

impl Write for Output {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        if self.write_bytes(text.as_bytes()) {
            Ok(())
        } else {
            Err(fmt::Error)
        }
    }
}

/// Prints like in `std`. Text beyond the size of the output buffer is dropped; the
/// linker argument `--output=BYTES` changes that size.
#[macro_export]
macro_rules! print {
    ($($arg:tt)*) => {{
        let _ = ::core::fmt::Write::write_fmt(
            &mut $crate::Output,
            ::core::format_args!($($arg)*),
        );
    }};
}

/// Like `print!`, plus a newline.
#[macro_export]
macro_rules! println {
    () => { $crate::print!("\n") };
    ($($arg:tt)*) => { $crate::print!("{}\n", ::core::format_args!($($arg)*)) };
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    print!("{info}");
    fail()
}

/// Checks that the compiler inserts, for example of array indices, end here.
/// They do not say where they are.
#[unsafe(no_mangle)]
extern "C" fn __hp48_panicked() -> ! {
    Output.write_bytes(b"panicked: overflow, bad index or similar");
    fail()
}

/// Functions that find the stack full end here, with an empty one.
#[unsafe(no_mangle)]
extern "C" fn __hp48_overflowed() -> ! {
    Output.write_bytes(b"panicked: stack overflow");
    fail()
}

/// Panics inside `core` end here. Those that blame the caller, like `unwrap`, do
/// not: they still have a message and a location.
#[unsafe(no_mangle)]
extern "C" fn __hp48_panicked_in_core() -> ! {
    Output.write_bytes(b"panicked in core");
    fail()
}
