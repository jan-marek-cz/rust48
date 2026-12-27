//! Forms and dialogs.
//!
//! They draw into a [`Screen`] and show it. A dialog covers the middle of what is there,
//! and does not restore it: draw that again afterwards. [`Form::run`] always does.
//!
//! ```ignore
//! let mut screen = Screen::new();
//! let fields = [
//!     Field::number("Width", "2.5"),
//!     Field::choice("Unit", &["cm", "inch"]),
//! ];
//! let mut form = Form::new("Size", fields);
//! if form.run(&mut screen, |_, _| Ok(())) {
//!     let [width, unit] = &form.fields;
//!     let (width, inches) = (width.value(), unit.index() == 1);
//! }
//! ```

use crate::Real;
use crate::keys::{self, Key, Press, Shift};
use crate::screen::{CHAR_HEIGHT, CHAR_WIDTH, HEIGHT, Screen, Text, WIDTH};
use core::fmt::{self, Display, Write};

/// A line of a form: a label, and something that the user can change.
pub struct Field {
    label: &'static str,
    value: Value,
}

enum Value {
    Number(Input),
    Text(Input),
    Choice {
        names: &'static [&'static str],
        index: usize,
    },
}

/// A number or a text while it is typed.
struct Input {
    negative: bool,
    /// Digits, and up to one point. In a text, anything in ASCII that is visible.
    text: [u8; Input::ROOM],
    length: usize,
}

impl Input {
    /// As much as fits on the display with the cursor.
    const ROOM: usize = 15;
    const DIGITS: usize = 10;

    fn new() -> Input {
        Input {
            negative: false,
            text: [0; Input::ROOM],
            length: 0,
        }
    }

    fn text(&self) -> &[u8] {
        &self.text[..self.length]
    }

    /// For numbers.
    fn add(&mut self, byte: u8) {
        let second_point = byte == b'.' && self.text().contains(&b'.');
        if self.length < Input::DIGITS && !second_point {
            self.add_any(byte);
        }
    }

    fn add_any(&mut self, byte: u8) {
        if self.length < Input::ROOM && matches!(byte, b' '..=b'~') {
            self.text[self.length] = byte;
            self.length += 1;
        }
    }

    fn number(&self) -> Real {
        let (mut digits, mut exponent, mut point) = (0, 0, false);
        for byte in self.text() {
            if *byte == b'.' {
                point = true;
            } else {
                digits = digits * 10 + i64::from(byte - b'0');
                exponent -= i32::from(point);
            }
        }
        if self.negative {
            digits = -digits;
        }
        // It has few digits, so it is not too large.
        Real::new(digits, exponent).unwrap_or(Real::ZERO)
    }

    fn press(&mut self, key: Key) -> bool {
        match key {
            Key::Point => self.add(b'.'),
            Key::Negate => self.negative = !self.negative,
            Key::Backspace if self.length > 0 => self.length -= 1,
            Key::Backspace => self.negative = false,
            Key::Del => (self.negative, self.length) = (false, 0),
            _ => match key.digit() {
                Some(digit) => self.add(b'0' + digit),
                None => return false,
            },
        }
        true
    }

    /// The same for a text, except for letters.
    fn press_text(&mut self, key: Key) -> bool {
        let byte = match key {
            Key::Backspace => {
                self.length = self.length.saturating_sub(1);
                return true;
            }
            Key::Del => {
                self.length = 0;
                return true;
            }
            Key::Point => b'.',
            Key::Space => b' ',
            Key::Add => b'+',
            Key::Subtract => b'-',
            Key::Multiply => b'*',
            Key::Divide => b'/',
            _ => match key.digit() {
                Some(digit) => b'0' + digit,
                None => return false,
            },
        };
        self.add_any(byte);
        true
    }
}

/// Whether keys are letters, like in the calculator's own command line: ALPHA is for one
/// letter, and ALPHA twice for all until it is pressed again. The left shift key makes the
/// next one small. After ALPHA twice, left shift and ALPHA make all of them small, or
/// capitals again. See the HP 48G Series User's Guide, page 2-4.
#[derive(Clone, Copy, PartialEq)]
struct Letters {
    alpha: Alpha,
    /// Whether all are small.
    small: bool,
    /// Whether the next one is different.
    shift: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Alpha {
    Off,
    Once,
    Locked,
}

impl Letters {
    const OFF: Letters = Letters {
        alpha: Alpha::Off,
        small: false,
        shift: false,
    };

    /// Returns the letter, if it is one.
    fn press(&mut self, press: Press) -> Option<u8> {
        match press.key {
            Key::Alpha => {
                *self = match (self.alpha, self.shift) {
                    (Alpha::Off, _) => Letters {
                        alpha: Alpha::Once,
                        ..Letters::OFF
                    },
                    (Alpha::Once, _) => Letters {
                        alpha: Alpha::Locked,
                        ..Letters::OFF
                    },
                    (Alpha::Locked, true) => Letters {
                        small: !self.small,
                        shift: false,
                        ..*self
                    },
                    (Alpha::Locked, false) => Letters::OFF,
                };
                return None;
            }
            Key::LeftShift => {
                self.shift = self.alpha != Alpha::Off && !self.shift;
                return None;
            }
            _ => {}
        }
        let small = self.small != (self.shift || press.shift == Shift::Left);
        // ALPHA can also stay down.
        let alpha = self.alpha != Alpha::Off || press.shift == Shift::Alpha;
        self.shift = false;
        if self.alpha == Alpha::Once {
            self.alpha = Alpha::Off;
        }
        let letter = press.key.letter().filter(|_| alpha)?;
        Some(if small {
            letter.to_ascii_lowercase()
        } else {
            letter
        })
    }

    /// Shows it at the bottom right.
    fn draw(self, screen: &mut Screen) {
        // Like the next letters.
        let text = match (self.alpha, self.small, self.shift) {
            (Alpha::Off, ..) => "",
            (Alpha::Once, _, false) => "A",
            (Alpha::Once, _, true) => "a",
            (Alpha::Locked, false, false) => "ABC",
            (Alpha::Locked, false, true) => "aBC",
            (Alpha::Locked, true, false) => "abc",
            (Alpha::Locked, true, true) => "Abc",
        };
        let width = 3 * CHAR_WIDTH + 1;
        let (x, y) = (WIDTH - width, STATUS + 7);
        screen.fill(x, y - 1, width, CHAR_HEIGHT + 1, false);
        let _ = screen.at(x + 1, y).write_str(text);
        if !text.is_empty() {
            screen.invert(x, y - 1, width, CHAR_HEIGHT + 1);
        }
    }
}

impl Field {
    /// A number with up to 10 digits. The user types it, with +/- for the sign.
    /// Backspace deletes the last character, and DEL all of them. `start` has digits, and
    /// maybe a minus and a point. Anything else in it is ignored.
    pub fn number(label: &'static str, start: &str) -> Field {
        let mut input = Input::new();
        input.negative = start.starts_with('-');
        for byte in start.bytes() {
            if byte.is_ascii_digit() || byte == b'.' {
                input.add(byte);
            }
        }
        Field {
            label,
            value: Value::Number(input),
        }
    }

    /// A text with up to 15 characters. Letters need the ALPHA key, like in the calculator's
    /// own command line: once for one letter, or twice for all until it is pressed again.
    /// The left shift key makes the next letter small. `start` is in it at first. What is
    /// not visible ASCII there is ignored.
    pub fn text(label: &'static str, start: &str) -> Field {
        let mut input = Input::new();
        for byte in start.bytes() {
            input.add_any(byte);
        }
        Field {
            label,
            value: Value::Text(input),
        }
    }

    /// One of several names, at first the first one. The left and right arrows change it.
    /// Panics if there are none.
    pub fn choice(label: &'static str, names: &'static [&'static str]) -> Field {
        assert!(!names.is_empty(), "no names");
        Field {
            label,
            value: Value::Choice { names, index: 0 },
        }
    }

    /// What is in a field for a number. An empty one counts as 0. Panics for another field.
    #[track_caller]
    pub fn value(&self) -> Real {
        match &self.value {
            Value::Number(input) => input.number(),
            _ => panic!("not a number"),
        }
    }

    /// What is in a field for a text. Panics for another field.
    #[track_caller]
    pub fn as_str(&self) -> &str {
        match &self.value {
            // It only has ASCII.
            Value::Text(input) => core::str::from_utf8(input.text()).unwrap_or(""),
            _ => panic!("not a text"),
        }
    }

    /// Which name is selected, from 0 on. Panics for a field that has none.
    #[track_caller]
    pub fn index(&self) -> usize {
        match &self.value {
            Value::Choice { index, .. } => *index,
            _ => panic!("not a choice"),
        }
    }

    /// Returns whether the key is one for this field.
    fn press(&mut self, key: Key) -> bool {
        match &mut self.value {
            Value::Number(input) => input.press(key),
            Value::Text(input) => input.press_text(key),
            Value::Choice { names, index } => {
                let last = names.len() - 1;
                *index = match key {
                    Key::Left if *index == 0 => last,
                    Key::Left => *index - 1,
                    Key::Right if *index == last => 0,
                    Key::Right => *index + 1,
                    _ => return false,
                };
                true
            }
        }
    }

    /// `y` is the first row of the text.
    fn draw(&self, screen: &mut Screen, y: i32, selected: bool) {
        const X: i32 = 60;
        let width = WIDTH - X;
        screen.fill(0, y - 2, X, FIELD_HEIGHT - 1, false);
        let _ = screen.at(2, y).write_str(self.label);
        // What is too long ends at the box.
        screen.fill(X, y - 2, width, FIELD_HEIGHT - 1, true);
        screen.fill(X + 1, y - 1, width - 2, FIELD_HEIGHT - 3, false);
        let mut text = screen.at(X + 3, y);
        match &self.value {
            Value::Number(input) | Value::Text(input) => {
                if input.negative {
                    let _ = text.write_char('-');
                }
                for byte in input.text() {
                    let _ = text.write_char(char::from(*byte));
                }
                if selected {
                    let _ = text.write_char('_');
                }
            }
            Value::Choice { names, index } => {
                let _ = write!(text, "< {} >", names[*index]);
            }
        }
        if selected {
            screen.invert(X + 1, y - 1, width - 2, FIELD_HEIGHT - 3);
        }
    }
}

/// How many rows a title has.
const TITLE: i32 = CHAR_HEIGHT + 1;
const FIELD_HEIGHT: i32 = 10;
const FIRST_FIELD: i32 = 11;
/// How many fields fit on the display.
const FIELDS: usize = 4;
const STATUS: i32 = 51;

/// Several fields under a title. If they do not fit on the display, they scroll.
pub struct Form<const N: usize> {
    pub fields: [Field; N],
    title: &'static str,
    selected: usize,
}

impl<const N: usize> Form<N> {
    pub fn new(title: &'static str, fields: [Field; N]) -> Self {
        Form {
            fields,
            title,
            selected: 0,
        }
    }

    /// Lets the user change the fields. Returns true after ENTER, and false after ON. To
    /// continue after that, run it again.
    ///
    /// `status` writes the line below the fields, at the start and after every change.
    pub fn run<F>(&mut self, screen: &mut Screen, mut status: F) -> bool
    where
        F: FnMut(&[Field; N], &mut Text) -> fmt::Result,
    {
        let title = self.title;
        // The first field on the display, or none if nothing is there yet.
        let mut first = None;
        let mut changed = true;
        let mut letters = Letters::OFF;
        loop {
            let selected = self.selected;
            let top = first
                .unwrap_or(0)
                .clamp((selected + 1).saturating_sub(FIELDS), selected);
            if first.is_none() {
                draw_empty(screen, title);
            }
            if first != Some(top) {
                draw_fields(screen, &self.fields, top, None, selected);
                first = Some(top);
            }
            if changed {
                screen.fill(0, STATUS, WIDTH, CHAR_HEIGHT, false);
                let _ = status(&self.fields, &mut screen.at(2, STATUS));
                screen.show();
            }
            changed = false;

            let press = keys::wait();
            let key = press.key;
            if let Some(Field {
                value: Value::Text(input),
                ..
            }) = self.fields.get_mut(selected)
            {
                let before = letters;
                let letter = letters.press(press);
                if letters != before {
                    letters.draw(screen);
                    screen.show();
                }
                if let Some(letter) = letter {
                    input.add_any(letter);
                    changed = true;
                    draw_fields(screen, &self.fields, top, Some([selected; 2]), selected);
                    continue;
                }
            }
            match key {
                Key::Enter => return true,
                Key::On => return false,
                Key::Up => self.selected = selected.saturating_sub(1),
                Key::Down if selected + 1 < N => self.selected += 1,
                _ => {
                    let field = self.fields.get_mut(selected);
                    changed = field.is_some_and(|field| field.press(key));
                }
            }
            if changed || self.selected != selected {
                draw_fields(
                    screen,
                    &self.fields,
                    top,
                    Some([selected, self.selected]),
                    self.selected,
                );
            }
        }
    }
}

/// Draws what does not change.
fn draw_empty(screen: &mut Screen, title: &str) {
    screen.clear();
    let _ = screen.at(2, 1).write_str(title);
    screen.invert(0, 0, WIDTH, TITLE);
    let _ = screen.at(2, STATUS + 7).write_str("ENTER: OK   ON: cancel");
}

/// Draws the visible fields, or only two of them.
fn draw_fields(
    screen: &mut Screen,
    fields: &[Field],
    top: usize,
    only: Option<[usize; 2]>,
    selected: usize,
) {
    for (i, field) in fields.iter().enumerate().skip(top).take(FIELDS) {
        if only.is_none_or(|only| only.contains(&i)) {
            let y = FIRST_FIELD + FIELD_HEIGHT * (i - top) as i32;
            field.draw(screen, y, i == selected);
        }
    }
    if fields.len() > FIELDS {
        draw_position(screen, fields.len(), selected);
    }
    screen.show();
}

/// Which line is selected, at the right of the title.
fn draw_position(screen: &mut Screen, count: usize, selected: usize) {
    let x = WIDTH - 5 * CHAR_WIDTH - 2;
    screen.fill(x, 0, WIDTH - x, TITLE, false);
    let _ = write!(screen.at(x, 1), "{:2}/{count}", selected + 1);
    screen.invert(x, 0, WIDTH - x, TITLE);
}

/// Shows a text until ENTER or ON is pressed. It can have several lines, and can be
/// `format_args!`. What is too long for the display is cut off.
pub fn message(screen: &mut Screen, title: &str, text: impl Display) {
    window(screen, title, &text, &["OK"], 0);
}

/// Asks a question. The arrows select yes or no, and ENTER answers. ON means no.
pub fn ask(screen: &mut Screen, title: &str, question: impl Display) -> bool {
    window(screen, title, &question, &["Yes", "No"], 0) == Some(0)
}

/// Returns which button was selected with ENTER, or `None` after ON.
fn window(
    screen: &mut Screen,
    title: &str,
    text: &dyn Display,
    buttons: &[&str],
    mut selected: usize,
) -> Option<usize> {
    let mut size = Size::default();
    let _ = write!(size, "{text}");
    // Every button has a margin of 4 pixels.
    let letters: usize = buttons.iter().map(|name| name.len() + 2).sum();
    let columns = size.width.max(title.len() as i32).max(letters as i32);
    let (x, y, width) = frame(screen, title, columns, size.lines * CHAR_HEIGHT + 12);
    let _ = write!(screen.at(x + 4, y), "{text}");
    let row = y + size.lines * CHAR_HEIGHT + 3;
    loop {
        let mut left = x + (width - CHAR_WIDTH * letters as i32) / 2;
        for (i, name) in buttons.iter().enumerate() {
            let wide = CHAR_WIDTH * (name.len() as i32 + 2);
            screen.fill(left, row - 1, wide, CHAR_HEIGHT + 1, false);
            let _ = screen.at(left + CHAR_WIDTH, row).write_str(name);
            if i == selected {
                screen.invert(left + 1, row - 1, wide - 2, CHAR_HEIGHT + 1);
            }
            left += wide;
        }
        screen.show();
        match keys::wait().key {
            Key::Enter => return Some(selected),
            Key::On => return None,
            Key::Left => selected = selected.saturating_sub(1),
            Key::Right => selected = (selected + 1).min(buttons.len() - 1),
            _ => {}
        }
    }
}

/// How many items of a list are visible.
const ITEMS: usize = 7;

/// Lets the user select one of several items with the up and down arrows and ENTER.
/// Returns its number, or `None` after ON, or if there are no items. `start` is
/// selected at first.
pub fn choose(screen: &mut Screen, title: &str, items: &[&str], start: usize) -> Option<usize> {
    let last = items.len().checked_sub(1)?;
    let visible = items.len().min(ITEMS);
    let longest = items.iter().map(|item| item.len()).max()?;
    // With room for the position.
    let columns = longest.max(title.len() + 7) as i32;
    let (x, y, width) = frame(screen, title, columns, visible as i32 * CHAR_HEIGHT + 1);
    let mut selected = start.min(last);
    let mut top = 0;
    loop {
        top = top.clamp((selected + 1).saturating_sub(visible), selected);
        if items.len() > visible {
            let (x, y) = (x + width - 5 * CHAR_WIDTH - 2, y - TITLE - 1);
            screen.fill(x, y - 1, 5 * CHAR_WIDTH, TITLE, false);
            let _ = write!(screen.at(x, y), "{:2}/{}", selected + 1, items.len());
            screen.invert(x, y - 1, 5 * CHAR_WIDTH, TITLE);
        }
        for (row, item) in items[top..].iter().take(visible).enumerate() {
            let y = y + CHAR_HEIGHT * row as i32;
            screen.fill(x + 1, y - 1, width - 2, CHAR_HEIGHT, false);
            let _ = screen.at(x + 4, y).write_str(item);
        }
        let row = y + CHAR_HEIGHT * (selected - top) as i32;
        screen.fill(
            x + 1,
            y + CHAR_HEIGHT * visible as i32 - 1,
            width - 2,
            1,
            false,
        );
        screen.invert(x + 2, row - 1, width - 4, CHAR_HEIGHT + 1);
        screen.show();
        match keys::wait().key {
            Key::Enter => return Some(selected),
            Key::On => return None,
            Key::Up => selected = selected.saturating_sub(1),
            Key::Down => selected = (selected + 1).min(last),
            _ => {}
        }
    }
}

/// Draws an empty window in the middle, with a title. Returns its left edge, the first row
/// for text, and its width. `height` is without the title.
fn frame(screen: &mut Screen, title: &str, columns: i32, height: i32) -> (i32, i32, i32) {
    let width = (columns * CHAR_WIDTH + 7).min(WIDTH);
    let height = (height + TITLE + 3).min(HEIGHT);
    let (x, y) = ((WIDTH - width) / 2, (HEIGHT - height) / 2);
    screen.fill(x, y, width, height, true);
    screen.fill(x + 1, y + TITLE, width - 2, height - TITLE - 1, false);
    screen.fill(x + 2, y, width - 4, TITLE, false);
    let _ = screen.at(x + 4, y + 1).write_str(title);
    screen.invert(x + 2, y, width - 4, TITLE);
    (x, y + TITLE + 2, width)
}

/// Measures a text.
struct Size {
    lines: i32,
    /// Of the longest line.
    width: i32,
    column: i32,
}

impl Default for Size {
    fn default() -> Self {
        Size {
            lines: 1,
            width: 0,
            column: 0,
        }
    }
}

impl Write for Size {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        for c in text.chars() {
            if c == '\n' {
                self.lines += 1;
                self.column = 0;
            } else {
                self.column += 1;
                self.width = self.width.max(self.column);
            }
        }
        Ok(())
    }
}
