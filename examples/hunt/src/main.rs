//! Robot hunt, a game in a maze that is seen from inside.
//!
//! The arrow keys walk and turn, ENTER shoots, DEL shows the map, and ON ends the
//! program. When all robots of a level are destroyed, the exit opens.
//!
//! Lengths are in 1/256 of a cell of the maze.
#![no_std]
#![no_main]

mod levels;
mod pictures;
mod tables;

use core::fmt::Write;
use hp48_rt::keys::{self, Key};
use hp48_rt::println;
use hp48_rt::screen::{BARS_HEIGHT, Bar, CHAR_HEIGHT, HEIGHT, Screen, WIDTH};
use hp48_rt::time::{TICKS_PER_SECOND, pause, ticks};
use levels::{LEVELS, SIZE};
use pictures::{BATTERY, EXPLOSION, FLASH, GUN, REPAIR, ROBOT, ROBOT_SHOOTS};
use tables::{STRIP_ANGLE, STRIP_COSINE, STRIPS, TURN, cosine_256, length, scale, sine_256};

const CELL: i32 = 256;
/// The middle of the view.
const CENTER_X: i32 = 2 * STRIPS as i32;
const CENTER_Y: i32 = BARS_HEIGHT / 2;

/// The fewest ticks for a picture. That is what makes the game equally fast on faster
/// calculators and emulators.
const FRAME: u32 = TICKS_PER_SECOND / 16;

/// For how many ticks the player turns slowly.
const SLOW: u32 = TICKS_PER_SECOND / 4;

/// What the cells of the maze contain.
const EMPTY: u8 = 0;
const BRICKS: u8 = 1;
const PANELS: u8 = 2;
const EXIT: u8 = 3;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Nothing,
    Robot,
    Explosion,
    Repair,
    Battery,
}

/// What stands in the maze.
#[derive(Clone, Copy)]
struct Thing {
    kind: Kind,
    x: i32,
    y: i32,
    /// How many more hits it survives.
    armor: u8,
    /// Whether it has noticed the player.
    awake: bool,
    /// Whether the player sees it, and thus it sees the player.
    visible: bool,
    /// Ticks until a robot shoots, or until an explosion is over.
    timer: i32,
}

const NOTHING: Thing = Thing {
    kind: Kind::Nothing,
    x: 0,
    y: 0,
    armor: 0,
    awake: false,
    visible: false,
    timer: 0,
};
const THINGS: usize = 16;

/// How long a robot is seen shooting.
const SHOT: i32 = TICKS_PER_SECOND as i32 / 6;

struct Wall {
    distance: u32,
    kind: u8,
    /// Whether it goes from north to south.
    side: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum End {
    /// The player pressed ON.
    Quit,
    Exit,
    Destroyed,
}

struct Game {
    screen: Screen,
    map: [u8; SIZE * SIZE],
    things: [Thing; THINGS],
    x: i32,
    y: i32,
    angle: u32,
    /// For how many ticks the player has been turning.
    turning: u32,
    health: i32,
    shots: u32,
    level: usize,
    robots: u32,
    destroyed: u32,
    /// The robot that a shot would hit.
    target: Option<usize>,
    random: u32,
}

impl Game {
    fn load(&mut self) {
        self.things = [NOTHING; THINGS];
        self.robots = 0;
        self.target = None;
        let mut things = 0;
        for (row, line) in LEVELS[self.level].iter().enumerate() {
            for (column, c) in line.iter().enumerate() {
                let x = column as i32 * CELL + CELL / 2;
                let y = row as i32 * CELL + CELL / 2;
                let mut kind = Kind::Nothing;
                let mut cell = EMPTY;
                match c {
                    b'#' => cell = BRICKS,
                    b'%' => cell = PANELS,
                    b'E' => cell = EXIT,
                    b'R' => kind = Kind::Robot,
                    b'+' => kind = Kind::Repair,
                    b'B' => kind = Kind::Battery,
                    b'>' | b'v' | b'<' | b'^' => {
                        (self.x, self.y) = (x, y);
                        self.angle = match c {
                            b'>' => 0,
                            b'v' => TURN / 4,
                            b'<' => TURN / 2,
                            _ => TURN / 4 * 3,
                        };
                    }
                    _ => {}
                }
                self.map[row * SIZE + column] = cell;
                if kind != Kind::Nothing {
                    self.things[things] = Thing {
                        kind,
                        x,
                        y,
                        armor: 1,
                        timer: TICKS_PER_SECOND as i32,
                        ..NOTHING
                    };
                    things += 1;
                    self.robots += u32::from(kind == Kind::Robot);
                }
            }
        }
    }

    /// Follows a ray to the first wall. It goes from one line of the grid to the next.
    fn cast(&self, angle: u32) -> Wall {
        let (x, y) = (self.x as u32, self.y as u32);
        let (left, top) = (x & 255, y & 255);
        // Between two lines from north to south, and from west to east.
        let (length_x, length_y) = (length(angle.wrapping_add(TURN / 4)), length(angle));
        // Directions as positions in the map, where -1 is 255.
        let (step_x, first_x) = if angle.wrapping_add(TURN / 4) & (TURN / 2) == 0 {
            (1u8, 256 - left)
        } else {
            (255, left)
        };
        let (step_y, first_y) = if angle & (TURN / 2) == 0 {
            (16u8, 256 - top)
        } else {
            (240, top)
        };
        let mut next_x = length_x.wrapping_mul(first_x) >> 8;
        let mut next_y = length_y.wrapping_mul(first_y) >> 8;
        let mut at = ((y >> 8 << 4) | x >> 8) as u8;
        // There are walls all around the maze.
        loop {
            let side = next_x < next_y;
            let distance;
            if side {
                distance = next_x;
                next_x = next_x.wrapping_add(length_x);
                at = at.wrapping_add(step_x);
            } else {
                distance = next_y;
                next_y = next_y.wrapping_add(length_y);
                at = at.wrapping_add(step_y);
            }
            let kind = self.map[usize::from(at)];
            if kind != EMPTY {
                return Wall {
                    distance,
                    kind,
                    side,
                };
            }
        }
    }

    /// Draws what the player sees. `flash` is for a shot.
    fn draw(&mut self, flash: bool) {
        let mut distances = [0; STRIPS];
        let mut farthest = 0;
        let mut bars = [Bar::new(1, [0, 0]); STRIPS];
        for i in 0..STRIPS {
            let angle = self.angle.wrapping_add(i32::from(STRIP_ANGLE[i]) as u32);
            let wall = self.cast(angle);
            // How far it is in the direction of the view. Otherwise walls look bent.
            let distance = wall.distance.wrapping_mul(STRIP_COSINE[i].into()) >> 8;
            let pattern = match (wall.kind, wall.side) {
                (BRICKS, false) => [0b0001, 0b0100],
                (BRICKS, true) => [0b0101, 0b1010],
                (PANELS, false) => [0b1111, 0b0000],
                (PANELS, true) => [0b1111, 0b0101],
                _ => [0b0101, 0b0101],
            };
            distances[i] = distance;
            farthest = farthest.max(distance);
            // `scale` is times 16, and this is half the height.
            bars[i] = Bar::new(scale(distance) >> 5, pattern);
        }
        self.screen.bars(&bars);

        self.draw_things(&distances, farthest);
        if flash {
            self.screen.picture(&FLASH, CENTER_X - 8, 27, 16, !0);
        }
        let y = BARS_HEIGHT - 16;
        self.screen.picture(&GUN, CENTER_X - 8, y, 16, !0);
        // Where a shot goes.
        self.screen.invert(CENTER_X - 1, CENTER_Y, 3, 1);
        self.screen.invert(CENTER_X, CENTER_Y - 1, 1, 3);
    }

    /// Draws what is in front of the walls, which have these distances.
    fn draw_things(&mut self, distances: &[u32; STRIPS], farthest: u32) {
        let (sine, cosine) = (sine_256(self.angle), cosine_256(self.angle));
        // Things in front of the player, the farthest first.
        let mut order = [(0, 0, 0); THINGS];
        let mut count = 0;
        for i in 0..THINGS {
            let thing = &mut self.things[i];
            thing.visible = false;
            if thing.kind == Kind::Nothing {
                continue;
            }
            let dx = thing.x.wrapping_sub(self.x);
            let dy = thing.y.wrapping_sub(self.y);
            // Many are behind the player, which the signs tell without a multiplication.
            if dx ^ cosine < 0 && dy ^ sine < 0 {
                continue;
            }
            // Nothing here can overflow: 4096 * 256 * 2 is the most.
            let distance = dx.wrapping_mul(cosine).wrapping_add(dy.wrapping_mul(sine));
            if distance < CELL * CELL / 3 {
                continue;
            }
            let right = dy.wrapping_mul(cosine).wrapping_sub(dx.wrapping_mul(sine));
            if right.abs() > distance {
                continue;
            }
            let (distance, right) = ((distance as u32 >> 8) as i32, right >> 8);
            if distance as u32 > farthest {
                continue;
            }
            let mut place = count;
            while place > 0 && order[place - 1].0 < distance {
                order[place] = order[place - 1];
                place -= 1;
            }
            order[place] = (distance, right, i);
            count += 1;
        }
        self.target = None;
        for &(distance, right, i) in &order[..count] {
            let thing = self.things[i];
            let picture = match thing.kind {
                Kind::Robot if thing.awake && thing.timer < SHOT => &ROBOT_SHOOTS,
                Kind::Robot => &ROBOT,
                Kind::Explosion => &EXPLOSION,
                Kind::Repair => &REPAIR,
                _ => &BATTERY,
            };
            // A wall there is that high, times 16. Things have 3/4 of it, and stand on the
            // same floor.
            let scale = scale(distance as u32);
            let size = (scale * 3) >> 6;
            let x = CENTER_X + (right.wrapping_mul(scale as i32) >> 12);
            let y = CENTER_Y + (scale >> 5) as i32 - size as i32;
            let left = x - (size >> 1) as i32;
            let end = left + size as i32;
            if left >= 4 * STRIPS as i32 || end <= 0 {
                continue;
            }
            // Walls that are nearer hide it.
            let first = left.max(0) as u32 >> 2;
            let last = (end - 1).min(4 * STRIPS as i32 - 1) as u32 >> 2;
            let mut strips = 0;
            let mut strip = 1u32 << first;
            for wall in &distances[first as usize..=last as usize] {
                if *wall > distance as u32 {
                    strips |= strip;
                }
                strip = strip.wrapping_add(strip);
            }
            if strips == 0 {
                continue;
            }
            let visible = self.screen.picture(picture, left, y, size, strips);
            self.things[i].visible = visible;
            // A shot has to hit more than the edge.
            let near = x.abs_diff(CENTER_X) <= (size >> 2).max(2);
            if near && thing.kind == Kind::Robot && strips >> (CENTER_X >> 2) & 1 == 1 {
                self.target = Some(i);
            }
        }
    }

    fn status(&mut self) {
        let (health, shots, robots) = (self.health.max(0), self.shots, self.robots);
        let y = HEIGHT - CHAR_HEIGHT;
        self.screen.fill(0, y, WIDTH, CHAR_HEIGHT, false);
        let mut text = self.screen.at(0, y);
        let _ = write!(text, "Armor {health}  Shots {shots}  ");
        let _ = if robots == 0 {
            write!(text, "Exit open")
        } else {
            write!(text, "Robots {robots}")
        };
        self.screen.show_rows(y, CHAR_HEIGHT);
    }

    /// Whether the player or a robot would be in a wall there.
    fn is_wall(&self, x: i32, y: i32) -> bool {
        const HALF: u32 = 60;
        let (x, y) = (x as u32, y as u32);
        let left = x.wrapping_sub(HALF) >> 8;
        let right = x.wrapping_add(HALF) >> 8;
        let top = y.wrapping_sub(HALF) >> 8 << 4;
        let bottom = y.wrapping_add(HALF) >> 8 << 4;
        let is_wall = |at: u32| self.map[at as usize & (SIZE * SIZE - 1)] != EMPTY;
        // Usually, all four corners are in the same cell.
        is_wall(top | left)
            || right != left && is_wall(top | right)
            || bottom != top && (is_wall(bottom | left) || right != left && is_wall(bottom | right))
    }

    fn cell(&self, x: i32, y: i32) -> u8 {
        self.map[((y >> 8 << 4) | x >> 8) as usize & (SIZE * SIZE - 1)]
    }

    /// Walks, but not through walls. Returns whether the exit is right in front.
    fn walk(&mut self, length: i32) -> bool {
        // The player may stop one step before a wall: 60 and at most 1/5 of 512.
        const NEAR: i32 = 170;
        let dx = (length * cosine_256(self.angle)) >> 8;
        let dy = (length * sine_256(self.angle)) >> 8;
        // One after the other, so that the player slides along walls.
        if !self.is_wall(self.x + dx, self.y) {
            self.x += dx;
        }
        if !self.is_wall(self.x, self.y + dy) {
            self.y += dy;
        }
        let (x, y) = (self.x, self.y);
        [(NEAR, 0), (-NEAR, 0), (0, NEAR), (0, -NEAR)]
            .iter()
            .any(|(dx, dy)| self.cell(x + dx, y + dy) == EXIT)
    }

    fn random(&mut self) -> u32 {
        self.random ^= self.random << 13;
        self.random ^= self.random >> 17;
        self.random ^= self.random << 5;
        self.random >> 8
    }

    /// Moves everything but the player. Returns whether the player was hit.
    fn update(&mut self, time: i32) -> bool {
        let mut hit = false;
        for i in 0..THINGS {
            // Most of them do nothing.
            let thing = &self.things[i];
            if thing.kind == Kind::Nothing
                || thing.kind == Kind::Robot && !(thing.awake || thing.visible)
            {
                continue;
            }
            let mut thing = *thing;
            let (dx, dy) = (self.x - thing.x, self.y - thing.y);
            let distance = dx.abs().max(dy.abs());
            match thing.kind {
                Kind::Explosion => {
                    thing.timer -= time;
                    if thing.timer < 0 {
                        thing.kind = Kind::Nothing;
                    }
                }
                Kind::Repair if distance < CELL / 2 && self.health < 100 => {
                    self.health = (self.health + 40).min(100);
                    thing.kind = Kind::Nothing;
                    self.things[i] = thing;
                    self.status();
                }
                Kind::Battery if distance < CELL / 2 => {
                    self.shots += 8;
                    thing.kind = Kind::Nothing;
                    self.things[i] = thing;
                    self.status();
                }
                Kind::Robot => {
                    thing.awake = true;
                    if thing.visible || thing.timer < SHOT {
                        thing.timer -= time;
                    }
                    if thing.timer < 0 {
                        thing.timer = (TICKS_PER_SECOND + (self.random() & 0x1FFF)) as i32;
                        // The farther away, the more often it misses.
                        let luck = (self.random() & 0x3FF) as i32;
                        if thing.visible && luck > distance / 2 {
                            self.health -= if distance < 2 * CELL { 12 } else { 6 };
                            hit = true;
                        }
                    }
                    // About 3/4 of a cell per second.
                    let step = (time * 3) >> 7;
                    if distance > CELL + CELL / 2 {
                        let x = thing.x + dx.clamp(-step, step);
                        let y = thing.y + dy.clamp(-step, step);
                        if self.is_free(i, x, y) {
                            // Along walls, like the player.
                            if !self.is_wall(x, thing.y) {
                                thing.x = x;
                            }
                            if !self.is_wall(thing.x, y) {
                                thing.y = y;
                            }
                        }
                    }
                }
                _ => continue,
            }
            self.things[i] = thing;
        }
        hit
    }

    /// Whether no other robot is there. Only one of two waits, so that both get away.
    fn is_free(&self, robot: usize, x: i32, y: i32) -> bool {
        // From -150 to 149, without `abs`.
        let is_near = |a: i32, b: i32| (a.wrapping_sub(b).wrapping_add(150) as u32) < 300;
        !self.things[..robot]
            .iter()
            .any(|other| other.kind == Kind::Robot && is_near(other.x, x) && is_near(other.y, y))
    }

    fn shoot(&mut self) {
        self.shots -= 1;
        if let Some(i) = self.target {
            let robot = &mut self.things[i];
            robot.awake = true;
            if robot.armor > 0 {
                robot.armor -= 1;
            } else {
                robot.kind = Kind::Explosion;
                robot.timer = TICKS_PER_SECOND as i32 / 2;
                self.robots -= 1;
                self.destroyed += 1;
                self.target = None;
            }
        }
        self.status();
    }

    fn show_map(&mut self) {
        const DOT: i32 = 3;
        let left = (WIDTH - DOT * SIZE as i32) / 2;
        self.screen.clear();
        for i in 0..SIZE * SIZE {
            let x = left + DOT * (i % SIZE) as i32;
            let y = DOT * (i / SIZE) as i32;
            match self.map[i] {
                EMPTY => {}
                EXIT => self.screen.fill(x + 1, y + 1, 1, 1, true),
                _ => self.screen.fill(x, y, DOT, DOT, true),
            }
        }
        let (x, y) = (left + (DOT * self.x >> 8), DOT * self.y >> 8);
        // Where the player is, and looks.
        self.screen.fill(x - 1, y - 1, 3, 3, true);
        let (dx, dy) = (cosine_256(self.angle), sine_256(self.angle));
        for i in 2..6 {
            self.screen.set(x + (i * dx >> 8), y + (i * dy >> 8), true);
        }
        let _ = write!(self.screen.at(0, 0), "Level {}", self.level + 1);
        let _ = write!(self.screen.at(0, 50), "Any key: back");
        self.screen.show();
    }

    fn play(&mut self) -> End {
        self.screen.clear();
        self.screen.show();
        self.status();
        self.draw(false);
        let mut last = ticks();
        loop {
            let mut shoots = false;
            // Also keys that are up again already. Up, down, left, right.
            let mut pressed = [false; 4];
            while let Some(press) = keys::next() {
                match press.key {
                    Key::On => return End::Quit,
                    Key::Enter => shoots = self.shots > 0,
                    Key::Up => pressed[0] = true,
                    Key::Down => pressed[1] = true,
                    Key::Left => pressed[2] = true,
                    Key::Right => pressed[3] = true,
                    Key::Del => {
                        self.show_map();
                        if keys::wait().key == Key::On {
                            return End::Quit;
                        }
                        self.screen.clear();
                        self.status();
                        last = ticks();
                    }
                    _ => {}
                }
            }

            // How much time this picture stands for, but not too much for one step.
            let passed = ticks().wrapping_sub(last);
            if passed < FRAME {
                pause(FRAME - passed);
            }
            let now = ticks();
            let time = now.wrapping_sub(last).min(TICKS_PER_SECOND / 5);
            last = now;

            for (pressed, key) in
                pressed
                    .iter_mut()
                    .zip([Key::Up, Key::Down, Key::Left, Key::Right])
            {
                *pressed |= keys::is_down(key);
            }
            let [up, down, left, right] = pressed;
            if left != right {
                // Slowly at first, to aim. The first step is small, however long it takes.
                let angle = match self.turning {
                    0 => (time >> 6).min(8),
                    ..SLOW => time >> 6,
                    _ => (time * 3) >> 6,
                };
                self.turning = (self.turning + time).min(TICKS_PER_SECOND);
                self.angle = if left {
                    self.angle.wrapping_sub(angle)
                } else {
                    self.angle.wrapping_add(angle)
                } & (TURN - 1);
            } else {
                self.turning = 0;
            }
            if up != down {
                // About 2 cells per second.
                let length = time as i32 >> 4;
                let at_exit = self.walk(if up { length } else { -length });
                if at_exit && self.robots == 0 {
                    return End::Exit;
                }
            }
            if shoots {
                self.shoot();
            }
            let hit = self.update(time as i32);
            self.draw(shoots);
            if hit {
                self.screen.invert(0, 0, 4 * STRIPS as i32, BARS_HEIGHT);
                self.status();
            }
            self.screen.show_rows(0, BARS_HEIGHT);
            if self.health <= 0 {
                return End::Destroyed;
            }
        }
    }

    /// Shows some lines and waits. Returns false for ON.
    fn message(&mut self, lines: &[&str]) -> bool {
        self.screen.clear();
        let mut y = (HEIGHT - 9 * lines.len() as i32) / 2;
        for line in lines {
            let x = (WIDTH - 4 * line.len() as i32) / 2;
            let _ = self.screen.at(x, y).write_str(line);
            y += 9;
        }
        self.screen.show();
        loop {
            match keys::wait().key {
                Key::Enter => return true,
                Key::On => return false,
                _ => {}
            }
        }
    }
}

#[unsafe(no_mangle)]
fn main() {
    let mut game = Game {
        screen: Screen::new(),
        map: [EMPTY; SIZE * SIZE],
        things: [NOTHING; THINGS],
        x: 0,
        y: 0,
        angle: 0,
        turning: 0,
        health: 0,
        shots: 0,
        level: 0,
        robots: 0,
        destroyed: 0,
        target: None,
        random: 1,
    };
    let title = [
        "R O B O T   H U N T",
        "Arrows: walk and turn",
        "ENTER: shoot   DEL: map",
        "Destroy all robots,",
        "then find the exit",
        "ENTER: start   ON: quit",
    ];
    let mut goes_on = game.message(&title);
    while goes_on {
        // It must not be 0.
        game.random = ticks() | 1;
        (game.health, game.shots, game.level, game.destroyed) = (100, 20, 0, 0);
        goes_on = loop {
            game.load();
            match game.play() {
                End::Quit => break false,
                End::Destroyed => {
                    pause(TICKS_PER_SECOND);
                    break game.message(&["The robots have won", "ENTER: again   ON: quit"]);
                }
                End::Exit => {}
            }
            game.level += 1;
            game.health = 100;
            game.shots += 5;
            if game.level == LEVELS.len() {
                break game.message(&[
                    "You have won!",
                    "All robots are destroyed",
                    "ENTER: again   ON: quit",
                ]);
            }
            if !game.message(&["You found the exit", "ENTER: next level"]) {
                break false;
            }
        };
    }
    println!("Robot hunt, destroyed: {}", game.destroyed);
}
