//! Counts down for ten seconds. The processor sleeps in the meantime, but the system
//! still notices keys. At the end, it prints those and how long all of it took.
#![no_std]
#![no_main]

use core::fmt::Write;
use hp48_rt::screen::Screen;
use hp48_rt::time::{TICKS_PER_SECOND, pause, ticks};
use hp48_rt::{keys, print, println};

#[unsafe(no_mangle)]
fn main() {
    let start = ticks();
    let mut screen = Screen::new();
    for seconds in (1..=10).rev() {
        screen.clear();
        let _ = write!(screen.at(0, 0), "Press some keys\n{seconds}");
        screen.show();
        // Not one second from now, or it would be too long in the end.
        let next = (11 - seconds) * TICKS_PER_SECOND;
        pause(next - ticks().wrapping_sub(start));
    }
    println!("{} ticks", ticks().wrapping_sub(start));
    while let Some(press) = keys::next() {
        print!("{:?} ", press.key);
    }
}
