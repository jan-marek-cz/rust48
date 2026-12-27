//! The keyboard.
//!
//! The system stays responsible for it: it debounces keys and remembers up to 15 of
//! them. When the program ends, the ones that it did not take are forgotten. The
//! system is slow at this, so while a key is down, programs run at a fraction of
//! their speed.

use crate::time::{self, TICKS_PER_SECOND, ticks};

/// The keys, from left to right and then down, by what is printed on them without
/// a shift.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
#[rustfmt::skip]
pub enum Key {
    A = 1, B, C, D, E, F,
    Mth, Prg, Cst, Var, Up, Nxt,
    Quote, Sto, Eval, Left, Down, Right,
    Sin, Cos, Tan, Sqrt, Power, Inverse,
    Enter, Negate, Eex, Del, Backspace,
    Alpha, Seven, Eight, Nine, Divide,
    LeftShift, Four, Five, Six, Multiply,
    RightShift, One, Two, Three, Subtract,
    On, Zero, Point, Space, Add,
}

impl Key {
    /// The number on the key, if it is one from 0 to 9.
    pub fn digit(self) -> Option<u8> {
        Some(match self {
            Key::Zero => 0,
            Key::One => 1,
            Key::Two => 2,
            Key::Three => 3,
            Key::Four => 4,
            Key::Five => 5,
            Key::Six => 6,
            Key::Seven => 7,
            Key::Eight => 8,
            Key::Nine => 9,
            _ => return None,
        })
    }
}

impl Key {
    /// The letter that the key has together with ALPHA, as a capital in ASCII. From the
    /// HP 48G Series User's Guide, page 2-3.
    pub fn letter(self) -> Option<u8> {
        match self {
            Key::Negate => Some(b'Y'),
            Key::Eex => Some(b'Z'),
            // From `A` to `Inverse`.
            _ if (self as u8) <= 24 => Some(b'A' - 1 + self as u8),
            _ => None,
        }
    }
}

/// By number, from 1 on.
#[rustfmt::skip]
const KEYS: [Key; 49] = {
    use Key::*;
    [
        A, B, C, D, E, F,
        Mth, Prg, Cst, Var, Up, Nxt,
        Quote, Sto, Eval, Left, Down, Right,
        Sin, Cos, Tan, Sqrt, Power, Inverse,
        Enter, Negate, Eex, Del, Backspace,
        Alpha, Seven, Eight, Nine, Divide,
        LeftShift, Four, Five, Six, Multiply,
        RightShift, One, Two, Three, Subtract,
        On, Zero, Point, Space, Add,
    ]
};

/// Which bit of the system's state says that a key is down. Nothing is known about
/// ON, which has bit 0.
#[rustfmt::skip]
const BITS: [u8; KEYS.len()] = [
    10, 48, 47, 46, 45, 44,
    16, 43, 42, 41, 40, 39,
    5, 38, 37, 36, 35, 34,
    22, 33, 32, 31, 30, 29,
    28, 27, 26, 25, 24,
    23, 21, 20, 19, 18,
    17, 15, 14, 13, 12,
    11, 9, 8, 7, 6,
    0, 4, 3, 2, 1,
];

/// A shift key that was down when another key was pressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shift {
    None,
    Left,
    Alpha,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Press {
    pub key: Key,
    pub shift: Shift,
}

// See `runtime.s`.
unsafe extern "C" {
    safe fn __hp48_key() -> u32;
    safe fn __hp48_held() -> u64;
    safe fn __hp48_cancelled() -> u32;
    safe fn __hp48_sleep();
}

/// The next key that was pressed, if any. ON jumps the queue.
pub fn next() -> Option<Press> {
    if __hp48_cancelled() != 0 {
        return Some(Press {
            key: Key::On,
            shift: Shift::None,
        });
    }
    press(__hp48_key() as u8)
}

/// Waits until a key is pressed. The processor sleeps in the meantime, which saves
/// power. The calculator does not turn itself off, though.
pub fn wait() -> Press {
    loop {
        if let Some(press) = next() {
            return press;
        }
        // Any interrupt ends this, not only one for a key.
        __hp48_sleep();
    }
}

/// Whether a key is down, except for ON: that one always counts as up. It can take
/// 1/16 s until this notices a change.
pub fn is_down(key: Key) -> bool {
    key != Key::On && __hp48_held() >> BITS[key as usize - 1] & 1 == 1
}

/// The number of a key, plus a shift in the two highest bits. A shift key alone has
/// no number.
fn press(code: u8) -> Option<Press> {
    let shift = match code >> 6 {
        0 => Shift::None,
        1 => Shift::Left,
        2 => Shift::Alpha,
        _ => Shift::Right,
    };
    let number = usize::from(code & 0x3F);
    if let Some(key) = number.checked_sub(1).and_then(|index| KEYS.get(index)) {
        return Some(Press { key: *key, shift });
    }
    let key = match shift {
        Shift::None => return None,
        Shift::Left => Key::LeftShift,
        Shift::Alpha => Key::Alpha,
        Shift::Right => Key::RightShift,
    };
    Some(Press {
        key,
        shift: Shift::None,
    })
}

/// Repeats what a key does while it is down, but not if it is only pressed for a
/// short time.
///
/// ```ignore
/// let press = keys::wait();
/// let mut repeat = Repeat::new(press.key, TICKS_PER_SECOND / 30);
/// loop {
///     step(press.key);
///     if !repeat.wait() {
///         break;
///     }
/// }
/// ```
pub struct Repeat {
    key: Key,
    interval: u32,
    /// When the current wait started, and how long it takes.
    start: u32,
    length: u32,
}

impl Repeat {
    /// The delay before the first repetition, like the one of the system.
    const DELAY: u32 = TICKS_PER_SECOND * 3 / 10;

    /// For a key that was just pressed. The interval is in ticks. The system notices
    /// late that a key is up, so with short intervals there are some repetitions
    /// too many.
    pub fn new(key: Key, interval: u32) -> Self {
        Repeat {
            key,
            interval,
            start: ticks(),
            length: Self::DELAY,
        }
    }

    /// Waits for the next repetition. Returns false when the key is up. Longer waits save
    /// power like `time::pause`.
    pub fn wait(&mut self) -> bool {
        while is_down(self.key) {
            let now = ticks();
            let passed = now.wrapping_sub(self.start);
            if passed >= self.length {
                self.start = now;
                self.length = self.interval;
                return true;
            }
            time::rest(self.length - passed);
        }
        false
    }
}
