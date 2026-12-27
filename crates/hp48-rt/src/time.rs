//! Real time. It does not depend on the speed of the processor.

pub const TICKS_PER_SECOND: u32 = 8192;

// See `runtime.s`.
unsafe extern "C" {
    safe fn __hp48_ticks() -> u64;
    safe fn __hp48_sleep_for(time: u32);
}

/// The system's clock. It wraps after about six days, so only use the
/// `wrapping_sub` of two values.
pub fn ticks() -> u32 {
    __hp48_ticks() as u32
}

/// Does nothing for a number of ticks. The processor sleeps for most of that time if it
/// is longer than 1/8 s, which saves power.
pub fn pause(length: u32) {
    let start = ticks();
    loop {
        let passed = ticks().wrapping_sub(start);
        if passed >= length {
            return;
        }
        rest(length - passed);
    }
}

/// Sleeps for a part of a number of ticks. It returns at once if there are too few, and
/// early if something happens.
pub(crate) fn rest(length: u32) {
    // The timer is not more precise than that.
    let time = (length / (TICKS_PER_SECOND / 16)).saturating_sub(1);
    if time > 0 {
        __hp48_sleep_for(time.min(7));
    }
}
