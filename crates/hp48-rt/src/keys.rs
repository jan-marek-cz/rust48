//! The keyboard.
//!
//! The system stays responsible for it: it debounces keys and remembers up to 15 of
//! them. When the program ends, the ones that it did not take are forgotten. The
//! system is slow at this, so while a key is down, programs run at a fraction of
//! their speed.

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

/// Waits until a key is pressed. This does not save power.
pub fn wait() -> Press {
    loop {
        if let Some(press) = next() {
            return press;
        }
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
