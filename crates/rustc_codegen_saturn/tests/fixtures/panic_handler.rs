//! What a program for the Saturn has to define. The host has its own.
#![no_std]

unsafe extern "C" {
    safe fn __ferrosat_panic() -> !;
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    __ferrosat_panic()
}
