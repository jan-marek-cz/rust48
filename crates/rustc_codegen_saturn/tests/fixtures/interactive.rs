//! Programs that use the display and keys, one for every value of `case`.
#![no_std]
#![no_main]
#![allow(unexpected_cfgs, unused_imports)]

use core::fmt::Write;
use core::hint::black_box as b;
use hp48_rt::keys::{self, Key};
use hp48_rt::println;
use hp48_rt::screen::{Bar, Picture, Screen};

#[cfg(case = "drawing")]
#[unsafe(no_mangle)]
fn main() {
    let mut screen = Screen::new();
    include!("drawing.in");
    assert!(b(&screen).is_set(130, 63) && !screen.is_set(12, 40) && !screen.is_set(131, 5));
    screen.show();
}

#[cfg(case = "view")]
#[unsafe(no_mangle)]
fn main() {
    let mut screen = Screen::new();
    const { assert!(size_of::<Screen>() == 17 * 64) }
    // SAFETY: that is all it contains.
    let bytes = |screen: &Screen| unsafe { &*(&raw const *screen).cast::<[u8; 17 * 64]>() };
    let report = |sum: u32| println!("{sum:x}");
    include!("view.in");
    screen.show();
}

/// Shows everything, and then only some rows of another picture.
#[cfg(case = "rows")]
#[unsafe(no_mangle)]
fn main() {
    let mut screen = Screen::new();
    screen.show();
    screen.fill(0, 0, 131, 64, true);
    for (y, height) in [(-3, 5), (7, 1), (10, 2), (20, 3), (30, 4), (40, 0), (50, -1), (62, 9), (64, 1), (-9, 9)] {
        screen.show_rows(b(y), b(height));
    }
}

/// Every pixel is dark before it draws text everywhere.
#[cfg(case = "edges")]
#[unsafe(no_mangle)]
fn main() {
    let mut screen = Screen::new();
    screen.fill(0, 0, 131, 64, true);
    let text = b("Hi\u{e9}\u{20ac} \u{7}~\u{7f}");
    for (x, y) in [(-6, 0), (100, -3), (101, 8), (102, 14), (103, 20), (104, 26), (3, 61), (50, 64), (140, 30), (0, 40), (1, 46), (2, 52), (60, 58), (-40, 34)] {
        let _ = screen.at(b(x), b(y)).write_str(text);
    }
    screen.show();
}

/// The test compares the letters with `text` below.
#[cfg(case = "text")]
#[unsafe(no_mangle)]
fn main() {
    let mut screen = Screen::new();
    screen.fill(0, 0, 20, 14, true);
    let _ = write!(screen.at(b(1), b(1)), "aF{}\n@\u{e9}", b(7));
    screen.show();
    screen.clear();
}

/// Prints every key, and whether it and the left shift key are down.
#[cfg(case = "keys")]
#[unsafe(no_mangle)]
fn main() {
    loop {
        let press = keys::wait();
        let down = [press.key, Key::LeftShift].map(keys::is_down);
        println!("{:?} {:?} {} {}", press.key, press.shift, down[0], down[1]);
        if press.key == Key::On {
            return;
        }
    }
}

/// Is busy for a while before it asks for keys.
#[cfg(case = "queue")]
#[unsafe(no_mangle)]
fn main() {
    for i in 0..b(20_000) {
        b(i);
    }
    while let Some(press) = keys::next() {
        println!("{:?}", press.key);
    }
}

/// Prints how long a pause was, and the keys that were pressed in the meantime.
#[cfg(case = "pause")]
#[unsafe(no_mangle)]
fn main() {
    use hp48_rt::time::{TICKS_PER_SECOND, pause, ticks};
    for length in [TICKS_PER_SECOND * 3, 1000, 1] {
        let start = ticks();
        pause(b(length));
        println!("{}", ticks().wrapping_sub(start) - length);
    }
    while let Some(press) = keys::next() {
        println!("{:?} {}", press.key, keys::is_down(press.key));
    }
}

/// Prints how often every key was repeated, and at the end how long a pause was.
#[cfg(case = "repeat")]
#[unsafe(no_mangle)]
fn main() {
    use hp48_rt::time::{TICKS_PER_SECOND, pause, ticks};
    let start = ticks();
    pause(TICKS_PER_SECOND / 2);
    let pause = ticks().wrapping_sub(start);
    loop {
        let press = keys::wait();
        if press.key == Key::On {
            println!("{pause}");
            return;
        }
        let mut repeat = keys::Repeat::new(press.key, TICKS_PER_SECOND / 20);
        let mut count = 0;
        while repeat.wait() {
            count += 1;
        }
        println!("{count}");
    }
}
