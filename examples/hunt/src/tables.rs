//! Tables, so that the game needs no division and little multiplication. The compiler
//! computes them, with floating point numbers that the program itself cannot use.

use core::f64::consts::PI;

/// Angles are in 1/1024 of a full turn.
pub const TURN: u32 = 1024;
const QUARTER: usize = TURN as usize / 4;

/// How wide a wall is on the screen that is one cell wide and one cell away.
const FOCUS: f64 = 98.0;
/// The view is that many strips wide, which have 4 pixels each.
pub const STRIPS: usize = 32;

const fn sine(x: f64) -> f64 {
    let mut term = x;
    let mut sum = x;
    let mut n = 1.0;
    while n < 20.0 {
        term *= -x * x / ((2.0 * n) * (2.0 * n + 1.0));
        sum += term;
        n += 1.0;
    }
    sum
}

const fn arc_tangent(x: f64) -> f64 {
    let mut power = x;
    let mut sum = x;
    let mut n = 1.0;
    // Only for the numbers up to 0.65 that are needed here.
    while n < 60.0 {
        power *= -x * x;
        sum += power / (2.0 * n + 1.0);
        n += 1.0;
    }
    sum
}

const fn round(x: f64) -> i32 {
    if x < 0.0 {
        (x - 0.5) as i32
    } else {
        (x + 0.5) as i32
    }
}

/// The sine for the first quarter of a turn, times 256.
static SINE: [u16; QUARTER + 1] = {
    let mut table = [0; QUARTER + 1];
    let mut i = 0;
    while i <= QUARTER {
        table[i] = round(256.0 * sine(i as f64 * 2.0 * PI / TURN as f64)) as u16;
        i += 1;
    }
    table
};

/// How long a ray is between two lines of the grid, times 256, by its angle to them.
static LENGTH: [u16; QUARTER + 1] = {
    let mut table = [u16::MAX; QUARTER + 1];
    let mut i = 1;
    while i <= QUARTER {
        let length = 256.0 / sine(i as f64 * 2.0 * PI / TURN as f64);
        table[i] = if length < 65535.0 {
            round(length) as u16
        } else {
            u16::MAX
        };
        i += 1;
    }
    table
};

/// The angle between the middle of the view and each strip.
pub static STRIP_ANGLE: [i16; STRIPS] = {
    let mut table = [0; STRIPS];
    let mut i = 0;
    while i < STRIPS {
        let angle = arc_tangent((4.0 * i as f64 - 62.0) / FOCUS);
        table[i] = round(angle * TURN as f64 / (2.0 * PI)) as i16;
        i += 1;
    }
    table
};

/// The cosine of these angles, times 256.
pub static STRIP_COSINE: [u16; STRIPS] = {
    let mut table = [0; STRIPS];
    let mut i = 0;
    while i < STRIPS {
        let angle = arc_tangent((4.0 * i as f64 - 62.0) / FOCUS);
        table[i] = round(256.0 * sine(PI / 2.0 - angle)) as u16;
        i += 1;
    }
    table
};

const SCALES: usize = 384;

/// How large a cell is on the screen, times 16, by its distance in 1/16 of a cell.
static SCALE: [u16; SCALES] = {
    let mut table = [0; SCALES];
    let mut i = 0;
    while i < SCALES {
        table[i] = round(FOCUS * 16.0 * 16.0 / (i as f64 + 0.5)) as u16;
        i += 1;
    }
    table
};

/// The position in a table for a quarter of a turn that is there four times, and every
/// second time backwards.
fn quarter(angle: u32) -> usize {
    let angle = angle & (TURN / 2 - 1);
    let index = if angle > TURN / 4 {
        TURN / 2 - angle
    } else {
        angle
    };
    index as usize
}

pub fn sine_256(angle: u32) -> i32 {
    let value = i32::from(SINE[quarter(angle)]);
    if angle & (TURN / 2) == 0 {
        value
    } else {
        -value
    }
}

pub fn cosine_256(angle: u32) -> i32 {
    sine_256(angle.wrapping_add(TURN / 4))
}

/// See `LENGTH`. The angle is the one to the lines.
pub fn length(angle: u32) -> u32 {
    LENGTH[quarter(angle)].into()
}

/// See `SCALE`. The distance is in 1/256 of a cell.
pub fn scale(distance: u32) -> u32 {
    SCALE[(distance >> 4).min(SCALES as u32 - 1) as usize].into()
}
