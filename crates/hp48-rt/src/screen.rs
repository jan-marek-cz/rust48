//! The display, without the menu.
//!
//! Programs draw into a [`Screen`] of their own, and [`Screen::show`] copies it to
//! the display. If a program uses that, the display is cleared when it starts, and
//! the system draws its own things again when it ends.

use core::fmt;

pub const WIDTH: i32 = 131;
pub const HEIGHT: i32 = 64;
/// Bytes per row. The last five bits are not visible.
const STRIDE: usize = 17;
const SIZE: usize = STRIDE * HEIGHT as usize;

/// Characters are 3 x 5 pixels, plus one pixel of space.
pub const CHAR_WIDTH: i32 = 4;
pub const CHAR_HEIGHT: i32 = 6;

// See `runtime.s`.
unsafe extern "C" {
    fn __hp48_show(pixels: *const u8) -> u32;
    fn __hp48_blend(at: *mut u8, rows: *const u8, count: u32, mask: u32, shift: u32);
}

/// A picture that fills the display. (0, 0) is the pixel at the top left. What is
/// outside is not drawn.
#[derive(Clone)]
pub struct Screen {
    /// The lowest bit is the leftmost pixel.
    pixels: [u8; SIZE],
}

impl Screen {
    pub const fn new() -> Self {
        Screen { pixels: [0; SIZE] }
    }

    pub fn clear(&mut self) {
        self.pixels.fill(0);
    }

    /// Copies the picture to the display.
    pub fn show(&self) {
        // SAFETY: it reads as many bytes as there are.
        let done = unsafe { __hp48_show(self.pixels.as_ptr()) };
        assert!(done != 0, "the display has not the expected size");
    }

    pub fn is_set(&self, x: i32, y: i32) -> bool {
        inside(x, y) && self.pixels[index(x, y)] & 1 << (x as u32 & 7) != 0
    }

    /// Makes a pixel dark or light.
    pub fn set(&mut self, x: i32, y: i32, dark: bool) {
        if inside(x, y) {
            let bit = 1 << (x as u32 & 7);
            let byte = &mut self.pixels[index(x, y)];
            *byte = if dark { *byte | bit } else { *byte & !bit };
        }
    }

    /// Makes a rectangle dark or light.
    pub fn fill(&mut self, x: i32, y: i32, width: i32, height: i32, dark: bool) {
        self.change(x, y, width, height, 0xFF, if dark { 0xFF } else { 0 });
    }

    /// Swaps dark and light in a rectangle.
    pub fn invert(&mut self, x: i32, y: i32, width: i32, height: i32) {
        self.change(x, y, width, height, 0, 0xFF);
    }

    /// First clears the bits in `clear`, then flips the ones in `flip`.
    fn change(&mut self, x: i32, y: i32, width: i32, height: i32, clear: u8, flip: u8) {
        let right = (x + width).min(WIDTH);
        let bottom = (y + height).min(HEIGHT);
        let (x, y) = (x.max(0), y.max(0));
        if x >= right || y >= bottom {
            return;
        }
        let first = index(x, y);
        let last = index(right - 1, y);
        let start = 0xFF << (x as u32 & 7);
        let end = 0xFF >> (7 - ((right - 1) as u32 & 7));
        let mut left = bottom - y;
        let mut row = 0;
        // Iterators would be calls here, and much slower.
        while left > 0 {
            let mut at = row + first;
            let mut mask: u8 = start;
            while at < row + last {
                let byte = &mut self.pixels[at];
                *byte = *byte & !(mask & clear) ^ (mask & flip);
                mask = 0xFF;
                at += 1;
            }
            mask &= end;
            let byte = &mut self.pixels[at];
            *byte = *byte & !(mask & clear) ^ (mask & flip);
            row += STRIDE;
            left -= 1;
        }
    }

    /// Replaces a part of the picture that is up to 8 pixels wide. In every byte of
    /// `rows` the lowest bit is the leftmost pixel. Only the pixels in `mask`
    /// change, or if that is 0, the ones that are set in `rows`.
    fn blend(&mut self, x: i32, y: i32, mask: u8, rows: &[u8]) {
        if x >= 0 && x <= WIDTH - 8 {
            let skip = if y < 0 { y.unsigned_abs() as usize } else { 0 };
            let y = y.max(0);
            if skip >= rows.len() || y >= HEIGHT {
                return;
            }
            let count = (rows.len() - skip).min((HEIGHT - y) as usize) as u32;
            // SAFETY: it reads `count` rows from `skip` on, which are there. All pixels
            // are inside, and so is the byte to the right of the first one.
            unsafe {
                let at = self.pixels.as_mut_ptr().add(index(x, y));
                let rows = rows.as_ptr().add(skip);
                __hp48_blend(at, rows, count, mask.into(), x as u32 & 7);
            }
            return;
        }
        let mut row = 0;
        while row < rows.len() {
            let bits = rows[row];
            let mask = if mask == 0 { bits } else { mask };
            let mut i = 0;
            while i < 8 {
                if mask >> i & 1 == 1 {
                    self.set(x + i, y + row as i32, bits >> i & 1 == 1);
                }
                i += 1;
            }
            row += 1;
        }
    }

    /// Draws a picture that is 8 pixels wide, and has a byte for every row. The
    /// lowest bit is the leftmost pixel. Pixels that are 0 stay as they are.
    pub fn draw(&mut self, x: i32, y: i32, rows: &[u8]) {
        self.blend(x, y, 0, rows);
    }

    /// Where to write text, for `write!`. (x, y) is the top left of the first
    /// character. A new line starts below that.
    pub fn at(&mut self, x: i32, y: i32) -> Text<'_> {
        Text {
            screen: self,
            left: x,
            x,
            y,
        }
    }

    /// Draws a character, including its background.
    fn character(&mut self, x: i32, y: i32, c: char) {
        let index = (c as usize).wrapping_sub(' ' as usize);
        // The last one is for characters that are not in ASCII.
        self.blend(x, y, 0xF, &GLYPHS[index.min(FONT.len() - 1)]);
    }
}

impl Default for Screen {
    fn default() -> Self {
        Screen::new()
    }
}

fn inside(x: i32, y: i32) -> bool {
    x >= 0 && x < WIDTH && y >= 0 && y < HEIGHT
}

fn index(x: i32, y: i32) -> usize {
    y as usize * STRIDE + x as usize / 8
}

/// Writes text into a [`Screen`]. See [`Screen::at`].
pub struct Text<'a> {
    screen: &'a mut Screen,
    left: i32,
    x: i32,
    y: i32,
}

impl fmt::Write for Text<'_> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        for c in text.chars() {
            if c == '\n' {
                self.x = self.left;
                self.y += CHAR_HEIGHT;
            } else {
                self.screen.character(self.x, self.y, c);
                self.x += CHAR_WIDTH;
            }
        }
        Ok(())
    }
}

/// The font as `blend` needs it.
static GLYPHS: [[u8; CHAR_HEIGHT as usize]; FONT.len()] = {
    let mut glyphs = [[0; CHAR_HEIGHT as usize]; FONT.len()];
    let mut i = 0;
    while i < 15 * FONT.len() {
        let (glyph, row, column) = (i / 15, i / 3 % 5, i % 3);
        if FONT[glyph] >> (14 - i % 15) & 1 == 1 {
            glyphs[glyph][row] |= 1 << column;
        }
        i += 1;
    }
    glyphs
};

/// ASCII from the space on. Every octal digit is a row of three pixels.
#[rustfmt::skip]
const FONT: [u16; 96] = [
    // space ! " # $ % & '
    0o00000, 0o22202, 0o55000, 0o57575, 0o36736, 0o51245, 0o25253, 0o22000,
    // ( ) * + , - . /
    0o12221, 0o42224, 0o05250, 0o02720, 0o00024, 0o00700, 0o00002, 0o11244,
    // 0 to 7
    0o75557, 0o26227, 0o71747, 0o71717, 0o55711, 0o74717, 0o74757, 0o71122,
    // 8 9 : ; < = > ?
    0o75757, 0o75717, 0o02020, 0o02024, 0o12421, 0o07070, 0o42124, 0o71202,
    // @ A to G
    0o71557, 0o25755, 0o65656, 0o34443, 0o65556, 0o74647, 0o74644, 0o34553,
    // H to O
    0o55755, 0o72227, 0o11152, 0o55655, 0o44447, 0o57755, 0o65555, 0o25552,
    // P to W
    0o65644, 0o25563, 0o65655, 0o34216, 0o72222, 0o55557, 0o55552, 0o55775,
    // X Y Z [ \ ] ^ _
    0o55255, 0o55222, 0o71247, 0o64446, 0o44211, 0o31113, 0o25000, 0o00007,
    // ` a to g
    0o42000, 0o03553, 0o46556, 0o03443, 0o13553, 0o02743, 0o12722, 0o03536,
    // h to o
    0o46555, 0o20627, 0o10152, 0o45655, 0o62227, 0o05775, 0o06555, 0o02552,
    // p to w
    0o06564, 0o03531, 0o05644, 0o03216, 0o27221, 0o05553, 0o05552, 0o05577,
    // x y z { | } ~ and what is not in ASCII
    0o05225, 0o05536, 0o07247, 0o32623, 0o22222, 0o62326, 0o00360, 0o75557,
];
