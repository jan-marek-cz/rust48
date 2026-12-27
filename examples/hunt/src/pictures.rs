//! Everything that stands in the maze, as text: `#` is dark, `.` is light, and through
//! the rest one sees what is behind.

use hp48_rt::screen::Picture;

pub static ROBOT: Picture = Picture::new([
    b"       ##       ",
    b"       ##       ",
    b"    ########    ",
    b"    #......#    ",
    b"    #.#..#.#    ",
    b"    #......#    ",
    b"    ########    ",
    b"      #..#      ",
    b"   ##########   ",
    b"  ##.#....#.##  ",
    b"  #.#..##..#.#  ",
    b"  #.#......#.#  ",
    b"  ##########.#  ",
    b"    #.#  #.# #  ",
    b"    #.#  #.#    ",
    b"   ####  ####   ",
])
.with_border();

/// While it shoots.
pub static ROBOT_SHOOTS: Picture = Picture::new([
    b"       ##       ",
    b"       ##       ",
    b"    ########    ",
    b"    #......#    ",
    b"    ###..###    ",
    b"    #......#    ",
    b" # # ####### # #",
    b"  .#. #..#  .#. ",
    b" #.#.######.#.# ",
    b"  .#.#....#.#.  ",
    b" # ###.##.### # ",
    b"   ###....###   ",
    b"    ########    ",
    b"    #.#  #.#    ",
    b"    #.#  #.#    ",
    b"   ####  ####   ",
])
.with_border();

pub static EXPLOSION: Picture = Picture::new([
    b"                ",
    b"   #    #    #  ",
    b"    #   #   #   ",
    b"  #  #.###.#  # ",
    b"   #.#.....#.#  ",
    b"    #..#.#..#   ",
    b"  ##..#...#..## ",
    b"    #...#...#   ",
    b" ###...###...###",
    b"    #...#...#   ",
    b"  ##..#...#..## ",
    b"    #..#.#..#   ",
    b"   #.#.....#.#  ",
    b"  #  #.###.#  # ",
    b"    #   #   #   ",
    b"   #    #    #  ",
])
.with_border();

pub static REPAIR: Picture = Picture::new([
    b"                ",
    b"                ",
    b"                ",
    b"                ",
    b"                ",
    b"                ",
    b"                ",
    b"                ",
    b"      ####      ",
    b"   ##########   ",
    b"   #...##...#   ",
    b"   #...##...#   ",
    b"   #.######.#   ",
    b"   #...##...#   ",
    b"   #...##...#   ",
    b"   ##########   ",
])
.with_border();

pub static BATTERY: Picture = Picture::new([
    b"                ",
    b"                ",
    b"                ",
    b"                ",
    b"                ",
    b"                ",
    b"                ",
    b"      ####      ",
    b"    ########    ",
    b"    #......#    ",
    b"    #..#...#    ",
    b"    #.##...#    ",
    b"    #.####.#    ",
    b"    #...##.#    ",
    b"    #...#..#    ",
    b"    ########    ",
])
.with_border();

/// What the player holds, at the bottom of the view.
pub static GUN: Picture = Picture::new([
    b"       ##       ",
    b"      #..#      ",
    b"      #..#      ",
    b"      #..#      ",
    b"     ##..##     ",
    b"     #.##.#     ",
    b"     #.##.#     ",
    b"    ##.##.##    ",
    b"    #......#    ",
    b"   ##.####.##   ",
    b"   #.######.#   ",
    b"   #.######.#   ",
    b"  ##........##  ",
    b"  #..........#  ",
    b"  #..........#  ",
    b"  #..........#  ",
])
.with_border();

pub static FLASH: Picture = Picture::new([
    b"                ",
    b"                ",
    b"                ",
    b"                ",
    b"        #       ",
    b"   #    #   #   ",
    b"    #  #.# #    ",
    b"     ##...#     ",
    b"   ##.......##  ",
    b"     #.....#    ",
    b"    #.......#   ",
    b"  ##..#...#..## ",
    b"     #.....#    ",
    b"    # #...# #   ",
    b"       #.#      ",
    b"        #       ",
])
.with_border();
