//! References and memory access. See milestone1.rs for how fixtures are used.

use core::hint::black_box;
use core::mem::{MaybeUninit, swap};
use core::ptr;

#[derive(Clone, Copy, PartialEq)]
struct Inner {
    tag: u8,
    value: u32,
}

#[derive(Clone, Copy)]
struct Outer {
    small: u8,
    inner: [Inner; 3],
    wide: u64,
}

fn inner(a: u32, b: u32, i: u8) -> Inner {
    Inner {
        tag: a as u8 ^ i,
        value: b.wrapping_add(i as u32),
    }
}

fn outer(a: u32, b: u32) -> Outer {
    Outer {
        small: b as u8,
        inner: [inner(a, b, 0), inner(a, b, 1), inner(a, b, 2)],
        wide: (a as u64) << 32 | b as u64,
    }
}

/// `x % n` for the low bits of `x`: general division is not supported yet.
#[inline(never)]
fn modulo(x: u32, n: u32) -> u32 {
    let mut x = x & 0x3FF;
    while x >= n {
        x -= n;
    }
    x
}

/// Mixes values of all sizes into one, so that no wrong byte is missed.
#[inline(never)]
fn mix(acc: u32, value: u64) -> u32 {
    let folded = value as u32 ^ (value >> 32) as u32;
    acc.rotate_left(5) ^ folded
}

#[inline(never)]
fn add_to(target: &mut u32, value: &u32) -> u32 {
    let old = *target;
    *target = target.wrapping_add(*value);
    old
}

#[unsafe(no_mangle)]
pub fn references(a: u32, b: u32) -> u32 {
    let (mut x, mut y) = (a, b);
    let old = add_to(&mut x, &y);
    swap(&mut x, &mut y);
    let nested = &mut &mut y;
    **nested ^= old;
    mix(x, y as u64)
}

#[inline(never)]
fn change(outer: &mut Outer, index: usize) -> &mut Inner {
    outer.small = outer.small.wrapping_add(1);
    outer.wide ^= 0x1234_5678_9ABC;
    &mut outer.inner[index]
}

#[unsafe(no_mangle)]
pub fn structs(a: u32, b: u32) -> u32 {
    let mut s = outer(a, b);
    let inner = change(&mut s, modulo(a, 3) as usize);
    inner.tag ^= 0x55;
    inner.value ^= a;
    let copy = black_box(s);
    let mut total = mix(copy.small as u32, copy.wide);
    for inner in &copy.inner {
        total = mix(mix(total, inner.tag as u64), inner.value as u64);
    }
    total
}

#[inline(never)]
fn fill(out: &mut [[u16; 5]; 4], a: u32, row: usize) {
    let mut column = 0;
    while column < 5 {
        out[row][column] = (a >> column) as u16;
        column += 1;
    }
}

/// Arrays of arrays, and an index that can be out of bounds.
#[unsafe(no_mangle)]
pub fn arrays(a: u32, b: u32) -> u32 {
    let mut grid = [[b as u16; 5]; 4];
    let mut row = 0;
    while row < 4 {
        fill(&mut grid, a ^ row as u32, row);
        row += 2;
    }
    let bytes = [a as u8; 100];
    let zeros = [0u64; 20];
    let picked = grid[modulo(a, 5) as usize][modulo(b, 5) as usize];
    mix(
        picked as u32,
        black_box(&bytes)[99] as u64 | black_box(&zeros)[19],
    )
}

#[inline(never)]
fn sum(values: &[u32]) -> u32 {
    let mut total = 0u32;
    let mut i = 0;
    while i < values.len() {
        total = total.wrapping_mul_3() ^ values[i];
        i += 1;
    }
    total
}

trait Triple {
    fn wrapping_mul_3(self) -> u32;
}

impl Triple for u32 {
    fn wrapping_mul_3(self) -> u32 {
        self.wrapping_add(self).wrapping_add(self)
    }
}

#[inline(never)]
fn patterns(values: &[u32]) -> u32 {
    match values {
        [] => 1,
        [one] => *one,
        [one, two] => one ^ (two << 1),
        [first, middle @ .., before, last] => {
            sum(middle) ^ first.wrapping_add(*last) ^ (before << 1) ^ middle.len() as u32
        }
    }
}

#[unsafe(no_mangle)]
pub fn slices(a: u32, b: u32) -> u32 {
    let values = [a, b, a ^ b, 7, a & b, 9, a | b];
    let [_, tail @ .., last] = &values;
    let len = (b % 8) as usize;
    patterns(&values[..len]) ^ sum(tail) ^ last ^ values[len..].len() as u32
}

#[unsafe(no_mangle)]
pub fn iterators(a: u32, b: u32) -> u32 {
    let mut values = [a, b, 3, 4, 5];
    for value in &mut values {
        *value ^= b;
    }
    let mut total = 0;
    for value in &values {
        total = mix(total, *value as u64);
    }
    for i in 0..modulo(a, 7) {
        total = mix(total, i as u64);
    }
    total
}

static TABLE: [u16; 6] = [1, 10, 100, 1000, 10000, 0xFFFF];
static WORDS: [&str; 3] = ["saturn", "", "hp48"];
static FUNCTIONS: [fn(u32) -> u32; 2] = [increment, invert];
static mut COUNTER: u32 = 5;
static mut BUFFER: [u8; 300] = [0; 300];

fn increment(x: u32) -> u32 {
    x.wrapping_add(1)
}

fn invert(x: u32) -> u32 {
    !x
}

#[unsafe(no_mangle)]
pub fn statics(a: u32, b: u32) -> u32 {
    let word = WORDS[modulo(b, 3) as usize].as_bytes();
    let mut total = TABLE[modulo(a, 6) as usize] as u32;
    let mut i = 0;
    while i < word.len() {
        total = mix(total, word[i] as u64);
        i += 1;
    }
    unsafe {
        COUNTER ^= a;
        BUFFER[modulo(a, 300) as usize] ^= b as u8;
        total = mix(
            total,
            COUNTER as u64 | (BUFFER[modulo(b, 300) as usize] as u64) << 32,
        );
    }
    FUNCTIONS[(a & 1) as usize](total)
}

#[derive(Clone, Copy)]
enum Direct {
    Empty,
    Byte(u8),
    Pair { x: u32, y: u16 },
}

#[derive(Clone, Copy)]
enum Niche {
    None,
    Other,
    Flag(bool),
}

#[repr(i8)]
#[derive(Clone, Copy)]
enum Signed {
    Low = -100,
    Zero = 0,
    High = 100,
}

#[inline(never)]
fn direct(a: u32, b: u32) -> Direct {
    match modulo(a, 3) {
        0 => Direct::Empty,
        1 => Direct::Byte(b as u8),
        _ => Direct::Pair { x: b, y: a as u16 },
    }
}

#[inline(never)]
fn niche(a: u32) -> Niche {
    match a % 4 {
        0 => Niche::None,
        1 => Niche::Other,
        n => Niche::Flag(n == 2),
    }
}

#[inline(never)]
fn find(values: &[u32], wanted: u32) -> Option<&u32> {
    let mut i = 0;
    while i < values.len() {
        if values[i] == wanted {
            return Some(&values[i]);
        }
        i += 1;
    }
    None
}

#[unsafe(no_mangle)]
pub fn enums(a: u32, b: u32) -> u32 {
    let first = match direct(a, b) {
        Direct::Empty => 1,
        Direct::Byte(b) => b as u32 + 2,
        Direct::Pair { x, y } => mix(x, y as u64),
    };
    let second = match niche(a) {
        Niche::None => 3,
        Niche::Other => 4,
        Niche::Flag(false) => 5,
        Niche::Flag(true) => 6,
    };
    let signed = match modulo(b, 3) {
        0 => Signed::Low,
        1 => Signed::Zero,
        _ => Signed::High,
    };
    let found = match find(&[1, 2, a], b % 4) {
        Some(value) => *value,
        None => 99,
    };
    mix(mix(first, second), black_box(signed) as i64 as u64) ^ found
}

/// Raw pointers and the functions of `core::ptr`.
#[unsafe(no_mangle)]
pub fn raw(a: u32, b: u32) -> u32 {
    let mut bytes = [0u8; 100];
    let p = &raw mut bytes as *mut u8;
    let (from, to) = (modulo(a, 40) as usize, modulo(b, 40) as usize);
    let mut total;
    unsafe {
        let mut i = 0;
        while i < 100 {
            p.add(i).write((a as u8).wrapping_add(i as u8));
            i += 1;
        }
        // Overlapping, in both directions.
        ptr::copy(p.add(from), p.add(to), modulo(b, 60) as usize);
        ptr::write_bytes(p.add(from + 1), b as u8, to / 2);
        let word = p.add(to).cast::<u32>().read_unaligned();
        p.add(3)
            .cast::<[u8; 2]>()
            .write_volatile([b as u8, a as u8]);
        total = mix(word, p.add(4).read_volatile() as u64);

        let mut copy = MaybeUninit::<[u8; 100]>::uninit();
        ptr::copy_nonoverlapping(p, copy.as_mut_ptr().cast(), 100);
        let copy = copy.assume_init();
        let mut i = 0;
        while i < 100 {
            total = mix(total, copy[i] as u64);
            i += 1;
        }

        let structs = [[a; 3]; 7];
        let first = &raw const structs[modulo(from as u32, 7) as usize];
        let second = &raw const structs[modulo(to as u32, 7) as usize];
        total = mix(total, first.offset_from(second) as i64 as u64);
        total = mix(total, (first < second) as u64);
        total ^= *first.cast::<u32>().add(1);
    }
    total
}

#[unsafe(no_mangle)]
pub fn comparisons(a: u32, b: u32) -> u32 {
    let x = [a as u8, b as u8, 3, 4];
    let mut y = [a as u8, b as u8, 3, 4];
    y[(a % 4) as usize] ^= (b & 1) as u8 * 0x81;
    let order = black_box(&x[..]).cmp(black_box(&y[..])) as i32 as u32;
    let equal = x == y;
    let sliced = x[..2] == y[..2];
    let text = "abc".as_bytes() == black_box("abd").as_bytes();
    order << 3 | (equal as u32) << 2 | (sliced as u32) << 1 | text as u32
}

#[inline(never)]
fn make(a: u32, b: u32) -> Outer {
    outer(a, b)
}

/// Results that a call writes to memory, and copies between memory.
#[unsafe(no_mangle)]
pub fn moves(a: u32, b: u32) -> u32 {
    let mut all = [make(1, 2); 3];
    let slot = &mut all[modulo(a, 3) as usize];
    *slot = make(a, b);
    slot.wide = black_box(slot.wide) ^ 1;
    let middle = slot.inner[1];
    slot.inner[2] = middle;
    let (first, rest) = all.split_at_mut(1);
    rest[(b % 2) as usize] = first[0];
    let mut wide = [a as u128, b as i32 as u128];
    let [x, y] = &mut wide;
    swap(x, y);
    let total = black_box(wide)[0] as u64;
    let mut total = mix(
        total as u32,
        (wide[0] < wide[1]) as u64 | (total >> 32) << 1,
    );
    let mut i = 0;
    while i < 3 {
        total = mix(total, all[i].wide);
        total = mix(total, all[i].inner[2].value as u64);
        total = mix(total, (all[i].inner[1] == all[i].inner[2]) as u64);
        i += 1;
    }
    total
}

#[track_caller]
#[inline(never)]
fn line() -> u32 {
    core::panic::Location::caller().line()
}

#[unsafe(no_mangle)]
pub fn locations(_: u32, _: u32) -> u32 {
    let first = line();
    let second = line();
    let pointer: fn() -> u32 = line;
    first << 16 | second << 4 | (pointer() != 0) as u32
}

#[unsafe(no_mangle)]
pub fn panics(a: u32, b: u32) -> u32 {
    if modulo(a, 3) == 0 {
        panic!("a message");
    }
    let some = if b % 2 == 0 { Some(a) } else { None };
    some.unwrap()
}

#[inline(never)]
fn blend(a: u32, b: u32, c: u32) -> u32 {
    a.wrapping_mul(31) ^ b.rotate_left(5) ^ c.wrapping_add(7)
}

#[inline(never)]
fn four(a: u32, b: u32) -> [u32; 4] {
    [a ^ 1, b ^ 2, a & b, a | b]
}

/// Assignments whose value is never used must not overwrite what is in use.
#[unsafe(no_mangle)]
#[allow(unused_assignments)]
pub fn dead_stores(a: u32, b: u32) -> u32 {
    let mut one = blend(a, b, 1);
    let mut pair = (blend(b, a, 2), blend(a, a, 3), 0u32);
    let first = blend(one, pair.0, pair.1);
    let x = blend(first, a, 4);
    let y = blend(first, b, 5);
    let z = blend(x, y, 6);
    one = a ^ 0x55;
    pair = (b, a, first);
    pair.2 = b ^ 0x77;
    let w = blend(z, x, 8);
    if w & 1 == 0 {
        one = blend(x, y, z);
        pair.1 = one ^ 3;
    }
    blend(x ^ first, y, z ^ w)
}

/// Values that change through a pointer while a register may hold them.
#[unsafe(no_mangle)]
pub fn aliases(a: u32, b: u32) -> u32 {
    let mut x = a;
    let mut y = [a, b];
    let p = &raw mut x;
    let q = (&raw mut y).cast::<u32>();
    // SAFETY: both point to locals, and nothing else borrows these.
    unsafe {
        *p = 1;
        let before = x;
        *p = 2;
        let after = x;
        *q = before;
        let old = y[0];
        *q = 9;
        let new = y[0];
        *q.add(1) = x;
        blend(before * 10 + after, old * 10 + new, y[1])
    }
}

/// A large result that is still in use while the next call's arguments are
/// computed.
#[unsafe(no_mangle)]
pub fn overlapping(a: u32, b: u32) -> u32 {
    let r = four(a, b);
    let t = r[0] ^ b;
    let s = r[1].wrapping_add(t);
    let u = r[2] ^ s ^ r[3];
    let v = blend(t, s, u);
    let q = four(v, t);
    blend(q[3] ^ v, q[2].wrapping_add(q[0]), q[1] ^ q[3])
}

#[derive(Clone, Copy)]
enum Mixed {
    One(u64),
    Two(u64, u64),
    None,
}

/// The same without `Copy`, so that clones are made one by one.
#[derive(Clone)]
enum Owned {
    One(u64),
    Two(u64, u64),
    None,
}

/// Copies of more than 32 bytes over long distances, while registers hold locals
/// and halves of other values.
#[unsafe(no_mangle)]
pub fn long_copies(a: u32, b: u32) -> u32 {
    let wide = (a as u64) << 32 | b as u64;
    let mixed = [Mixed::One(wide), Mixed::None, Mixed::Two(wide, 5)].into_iter();
    let owned = [Owned::Two(7, wide), Owned::None, Owned::One(wide)].into_iter();
    let mut acc = mixed.clone().count() as u32 + b % 8;
    acc = acc * 10 + owned.clone().count() as u32;
    for value in mixed.clone() {
        acc = match value {
            Mixed::One(x) => mix(acc, x),
            Mixed::Two(x, y) => mix(mix(acc, x), y),
            Mixed::None => acc ^ 1,
        };
    }
    for value in owned.clone() {
        acc = match value {
            Owned::One(x) => mix(acc, x),
            Owned::Two(x, y) => mix(mix(acc, x), y),
            Owned::None => acc ^ 1,
        };
    }
    acc
}

/// The same without anything else, because that changes which registers are used.
#[unsafe(no_mangle)]
pub fn copied_iterator(a: u32, b: u32) -> u32 {
    let all = [Mixed::One(a as u64), Mixed::None];
    (all.into_iter().clone().count() as u32).wrapping_add(b)
}

#[unsafe(no_mangle)]
pub fn cloned_iterator(a: u32, b: u32) -> u32 {
    let all = [Owned::One(a as u64), Owned::None];
    (all.into_iter().clone().count() as u32).wrapping_add(b)
}
