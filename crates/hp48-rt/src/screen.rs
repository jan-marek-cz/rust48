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
    fn __hp48_show(pixels: *const u8, skip: u32, count: u32) -> u32;
    fn __hp48_clear(pixels: *mut u8);
    fn __hp48_fill(at: *mut u8, rows: u32, first: u32, last: u32, how: u32);
    fn __hp48_picture(stretch: *mut Stretch);
    fn __hp48_bars(at: *mut u8, bars: *const Bar, count: u32);
    fn __hp48_draw(at: *mut u8, rows: *const u8, count: u32, shift: u32);
    fn __hp48_text(at: *mut u8, shift: u32, font: *const u16, text: *const u8, count: u32) -> u32;
}

/// The height of the area that [`Screen::bars`] draws.
pub const BARS_HEIGHT: i32 = 56;

/// A vertical bar for [`Screen::bars`].
#[derive(Clone, Copy)]
#[repr(C)]
pub struct Bar {
    /// Rows above it, and as many below. Together with `pairs`, this always makes
    /// `BARS_HEIGHT` rows.
    space: u8,
    /// Half the number of rows between the first and the last one.
    pairs: u8,
    pixels: u8,
    unused: u8,
}

impl Bar {
    /// `half` is half its height, from 1 to `BARS_HEIGHT / 2`. Its rows have the pixels
    /// in `pattern`, one after the other. Only the lowest four bits of these count, and
    /// the lowest is the leftmost pixel. The first and the last row are dark.
    pub fn new(half: u32, pattern: [u8; 2]) -> Self {
        const MAX: u32 = BARS_HEIGHT as u32 / 2;
        let half = half.clamp(1, MAX) as u8;
        let space = MAX as u8 - half;
        // So that the patterns of all bars fit together.
        let [first, second] = if space & 1 == 1 {
            pattern
        } else {
            [pattern[1], pattern[0]]
        };
        Bar {
            space,
            pairs: half - 1,
            pixels: first & 0xF | second << 4,
            unused: 0,
        }
    }
}

/// A picture with 16 x 16 pixels for [`Screen::picture`], which are dark, light, or
/// transparent.
pub struct Picture {
    /// Two bits for every pixel. The highest is whether the leftmost one is not
    /// transparent, and the next one is whether it is dark.
    rows: [u32; 16],
}

impl Picture {
    /// Makes a picture from text: `#` is dark, `.` is light, and the rest is transparent.
    pub const fn new(text: [&[u8; 16]; 16]) -> Self {
        let mut rows = [0; 16];
        let mut i = 0;
        while i < 256 {
            let bits = match text[i / 16][i % 16] {
                b'#' => 3,
                b'.' => 2,
                _ => 0,
            };
            rows[i / 16] |= bits << (30 - 2 * (i % 16));
            i += 1;
        }
        Picture { rows }
    }

    /// The same with a light border, where there is room. Then it stands out from what is
    /// behind it.
    pub const fn with_border(self) -> Self {
        const COVERS: u32 = 0xAAAA_AAAA;
        let mut rows = self.rows;
        let mut i = 0;
        while i < 16 {
            let covers = self.rows[i] & COVERS;
            rows[i] |= covers << 2 | covers >> 2;
            if i > 0 {
                rows[i] |= self.rows[i - 1] & COVERS;
            }
            if i < 15 {
                rows[i] |= self.rows[i + 1] & COVERS;
            }
            i += 1;
        }
        Picture { rows }
    }
}

/// How to draw a `Picture`, for the assembly code.
#[repr(C)]
struct Stretch {
    at: *mut u8,
    rows: *const [u32; 16],
    size: u32,
    /// How many columns of pixels are to the left of `at`.
    skip_x: u32,
    /// The column of pixels where it starts otherwise.
    first: u32,
    strips: u32,
    /// How many rows of pixels are above `at`.
    skip_y: u32,
    /// How many there are from `at` on.
    lines: u32,
    left: u32,
    drawn: u32,
    columns: [u64; 16],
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
        // SAFETY: it writes as many bytes as there are.
        unsafe { __hp48_clear(self.pixels.as_mut_ptr()) }
    }

    /// Copies the picture to the display.
    pub fn show(&self) {
        // SAFETY: these are all rows.
        unsafe { self.copy(0, 2 * SIZE as u32) }
    }

    /// Copies only some rows of the picture, from `y` on. The fewer, the faster.
    pub fn show_rows(&self, y: i32, height: i32) {
        let bottom = (y + height).min(HEIGHT);
        let y = y.max(0);
        if y < bottom {
            let count = index(0, bottom - y) as u32;
            // SAFETY: these rows are there.
            unsafe { self.copy((index(0, y) as u32) << 1, count << 1) }
        }
    }

    /// Copies `count` nibbles after the first `skip` ones.
    ///
    /// # Safety
    ///
    /// The picture must have as many.
    unsafe fn copy(&self, skip: u32, count: u32) {
        // SAFETY: see above.
        let done = unsafe { __hp48_show(self.pixels.as_ptr(), skip, count) };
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
        self.change(x, y, width, height, dark.into());
    }

    /// Swaps dark and light in a rectangle.
    pub fn invert(&mut self, x: i32, y: i32, width: i32, height: i32) {
        self.change(x, y, width, height, 2);
    }

    /// Makes a rectangle light, dark, or the opposite, if `how` is 0, 1 or 2.
    fn change(&mut self, x: i32, y: i32, width: i32, height: i32, how: u32) {
        let right = (x + width).min(WIDTH);
        let bottom = (y + height).min(HEIGHT);
        let (x, y) = (x.max(0), y.max(0));
        if x >= right || y >= bottom {
            return;
        }
        let rows = (bottom - y) as u32;
        let first_row = index(0, y);
        let (mut x, right) = (x as u32, right as u32);
        // Up to 8 bytes at a time. The last ones have to end with the row.
        while x < right {
            let byte = (x >> 3).min(STRIDE as u32 - 8);
            let start = byte << 3;
            let end = right.min(start.wrapping_add(64));
            let first = x.wrapping_sub(start);
            let last = end.wrapping_sub(start).wrapping_sub(1);
            // SAFETY: the 8 bytes from there on are in the row, and so are the bits. All
            // rows are in the picture.
            unsafe {
                let at = self.pixels.as_mut_ptr().add(first_row).add(byte as usize);
                __hp48_fill(at, rows, first, last, how);
            }
            x = end;
        }
    }

    /// Fills the first `BARS_HEIGHT` rows with up to 32 bars, which are 4 pixels wide and
    /// have their middle in the middle of these rows. What is above and below them
    /// becomes light. This is much faster than a rectangle for each.
    pub fn bars(&mut self, bars: &[Bar]) {
        let count = bars.len().min(32) as u32;
        if count > 0 {
            // SAFETY: 32 bars are 16 bytes wide, and each has `BARS_HEIGHT` rows.
            unsafe { __hp48_bars(self.pixels.as_mut_ptr(), bars.as_ptr(), count) }
        }
    }

    /// Draws a picture that is stretched to `size` x `size` pixels, up to 512, into the
    /// area for [`Screen::bars`]. Every bit in `strips` is for 4 columns of pixels there,
    /// the lowest for the leftmost ones. Where it is 0, something hides the picture.
    /// Returns whether something of it may be visible.
    pub fn picture(&mut self, picture: &Picture, x: i32, y: i32, size: u32, strips: u32) -> bool {
        const AREA: i32 = 128;
        const NONE: i32 = -512;
        let size = size.min(512);
        // Not so far away that the sums below overflow.
        let (x, y) = (x.max(NONE), y.max(NONE));
        if x >= AREA || y >= BARS_HEIGHT {
            return false;
        }
        let end = x + size as i32;
        if end <= 0 || y + size as i32 <= 0 {
            return false;
        }
        let first = x.max(0);
        let top = y.max(0);
        let mut any = false;
        // 8 bytes at a time. Usually, that is enough. The 8 bytes must be in the row.
        let mut start = (first & !7).min(72);
        loop {
            // SAFETY: the rows from `top` on are there, and 8 bytes from `start` on.
            let at = unsafe { self.pixels.as_mut_ptr().add(index(start, top)) };
            let mut stretch = Stretch {
                at,
                rows: &picture.rows,
                size,
                skip_x: (start - x).max(0) as u32,
                first: (x - start).max(0) as u32,
                strips: strips >> (start >> 2),
                skip_y: (top - y) as u32,
                lines: (BARS_HEIGHT - top) as u32,
                left: 16,
                drawn: 0,
                columns: [0; 16],
            };
            // SAFETY: `lines` keeps it in the picture, and `strips` ends where its rows do.
            unsafe { __hp48_picture(&mut stretch) }
            any |= stretch.drawn != 0;
            start += 64;
            if start >= end.min(AREA) {
                return any;
            }
            start = start.min(72);
        }
    }

    /// Draws a picture that is 8 pixels wide, and has a byte for every row. The
    /// lowest bit is the leftmost pixel. Pixels that are 0 stay as they are.
    pub fn draw(&mut self, x: i32, y: i32, rows: &[u8]) {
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
                __hp48_draw(at, rows.as_ptr().add(skip), count, x as u32 & 7);
            }
            return;
        }
        for (row, bits) in rows.iter().enumerate() {
            for i in 0..8 {
                if bits >> i & 1 == 1 {
                    self.set(x + i, y + row as i32, true);
                }
            }
        }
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

    /// Draws characters next to each other, including their background. Returns how many
    /// it drew: it stops before one that is not in ASCII, or not completely inside.
    #[inline(never)]
    fn text(&mut self, x: i32, y: i32, text: &[u8]) -> usize {
        if x < 0 || x > WIDTH - CHAR_WIDTH || y < 0 || y > HEIGHT - CHAR_HEIGHT {
            return 0;
        }
        // CHAR_WIDTH is 4.
        let room = (WIDTH as u32).wrapping_sub(x as u32) >> 2;
        let count = room.min(text.len() as u32);
        if count == 0 {
            return 0;
        }
        // SAFETY: there are as many characters, and all their pixels are inside. The font
        // has one for each from #20 to #7F.
        unsafe {
            let at = self.pixels.as_mut_ptr().add(index(x, y));
            __hp48_text(at, x as u32 & 7, GLYPHS.as_ptr(), text.as_ptr(), count) as usize
        }
    }

    /// Draws one character anywhere, from #20 to #7F.
    #[inline(never)]
    fn character(&mut self, x: i32, y: i32, c: u8) {
        if x <= -CHAR_WIDTH || x >= WIDTH || self.text(x, y, &[c]) == 1 {
            return;
        }
        let mut bits = GLYPHS[usize::from(c - b' ')];
        for y in y..y + CHAR_HEIGHT {
            for column in 0..CHAR_WIDTH - 1 {
                self.set(x + column, y, bits & 1 == 1);
                bits >>= 1;
            }
            self.set(x + CHAR_WIDTH - 1, y, false);
        }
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

/// In bytes, for a pixel inside, or just below.
fn index(x: i32, y: i32) -> usize {
    // Multiplication is slow.
    let row = y as usize;
    (row << 4).wrapping_add(row).wrapping_add(x as usize >> 3)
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
        let mut left = text.as_bytes();
        while let [c, after @ ..] = left {
            // Most of the text, and much faster than one after the other.
            let done = self.screen.text(self.x, self.y, left);
            if done > 0 {
                self.x += (done as i32) << 2;
                left = &left[done..];
                continue;
            }
            left = after;
            if *c == b'\n' {
                self.x = self.left;
                self.y += CHAR_HEIGHT;
            } else if c & 0xC0 != 0x80 {
                // All other bytes of a character that is not in ASCII are skipped. The
                // font has a box for it in the last place.
                let c = if (b' '..0x7F).contains(c) { *c } else { 0x7F };
                self.screen.character(self.x, self.y, c);
                self.x += CHAR_WIDTH;
            }
        }
        Ok(())
    }
}

/// The font as `__hp48_text` needs it.
static GLYPHS: [u16; FONT.len()] = {
    let mut glyphs = [0; FONT.len()];
    let mut i = 0;
    while i < 15 * FONT.len() {
        let (glyph, bit) = (i / 15, i % 15);
        // Both start with the first row and the leftmost pixel.
        glyphs[glyph] |= (FONT[glyph] >> (14 - bit) & 1) << bit;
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
