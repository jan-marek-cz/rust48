//! Snake. The arrow keys steer, ENTER pauses, and ON ends the program.
//!
//! The best score is on the calculator's stack at the end.
#![no_std]
#![no_main]

use core::fmt::Write;
use hp48_rt::keys::{self, Key};
use hp48_rt::println;
use hp48_rt::screen::{CHAR_HEIGHT, HEIGHT, Screen, WIDTH};
use hp48_rt::time::{TICKS_PER_SECOND, pause, ticks};

/// The field, in cells of 4 x 4 pixels. The last row and column of a cell only have
/// pixels if the snake goes on there.
const CELL: i32 = 4;
const COLUMNS: i32 = 32;
const ROWS: i32 = 14;
const CELLS: usize = (COLUMNS * ROWS) as usize;
/// The pixel at the top left of the field, inside the frame.
const LEFT: i32 = 1;
const TOP: i32 = CHAR_HEIGHT + 1;

/// Between two steps, at the start and at the end.
const SLOW: u32 = TICKS_PER_SECOND / 6;
const FAST: u32 = TICKS_PER_SECOND / 16;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Cell {
    x: i8,
    y: i8,
}

impl Cell {
    /// The next cell in a direction, which can be outside.
    fn step(self, (dx, dy): Direction) -> Cell {
        Cell {
            x: self.x + dx,
            y: self.y + dy,
        }
    }

    fn is_inside(self) -> bool {
        (0..COLUMNS).contains(&self.x.into()) && (0..ROWS).contains(&self.y.into())
    }

    /// The pixel at the top left.
    fn pixel(self) -> (i32, i32) {
        (
            LEFT + CELL * i32::from(self.x),
            TOP + CELL * i32::from(self.y),
        )
    }
}

type Direction = (i8, i8);

/// The cells of the snake, in a ring.
struct Snake {
    cells: [Cell; CELLS],
    tail: usize,
    length: usize,
}

impl Snake {
    fn cell(&self, index: usize) -> Cell {
        self.cells[wrap(self.tail + index)]
    }

    fn push(&mut self, head: Cell) {
        self.cells[wrap(self.tail + self.length)] = head;
        self.length += 1;
    }

    /// Removes the end, and returns it with the direction to the cell after it.
    fn pop(&mut self) -> (Cell, Direction) {
        let (end, next) = (self.cell(0), self.cell(1));
        self.tail = wrap(self.tail + 1);
        self.length -= 1;
        (end, (next.x - end.x, next.y - end.y))
    }
}

fn wrap(index: usize) -> usize {
    if index < CELLS { index } else { index - CELLS }
}

/// Xorshift, which needs no multiplication.
struct Random(u32);

impl Random {
    fn cell(&mut self) -> Cell {
        loop {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 17;
            self.0 ^= self.0 << 5;
            // Both are at most a power of two.
            let (x, y) = (self.0 >> 8 & 31, self.0 >> 16 & 15);
            let cell = Cell {
                x: x as i8,
                y: y as i8,
            };
            if cell.is_inside() {
                return cell;
            }
        }
    }
}

struct Game {
    screen: Screen,
    snake: Snake,
    random: Random,
    best: usize,
}

impl Game {
    /// Draws or removes a part of the snake, and its connection to the next one.
    fn part(&mut self, cell: Cell, (dx, dy): Direction, dark: bool) {
        let (x, y) = cell.pixel();
        let left = x + i32::from(dx.min(0));
        let top = y + i32::from(dy.min(0));
        let width = CELL - 1 + i32::from(dx.abs());
        let height = CELL - 1 + i32::from(dy.abs());
        self.screen.fill(left, top, width, height, dark);
        self.screen.show_rows(top, height);
    }

    /// The picture also says where the snake is: only its cells have a dark center.
    fn is_snake(&self, cell: Cell) -> bool {
        let (x, y) = cell.pixel();
        self.screen.is_set(x + 1, y + 1)
    }

    /// Puts food into a free cell.
    fn food(&mut self) -> Cell {
        loop {
            let cell = self.random.cell();
            if !self.is_snake(cell) {
                let (x, y) = cell.pixel();
                self.screen.draw(x, y, &[0b010, 0b101, 0b010]);
                self.screen.show_rows(y, CELL);
                return cell;
            }
        }
    }

    fn score(&mut self, score: usize) {
        let best = self.best;
        let _ = write!(self.screen.at(0, 0), "Score {score}  Best {best}  ");
        self.screen.show_rows(0, CHAR_HEIGHT);
    }

    /// A box with two lines in the middle.
    fn message(&mut self, first: &str, second: &str) {
        let (x, y, width, height) = (16, 24, 99, 19);
        self.screen.fill(x, y, width, height, true);
        self.screen.fill(x + 1, y + 1, width - 2, height - 2, false);
        for (text, y) in [(first, y + 4), (second, y + 11)] {
            // Every character is 4 pixels wide.
            let start = (WIDTH - 4 * text.len() as i32) / 2;
            let _ = self.screen.at(start, y).write_str(text);
        }
        self.screen.show();
    }

    /// Returns the score, or nothing if ON ends the program.
    fn play(&mut self) -> Option<usize> {
        self.screen.clear();
        self.screen
            .fill(0, TOP - 1, WIDTH - 1, HEIGHT - TOP + 1, true);
        self.screen
            .fill(LEFT, TOP, WIDTH - 3, HEIGHT - TOP - 1, false);
        self.screen.show();
        self.score(0);

        let mut direction: Direction = (1, 0);
        let mut head = Cell { x: 4, y: 6 };
        (self.snake.tail, self.snake.length) = (0, 0);
        self.snake.push(head);
        self.part(head, (0, 0), true);
        for _ in 0..3 {
            head = head.step(direction);
            self.snake.push(head);
            self.part(head, (-1, 0), true);
        }

        let mut score = 0;
        let mut food = self.food();
        let mut interval = SLOW;
        let mut next = ticks();
        loop {
            next = next.wrapping_add(interval);
            let left = next.wrapping_sub(ticks()) as i32;
            if left > 0 {
                pause(left as u32);
            } else {
                // Too late, so do not hurry afterwards.
                next = ticks();
            }

            // One turn per step. The system remembers the other keys, so that two quick
            // turns work.
            while let Some(press) = keys::next() {
                let new: Direction = match press.key {
                    Key::Left => (-1, 0),
                    Key::Right => (1, 0),
                    Key::Up => (0, -1),
                    Key::Down => (0, 1),
                    Key::Enter => {
                        if keys::wait().key == Key::On {
                            return None;
                        }
                        next = ticks();
                        continue;
                    }
                    Key::On => return None,
                    _ => continue,
                };
                // Neither the same direction nor back.
                if (new.0 == 0) != (direction.0 == 0) {
                    direction = new;
                    break;
                }
            }

            head = head.step(direction);
            if head == food {
                score += 1;
                self.best = self.best.max(score);
                self.score(score);
                interval = (interval - interval / 32).max(FAST);
            } else {
                // First, because the head may follow right behind the end.
                let (end, to_next) = self.snake.pop();
                self.part(end, to_next, false);
            }
            if !head.is_inside() || self.is_snake(head) {
                return Some(score);
            }
            self.snake.push(head);
            let (dx, dy) = direction;
            self.part(head, (-dx, -dy), true);
            if head == food {
                if self.snake.length == CELLS {
                    return Some(score);
                }
                food = self.food();
            }
        }
    }
}

#[unsafe(no_mangle)]
fn main() {
    let mut game = Game {
        screen: Screen::new(),
        snake: Snake {
            cells: [Cell { x: 0, y: 0 }; CELLS],
            tail: 0,
            length: 0,
        },
        random: Random(1),
        best: 0,
    };
    game.message("S N A K E", "ENTER: play  ON: quit");
    'games: loop {
        loop {
            match keys::wait().key {
                Key::Enter => break,
                Key::On => break 'games,
                _ => {}
            }
        }
        // Nobody knows when they press a key that exactly. It must not be 0.
        game.random = Random(ticks() | 1);
        let best = game.best;
        let Some(score) = game.play() else {
            break;
        };

        for _ in 0..4 {
            game.screen.invert(LEFT, TOP, WIDTH - 3, HEIGHT - TOP - 1);
            game.screen.show();
            pause(TICKS_PER_SECOND / 8);
        }
        let text = if score > best {
            "Best score!"
        } else {
            "Game over"
        };
        game.message(text, "ENTER: again  ON: quit");
    }
    println!("Snake, best score: {}", game.best);
}
