//! Draw with the arrow keys.
//!
//! ENTER raises and lowers the pen, DEL clears the picture and ON ends the program.
//! The top line shows the last key.
#![no_std]
#![no_main]

use core::fmt::Write;
use hp48_rt::keys::{self, Key, Repeat};
use hp48_rt::screen::{CHAR_HEIGHT, HEIGHT, Screen, WIDTH};
use hp48_rt::time::TICKS_PER_SECOND;

/// The first row below the text.
const TOP: i32 = CHAR_HEIGHT + 1;

#[unsafe(no_mangle)]
fn main() {
    let mut screen = Screen::new();
    let _ = write!(screen.at(0, 0), "Arrows, ENTER, DEL, ON to quit");
    screen.fill(0, TOP - 1, WIDTH, 1, true);

    let (mut x, mut y) = (WIDTH / 2, (TOP + HEIGHT) / 2);
    let mut pen_down = true;
    loop {
        if pen_down {
            screen.set(x, y, true);
        }
        // The cursor is not part of the picture.
        screen.invert(x - 1, y, 3, 1);
        screen.show();
        screen.invert(x - 1, y, 3, 1);

        let press = keys::wait();
        screen.fill(0, 0, WIDTH, CHAR_HEIGHT, false);
        let _ = write!(screen.at(0, 0), "{:?} ", press.key);
        let (dx, dy) = match press.key {
            Key::Left => (-1, 0),
            Key::Right => (1, 0),
            Key::Up => (0, -1),
            Key::Down => (0, 1),
            Key::Enter => {
                pen_down = !pen_down;
                continue;
            }
            Key::Del => {
                screen.fill(0, TOP, WIDTH, HEIGHT - TOP, false);
                continue;
            }
            Key::On => return,
            _ => continue,
        };
        let mut repeat = Repeat::new(press.key, TICKS_PER_SECOND / 30);
        // The other rows do not change until the key is up, except for the text.
        screen.show_rows(0, CHAR_HEIGHT);
        loop {
            let old = y;
            x = (x + dx).clamp(0, WIDTH - 1);
            y = (y + dy).clamp(TOP, HEIGHT - 1);
            if pen_down {
                screen.set(x, y, true);
            }
            screen.invert(x - 1, y, 3, 1);
            // The cursor was in one of these rows and is in the other one now.
            screen.show_rows(old.min(y), 2);
            screen.invert(x - 1, y, 3, 1);
            if !repeat.wait() {
                break;
            }
        }
    }
}
