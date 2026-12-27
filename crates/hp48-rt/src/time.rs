//! Real time. It does not depend on the speed of the processor.

pub const TICKS_PER_SECOND: u32 = 8192;

// See `runtime.s`.
unsafe extern "C" {
    safe fn __hp48_ticks() -> u64;
}

/// The system's clock. It wraps after about six days, so only use the
/// `wrapping_sub` of two values.
pub fn ticks() -> u32 {
    __hp48_ticks() as u32
}

/// Does nothing for a number of ticks. This does not save power.
pub fn pause(length: u32) {
    let start = ticks();
    while ticks().wrapping_sub(start) < length {}
}
