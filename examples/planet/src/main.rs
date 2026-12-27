//! Draws a planet with a ring, and waits for a key.
#![no_std]
#![no_main]

use core::fmt::Write;
use hp48_rt::{keys, println, screen::Screen};

#[unsafe(no_mangle)]
fn main() {
    let mut screen = Screen::new();
    let _ = write!(screen.at(34, 4), "Hello from Rust!");

    for y in -16..=16 {
        let (circle, ellipse) = (y * y, 12 * y * y);
        for x in -40..=40 {
            let planet = x * x + circle < 16 * 16;
            let ring = (26 * 26..40 * 40).contains(&(x * x + ellipse));
            // The upper half of the ring is behind the planet.
            let dark = if planet && (y < 0 || !ring) {
                (x + y) % 2 == 0
            } else {
                ring
            };
            screen.set(65 + x, 36 + y, dark);
        }
    }

    screen.show();
    keys::wait();
    println!("Goodbye!");
}
