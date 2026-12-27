//! Says hello with a picture, and waits for a key.
#![no_std]
#![no_main]

use core::fmt::Write;
use hp48_rt::{keys, println, screen::Screen};

const CRAB: [&str; 13] = [
    " ## #           # ## ",
    "##  ## ##   ## ##  ##",
    "###### ##   ## ######",
    " ####   #   #   #### ",
    "  ##  #########  ##  ",
    "  #################  ",
    "   ###############   ",
    "     ####   ####     ",
    "  #################  ",
    " #   ###########   # ",
    "  ### ######### ###  ",
    " #   #         #   # ",
    "    #           #    ",
];

#[unsafe(no_mangle)]
fn main() {
    let mut screen = Screen::new();
    let _ = write!(screen.at(34, 4), "Hello from Rust!");

    // Every # becomes a dark square of 3 x 3 pixels.
    for (row, y) in CRAB.iter().zip((18..).step_by(3)) {
        for (c, x) in row.chars().zip((34..).step_by(3)) {
            if c == '#' {
                screen.fill(x, y, 3, 3, true);
            }
        }
    }

    screen.show();
    keys::wait();
    println!("Goodbye!");
}
